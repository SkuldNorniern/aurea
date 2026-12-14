# aurea-image

Decodes PNG, JPEG, GIF and WebP to straight RGBA8, and writes PNG.

`decode` reads a still image and `decode_into` reuses a buffer.
`decode_animation` reads every frame of a GIF, APNG or animated WebP, each with its delay, plus the loop count.
`sniff` tells the format from the first bytes.

Sizes are checked against `Limits` before any memory is reserved, so a file can't make it allocate more than the caller allows.
No external decoder crates. `no_std` with `alloc`.

```rust
use aurea_image::{Limits, decode_animation};

let bytes = std::fs::read("spinner.webp")?;
let animation = decode_animation(&bytes, &Limits::default())?;
for frame in &animation.frames {
    // frame.image is the whole canvas for this frame, frame.delay_ms how long it stays
}
```

Apps normally get images through `aurea::render`. This crate works alone too.

## License

Apache-2.0
