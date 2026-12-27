//! A long list of wrapped rows of differing height. Run with `cargo run --example variable_list`.

use std::cell::RefCell;
use std::rc::{Rc, Weak};

use aurea::elements::{Axis, Container, Stack};
use aurea::platform::is_motion_reduced;
use aurea::render::{Canvas, RendererBackend, request_canvas_redraw, request_canvas_redraw_at};
use aurea::ui::{Button, RowHeights, Theme, UiState, VariableList};
use aurea::{AureaResult, Rect, Window, WindowEvent};

const ROWS: usize = 10_000;
const LINE: f32 = 18.0;
const PAD: f32 = 8.0;

struct Results {
    offset: f32,
    heights: RowHeights,
    picked: Option<usize>,
    /// Text length of each result, in words.
    words: Vec<usize>,
}

fn words(n: usize) -> String {
    (0..n)
        .map(|i| ["match", "in", "the", "source", "of", "a", "file"][i % 7])
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() -> AureaResult<()> {
    let mut window = Window::new("Variable list", (520, 420))?;
    let canvas = Canvas::new((520, 420), RendererBackend::Cpu)?;
    let id = canvas.id();
    let state = Rc::new(RefCell::new(UiState::<u32>::new()));
    state.borrow_mut().set_reduced_motion(is_motion_reduced());
    let results = Rc::new(RefCell::new(Results {
        offset: 0.0,
        heights: RowHeights::new(ROWS, LINE + 2.0 * PAD),
        picked: None,
        words: (0..ROWS).map(|i| 3 + (i * 37) % 60).collect(),
    }));
    let theme = Theme::dark();
    let window_ref: Rc<RefCell<Weak<Window>>> = Rc::new(RefCell::new(Weak::new()));

    let drawn = Rc::clone(&state);
    let seen = Rc::clone(&window_ref);
    canvas.set_draw_callback(move |ctx| {
        let mut state = drawn.borrow_mut();
        let mut r = results.borrow_mut();
        ctx.clear(theme.palette.background)?;
        #[allow(clippy::cast_precision_loss)]
        let (w, h) = (ctx.width() as f32, ctx.height() as f32);
        {
            let mut ui = state.frame(ctx, &theme);
            let Results {
                offset,
                heights,
                picked,
                words: lens,
            } = &mut *r;
            if Button::new("Row 5000")
                .show(&mut ui, 1, Rect::new(8.0, 8.0, 96.0, 28.0))?
                .clicked
            {
                heights.reveal(5000);
            }
            if Button::new("Add 20 above")
                .show(&mut ui, 2, Rect::new(112.0, 8.0, 120.0, 28.0))?
                .clicked
            {
                heights.insert(0, 20);
                lens.splice(0..0, (0..20).map(|i| 5 + i * 3));
            }
            let view = Rect::new(8.0, 44.0, w - 16.0, h - 52.0);
            let mut rows = VariableList::new(offset, heights)
                .selected(picked)
                .begin(&mut ui, 3, view)?;
            while let Some((ui, row)) = rows.next_row() {
                let p = ui.theme.palette;
                if row.picked || row.hovered {
                    ui.fill(row.rect, p.hover)?;
                }
                let fonts = ui.fonts();
                let text = format!("{}: {}", row.index, words(lens[row.index]));
                let inner = Rect::new(
                    row.rect.x + PAD,
                    row.rect.y + PAD,
                    row.rect.width - 2.0 * PAD,
                    LINE * 1000.0,
                );
                let lines = ui.wrapped_lines(&text, &fonts.text, inner.width);
                #[allow(clippy::cast_precision_loss)]
                let height = lines as f32 * LINE;
                let at = Rect::new(inner.x, inner.y, inner.width, height);
                ui.text_wrapped(&text, at, &fonts.text, p.text, LINE)?;
                rows.set_height(height + 2.0 * PAD);
            }
            rows.end()?;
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

    let mut layout = Stack::new(Axis::Column)?;
    layout.set_padding(0)?;
    layout.add_weighted(canvas, 1.0)?;
    window.set_content(layout)?;
    let window = Rc::new(window);
    *window_ref.borrow_mut() = Rc::downgrade(&window);
    window.show();
    window.run()
}
