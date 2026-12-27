# aurea-font

Reads OpenType, TrueType and WOFF fonts from bytes: character maps, metrics and outlines.

```rust
use aurea_font::{Font, Pen};

fn trace(font: &Font, glyph: u16, pen: &mut impl Pen) {
    // 16 px per em
    let _ = font.draw(glyph, 16.0, pen);
}
```

It does not shape text. Without the `std` feature it is `no_std`, and `alloc` adds WOFF and variable TrueType outlines.

## License

Apache-2.0
