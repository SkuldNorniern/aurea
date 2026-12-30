//! The ZenGPU instance and device, with the upload jobs and pipeline sets kept on it.

use aurea_foundation::opaque_debug;
use std::collections::{HashMap, HashSet};
use std::mem;
use std::sync::atomic::AtomicU64;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use aurea_foundation::{AureaError, AureaResult};
use zengpu::hal::{
    DeviceRequest, DeviceType, Features, Format, GpuAdapter, GpuDevice, GpuError, PipelineHandle,
    Point, Submission, SubmissionStatus, TextureHandle, TextureWrite,
};
use zengpu::native::{NativeAdapter, NativeDevice, NativeInstance};
#[cfg(not(any(target_os = "macos", target_os = "ios")))]
use zengpu::vulkan::DeviceContext;

use super::super::pipelines::{Pipelines, create_mip_down};
use super::super::surface::WINDOW_FORMAT;
use super::gpu_err;
use super::image::{ZenGpuImage, make_image_texture};
use super::mip::{CpuMips, Mips, Task, land_cpu_mips, mip_levels};
use crate::gpu::batch::DrawRef;
use crate::renderer::FrameWaker;
use crate::types::{GpuTexture, Image, Sampling};

/// A device that did not open, with ZenGPU's reason; a lost one stays [`AureaError::DeviceLost`].
fn unavailable(e: GpuError) -> AureaError {
    match e {
        GpuError::DeviceLost => AureaError::DeviceLost,
        e => AureaError::GpuUnavailable(e.to_string()),
    }
}

/// What a context asks of its device: video decoding when the GPU has it.
fn device_request() -> DeviceRequest {
    DeviceRequest {
        optional: Features::VIDEO_DECODE,
        ..DeviceRequest::default()
    }
}

/// A ZenGPU instance and device. Share one in an `Arc` between renderers and images on the same
/// GPU.
pub struct ZenGpuContext {
    /// One set per target format: a pipeline only draws to the format it was made for.
    pipelines: Mutex<Vec<(Format, Weak<SharedPipelines>)>>,
    /// The mip kernel, made on first use. Owned here, not by `pipelines`, which may be gone.
    mip_down: Mutex<Option<PipelineHandle>>,
    pub(super) mip_jobs: Mutex<HashMap<TextureHandle, PendingMip>>,
    /// Mips a worker is filtering, until [`Self::flush_uploads`] queues them. A texture's entry
    /// goes when the texture is destroyed or written anew, so stale levels never land.
    pub(super) cpu_mips: Mutex<HashMap<TextureHandle, CpuMips>>,
    /// Feeds the thread that filters mips on the CPU, started with the first job.
    pub(super) mip_worker: Mutex<Option<Sender<Task>>>,
    /// Who to tell when a mip worker finishes.
    pub(super) wakers: Arc<Wakers>,
    /// Counts the times filtered mips were queued, so each renderer redraws what they change.
    pub(super) landings: AtomicU64,
    /// Array layers whose level views a mip build holds, until its work completes.
    layer_views: Mutex<Vec<LayerViews>>,
    /// Textures with writes queued on the device and not yet tracked, until the next flush.
    queued: Mutex<HashSet<TextureHandle>>,
    /// What [`Self::replacement`] opened.
    replacement: Mutex<Weak<Self>>,
    instance: NativeInstance,
    device: NativeDevice,
    info: GpuInfo,
}

impl Drop for ZenGpuContext {
    fn drop(&mut self) {
        for mips in locked(&self.cpu_mips).values() {
            mips.cancel();
        }
        let jobs = self.mip_jobs.get_mut().unwrap_or_else(|p| p.into_inner());
        if !jobs.is_empty() {
            // Teardown may wait. Normal upload submission and polling never do.
            let _ = self.device.wait_idle();
            for (texture, job) in jobs.drain() {
                drop(job.work);
                let _ = self.device.release_storage_levels(texture);
                if job.destroy {
                    self.device.destroy_texture(texture);
                }
            }
        }
        let mip = self
            .mip_down
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(pipeline) = mip {
            self.device.destroy_pipeline(pipeline);
        }
    }
}

/// The calls renderers on a context want when background work finishes. They are weak: a renderer
/// holds its own, and dropping it unregisters.
#[derive(Default)]
pub(super) struct Wakers(Mutex<Vec<Weak<dyn Fn() + Send + Sync>>>);

impl Wakers {
    pub(super) fn add(&self, waker: &FrameWaker) {
        let mut all = locked(&self.0);
        all.retain(|w| w.strong_count() > 0);
        all.push(Arc::downgrade(waker));
    }

    pub(super) fn wake(&self) {
        let live: Vec<FrameWaker> = locked(&self.0).iter().filter_map(Weak::upgrade).collect();
        for waker in live {
            waker();
        }
    }
}

/// The `(texture, layer)` pairs one mip build made level views for.
struct LayerViews {
    layers: Vec<(TextureHandle, u32)>,
    work: Work,
}

pub(super) struct PendingMip {
    pub(super) work: Work,
    // Keep base uploads and superseded updates owned until the newest update is
    // done. This also avoids backend orphan collection under compute-table locks.
    pub(super) dependencies: Vec<Work>,
    pub(super) destroy: bool,
}

impl PendingMip {
    pub(super) fn new(work: Work) -> Self {
        Self {
            work,
            dependencies: Vec::new(),
            destroy: false,
        }
    }
}

/// Locks a mutex, taking the data even after a panic elsewhere poisoned it.
pub(super) fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(super) fn track_upload(
    jobs: &mut HashMap<TextureHandle, PendingMip>,
    texture: TextureHandle,
    mut job: PendingMip,
) {
    if let Some(old) = jobs.remove(&texture) {
        job.dependencies.push(old.work);
        job.dependencies.extend(old.dependencies);
    }
    jobs.insert(texture, job);
}

/// Something the GPU was given that must be done before what it uses goes.
#[derive(Clone)]
pub(super) enum Work {
    /// Texture writes and copies.
    Transfer(Arc<Submission>),
    Kernels(Point),
}

impl Work {
    pub(super) fn is_done(&self, device: &NativeDevice) -> Result<bool, GpuError> {
        match self {
            Self::Transfer(work) => Ok(work.poll()? == SubmissionStatus::Complete),
            Self::Kernels(point) => device.is_done(*point),
        }
    }

    pub(super) fn wait(&self, device: &NativeDevice) -> Result<(), GpuError> {
        match self {
            Self::Transfer(work) => work.wait(Duration::MAX),
            Self::Kernels(point) => device.wait(*point, Duration::MAX),
        }
    }
}

/// A GPU a context can open, for a GPU setting. See [`ZenGpuContext::adapters`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuChoice {
    /// Display name.
    pub name: String,
    /// Stable across runs for this GPU and driver. Save it and pass it to
    /// [`ZenGpuContext::on_adapter`].
    pub uuid: [u8; 16],
    /// A discrete card, not one built into the CPU.
    pub discrete: bool,
}

/// The GPU a context runs on and how it came to be that one. See [`ZenGpuContext::info`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct GpuInfo {
    /// Display name.
    pub name: String,
    /// The [`GpuChoice::uuid`] of this GPU.
    pub uuid: [u8; 16],
    /// A discrete card, not one built into the CPU.
    pub discrete: bool,
    /// Runs on the CPU, such as llvmpipe, not on a GPU.
    pub software: bool,
    /// Why this is not the GPU the system picked first, or why it is a software one. `None`
    /// when the system's pick opened, or the GPU was asked for by uuid.
    pub fallback: Option<String>,
}

fn info_of(adapter: &NativeAdapter, fallback: Option<String>) -> GpuInfo {
    let info = adapter.info();
    GpuInfo {
        name: info.name.clone(),
        uuid: adapter.uuid(),
        discrete: info.device_type == DeviceType::Discrete,
        software: info.device_type == DeviceType::Cpu,
        fallback,
    }
}

/// Why `used` is not the system's pick `first`: it is software, or the pick did not open.
fn fallback_reason(
    first: &(String, bool),
    used: &NativeAdapter,
    first_uuid: [u8; 16],
    skipped: &[String],
) -> Option<String> {
    let software = used.info().device_type == DeviceType::Cpu;
    if used.uuid() == first_uuid && !software {
        return None;
    }
    let tried = if skipped.is_empty() {
        String::new()
    } else {
        format!("; did not open: {}", skipped.join(", "))
    };
    if software {
        Some(format!("no hardware GPU opened{tried}"))
    } else if first.1 {
        Some(format!("the system's pick {} is software", first.0))
    } else {
        Some(format!("the system's pick {} did not open{tried}", first.0))
    }
}

impl ZenGpuContext {
    /// Polls image uploads and releases completed mip views without waiting.
    /// Returns the number of images still uploading on this context.
    pub fn poll_uploads(&self) -> AureaResult<usize> {
        self.flush_uploads().map_err(gpu_err)?;
        self.collect_uploads().map_err(gpu_err)
    }

    /// Whether a worker finished mips that the next frame will queue and show.
    pub fn wants_frame(&self) -> bool {
        locked(&self.cpu_mips).values().any(|mips| mips.is_done())
    }

    /// Has the level views of `layers` freed when `work` completes, unless a later build holds
    /// them too. Several builds share a layer once a tile is evicted and its layer reused.
    pub(super) fn hold_layer_views(
        &self,
        layers: impl IntoIterator<Item = (TextureHandle, u32)>,
        work: Work,
    ) {
        let layers: Vec<_> = layers.into_iter().collect();
        if !layers.is_empty() {
            locked(&self.layer_views).push(LayerViews { layers, work });
        }
    }

    /// Frees the level views of layers whose builds are all done.
    fn release_layer_views(&self) -> Option<GpuError> {
        let mut held = locked(&self.layer_views);
        let mut done = Vec::new();
        let mut error = None;
        held.retain(|views| match views.work.is_done(&self.device) {
            Ok(true) => {
                done.extend_from_slice(&views.layers);
                false
            }
            Ok(false) => true,
            Err(e) => {
                error = Some(e);
                true
            }
        });
        done.sort_unstable_by_key(|&(texture, layer)| (texture.index(), layer));
        done.dedup();
        for (texture, layer) in done {
            if !held.iter().any(|v| v.layers.contains(&(texture, layer))) {
                let _ = self.device.release_storage_layer(texture, layer);
            }
        }
        error
    }

    pub(super) fn collect_uploads(&self) -> Result<usize, GpuError> {
        let layer_error = self.release_layer_views();
        let mut jobs = locked(&self.mip_jobs);
        let mut error = layer_error;
        jobs.retain(|&texture, job| match job.work.is_done(&self.device) {
            Ok(true) => {
                if let Err(e) = self.device.release_storage_levels(texture) {
                    error = Some(e);
                    return true;
                }
                if job.destroy {
                    self.device.destroy_texture(texture);
                }
                false
            }
            Ok(false) => true,
            Err(e) => {
                error = Some(e);
                true
            }
        });
        match error {
            Some(e) => Err(e),
            None => Ok(jobs.len() + locked(&self.cpu_mips).len()),
        }
    }

    /// Queues `writes` to `textures`, to share a submission with the others queued. They reach the
    /// device's work at once, but a present only sees them after [`Self::flush_uploads`].
    pub(super) fn queue_writes(
        &self,
        textures: impl IntoIterator<Item = TextureHandle>,
        writes: &[TextureWrite<'_>],
    ) -> Result<(), GpuError> {
        self.device.queue_texture_writes(writes)?;
        locked(&self.queued).extend(textures);
        Ok(())
    }

    /// Submits the queued writes and tracks their textures on that submission, so
    /// [`ZenGpuImage::upload_complete`] and deferred destroys see it. Textures whose writes went
    /// out with other work are not tracked: the queue is ordered, so their texels are there.
    pub(super) fn flush_uploads(&self) -> Result<(), GpuError> {
        land_cpu_mips(self)?;
        let textures = mem::take(&mut *locked(&self.queued));
        let Some(work) = self.device.flush_texture_writes()? else {
            return Ok(());
        };
        let work = Work::Transfer(Arc::new(work));
        let mut jobs = locked(&self.mip_jobs);
        for texture in textures {
            track_upload(&mut jobs, texture, PendingMip::new(work.clone()));
        }
        Ok(())
    }

    /// Drops the mips a worker is filtering for `texture`: they would land on a texture that is
    /// gone or holds other pixels.
    pub(super) fn cancel_cpu_mips(&self, texture: TextureHandle) {
        if let Some(mips) = locked(&self.cpu_mips).remove(&texture) {
            mips.cancel();
        }
    }

    /// Has `work` tracked on `texture`, so it is not destroyed before `work` completes.
    pub(super) fn track_work(&self, texture: TextureHandle, work: PendingMip) {
        track_upload(&mut locked(&self.mip_jobs), texture, work);
    }

    pub(super) fn destroy_image(&self, texture: TextureHandle) {
        self.cancel_cpu_mips(texture);
        locked(&self.queued).remove(&texture);
        let _ = self.collect_uploads();
        let mut jobs = locked(&self.mip_jobs);
        if let Some(job) = jobs.get_mut(&texture) {
            job.destroy = true;
        } else {
            self.device.destroy_texture(texture);
        }
    }

    /// Uploads `image` to this device as an app-owned texture. Mip levels are made for
    /// [`Sampling::Smooth`](crate::Sampling::Smooth). Other samplings get one level.
    pub fn upload_image(
        self: &Arc<Self>,
        image: &Image,
        sampling: Sampling,
    ) -> AureaResult<ZenGpuImage> {
        let levels = if sampling == Sampling::Smooth {
            mip_levels(image.width, image.height)
        } else {
            1
        };
        let mips = self.mip_path(Format::Rgba8Unorm, levels);
        let handle = make_image_texture(
            self,
            image.width,
            image.height,
            &image.data,
            levels,
            Format::Rgba8Unorm,
            mips,
        )?;
        let owned = ZenGpuImage {
            context: Arc::clone(self),
            texture: GpuTexture::from_zengpu(handle, (image.width, image.height)),
            levels,
            mips,
        };
        // an app may draw it on its own, where nothing flushes for it
        self.flush_uploads().map_err(gpu_err)?;
        Ok(owned)
    }

    /// Where mips for `format` are built: on the GPU when this device can write them to a
    /// storage texture, else on the CPU.
    pub(super) fn mip_path(&self, format: Format, levels: u32) -> Mips {
        let device = self.device();
        if levels < 2
            || format != Format::Rgba8Unorm
            || !device.format_caps(format).storage
            || device.limits().max_storage_textures == 0
        {
            return Mips::Cpu;
        }
        let mut cached = locked(&self.mip_down);
        if cached.is_none() {
            *cached = create_mip_down(device).ok();
        }
        cached.map_or(Mips::Cpu, Mips::Gpu)
    }

    /// A context on a GPU: the one the system picks for graphics, or if that fails to open, the
    /// next hardware GPU in order. A software adapter (llvmpipe) is used only when no hardware
    /// GPU opens, and [`info`](Self::info) says so, with the reason, which is also logged.
    /// [`AureaError::GpuUnavailable`] says why there is none: no GPU, or drivers without what
    /// ZenGPU needs, with the first GPU's error.
    pub fn new() -> AureaResult<Self> {
        let instance = NativeInstance::new_with_surface().map_err(unavailable)?;
        let first = instance
            .request_graphics_adapter()
            .ok_or_else(|| AureaError::GpuUnavailable("no GPU adapter".into()))?;
        let first_uuid = first.uuid();
        let pick = (
            first.info().name.clone(),
            first.info().device_type == DeviceType::Cpu,
        );
        let mut order = vec![first];
        order.extend(
            instance
                .graphics_adapters()
                .into_iter()
                .filter(|adapter| adapter.uuid() != first_uuid),
        );
        // hardware before software, the system's order kept inside each
        order.sort_by_key(|adapter| adapter.info().device_type == DeviceType::Cpu);

        let mut skipped = Vec::new();
        let mut first_error = None;
        for adapter in &order {
            match adapter.open_graphics(device_request()) {
                Ok(device) => {
                    let fallback = fallback_reason(&pick, adapter, first_uuid, &skipped);
                    let info = info_of(adapter, fallback);
                    match (&info.fallback, info.software) {
                        (Some(why), true) => {
                            log::warn!("GPU: software adapter {}: {why}", info.name)
                        }
                        (Some(why), false) => log::info!("GPU: {}: {why}", info.name),
                        _ => {}
                    }
                    return Ok(Self::with(instance, info, device));
                }
                Err(error) => {
                    skipped.push(format!("{}: {error:?}", adapter.info().name));
                    first_error.get_or_insert(error);
                }
            }
        }
        Err(unavailable(
            first_error.expect("the system's pick was tried"),
        ))
    }

    /// The GPUs a context can open, for a GPU setting.
    pub fn adapters() -> AureaResult<Vec<GpuChoice>> {
        let instance = NativeInstance::new_with_surface().map_err(unavailable)?;
        Ok(instance
            .graphics_adapters()
            .iter()
            .map(|a| GpuChoice {
                name: a.info().name.clone(),
                uuid: a.uuid(),
                discrete: a.info().device_type == DeviceType::Discrete,
            })
            .collect())
    }

    /// A context on the GPU with this [`GpuChoice::uuid`]. Errors when that GPU is not there.
    pub fn on_adapter(uuid: [u8; 16]) -> AureaResult<Self> {
        let instance = NativeInstance::new_with_surface().map_err(unavailable)?;
        let adapter = instance
            .graphics_adapter_by_uuid(uuid)
            .ok_or_else(|| AureaError::GpuUnavailable("that GPU is not there".into()))?;
        Self::open(instance, &adapter)
    }

    /// A new context on this one's GPU, for after a device loss. Use it once
    /// [`is_lost`](Self::is_lost) is true.
    pub fn reopen(&self) -> AureaResult<Self> {
        Self::on_adapter(self.info.uuid)
    }

    /// The context to go on with once this one [`is_lost`](Self::is_lost), the same for everyone who
    /// asks. The first call opens it, on the same GPU.
    pub fn replacement(&self) -> AureaResult<Arc<Self>> {
        let mut replacement = locked(&self.replacement);
        if let Some(context) = replacement.upgrade() {
            return if context.is_lost() {
                context.replacement()
            } else {
                Ok(context)
            };
        }
        let context = Arc::new(self.reopen()?);
        *replacement = Arc::downgrade(&context);
        Ok(context)
    }

    /// Whether the device is gone, after a driver reset or a GPU removal.
    pub fn is_lost(&self) -> bool {
        self.device.is_lost()
    }

    /// Which GPU this context is on.
    pub fn adapter_uuid(&self) -> [u8; 16] {
        self.info.uuid
    }

    /// The GPU this context runs on: name, whether it is software, and why it is not the
    /// system's pick when it is not.
    pub fn info(&self) -> &GpuInfo {
        &self.info
    }

    fn open(instance: NativeInstance, adapter: &NativeAdapter) -> AureaResult<Self> {
        let device = adapter
            .open_graphics(device_request())
            .map_err(unavailable)?;
        Ok(Self::with(instance, info_of(adapter, None), device))
    }

    fn with(instance: NativeInstance, info: GpuInfo, device: NativeDevice) -> Self {
        Self {
            pipelines: Mutex::new(Vec::new()),
            mip_down: Mutex::new(None),
            mip_jobs: Mutex::new(HashMap::new()),
            cpu_mips: Mutex::new(HashMap::new()),
            mip_worker: Mutex::new(None),
            wakers: Arc::default(),
            landings: AtomicU64::new(0),
            layer_views: Mutex::new(Vec::new()),
            queued: Mutex::new(HashSet::new()),
            replacement: Mutex::default(),
            info,
            instance,
            device,
        }
    }

    /// The ZenGPU instance this context owns.
    pub fn instance(&self) -> &NativeInstance {
        &self.instance
    }

    /// The ZenGPU device this context owns.
    pub fn device(&self) -> &NativeDevice {
        &self.device
    }

    pub(super) fn shared_pipelines(
        self: &Arc<Self>,
        format: Format,
    ) -> AureaResult<Arc<SharedPipelines>> {
        let mut cached = self
            .pipelines
            .lock()
            .map_err(|_| AureaError::RenderingFailed)?;
        cached.retain(|(_, set)| set.strong_count() > 0);
        let live = cached.iter().find(|(made_for, _)| *made_for == format);
        if let Some(pipelines) = live.and_then(|(_, set)| set.upgrade()) {
            return Ok(pipelines);
        }
        let pipelines = Arc::new(SharedPipelines {
            format,
            pipelines: Mutex::new(Pipelines::default()),
            context: Arc::clone(self),
        });
        cached.push((format, Arc::downgrade(&pipelines)));
        Ok(pipelines)
    }

    /// Builds every pipeline a window renderer draws with, so its first frame skips that work.
    /// Slow (shader compiles), and safe to run on a worker thread while the window opens.
    ///
    /// ```no_run
    /// use std::sync::Arc;
    /// use aurea_render::ZenGpuContext;
    ///
    /// let context = Arc::new(ZenGpuContext::new()?);
    /// // keep it until the window's renderer is made
    /// let _prepared = context.prepare_window_pipelines()?;
    /// # Ok::<(), aurea_foundation::AureaError>(())
    /// ```
    pub fn prepare_window_pipelines(self: &Arc<Self>) -> AureaResult<PreparedPipelines> {
        let shared = self.shared_pipelines(WINDOW_FORMAT)?;
        shared
            .pipelines
            .lock()
            .map_err(|_| AureaError::RenderingFailed)?
            .ensure(
                self.device(),
                WINDOW_FORMAT,
                &[
                    DrawRef::Rect(0),
                    DrawRef::Shape(0),
                    DrawRef::Gradient(0),
                    DrawRef::Image(0),
                    DrawRef::Text(0),
                ],
            )
            .map_err(gpu_err)?;
        Ok(PreparedPipelines { _held: shared })
    }

    /// The Vulkan device context, for frame graphs and engine-side Vulkan resources. Not built on
    /// macOS or iOS.
    #[cfg(not(any(target_os = "macos", target_os = "ios")))]
    pub fn device_context(&self) -> DeviceContext {
        self.device.context()
    }
}

/// The pipelines a window renderer draws with, built ahead by
/// [`ZenGpuContext::prepare_window_pipelines`]. A renderer made while this is held starts with
/// them; dropping it lets them go once no renderer uses them.
pub struct PreparedPipelines {
    _held: Arc<SharedPipelines>,
}

pub(super) struct SharedPipelines {
    pub(super) format: Format,
    pub(super) pipelines: Mutex<Pipelines>,
    pub(super) context: Arc<ZenGpuContext>,
}

impl SharedPipelines {
    /// Whether the target is sRGB: the hardware then blends in linear light, as the CPU does.
    pub(super) fn linear(&self) -> bool {
        super::target::is_srgb(self.format)
    }
}

impl Drop for SharedPipelines {
    fn drop(&mut self) {
        let pipelines = self
            .pipelines
            .get_mut()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pipelines.destroy(self.context.device());
    }
}

opaque_debug! {
    [] ZenGpuContext, "ZenGpuContext" { info }
    [] PreparedPipelines, "PreparedPipelines" {}
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    use zengpu::hal::SamplerDesc;
    #[test]
    fn renderers_share_pipelines_without_retaining_the_device_forever() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let first = context
            .shared_pipelines(Format::Bgra8Unorm)
            .expect("pipelines");
        let second = context
            .shared_pipelines(Format::Bgra8Unorm)
            .expect("shared pipelines");
        assert!(Arc::ptr_eq(&first, &second));
        let other = context
            .shared_pipelines(Format::Rgba8Unorm)
            .expect("other format");
        assert!(!Arc::ptr_eq(&first, &other));
        drop(other);
        let weak = Arc::downgrade(&first);
        drop(first);
        assert!(weak.upgrade().is_some());
        drop(second);
        assert!(weak.upgrade().is_none());
        assert_eq!(Arc::strong_count(&context), 1);
    }

    #[test]
    fn pipelines_are_created_only_when_drawn_and_reused_afterward() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let shared = context.shared_pipelines(Format::Bgra8Unorm).expect("cache");
        let mut pipelines = shared.pipelines.lock().expect("lock");
        pipelines
            .ensure(context.device(), Format::Bgra8Unorm, &[])
            .expect("clear-only frame");
        assert!(pipelines.rect.is_none() && pipelines.text.is_none());
        assert!(
            pipelines.shape.is_none() && pipelines.image.is_none() && pipelines.gradient.is_none()
        );
        pipelines
            .ensure(
                context.device(),
                Format::Bgra8Unorm,
                &[DrawRef::Rect(0), DrawRef::Rect(1)],
            )
            .expect("rects");
        let rect = pipelines.rect.expect("rect pipeline");
        assert!(
            pipelines.text.is_none()
                && pipelines.shape.is_none()
                && pipelines.image.is_none()
                && pipelines.gradient.is_none()
        );
        pipelines
            .ensure(
                context.device(),
                Format::Bgra8Unorm,
                &[DrawRef::Rect(0), DrawRef::Text(0)],
            )
            .expect("text");
        assert_eq!(pipelines.rect, Some(rect));
        assert!(pipelines.text.is_some());
        pipelines
            .ensure(
                context.device(),
                Format::Bgra8Unorm,
                &[DrawRef::Shape(0), DrawRef::Gradient(0), DrawRef::Image(0)],
            )
            .expect("remaining kinds");
        assert!(
            pipelines.shape.is_some() && pipelines.image.is_some() && pipelines.gradient.is_some()
        );
    }

    #[test]
    fn pending_image_drop_and_polling_never_wait_for_its_submission() {
        use std::sync::atomic::AtomicBool;
        use zengpu::hal::GpuSubmission;
        struct HeldUpload(Arc<AtomicBool>);
        impl GpuSubmission for HeldUpload {
            fn poll(&self) -> Result<SubmissionStatus, GpuError> {
                Ok(if self.0.load(Ordering::Acquire) {
                    SubmissionStatus::Complete
                } else {
                    SubmissionStatus::Pending
                })
            }
            fn wait(&self, _: Duration) -> Result<(), GpuError> {
                panic!("upload polling waited")
            }
        }
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let context = Arc::new(context);
        let owned = context
            .upload_image(&Image::new((2, 2), vec![255; 16]), Sampling::Nearest)
            .expect("image");
        context.device().wait_idle().expect("initial upload");
        context.poll_uploads().expect("collect initial upload");
        let texture = owned.texture().zengpu();
        let done = Arc::new(AtomicBool::new(false));
        context.mip_jobs.lock().expect("jobs").insert(
            texture,
            PendingMip {
                work: Work::Transfer(Arc::new(Box::new(HeldUpload(Arc::clone(&done))))),
                dependencies: Vec::new(),
                destroy: false,
            },
        );
        assert!(!owned.upload_complete().expect("pending"));
        drop(owned);
        assert_eq!(context.poll_uploads().expect("no wait"), 1);
        assert!(context.mip_jobs.lock().expect("jobs")[&texture].destroy);
        done.store(true, Ordering::Release);
        assert_eq!(context.poll_uploads().expect("retire completed image"), 0);
        let sampler = context
            .device()
            .create_sampler(SamplerDesc::default())
            .expect("sampler");
        assert!(context.device().bind_texture(texture, sampler).is_none());
        context.device().destroy_sampler(sampler);
    }

    #[test]
    fn a_context_reopens_on_its_own_gpu() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let uuid = context.adapter_uuid();
        let listed = ZenGpuContext::adapters().expect("adapters");
        assert!(listed.iter().any(|a| a.uuid == uuid), "{listed:?}");
        let again = context.reopen().expect("reopen");
        assert_eq!(again.adapter_uuid(), uuid);
        assert!(ZenGpuContext::on_adapter([0xEE; 16]).is_err());
    }

    #[test]
    fn the_default_context_prefers_hardware_and_says_why_it_is_software() {
        let Ok(context) = ZenGpuContext::new() else {
            return;
        };
        let info = context.info();
        let listed = ZenGpuContext::adapters().expect("adapters");
        let ours = listed.iter().find(|a| a.uuid == info.uuid).expect("listed");
        assert_eq!(ours.name, info.name);
        if info.software {
            assert!(
                info.fallback.is_some(),
                "software without a reason: {info:?}"
            );
            assert!(
                listed.iter().all(|a| ZenGpuContext::on_adapter(a.uuid)
                    .map_or(true, |other| other.info().software)),
                "a hardware GPU opens, yet the default is software"
            );
        }
        assert_eq!(context.reopen().expect("reopen").info().fallback, None);
    }
}
