//! Reorder rows by dragging one onto another; Escape puts it back.
//! Run with `cargo run --example drag_rows`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use aurea::platform::is_motion_reduced;
use aurea::render::{Canvas, RendererBackend, request_canvas_redraw, request_canvas_redraw_at};
use aurea::ui::{Align, PressDrag, Sense, Theme, Ui, UiState};
use aurea::{AureaResult, Rect, Window, WindowEvent};

const ROW: f32 = 36.0;

fn draw_rows(ui: &mut Ui<'_, u32>, rows: &mut Vec<String>, width: f32) -> AureaResult<()> {
    let mut moved = None;
    for (i, key) in (100_u32..).take(rows.len()).enumerate() {
        #[allow(clippy::cast_precision_loss)]
        let rect = Rect::new(16.0, 16.0 + i as f32 * (ROW + 4.0), width - 32.0, ROW);
        let input = ui.interact(key, 0, rect, Sense::Click, true);
        let p = ui.theme.palette;
        let lifted = ui.is_dragging(key, 0);
        ui.round(rect, 6.0, if input.hovered { p.hover } else { p.raised })?;
        let font = ui.fonts().text.clone();
        let color = if lifted { p.faint } else { p.text };
        ui.text(
            &rows[i],
            rect.inset_xy(12.0, 0.0),
            &font,
            color,
            Align::Start,
        )?;
        if let Some(PressDrag::Drag(_)) = ui.press_drag(key, 0, input, None) {
            ui.start_drag(key, 0, i);
            ui.drag_label(&rows[i]);
        }
        if ui.drag_over::<usize>(rect).is_some() {
            ui.accept_drop(rect)?;
        }
        if let Some(from) = ui.take_drop::<usize>(rect) {
            moved = Some((from, i));
        }
    }
    if let Some((from, to)) = moved {
        let row = rows.remove(from);
        rows.insert(to, row);
    }
    Ok(())
}

fn main() -> AureaResult<()> {
    let mut window = Window::new("Drag rows", (360, 300))?;
    let canvas = Canvas::new((360, 300), RendererBackend::Cpu)?;
    let id = canvas.id();
    let state = Rc::new(RefCell::new(UiState::<u32>::new()));
    state.borrow_mut().set_reduced_motion(is_motion_reduced());
    let mut rows: Vec<String> = ["Intro", "Setup", "Usage", "Limits", "Credits"]
        .map(String::from)
        .into();
    let theme = Theme::dark();
    let window_ref: Rc<RefCell<Weak<Window>>> = Rc::new(RefCell::new(Weak::new()));

    let drawn = Rc::clone(&state);
    let seen = Rc::clone(&window_ref);
    canvas.set_draw_callback(move |ctx| {
        let mut state = drawn.borrow_mut();
        ctx.clear(theme.palette.background)?;
        #[allow(clippy::cast_precision_loss)]
        let width = ctx.width() as f32;
        {
            let mut ui = state.frame(ctx, &theme);
            draw_rows(&mut ui, &mut rows, width)?;
        }
        if let Some(window) = seen.borrow().upgrade() {
            state.sync_window(&window);
        }
        if state.wants_frame() {
            request_canvas_redraw(id);
        } else if let Some(at) = state.next_frame_at() {
            request_canvas_redraw_at(id, at);
        }
        Ok(())
    })?;

    let input = Rc::clone(&state);
    window.on_event(move |event| {
        if input.borrow_mut().handle(event) || matches!(event, WindowEvent::Resized { .. }) {
            request_canvas_redraw(id);
        }
    });
    window.set_content(canvas)?;
    let window = Rc::new(window);
    *window_ref.borrow_mut() = Rc::downgrade(&window);
    window.show();
    window.run()
}
