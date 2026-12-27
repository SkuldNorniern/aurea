# Aurea

Rust GUI toolkit with native widgets, canvas widgets, and a CPU or GPU renderer.

> Pre-alpha. APIs still change. Not for production.

[API docs](https://docs.rs/aurea)

## Quick start

```bash
cargo add aurea
```

```rust,no_run
use aurea::elements::Label;
use aurea::{AureaResult, Window};

fn main() -> AureaResult<()> {
    let mut window = Window::new("Hello", (400, 300))?;
    window.set_content(Label::new("Hello, Aurea!")?)?;
    window.run()
}
```

`aurea::elements` has the system's native widgets. `aurea::ui` has canvas widgets, drawn by Aurea and styled by a `Theme`. One window can use both, see `examples/hybrid_ui.rs`.

## Canvas app

```rust,no_run
use aurea::app::{self, App};
use aurea::ui::{Button, Ui};
use aurea::{AureaResult, Rect};

struct Counter {
    count: u32,
}

impl App for Counter {
    fn draw(&mut self, ui: &mut Ui<'_>, _: Rect) -> AureaResult<()> {
        let label = format!("Clicked {}", self.count);
        let at = Rect::new(24.0, 24.0, 160.0, 36.0);
        if Button::new(&label).show(ui, 0, at)?.clicked {
            self.count += 1;
        }
        Ok(())
    }
}

fn main() -> AureaResult<()> {
    app::run(Counter { count: 0 })
}
```

The same code runs on desktop, iOS and Android. `examples/app_tour.rs` adds menus, file pickers and a second window.

## Threads

Windows, widgets and canvases stay on the UI thread, which is the main thread on macOS and iOS. From other threads use `aurea::task::on_ui_thread` or `Window::proxy`.

## Support

| | Windows | macOS | Linux (GTK3) | iOS, iPadOS | Android |
| --- | --- | --- | --- | --- | --- |
| Windows | yes | yes | yes | one full-screen host | one full-screen host |
| Native widgets | yes | yes | yes | yes, over the canvas | no |
| Native menu bar | yes | yes | yes | iPad | no |
| Custom title bar | yes | untested | yes | no | no |
| Printing | yes | yes | yes | no | no |
| Tray icon, hide on close, sheet windows | yes | yes | yes | no | no |
| Share sheet | no | no | no | yes | yes |
| Pen pressure and tilt | yes | untested on a tablet | untested on a tablet | yes | yes |
| Raw mouse, cursor lock | yes | yes | X11; on Wayland the pointer stops at the edge | no | no |
| Fractional scaling | yes | yes | whole scales only | not needed | yes |
| Screen readers | yes | yes | yes | canvas widgets | canvas widgets |

Everywhere: canvas widgets, animated GIF, PNG, WebP and AVIF, video with sound (VP8 and AV1 in WebM and MP4, and on ZenGPU also H.264 and VP9 where the GPU decodes them, from a file, as it downloads, or over HLS and DASH, low latency too; subtitles from WebVTT, SubRip, TTML, MP4, WebM and streams), sound playback (MP3, AAC, Opus, Vorbis, FLAC, WAV), IME, touch gestures, game controllers, file drops, clipboard, file pickers, dark mode, reduced motion, app fonts.

iOS and Android are experimental, see [`mobile/`](mobile/).

## Compared with GPUI

Same 1280x800 scene in both: 40 cards with 280 text runs (normal), 400 cards with 800 runs (heavy). Release builds on Windows 11, Ryzen 9 9900X, RTX 4090. `gpui 0.2.2` on DirectX 11, Aurea GPU on Vulkan.

| | Aurea CPU | Aurea GPU | GPUI |
| --- | ---: | ---: | ---: |
| CPU per animated frame, normal | 1.14 ms | 0.68 ms | 1.73 ms |
| CPU per animated frame, heavy | 1.39 ms | 0.77 ms | 5.82 ms |
| launch to first frame | 246 ms | 244 ms | 506 ms |
| idle CPU | 0 | 0 | 0 |
| private memory | 9 MB | 200 MB | 100-109 MB |
| GPU memory | 0 | 64 MB | 28 MB |
| threads | 8 | 29 | 89 |
| exe size | 4.2 MB | 5.3 MB | 10.4 MB |

Frames measured 2026-12-03, launch 2026-12-14 at `be33d8de` (median of 5), the rest 2026-12-22 at `cd78aa0e`. Most of the GPU build's memory is the NVIDIA Vulkan driver: `vkcube` alone takes 176 MB private and 62 MB GPU memory.

| | Aurea | GPUI |
| --- | --- | --- |
| Platforms | Windows, macOS, Linux, iOS, Android | Windows, macOS, Linux |
| Linux windowing | GTK3, X11 and Wayland | own, X11 and Wayland |
| GPU | Vulkan, Metal (ZenGPU); wgpu apps can host it | DirectX 11, Metal, Vulkan (blade) |
| Without a GPU | CPU rasterizer | no |
| Native widgets | buttons, fields, lists, tables, more | no, all drawn |
| Native menu bar | Windows, macOS, Linux, iPad | macOS only |
| Tray icon | Windows, macOS, Linux | no |
| Screen readers | UIA, NSAccessibility, AT-SPI, iOS, Android | no |
| Right-to-left text | Arabic, Hebrew, mixed with Latin | no |
| IME | all platforms | desktop |
| Pen pressure and tilt | Windows Ink, Wintab, iOS, Android; macOS and Linux untested | no |
| Game controllers | Windows, macOS, Linux, iOS, Android | no |
| Layout | native stacks; rects, flex, grid and docks on a canvas | flexbox (taffy) |
| App model | immediate-mode canvas UI, retained native widgets | retained views with entities |
| `no_std` crates | `mantissa` (math), `calamus` (fonts), `littra` (Unicode), `presso` (zlib), animation, audio, foundation, image, media, raster, render, runtime, video | no |

## Features

Most features are on by default and can be turned off one by one, see the [API docs](https://docs.rs/aurea). These are opt-in:

| Feature | Adds |
| --- | --- |
| `zengpu` | GPU rendering with ZenGPU, on Metal (macOS) or Vulkan with descriptor indexing (not on Raspberry Pi 5). |
| `wgpu` | `render::WgpuRenderer` and surface helpers for wgpu apps. |
| `accessibility` | Screen reader support for canvas widgets, with AccessKit. |
| `test-harness` | `ui::harness`, headless UI tests for canvas widgets. |
| `mobile` | iOS and Android hosts. |

```toml
aurea = { version = "0.1", features = ["zengpu"] }
```

## Examples

```bash
cargo run --example widgets
cargo run --example zengpu_canvas --features zengpu
```

| Topic | Examples |
| --- | --- |
| Windows | `app_tour`, `window`, `window_bar`, `multi_window`, `one_entry`, `single_instance`, `tray`, `cursor_lock`, `gamepad` |
| Native widgets | `native_inputs`, `table`, `row_list`, `notepad`, `custom_control` |
| Canvas widgets | `widgets`, `custom_look`, `icons`, `live_chart`, `scope`, `browser`, `ide_like`, `hybrid_ui`, `variable_list`, `drag_rows` |
| Drawing | `canvas_showcase`, `canvas_demo`, `canvas_text`, `canvas_gradient`, `canvas_image`, `canvas_blend`, `fontkit` |
| Animation | `animate_fade`, `animate_bounce`, `animate_multi` |
| ZenGPU (`--features zengpu`) | `zengpu_canvas`, `zengpu_demo`, `zengpu_triangle`, `zengpu_cube`, `zengpu_textured_quad`, `zengpu_offscreen`, `zengpu_2d_displaylist`, `zengpu_shared_context` |
| wgpu (`--features wgpu`) | `wgpu_window`, `wgpu_canvas` |

## Projects using Aurea

| Project | Preview |
| --- | --- |
| [Ozone](https://github.com/SkuldNorniern/ozone) | ![Ozone editor](assets/projects/ozone.png) |
| [Ligase](https://github.com/SkuldNorniern/ligase) | ![Ligase editor](assets/projects/ligase.png) |
| [Ossera](https://github.com/SkuldNorniern/ossera), a game engine | ![Ossera editor with the Dustlight demo](assets/projects/ossera.png) |

## aurea-cli

```bash
cargo install aurea-cli
aurea new my-app
aurea run            # restarts on code changes
aurea run --android  # or --ios
```

## Building

Rust 1.90+.

- Windows: MSVC.
- macOS: Xcode command line tools.
- Linux: GTK3 dev libraries. On Debian and Ubuntu:

  ```bash
  sudo apt install libgtk-3-dev libx11-xcb-dev pkg-config
  ```

  The `zengpu` feature also needs `libvulkan-dev`.

## License

Apache-2.0
