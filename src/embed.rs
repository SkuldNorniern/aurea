//! Embed FFI for Aurea-in-SwiftUI (macOS) and similar host integration.

use crate::elements::Element;
use crate::ffi::*;
use crate::platform::ui_thread::is_process_main_thread;
use crate::render::{Canvas, Color, Paint, PaintStyle, Point, Rect, RendererBackend};
use std::cell::RefCell;
use std::collections::HashMap;
use std::os::raw::{c_int, c_void};
use std::ptr::null_mut;

thread_local! {
    static EMBED_CANVASES: RefCell<HashMap<usize, Box<Canvas>>> = RefCell::new(HashMap::new());
    static EMBED_INIT: RefCell<bool> = const { RefCell::new(false) };
}

fn ensure_init() -> bool {
    // AppKit throws when init runs off the main thread
    if !is_process_main_thread() {
        return false;
    }
    EMBED_INIT.with(|init| {
        let mut flag = init.borrow_mut();
        if !*flag {
            let _ = unsafe { ng_platform_init() };
            *flag = true;
        }
    });
    true
}

/// Creates a CPU canvas of `width` by `height` for a host to place in its own view, and returns its
/// handle. It shows a placeholder drawing until the host draws over it. Returns null for a size
/// that is not positive, or when called off the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn aurea_embed_create_canvas(width: c_int, height: c_int) -> *mut c_void {
    if width <= 0 || height <= 0 {
        return null_mut();
    }
    if !ensure_init() {
        return null_mut();
    }

    let mut canvas = match Canvas::new(
        width.cast_unsigned(),
        height.cast_unsigned(),
        RendererBackend::Cpu,
    ) {
        Ok(c) => c,
        Err(_) => return null_mut(),
    };

    let _ = canvas.draw(|ctx| {
        ctx.clear(Color::rgb(248, 248, 252))?;
        let paint = Paint::new()
            .color(Color::rgb(100, 100, 120))
            .style(PaintStyle::Fill);
        ctx.draw_rect(
            Rect::new(
                (width as f32) * 0.2,
                (height as f32) * 0.4,
                (width as f32) * 0.6,
                (height as f32) * 0.2,
            ),
            &paint,
        )?;
        ctx.draw_circle(
            Point::new((width as f32) * 0.5, (height as f32) * 0.5),
            (width as f32) * 0.05,
            &paint,
        )?;
        Ok(())
    });
    let ptr = Element::handle(&canvas);
    let key = ptr as usize;
    EMBED_CANVASES.with(|c| {
        c.borrow_mut().insert(key, Box::new(canvas));
    });
    ptr
}

/// Releases a canvas from `aurea_embed_create_canvas`. A null handle does nothing.
#[unsafe(no_mangle)]
pub extern "C" fn aurea_embed_destroy_canvas(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    let key = handle as usize;
    EMBED_CANVASES.with(|c| {
        c.borrow_mut().remove(&key);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embed_create_returns_null_on_invalid_size() {
        assert!(aurea_embed_create_canvas(0, 100).is_null());
        assert!(aurea_embed_create_canvas(100, 0).is_null());
        assert!(aurea_embed_create_canvas(-1, 100).is_null());
    }
}

#[cfg(test)]
mod canvas_embedding_tests {
    use super::*;

    #[test]
    #[ignore = "creates a native widget; run with --ignored"]
    fn embedding_creates_a_canvas() {
        let handle = aurea_embed_create_canvas(100, 100);

        assert!(!handle.is_null());
        aurea_embed_destroy_canvas(handle);
    }
}
