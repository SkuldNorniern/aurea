//! Draws what is told over the picture of a video.

use crate::AureaResult;
use crate::media::Cue;
use crate::render::{Color, Rect};
use crate::ui::Align;
use crate::ui::frame::Ui;
use crate::ui::state::WidgetId;

/// How high letters are, and how far text stays from the edges, as shares of the picture.
const LETTERS: f32 = 0.045;
const EDGE: f32 = 0.05;
/// The smallest that people read well.
const SMALLEST: f32 = 12.0;
const LINE: f32 = 1.3;
const TEXT: Color = Color::rgb(255, 255, 255);
const BACK: Color = Color::rgba(0, 0, 0, 190);

/// Draws `cues` over a picture in `rect`: those with a place there, and the others at its bottom,
/// the first on top.
pub(super) fn paint<'c, Id: WidgetId>(
    ui: &mut Ui<'_, Id>,
    cues: impl Iterator<Item = &'c Cue>,
    rect: Rect,
) -> AureaResult<()> {
    let size = (rect.height * LETTERS).max(SMALLEST);
    let font = ui.theme.font(size);
    let line = size * LINE;
    let padding = size * 0.4;
    let room = rect.width * (1.0 - 2.0 * EDGE) - 2.0 * padding;
    if room <= 0.0 {
        return Ok(());
    }
    let (top, bottom) = (rect.y, rect.bottom() - rect.height * EDGE);
    let mut placed = Vec::new();
    let (mut high, mut low) = (top, 0.0);
    for cue in cues {
        #[allow(clippy::cast_precision_loss)]
        let height = ui.wrapped_lines(&cue.text, &font, room) as f32 * line;
        let y = match cue.top {
            Some(share) => {
                let y = (rect.y + rect.height * share)
                    .min(bottom - height)
                    .max(high);
                high = y + height;
                y
            }
            None => {
                low += height;
                // from the bottom, moved up by those that follow
                -low
            }
        };
        placed.push((cue, y, height));
    }
    for (cue, y, height) in placed {
        let y = match cue.top {
            Some(_) => y,
            None => bottom - low - y - height,
        };
        let width = ui.lines_width(&cue.text, &font).min(room);
        let middle = rect.x + rect.width / 2.0;
        let back = Rect::new(
            middle - width / 2.0 - padding,
            y,
            width + 2.0 * padding,
            height,
        );
        ui.fill(back, BACK)?;
        let at = Rect::new(middle - room / 2.0, y, room, height);
        ui.wrapped(&cue.text, at, &font, (TEXT, Align::Center), line)?;
    }
    Ok(())
}
