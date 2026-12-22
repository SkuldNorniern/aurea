# Aurea

Rust GUI toolkit: native windows and widgets, canvas widgets in `aurea::ui`, and a renderer with CPU and optional GPU backends.

> Pre-alpha. APIs still move. Not for production.

API docs: [docs.rs/aurea](https://docs.rs/aurea)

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

## Widgets

Native widgets (`aurea::elements`) are the system's own controls. Canvas widgets (`aurea::ui`) are drawn by Aurea, the same everywhere, and styled by a `Theme`. Both can share a window, see `examples/hybrid_ui.rs`.

## Canvas widgets

```rust,no_run
use aurea::elements::{Container, Orientation, Stack};
use aurea::render::{Canvas, RendererBackend, request_canvas_redraw};
use aurea::ui::{Button, Theme, UiState};
use aurea::{AureaResult, Rect, Window};
use std::cell::RefCell;
use std::rc::Rc;

fn main() -> AureaResult<()> {
    let mut window = Window::new("Counter", (320, 200))?;
    let canvas = Canvas::new(320, 200, RendererBackend::Cpu)?;
    let id = canvas.id();
    let state = Rc::new(RefCell::new(UiState::<u8>::new()));
    let theme = Theme::dark();
    let mut count = 0;

    let drawn = Rc::clone(&state);
    canvas.set_draw_callback(move |ctx| {
        ctx.clear(theme.palette.background)?;
        let mut state = drawn.borrow_mut();
        let mut ui = state.frame(ctx, &theme);
        let label = format!("Clicked {count}");
        let at = Rect::new(24.0, 24.0, 160.0, 36.0);
        if Button::new(&label).show(&mut ui, 0, at)?.clicked {
            count += 1;
        }
        drop(ui);
        // Hover fades and the like ask for the next frame.
        if state.wants_frame() {
            request_canvas_redraw(id);
        }
        Ok(())
    })?;

    window.on_event(move |event| {
        if state.borrow_mut().handle(event) {
            request_canvas_redraw(id);
        }
    });

    let mut layout = Stack::new(Orientation::Vertical)?;
    layout.add(canvas)?;
    window.set_content(layout)?;
    window.run()
}
```

## Threads

Widgets and canvases stay on the UI thread, the one that made the first window (the main thread on macOS and iOS). From other threads, use `aurea::on_ui_thread`, or `Window::proxy` for a `Send + Sync` handle. `aurea::after_frame` queues work from a draw callback that borrows nothing, such as opening a file dialog.

## Support

| | Windows | macOS | Linux (GTK3) | iOS, iPadOS | Android |
| --- | --- | --- | --- | --- | --- |
| Windows | yes | yes | yes | one full-screen host | one full-screen host |
| Native widgets | yes | yes | yes | yes, over the canvas | no |
| Native menu bar | yes | yes | yes | iPad | no |
| Tray icon, hide on close, sheet windows | yes | yes | yes | no | no |
| Share sheet | no | no | no | yes | yes |
| Pen pressure and tilt | yes | untested on a tablet | untested on a tablet | yes | yes |
| Raw mouse, cursor lock | yes | yes | X11; on Wayland the pointer stops at the edge | no | no |
| Fractional scaling | yes | yes | whole scales only | not needed | yes |
| Screen readers | yes | yes | yes | canvas widgets | canvas widgets |

Everywhere: canvas widgets, IME, mouse, wheel, pinch, twist, two-finger scroll, game controllers, dropped files, clipboard text and images, file pickers, dark mode, reduced motion, app fonts.

iOS and Android are experimental. Samples are in [`mobile/`](mobile/). On the wgpu backend, non-normal blend modes draw on the CPU; ZenGPU draws them itself.

## Compared with GPUI

Same scene in both: 1280x800, 40 cards with 280 text runs (normal), and 400 cards with 800 runs (heavy). Windows 11, Ryzen 9 9900X, RTX 4090, release builds. GPUI is `gpui 0.2.2` on DirectX 11. Aurea's GPU build is on Vulkan.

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

Animated frames from 2026-12-03, launch from 2026-12-14 at `be33d8de`, the rest from 2026-12-22 at `cd78aa0e`. Launch counts from process start, median of 5. Aurea's GPU memory is the NVIDIA Vulkan driver floor: `vkcube` alone takes 176 MB private and 62 MB GPU memory.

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
| File pickers, clipboard, drag and drop | yes | yes |
| Layout | native stacks; canvas widgets placed by rect, with docks and splitters | flexbox (taffy) |
| App model | immediate-mode canvas UI, retained native widgets | retained views with entities, actions and keymaps |
| `no_std` crates | math, raster, font, image, compress, unicode, render | no |

## Features

Input, clipboard, files, menus, tray, dialogs and canvas widgets are on by default, each with its own feature to turn off. The five below are opt-in. The CPU renderer always works.

| Feature | What it adds |
| --- | --- |
| `zengpu` | GPU rendering through ZenGPU, on Metal (macOS) or Vulkan. Vulkan needs descriptor indexing, which the Raspberry Pi 5 driver lacks. |
| `wgpu` | `render::WgpuRenderer` and surface helpers for a wgpu app. |
| `accessibility` | Screen readers for canvas widgets, through AccessKit. |
| `test-harness` | `ui::harness`: headless frames, input, a held clock and clipboard for testing an app's canvas widgets. |
| `mobile` | iOS and Android hosts. See [`mobile/`](mobile/). |

```toml
aurea = { version = "0.1", features = ["zengpu"] }
```

`aurea::set_native_font` sets the font of native menus and widgets. Not on iOS and Android.

## Examples

```bash
cargo run --example window
cargo run --example widgets
cargo run --example zengpu_canvas --features zengpu
```

| Topic | Examples |
| --- | --- |
| Windows | `window`, `multi_window`, `one_entry`, `single_instance`, `tray`, `cursor_lock` |
| Native widgets | `native_inputs`, `table`, `row_list`, `notepad`, `custom_control` |
| Canvas widgets | `widgets`, `icons`, `live_chart`, `scope`, `ide_like`, `hybrid_ui`, `variable_list`, `drag_rows` |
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

## The aurea command

`cargo install aurea-cli` adds `aurea`. `aurea run` builds and runs an app, restarting it on code changes. `aurea new <name>` makes an app that also runs on Android and iOS. `aurea run --android` or `--ios` runs it there. See [`mobile/`](mobile/).

## Building

Rust 1.90+.

- Windows: MSVC.
- macOS: Xcode command line tools.
- Linux: GTK3 dev libraries. On Debian and Ubuntu:

  ```bash
  sudo apt install libgtk-3-dev libx11-xcb-dev pkg-config
  ```

  The `zengpu` feature also needs `libvulkan-dev`.

`scripts/linux-sway.sh [scale] [filter]` runs the Linux window size tests under headless sway, on Wayland and XWayland.

## License

Apache-2.0
