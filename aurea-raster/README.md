# aurea-raster

Shapes, colours, paints and blending for the [Aurea](https://docs.rs/aurea) CPU renderer. `no_std` with `alloc`.

```rust
use aurea_raster::geometry::rect::Rect;
use aurea_raster::paint::{Paint, color::Color};

let area = Rect::new(1.0, 1.0, 2.0, 2.0);
let paint = Paint::new().color(Color::rgb(255, 0, 0));
```

The code that fills pixels is for `aurea-render` and may change in any release. In an Aurea app the types are in `aurea::render`.

## License

Apache-2.0
