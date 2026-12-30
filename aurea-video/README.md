# aurea-video

Decodes VP8, VP9 and AV1 in software. `vp8::Decoder` and `vp9::Decoder` give YUV 4:2:0 frames, `av1::Decoder` pictures in any layout and depth, `to_rgba` converts them. `av1::decode_still` decodes the picture of an AVIF file.

```rust
use aurea_media::{Track, webm::Reader};
use aurea_video::vp8::Decoder;

let mut reader = Reader::new(file, Track::Video)?;
let mut decoder = Decoder::new(1 << 24);
let mut packet = Vec::new();
while let Some(time) = reader.next_packet(&mut packet)? {
    if let Some(frame) = decoder.decode(&packet)? {
        show(time, frame);
    }
}
```

`aurea-media` reads the packets out of files. `no_std` with `alloc`.

## License

Apache-2.0
