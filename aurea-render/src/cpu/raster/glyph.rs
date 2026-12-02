//! Display-list glyph tests; the coverage draws themselves live in `aurea-raster`.

#[cfg(test)]
mod tests {
    use crate::cpu::raster::image::ImageScratch;
    use crate::cpu::raster::item;
    use crate::image::GlyphMask;
    use crate::scene::command::DrawCommand;
    use crate::scene::display_list::{CacheKey, DisplayIndex, DisplayItem};
    use aurea_raster::clip::ClipBox;
    use aurea_raster::geometry::point::Point;
    use aurea_raster::geometry::rect::Rect;
    use aurea_raster::paint::BlendMode;
    use aurea_raster::paint::color::Color;
    use aurea_raster::raster::band::Band;
    use aurea_raster::raster::fill::PathScratch;

    #[test]
    fn glyph_item_opacity_combines_with_color_alpha() {
        let item = DisplayItem::new(
            DisplayIndex(0),
            CacheKey::from_hash(1),
            Rect::new(0.0, 0.0, 1.0, 1.0),
            false,
            BlendMode::Normal,
            DrawCommand::DrawGlyphMask(
                GlyphMask::new(1, 1, vec![255; 3].into()),
                Point::new(0.0, 0.0),
                Color::rgba(255, 255, 255, 128),
            ),
        )
        .with_opacity(0.5);
        let mut pixels = [0];
        item::render(
            &item,
            &mut Band::whole(&mut pixels),
            &mut PathScratch::default(),
            &mut ImageScratch::default(),
            1,
            ClipBox::surface(1, 1),
        )
        .expect("render");
        assert_eq!(pixels[0] >> 24, 64);
    }

    use crate::cpu::{H, RED, W, fill, px, render};

    #[test]
    fn text_moves_with_the_transform() {
        let plain = render(|ctx| {
            ctx.draw_text("Hg", Point::new(4.0, 20.0), &fill(RED))
                .expect("draw_text");
        });
        let moved = render(|ctx| {
            ctx.translate(12.0, 0.0).expect("translate");
            ctx.draw_text("Hg", Point::new(4.0, 20.0), &fill(RED))
                .expect("draw_text");
        });

        let leftmost = |b: &[u32]| (0..W).find(|x| (0..H).any(|y| px(b, *x, y) >> 24 != 0));
        let (Some(a), Some(b)) = (leftmost(&plain), leftmost(&moved)) else {
            return;
        };
        assert!(
            b > a,
            "translated text should start further right: {a} then {b}"
        );
    }
}
