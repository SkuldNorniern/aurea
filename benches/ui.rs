//! Frame cost of a widget-heavy canvas on the CPU rasterizer, with no window: a grid of buttons,
//! sliders, toggles and fields beside a long list. Run with `cargo bench --bench ui`.

use std::time::Instant;

use aurea::render::{CpuRasterizer, Renderer};
use aurea::ui::{
    Align, Button, ListView, RowHeights, Slider, TextField, Theme, Toggle, Ui, UiState,
    VariableList,
};
use aurea::window::{Modifiers, MouseButtons, PointerKind, ScrollEvent, WindowEvent};
use aurea::{AureaResult, Rect};

mod support;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 800;
const FRAMES: u32 = 300;
const ROWS: usize = 12;
const COLS: usize = 4;

#[global_allocator]
static GLOBAL: support::Counting = support::Counting;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Id {
    Button(usize),
    Slider(usize),
    Toggle(usize),
    Field(usize),
    List,
}

struct App {
    levels: Vec<f32>,
    on: Vec<bool>,
    names: Vec<String>,
    scroll: f32,
    picked: Option<usize>,
    /// Draw 100k rows of differing height instead of 2000 of one.
    variable: Option<RowHeights>,
}

fn panel(ui: &mut Ui<'_, Id>, app: &mut App) -> AureaResult<()> {
    let cell = |r: usize, c: usize| {
        #[allow(clippy::cast_precision_loss)]
        Rect::new(16.0 + c as f32 * 210.0, 16.0 + r as f32 * 60.0, 196.0, 30.0)
    };
    for r in 0..ROWS {
        for c in 0..COLS {
            let i = r * COLS + c;
            let at = cell(r, c);
            match c {
                0 => {
                    Button::new("Apply").show(ui, Id::Button(i), at)?;
                }
                1 => {
                    Slider::new(&mut app.levels[i], 0.0..=1.0).show(ui, Id::Slider(i), at)?;
                }
                2 => {
                    Toggle::new(&mut app.on[i])
                        .label("Enabled")
                        .show(ui, Id::Toggle(i), at)?;
                }
                _ => {
                    TextField::new(&mut app.names[i]).placeholder("Name").show(
                        ui,
                        Id::Field(i),
                        at,
                    )?;
                }
            }
        }
    }
    let list = Rect::new(870.0, 16.0, 390.0, 760.0);
    if let Some(heights) = &mut app.variable {
        let mut rows = VariableList::new(&mut app.scroll, heights)
            .selected(&mut app.picked)
            .begin(ui, Id::List, list)?;
        while let Some((ui, row)) = rows.next_row() {
            let fonts = ui.fonts();
            let text = Rect::new(row.rect.x + 10.0, row.rect.y, row.rect.width - 20.0, 26.0);
            ui.text(
                "A row in a long list",
                text,
                &fonts.text,
                ui.theme.palette.text,
                Align::Start,
            )?;
            rows.set_height(26.0 + (row.index % 5) as f32 * 8.0);
        }
        rows.end()?;
        return Ok(());
    }
    let mut rows = ListView::new(&mut app.scroll, 2000, 26.0)
        .selected(&mut app.picked)
        .begin(ui, Id::List, list)?;
    while let Some((ui, row)) = rows.next_row() {
        if row.picked || row.hovered {
            ui.fill(row.rect, ui.theme.palette.hover)?;
        }
        let fonts = ui.fonts();
        let text = Rect::new(
            row.rect.x + 10.0,
            row.rect.y,
            row.rect.width - 20.0,
            row.rect.height,
        );
        ui.text(
            "A row in a long list",
            text,
            &fonts.text,
            ui.theme.palette.text,
            Align::Start,
        )?;
    }
    rows.end()?;
    Ok(())
}

fn run(name: &str, event: impl Fn(u32) -> Option<WindowEvent>) -> AureaResult<()> {
    let theme = Theme::dark();
    let mut raster = CpuRasterizer::with_size((WIDTH, HEIGHT));
    let mut state = UiState::<Id>::new();
    let n = ROWS * COLS;
    let mut app = App {
        levels: vec![0.5; n],
        on: vec![false; n],
        names: (0..n).map(|i| format!("Item {i}")).collect(),
        scroll: 0.0,
        picked: None,
        variable: name
            .starts_with("var")
            .then(|| RowHeights::new(100_000, 40.0)),
    };
    let mut frame = |state: &mut UiState<Id>, app: &mut App| -> AureaResult<(f64, f64)> {
        let start = Instant::now();
        let mut ctx = raster.begin_frame()?;
        ctx.clear(theme.palette.background)?;
        {
            let mut ui = state.frame(&mut *ctx, &theme);
            panel(&mut ui, app)?;
        }
        drop(ctx);
        let built = start.elapsed().as_secs_f64();
        raster.end_frame()?;
        Ok((built, start.elapsed().as_secs_f64()))
    };
    for _ in 0..30 {
        frame(&mut state, &mut app)?;
    }
    let before = support::allocations();
    let (mut built, mut total) = (0.0, 0.0);
    for i in 0..FRAMES {
        if let Some(event) = event(i) {
            state.handle(&event);
        }
        let (b, t) = frame(&mut state, &mut app)?;
        built += b;
        total += t;
    }
    let allocations = support::allocations() - before;
    let per = f64::from(FRAMES);
    println!(
        "{name:<8} {:>8.1} us/frame ({:>7.1} us building), {:>7.1} allocations/frame",
        total / per * 1e6,
        built / per * 1e6,
        allocations as f64 / per
    );
    Ok(())
}

fn moved(x: f64, y: f64) -> WindowEvent {
    WindowEvent::MouseMove {
        x,
        y,
        buttons: MouseButtons::default(),
        modifiers: Modifiers::default(),
        time: Default::default(),
        pointer: PointerKind::Mouse,
    }
}

fn main() -> AureaResult<()> {
    run("idle", |_| None)?;
    run("hover", |i| {
        let i = f64::from(i % 200);
        Some(moved(20.0 + i * 4.0, 20.0 + (i * 3.3) % 700.0))
    })?;
    run("scroll", |i| {
        Some(if i == 0 {
            moved(1000.0, 400.0)
        } else {
            WindowEvent::Scroll(ScrollEvent::wheel(0.0, -1.0, 16.0, Modifiers::default()))
        })
    })?;
    run("var", |i| {
        Some(if i == 0 {
            moved(1000.0, 400.0)
        } else {
            WindowEvent::Scroll(ScrollEvent::wheel(0.0, -1.0, 16.0, Modifiers::default()))
        })
    })?;
    Ok(())
}
