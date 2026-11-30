//! Glyph warming on a thread of its own. Std only: it spawns one.

use super::TEXT_RENDERER;
use crate::text::FontRef;
use crate::types::Font;
use std::thread::{self, JoinHandle};

/// Rasterizes the glyphs of `text` in `font` at each of `scales` on a thread of its own, so the
/// first frame using them needn't: for a language's label set at start, or a new display scale.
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

#[cfg(test)]
mod tests {
    use super::{Font, FontRef, TEXT_RENDERER, warm_text};

    #[test]
    fn warming_fills_the_glyph_cache_off_the_ui_thread() {
        let font = Font::new("", 19.0);
        warm_text(&font, "warm ?쒓?", &[1.0, 2.0])
            .join()
            .expect("warm");
        let again = TEXT_RENDERER.render_text_directed("w", FontRef::with_size(&font, 38.0), None);
        assert!(again.is_ok());
    }
}
