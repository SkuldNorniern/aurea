//! Glyph warming on a thread of its own. Std only: it spawns one.

use super::TEXT_RENDERER;
use crate::text::FontRef;
use crate::types::Font;
use std::thread::{self, JoinHandle};

/// Rasterizes each character of `text` in `font` on a new thread, so the first frame that draws
/// them does not have to. `scales` are multiples of the font size, one pass each: `[1.0, 2.0]`
/// warms the size and its 2x. For a label set known at start, or a new display scale. Join the
/// handle to wait for it.
pub fn warm_text(font: &Font, text: &str, scales: &[f32]) -> JoinHandle<()> {
    let (font, text, scales) = (font.clone(), text.to_string(), scales.to_vec());
    thread::spawn(move || {
        let mut one = String::new();
        for scale in scales {
            let sized = FontRef::with_size(&font, font.size * scale);
            for ch in text.chars() {
                one.clear();
                one.push(ch);
                if let Err(error) = TEXT_RENDERER.render_text_directed(&one, sized, None) {
                    log::debug!("warming {ch:?}: {error}");
                }
            }
        }
    })
}
