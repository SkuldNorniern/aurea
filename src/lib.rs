//! Native GUI toolkit: windowing, widgets and rendering.
//!
//! ```rust,no_run
//! use aurea::prelude::native::*;
//!
//! fn main() -> AureaResult<()> {
//!     let mut window = Window::new("Hello", (400, 300))?;
//!     window.set_content(Label::new("Hello, Aurea!")?)?;
//!     window.run()?;
//!     Ok(())
//! }
//! ```
//!
//! # Where things are
//!
//! The root has the names most programs start from. Everything else is in its module:
//!
//! - [`window`]: [`Window`], its events through [`Window::on_event`], and the run loop.
//! - [`app`]: an app on a canvas, [`app::App`].
//! - [`elements`]: native widgets and layout, the system's own controls.
//! - [`render`]: [`Canvas`] and what draws on it, [`DrawingContext`] and [`render::Paint`].
//! - [`ui`]: widgets drawn on a canvas, the same on every platform, styled by a [`ui::Theme`].
//! - [`animation`]: eased values, for use in a frame.
//! - [`input`]: keys and shortcuts, pens, touch and gamepads.
//! - [`menu`], [`tray`], [`dialog`], [`mod@print`], [`clipboard`], [`files`]: the rest of the desktop.
//! - [`platform`]: the device, its screen and settings, and what it supports.
//! - [`sound`]: files and samples on the speaker.
//! - [`task`]: futures, blocking work, timers and calls from other threads.
//! - [`integration`]: native handles and other renderers.
//! - [`prelude`]: the types most apps need, to glob-import. [`prelude::native`] adds the native
//!   widgets and [`prelude::canvas`] adds [`ui`]'s, which share names with them.
//!
//! # An app on a canvas
//!
//! An app that draws its own UI is a struct with [`app::App`], run by [`app::run`] on the desktop,
//! iOS and Android. Clicks are answers from the widgets it draws, menu picks come to
//! [`app::App::command`], and a dialog or picker gives a [`task::Task`] to read in a later frame.
//!
//! # A canvas draws when asked
//!
//! [`Canvas::set_painter`] gives a canvas its drawing, and damage tracking repaints what changed.
//! Ask for a frame with [`render::request_canvas_redraw`], or run [`Canvas::on_frame`] to animate:
//! it runs every frame until it returns `false`, and [`FrameInfo::delta`] is the time to move by.
//!
//! # Threads
//!
//! Windows, widgets and canvases stay on the UI thread, the one that made the first window (on
//! Linux the first widget or canvas counts too); on macOS and iOS that has to be the main thread.
//! Elsewhere, making one answers [`AureaError::NotMainThread`], and a call with no result does
//! nothing. From other threads, [`task::on_ui_thread`] queues a closure and [`Window::proxy`] gives a
//! [`window::WindowProxy`].
//! Work that needs nothing borrowed goes in [`app::App::after_frame`], or [`task::after_frame`] outside
//! an app.
//!
//! # Features
//!
//! On by default, except the opt-in ones at the end. Use `default-features = false` to pick only
//! some. The CPU renderer, keys and the mouse are always on.
//!
//! - `input`: keyboard, mouse, text, pen, touch, gestures and file drops. Its parts are
//!   `text-input`, `ime`, `raw-mouse`, `pen`, `touch`, `gestures`, `drop-files` and `gamepad`, and
//!   [`input::supported`] says which are there.
//! - `gamepad`: game controllers, polled through [`input::gamepad::Pads`], while a window has
//!   focus, or on iOS and Android while the app is active. Windows, Linux, macOS, iOS and Android.
//! - `clipboard`: clipboard text and images. Text fields copy and paste only with it.
//! - `files`: opening, revealing and sharing files, and the app's folders. Pick and save on the
//!   desktop need `dialog` too; on phones they are part of `files`.
//! - `menu`: menu bars, [`Window::create_menu_bar`]. The menu tree also draws an in-app popup, so
//!   [`menu::MenuSpec`] needs `ui-core`.
//! - `tray`: icons in the notification area, [`tray::TrayIcon`].
//! - `dialog`: native file, message and colour dialogs.
//! - `print`: the system print dialog, print jobs and `print::pdf`.
//! - `single-instance`: [`app::single_instance`], which needs `files`.
//! - `embed`: SwiftUI hosts on macOS and the C embedding API.
//! - `widgets`: the native controls in [`elements`]. Layout and canvases stay without it.
//! - `ui`: the canvas widget toolkit, [`app::run`] and [`animation`]. Its parts are `ui-core`,
//!   `ui-graph`, `ui-dock`, `ui-color`, `ui-text-edit` and `ui-video`; `ui` is all of them.
//! - `ui-core`: the toolkit without the parts below.
//! - `ui-graph`: plots and scope views, [`ui::graph`].
//! - `ui-dock`: docking panels, [`ui::Dock`].
//! - `ui-color`: colour picker, colour wheel and swatches.
//! - `ui-text-edit`: multiline [`ui::TextArea`].
//! - `ui-video`: videos, [`ui::Video`].
//! - `sound`: playing sound, [`sound::Sound`], and the sound of a video.
//! - `effects`: backdrop blur, frost and other filters on the CPU renderer; off, a backdrop draws
//!   nothing.
//! - `system-fonts`: installed fonts by name and for fallback; off, only fonts the app registers,
//!   then the built-in face.
//!
//! Opt-in:
//!
//! - `zengpu`: GPU rendering through ZenGPU, on Metal on macOS and Vulkan elsewhere, and on the
//!   CPU where no GPU opens.
//!   [`app::run`] uses it once on; a [`Canvas`] asks with
//!   [`render::Canvas::new_preferring_gpu`].
//! - `wgpu`: `render::WgpuRenderer` and surface helpers, for fitting Aurea into a wgpu app. An
//!   integration: new drawing comes to ZenGPU first.
//! - `accessibility`: screen reader support for canvas widgets, through AccessKit.
//! - `test-harness`: `ui::harness`, a headless UI with a held clock and clipboard for testing
//!   canvas widgets. Brings `accessibility`.
//! - `mobile`: iOS and Android hosts. Brings `ui`, `dialog`, `files`, `menu` and `clipboard`.
//!
//! # App identity
//!
//! An app's name, id and icon live in its `Cargo.toml`. The `aurea-build` crate reads them in the
//! app's `build.rs`, and [`identity!`] picks them up.
//!
//! # Stability
//!
//! The promise covers what `aurea` exports and documents. Anything `#[doc(hidden)]`, here or in an
//! `aurea-*` crate (such as `aurea_render::internal`), is plumbing that may change in any release.
//!
//! An old name or path stays for one release with a deprecation warning, then goes: what 0.2
//! deprecates is gone in 0.3.

// Clippy flags const thread_locals on Android too.
#![cfg_attr(target_os = "android", allow(clippy::missing_const_for_thread_local))]

#[cfg(all(any(target_os = "ios", target_os = "android"), not(feature = "mobile")))]
compile_error!(
    "Aurea's iOS and Android hosts are experimental: enable the `mobile` feature to build them"
);

#[cfg(target_os = "android")]
pub mod android;
#[cfg(all(any(target_os = "ios", target_os = "android"), feature = "zengpu"))]
mod gpu_ready;
#[cfg(target_os = "ios")]
pub mod ios;
#[cfg(any(target_os = "ios", target_os = "android"))]
mod wake;

#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;

#[cfg(feature = "ui-core")]
pub use aurea_animation as animation;

/// Plays sound: files, samples in memory, and samples the app makes as it goes.
///
/// ```no_run
/// use aurea::sound::Sound;
///
/// # fn f() -> aurea::AureaResult<()> {
/// let click = Sound::from_path("click.wav")?;
/// click.play();
/// let music = Sound::from_path("music.m4a")?.looping(true).volume(0.4).play();
/// music.pause();
/// # Ok(())
/// # }
/// ```
///
/// Sounds play at once, on the speaker the user chose. Without one they play on unheard, so what
/// waits for them goes on.
#[cfg(feature = "sound")]
pub mod sound {
    pub use aurea_audio::play::{Error, Playback, Sound, Stream, set_volume, volume};
}

/// Media that plays while the app downloads it, as MP4 in fragments or WebM.
///
/// ```no_run
/// use aurea::media::MediaSource;
/// # #[cfg(feature = "ui-video")]
/// use aurea::ui::Video;
///
/// # fn download(part: u32) -> Vec<u8> { Vec::new() }
/// # fn f() -> aurea::AureaResult<()> {
/// let source = MediaSource::new();
/// let buffer = source.add_buffer();
/// # #[cfg(feature = "ui-video")]
/// let video = Video::from_media(&source);
/// // on a thread of the app's own, while the video plays:
/// for part in 0..20 {
///     buffer.append(&download(part))?;
/// }
/// source.finish();
/// # Ok(())
/// # }
/// ```
///
/// `Sound::from_media` plays one without a picture. [`Stream`](media::Stream) fills one from HLS or
/// DASH.
#[cfg(any(feature = "sound", feature = "ui-video"))]
pub mod media {
    pub use aurea_media::stream::{Format, MediaBuffer, MediaReader, MediaSource, Next, Packet};
    pub use aurea_media::subtitles::{Cue, Subtitles};
    pub use aurea_media::{
        Body, Codec, Error, Label, Loader, Quality, Request, Response, Source, Stream, Track,
        Tracks,
    };
}

/// The decoders that [`Video`](ui::Video) plays with, for pictures of the app's own streams.
#[cfg(feature = "ui-video")]
pub mod video {
    #[cfg(feature = "zengpu")]
    pub use aurea_video::gpu;
    pub use aurea_video::{Decoder, Error, Frame, Picture, Plane};
}

pub mod app;
mod appearance;
mod clock;
mod device;
pub mod dialog;
mod dispatch;
pub mod elements;
// C entry points for a host; the symbols are exported whatever the Rust path is
#[cfg(feature = "embed")]
mod embed;
pub(crate) mod ffi;
#[cfg(feature = "files")]
pub mod files;
mod image;
pub mod input;
pub mod integration;
#[cfg(feature = "ui-core")]
pub(crate) use input::keyboard;
/// App lifecycle notifications.
pub mod lifecycle;
pub mod locale;
/// Logging setup.
pub mod logger;
pub mod menu;
mod native_font;
pub mod platform;
pub mod prelude;
pub mod print;
pub(crate) mod registry;
pub mod render;
mod screen;
#[cfg(feature = "files")]
mod sheets;
pub mod task;
#[cfg(feature = "tray")]
pub mod tray;
#[cfg(feature = "ui-core")]
pub mod ui;
pub mod window;

// The names most programs start from. Everything else is documented in its module only.
#[doc(no_inline)]
pub use crate::elements::{Axis, Container, Element};
#[doc(no_inline)]
pub use crate::render::{
    Canvas, Color, DrawingContext, FrameInfo, Insets, Point, Rect, RendererBackend, Size,
};
#[doc(inline)]
pub use crate::window::clipboard;
#[doc(no_inline)]
pub use crate::window::{
    CursorIcon, KeyCode, Modifiers, MouseButton, Window, WindowEvent, WindowId,
};
pub use aurea_foundation::{AureaError, AureaResult};

mod paths;
#[doc(hidden)]
pub use paths::*;
