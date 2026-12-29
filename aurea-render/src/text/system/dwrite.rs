//! The parts of DirectWrite text needs, over its COM interfaces.

use aurea_foundation::sync::PoisonError;
use std::collections::HashMap;
use std::ffi::{OsString, c_void};
use std::iter::once;
use std::mem::zeroed;
use std::ops::Deref;
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::ptr::{NonNull, from_ref, null, null_mut, read_unaligned};
use std::slice::from_raw_parts;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock, Weak};

use super::dwrite_sys::{
    AxisValue, Bool, DWriteCreateFactory, E_FAIL, E_NOINTERFACE, FACTORY_TYPE_SHARED,
    FONT_STRETCH_NORMAL, FONT_STYLE_ITALIC, FONT_STYLE_NORMAL, FontMetrics, GlyphRun, Guid,
    Hresult, IDWriteFactory, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFace5,
    IDWriteFontFamily, IDWriteFontFile, IDWriteFontFileLoader, IDWriteFontFileLoaderVtbl,
    IDWriteFontFileStream, IDWriteFontFileStreamVtbl, IDWriteLocalFontFileLoader, IUnknown,
    IUnknownVtbl, Interface, RENDERING_MODE_NATURAL, RENDERING_MODE_NATURAL_SYMMETRIC, Rect, S_OK,
    TEXTURE_CLEARTYPE_3X1, succeeded,
};

use crate::text::glyph::FontBytes;
use crate::text::platform::SubpixelGlyph;
use crate::text::system::WeakBytes;
use crate::types::FontVariation;

/// An owned reference to a COM object.
struct Com<T>(NonNull<T>);

// SAFETY: every object here comes from a shared factory, and those are free-threaded.
unsafe impl<T> Send for Com<T> {}
// SAFETY: as above.
unsafe impl<T> Sync for Com<T> {}

impl<T> Com<T> {
    /// The object `call` writes out, when it succeeds.
    fn created(call: impl FnOnce(*mut *mut T) -> Hresult) -> Option<Self> {
        let mut out = null_mut();
        if !succeeded(call(&raw mut out)) {
            return None;
        }
        NonNull::new(out).map(Self)
    }

    fn as_ptr(&self) -> *mut T {
        self.0.as_ptr()
    }

    fn unknown(&self) -> &IUnknown {
        // SAFETY: every COM interface starts with IUnknown's.
        unsafe { self.0.cast().as_ref() }
    }

    /// The same object as another of its interfaces, when it has it.
    fn cast<U: Interface>(&self) -> Option<Com<U>> {
        Com::created(|out: *mut *mut U| {
            // SAFETY: `out` receives a reference of the asked type.
            unsafe { self.unknown().query_interface(&U::IID, out.cast()) }
        })
    }
}

impl<T> Deref for Com<T> {
    type Target = T;

    fn deref(&self) -> &T {
        // SAFETY: the reference held keeps the object alive.
        unsafe { self.0.as_ref() }
    }
}

impl<T> Clone for Com<T> {
    fn clone(&self) -> Self {
        // SAFETY: the object is alive; this adds the reference the clone releases.
        unsafe { self.unknown().add_ref() };
        Self(self.0)
    }
}

impl<T> Drop for Com<T> {
    fn drop(&mut self) {
        // SAFETY: gives back the reference this holds.
        unsafe { self.unknown().release() };
    }
}

fn factory() -> Option<&'static Com<IDWriteFactory>> {
    static FACTORY: OnceLock<Option<Com<IDWriteFactory>>> = OnceLock::new();
    FACTORY
        .get_or_init(|| {
            Com::created(|out: *mut *mut IDWriteFactory| {
                // SAFETY: `out` receives a reference of the asked type.
                unsafe {
                    DWriteCreateFactory(FACTORY_TYPE_SHARED, &IDWriteFactory::IID, out.cast())
                }
            })
        })
        .as_ref()
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(once(0)).collect()
}

/// The fonts installed on the system.
pub(super) struct FontCollection(Com<IDWriteFontCollection>);

impl FontCollection {
    pub(super) fn system() -> Option<Self> {
        let factory = factory()?;
        // SAFETY: `out` receives a collection reference.
        Com::created(|out| unsafe { factory.get_system_font_collection(out, 0) }).map(Self)
    }

    pub(super) fn family_by_name(&self, name: &str) -> Option<FontFamily> {
        let name = wide(name);
        let (mut index, mut exists): (u32, Bool) = (0, 0);
        // SAFETY: `name` ends in a NUL and the outputs are valid.
        let found = unsafe {
            self.0
                .find_family_name(name.as_ptr(), &raw mut index, &raw mut exists)
        };
        if !succeeded(found) || exists == 0 {
            return None;
        }
        self.family(index)
    }

    fn family(&self, index: u32) -> Option<FontFamily> {
        // SAFETY: `out` receives a family reference.
        Com::created(|out| unsafe { self.0.family(index, out) }).map(FontFamily)
    }

    /// Every family's name, in English when it has one.
    pub(super) fn family_names(&self) -> Vec<String> {
        // SAFETY: takes no arguments.
        let count = unsafe { self.0.family_count() };
        let mut names: Vec<String> = (0..count)
            .filter_map(|index| self.family(index)?.name())
            .collect();
        names.sort_unstable();
        names.dedup();
        names
    }
}

/// A family of installed fonts.
pub(super) struct FontFamily(Com<IDWriteFontFamily>);

impl FontFamily {
    /// The closest face to a weight and style, at normal width.
    pub(super) fn matching_face(&self, weight: u16, italic: bool) -> Option<FontFace> {
        let style = if italic {
            FONT_STYLE_ITALIC
        } else {
            FONT_STYLE_NORMAL
        };
        let font = Com::created(|out| {
            // SAFETY: `out` receives a font reference.
            unsafe {
                self.0
                    .first_matching_font(u32::from(weight), FONT_STRETCH_NORMAL, style, out)
            }
        })?;
        // SAFETY: `out` receives a face reference.
        Com::created(|out| unsafe { font.create_font_face(out) }).map(|face| FontFace(face, None))
    }

    fn name(&self) -> Option<String> {
        // SAFETY: `out` receives a strings reference.
        let names = Com::created(|out| unsafe { self.0.family_names(out) })?;
        let locale = wide("en-us");
        let (mut index, mut exists): (u32, Bool) = (0, 0);
        // SAFETY: `locale` ends in a NUL and the outputs are valid.
        let found =
            unsafe { names.find_locale_name(locale.as_ptr(), &raw mut index, &raw mut exists) };
        if !succeeded(found) || exists == 0 {
            index = 0;
        }
        let mut length = 0;
        // SAFETY: the output is valid.
        if !succeeded(unsafe { names.string_length(index, &raw mut length) }) {
            return None;
        }
        let mut name: Vec<u16> = vec![0; length as usize + 1];
        // SAFETY: the buffer holds `length` characters and their NUL.
        let copied = unsafe { names.string(index, name.as_mut_ptr(), length + 1) };
        name.pop();
        succeeded(copied).then(|| String::from_utf16_lossy(&name))
    }
}

/// One font face, and the bytes it reads when its font is in memory.
#[derive(Clone)]
pub(super) struct FontFace(Com<IDWriteFontFace>, Option<FontBytes>);

impl FontFace {
    /// The face at `index` of a font file held in memory.
    pub(super) fn from_bytes(bytes: FontBytes, index: u32) -> Option<Self> {
        let factory = factory()?;
        let file = memory_file(factory, &bytes)?;
        let (mut supported, mut file_type, mut face_type, mut faces): (Bool, u32, u32, u32) =
            (0, 0, 0, 0);
        // SAFETY: the outputs are valid.
        let analyzed = unsafe {
            file.analyze(
                &raw mut supported,
                &raw mut file_type,
                &raw mut face_type,
                &raw mut faces,
            )
        };
        if !succeeded(analyzed) || supported == 0 {
            return None;
        }
        let files = [file.as_ptr()];
        Com::created(|out| {
            // SAFETY: `files` holds the one file it says, alive through the call.
            unsafe { factory.create_font_face(face_type, 1, files.as_ptr(), index, out) }
        })
        .map(|face| Self(face, Some(bytes)))
    }

    /// This face at `variations`, when it has variable axes and the system can vary them.
    pub(super) fn varied(&self, variations: &[FontVariation]) -> Option<Self> {
        let face = self.0.cast::<IDWriteFontFace5>()?;
        // SAFETY: takes no arguments.
        let count = unsafe { face.axis_value_count() };
        if count == 0 {
            return None;
        }
        // SAFETY: an axis value is plain integers and floats.
        let mut axes: Vec<AxisValue> = vec![unsafe { zeroed() }; count as usize];
        // SAFETY: `axes` holds `count` values.
        if !succeeded(unsafe { face.axis_values(axes.as_mut_ptr(), count) }) {
            return None;
        }
        for variation in variations {
            let tag = u32::from_le_bytes(variation.tag);
            match axes.iter_mut().find(|axis| axis.tag == tag) {
                Some(axis) => axis.value = variation.value,
                None => axes.push(AxisValue {
                    tag,
                    value: variation.value,
                }),
            }
        }
        // SAFETY: `out` receives a resource reference.
        let resource = Com::created(|out| unsafe { face.font_resource(out) })?;
        let count = u32::try_from(axes.len()).ok()?;
        let varied = Com::created(|out| {
            // SAFETY: `axes` holds `count` values for the call and `out` receives a face reference.
            unsafe { resource.create_font_face(axes.as_ptr(), count, out) }
        })?;
        varied.cast().map(|face| Self(face, self.1.clone()))
    }

    /// Ascent, descent and units per em.
    pub(super) fn metrics(&self) -> (f32, f32, f32) {
        // SAFETY: the metrics are plain integers.
        let mut metrics: FontMetrics = unsafe { zeroed() };
        // SAFETY: the output is valid.
        unsafe { self.0.metrics(&raw mut metrics) };
        (
            f32::from(metrics.ascent),
            f32::from(metrics.descent),
            f32::from(metrics.design_units_per_em.max(1)),
        )
    }

    /// The face's glyph for `ch`, when it has one.
    pub(super) fn glyph_index(&self, ch: char) -> Option<u16> {
        let code_point = u32::from(ch);
        let mut glyph = 0;
        // SAFETY: one code point in, one glyph out.
        let found = unsafe {
            self.0
                .glyph_indices(&raw const code_point, 1, &raw mut glyph)
        };
        (succeeded(found) && glyph != 0).then_some(glyph)
    }

    /// Which face of its font file this is.
    pub(super) fn index(&self) -> u32 {
        // SAFETY: takes no arguments.
        unsafe { self.0.index() }
    }

    /// The font file the face comes from.
    pub(super) fn file(&self) -> Option<FontFile> {
        let mut count = 1;
        let mut file = null_mut();
        // SAFETY: there is room for the one file; a face made of more fails here and has no file.
        let found = unsafe { self.0.files(&raw mut count, &raw mut file) };
        if !succeeded(found) {
            return None;
        }
        NonNull::new(file).map(|file| FontFile(Com(file)))
    }

    /// `glyph` at `size` as hinted ClearType coverage.
    pub(super) fn subpixel_glyph(&self, glyph: u16, size: f32) -> Option<SubpixelGlyph> {
        let factory = factory()?;
        let glyphs = [glyph];
        let run = GlyphRun {
            font_face: self.0.as_ptr(),
            font_em_size: size,
            glyph_count: 1,
            glyph_indices: glyphs.as_ptr(),
            glyph_advances: null(),
            glyph_offsets: null(),
            is_sideways: 0,
            bidi_level: 0,
        };
        // CFF outlines carry no vertical hinting, so across-only smoothing drops thin strokes that
        // sit between rows: 드 draws as ㄷ at 13 px.
        let mode = if self.0.has_table(*b"glyf") {
            RENDERING_MODE_NATURAL
        } else {
            RENDERING_MODE_NATURAL_SYMMETRIC
        };
        let analysis = Com::created(|out| {
            // SAFETY: `run` and the glyphs it points at outlive the call.
            unsafe { factory.create_glyph_run_analysis(&run, mode, out) }
        })?;
        // SAFETY: the bounds are plain integers.
        let mut bounds: Rect = unsafe { zeroed() };
        // SAFETY: the output is valid.
        let measured =
            unsafe { analysis.alpha_texture_bounds(TEXTURE_CLEARTYPE_3X1, &raw mut bounds) };
        if !succeeded(measured) {
            return None;
        }
        let width = u32::try_from(bounds.right - bounds.left).unwrap_or(0);
        let height = u32::try_from(bounds.bottom - bounds.top).unwrap_or(0);
        if width == 0 || height == 0 {
            return Some(SubpixelGlyph {
                width: 0,
                height: 0,
                left: 0,
                top: 0,
                coverage: Vec::new(),
            });
        }
        let size = width.checked_mul(height)?.checked_mul(3)?;
        let mut coverage = vec![0; size as usize];
        // SAFETY: `coverage` holds the `size` bytes these bounds take in this texture type.
        let drawn = unsafe {
            analysis.alpha_texture(
                TEXTURE_CLEARTYPE_3X1,
                &raw const bounds,
                coverage.as_mut_ptr(),
                size,
            )
        };
        succeeded(drawn).then_some(SubpixelGlyph {
            width,
            height,
            left: bounds.left,
            top: bounds.top,
            coverage,
        })
    }
}

/// A font file DirectWrite knows.
pub(super) struct FontFile(Com<IDWriteFontFile>);

impl FontFile {
    fn key(&self) -> Option<(*const c_void, u32)> {
        let (mut key, mut size) = (null(), 0);
        // SAFETY: the outputs are valid; the key lives as long as the file.
        let found = unsafe { self.0.reference_key(&raw mut key, &raw mut size) };
        succeeded(found).then_some((key, size))
    }

    fn loader(&self) -> Option<Com<IDWriteFontFileLoader>> {
        // SAFETY: `out` receives a loader reference.
        Com::created(|out| unsafe { self.0.loader(out) })
    }

    /// Where the file is on disk, when it is on disk.
    pub(super) fn path(&self) -> Option<PathBuf> {
        let (key, key_size) = self.key()?;
        let loader = self.loader()?.cast::<IDWriteLocalFontFileLoader>()?;
        let mut length = 0;
        // SAFETY: the key belongs to this loader and the output is valid.
        let measured = unsafe { loader.file_path_length(key, key_size, &raw mut length) };
        if !succeeded(measured) {
            return None;
        }
        let mut path: Vec<u16> = vec![0; length as usize + 1];
        // SAFETY: the buffer holds `length` characters and their NUL.
        let copied = unsafe { loader.file_path(key, key_size, path.as_mut_ptr(), length + 1) };
        path.pop();
        succeeded(copied).then(|| OsString::from_wide(&path).into())
    }

    /// The whole file, read where DirectWrite holds it: a file on disk stays mapped, shared with
    /// other apps, rather than copied onto the heap.
    pub(super) fn view(&self) -> Option<FileView> {
        let (key, key_size) = self.key()?;
        let loader = self.loader()?;
        // SAFETY: the key belongs to this loader and `out` receives a stream reference.
        let stream =
            Com::created(|out| unsafe { loader.create_stream_from_key(key, key_size, out) })?;
        let mut size = 0;
        // SAFETY: the output is valid.
        if !succeeded(unsafe { stream.file_size(&raw mut size) }) {
            return None;
        }
        let len = usize::try_from(size).ok()?;
        let (mut start, mut context) = (null(), null_mut());
        // SAFETY: the file holds this range and the outputs are valid.
        let read = unsafe { stream.read_file_fragment(&raw mut start, 0, size, &raw mut context) };
        if !succeeded(read) || (start.is_null() && len > 0) {
            return None;
        }
        Some(FileView {
            stream,
            context,
            start: start.cast(),
            len,
        })
    }

    #[cfg(test)]
    fn bytes(&self) -> Option<Vec<u8>> {
        self.view().map(|view| view.as_ref().to_vec())
    }
}

/// A whole font file as its stream reads it, held until drop.
pub(super) struct FileView {
    stream: Com<IDWriteFontFileStream>,
    context: *mut c_void,
    start: *const u8,
    len: usize,
}

// SAFETY: the stream comes from a shared factory, which is free-threaded, and the fragment is only
// read.
unsafe impl Send for FileView {}
// SAFETY: as above.
unsafe impl Sync for FileView {}

impl AsRef<[u8]> for FileView {
    fn as_ref(&self) -> &[u8] {
        if self.len == 0 {
            return &[];
        }
        // SAFETY: the fragment holds `len` bytes until it is released in drop.
        unsafe { from_raw_parts(self.start, self.len) }
    }
}

impl Drop for FileView {
    fn drop(&mut self) {
        // SAFETY: releases the fragment `view` read, once; nothing borrows it past `self`.
        unsafe { self.stream.release_file_fragment(self.context) };
    }
}

/// Fonts held in memory, while a face reads them.
#[derive(Default)]
struct MemoryFonts {
    /// By the key DirectWrite asks for them under.
    by_key: HashMap<u64, WeakBytes>,
    /// The key of the next font. Never reused: DirectWrite may still know a font that is gone.
    next: u64,
}

impl MemoryFonts {
    /// The key of `bytes`, the same while they are alive.
    fn key(&mut self, bytes: &FontBytes) -> u64 {
        let weak = Arc::downgrade(bytes);
        self.by_key.retain(|_, held| held.strong_count() > 0);
        if let Some((&key, _)) = self.by_key.iter().find(|(_, held)| held.ptr_eq(&weak)) {
            return key;
        }
        let key = self.next;
        self.next += 1;
        self.by_key.insert(key, weak);
        key
    }
}

static MEMORY_FONTS: LazyLock<Mutex<MemoryFonts>> = LazyLock::new(Mutex::default);

/// The size of those keys.
const KEY_SIZE: u32 = u64::BITS / 8;

/// A DirectWrite font file reading `bytes`.
fn memory_file(factory: &Com<IDWriteFactory>, bytes: &FontBytes) -> Option<Com<IDWriteFontFile>> {
    static LOADER_ADDED: OnceLock<bool> = OnceLock::new();
    let loader = from_ref(&MEMORY_LOADER).cast_mut().cast();
    let added = *LOADER_ADDED.get_or_init(|| {
        // SAFETY: the loader is static, so it outlives the factory's use of it.
        succeeded(unsafe { factory.register_font_file_loader(loader) })
    });
    if !added {
        return None;
    }
    let key = MEMORY_FONTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .key(bytes);
    Com::created(|out| {
        // SAFETY: the key is copied by the call and the loader is registered.
        unsafe {
            factory.create_custom_font_file_reference(
                (&raw const key).cast(),
                KEY_SIZE,
                loader,
                out,
            )
        }
    })
}

/// The loader for [`MEMORY_FONTS`], a COM object with static lifetime.
#[repr(C)]
struct MemoryLoader(IDWriteFontFileLoader);

// SAFETY: it holds a pointer to a static table, and nothing writes through it.
unsafe impl Sync for MemoryLoader {}

static MEMORY_LOADER: MemoryLoader = MemoryLoader(IDWriteFontFileLoader {
    vtbl: &LOADER_TABLE,
});

static LOADER_TABLE: IDWriteFontFileLoaderVtbl = IDWriteFontFileLoaderVtbl {
    unknown: IUnknownVtbl {
        query_interface: loader_query,
        add_ref: static_reference,
        release: static_reference,
    },
    create_stream_from_key: loader_open,
};

unsafe extern "system" fn static_reference(_: *mut c_void) -> u32 {
    1
}

unsafe extern "system" fn loader_query(
    this: *mut c_void,
    id: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    // SAFETY: COM passes a valid id and output.
    unsafe {
        let known = *id == IUnknown::IID || *id == IDWriteFontFileLoader::IID;
        *out = if known { this } else { null_mut() };
        if known { S_OK } else { E_NOINTERFACE }
    }
}

unsafe extern "system" fn loader_open(
    _: *mut c_void,
    key: *const c_void,
    key_size: u32,
    out: *mut *mut c_void,
) -> Hresult {
    if key_size != KEY_SIZE {
        return E_FAIL;
    }
    // SAFETY: the key is the `u64` `memory_file` gave, at any alignment.
    let key = unsafe { read_unaligned(key.cast::<u64>()) };
    let Some(bytes) = MEMORY_FONTS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .by_key
        .get(&key)
        .and_then(Weak::upgrade)
    else {
        return E_FAIL;
    };
    let stream = Box::new(MemoryStream {
        base: IDWriteFontFileStream {
            vtbl: &STREAM_TABLE,
        },
        references: AtomicU32::new(1),
        bytes,
    });
    // SAFETY: COM passes a valid output, and the reference it gets is released through the table.
    unsafe { *out = Box::into_raw(stream).cast() };
    S_OK
}

/// A COM stream over a font in memory.
#[repr(C)]
struct MemoryStream {
    base: IDWriteFontFileStream,
    references: AtomicU32,
    bytes: FontBytes,
}

static STREAM_TABLE: IDWriteFontFileStreamVtbl = IDWriteFontFileStreamVtbl {
    unknown: IUnknownVtbl {
        query_interface: stream_query,
        add_ref: stream_add_reference,
        release: stream_release,
    },
    read_file_fragment: stream_read,
    release_file_fragment: stream_release_fragment,
    get_file_size: stream_size,
    get_last_write_time: stream_write_time,
};

unsafe extern "system" fn stream_query(
    this: *mut c_void,
    id: *const Guid,
    out: *mut *mut c_void,
) -> Hresult {
    // SAFETY: COM passes a valid id and output, and `this` is a live stream.
    unsafe {
        let known = *id == IUnknown::IID || *id == IDWriteFontFileStream::IID;
        if !known {
            *out = null_mut();
            return E_NOINTERFACE;
        }
        stream_add_reference(this);
        *out = this;
    }
    S_OK
}

unsafe extern "system" fn stream_add_reference(this: *mut c_void) -> u32 {
    // SAFETY: `this` is a live stream.
    let stream = unsafe { &*this.cast::<MemoryStream>() };
    stream.references.fetch_add(1, Ordering::Relaxed) + 1
}

unsafe extern "system" fn stream_release(this: *mut c_void) -> u32 {
    let stream = this.cast::<MemoryStream>();
    // SAFETY: `this` is a live stream.
    let left = unsafe { (*stream).references.fetch_sub(1, Ordering::AcqRel) } - 1;
    if left == 0 {
        // SAFETY: that was the last reference to what `loader_open` boxed.
        drop(unsafe { Box::from_raw(stream) });
    }
    left
}

unsafe extern "system" fn stream_read(
    this: *mut c_void,
    start: *mut *const c_void,
    offset: u64,
    size: u64,
    context: *mut *mut c_void,
) -> Hresult {
    // SAFETY: `this` is a live stream.
    let contents: &[u8] = unsafe { (*(*this.cast::<MemoryStream>()).bytes).as_ref() };
    let fragment = usize::try_from(offset).ok().zip(usize::try_from(size).ok());
    let fragment =
        fragment.and_then(|(offset, size)| contents.get(offset..offset.checked_add(size)?));
    // SAFETY: COM passes valid outputs; the bytes last as long as the stream, as it requires.
    unsafe {
        *context = null_mut();
        match fragment {
            Some(fragment) => {
                *start = fragment.as_ptr().cast();
                S_OK
            }
            None => {
                *start = null();
                E_FAIL
            }
        }
    }
}

unsafe extern "system" fn stream_release_fragment(_: *mut c_void, _: *mut c_void) {}

unsafe extern "system" fn stream_size(this: *mut c_void, size: *mut u64) -> Hresult {
    // SAFETY: `this` is a live stream and COM passes a valid output.
    unsafe {
        let contents: &[u8] = (*(*this.cast::<MemoryStream>()).bytes).as_ref();
        *size = contents.len() as u64;
    }
    S_OK
}

unsafe extern "system" fn stream_write_time(_: *mut c_void, time: *mut u64) -> Hresult {
    // SAFETY: COM passes a valid output. Memory has no write time; zero says so.
    unsafe { *time = 0 };
    S_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    const TUFFY: &[u8] = include_bytes!("../../../fonts/Tuffy.ttf");

    fn stream(bytes: &FontBytes) -> *mut MemoryStream {
        Box::into_raw(Box::new(MemoryStream {
            base: IDWriteFontFileStream {
                vtbl: &STREAM_TABLE,
            },
            references: AtomicU32::new(1),
            bytes: bytes.clone(),
        }))
    }

    /// `stream_read`'s result, and the bytes it gave.
    unsafe fn read(this: *mut MemoryStream, offset: u64, size: u64) -> (Hresult, Vec<u8>) {
        let (mut start, mut context) = (null(), null_mut());
        // SAFETY: the caller's stream is live and the outputs are valid.
        unsafe {
            let result = stream_read(this.cast(), &raw mut start, offset, size, &raw mut context);
            let bytes = if result == S_OK {
                from_raw_parts(start.cast::<u8>(), usize::try_from(size).expect("size")).to_vec()
            } else {
                Vec::new()
            };
            (result, bytes)
        }
    }

    #[test]
    fn a_stream_reads_only_what_the_font_holds() {
        let this = stream(&(Arc::new(TUFFY) as FontBytes));
        let past = TUFFY.len() as u64;
        let mut size = 0;
        // SAFETY: a live stream, released once at the end.
        let (inside, beyond, wrapped, sized) = unsafe {
            let results = (
                read(this, 4, 8),
                read(this, past, 1),
                read(this, 1, u64::MAX),
                stream_size(this.cast(), &raw mut size),
            );
            stream_release(this.cast());
            results
        };
        assert_eq!(inside, (S_OK, TUFFY[4..12].to_vec()));
        assert_eq!(beyond.0, E_FAIL);
        assert_eq!(wrapped.0, E_FAIL);
        assert_eq!((sized, size), (S_OK, past));
    }

    #[test]
    fn a_stream_frees_its_font_on_the_last_release() {
        let bytes: FontBytes = Arc::new(TUFFY);
        let this = stream(&bytes).cast::<c_void>();
        assert_eq!(Arc::strong_count(&bytes), 2);
        // SAFETY: a live stream, with each reference released once.
        let counts = unsafe {
            (
                stream_add_reference(this),
                stream_release(this),
                stream_release(this),
            )
        };
        assert_eq!(counts, (2, 1, 0));
        assert_eq!(Arc::strong_count(&bytes), 1);
    }

    #[test]
    fn a_font_in_memory_has_no_path_and_gives_its_bytes_back() {
        let face = FontFace::from_bytes(Arc::new(TUFFY), 0).expect("a face");
        assert!(face.glyph_index('H').is_some());
        assert!(face.glyph_index('가').is_none());
        let file = face.file().expect("its file");
        assert!(file.path().is_none());
        assert_eq!(file.bytes().expect("bytes"), TUFFY);
    }

    #[test]
    fn a_font_in_memory_is_freed_with_its_last_face() {
        let bytes: FontBytes = Arc::new(TUFFY.to_vec());
        let held = Arc::downgrade(&bytes);
        let face = FontFace::from_bytes(bytes, 0).expect("a face");
        assert!(face.subpixel_glyph(40, 24.0).is_some());
        let copy = face.clone();
        drop(face);
        assert!(held.upgrade().is_some());
        drop(copy);
        assert!(held.upgrade().is_none());
    }

    #[test]
    fn an_installed_font_has_a_path_and_clones_share_it() {
        let collection = FontCollection::system().expect("the system fonts");
        let family = collection.family_by_name("Segoe UI").expect("segoe ui");
        let face = family.matching_face(400, false).expect("a face");
        let copy = face.clone();
        drop(face);
        let path = copy.file().and_then(|file| file.path()).expect("a path");
        assert!(path.exists());
        assert!(collection.family_by_name("__no_such_font__").is_none());
        let names = collection.family_names();
        assert!(names.iter().any(|name| name == "Segoe UI"));
    }

    #[test]
    fn what_is_not_a_font_makes_no_face() {
        assert!(FontFace::from_bytes(Arc::new(b"nope".as_slice()), 0).is_none());
    }
}
