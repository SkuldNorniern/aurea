# aurea-video

Decodes VP8, VP9, AV1, H.264 and H.265 in software, and with the feature `zengpu` VP9, AV1 and H.264 on the GPU. `Decoder` picks who does it: the GPU it is given where that decodes the stream, software otherwise.

```rust
use aurea_media::{Track, webm::Reader};
use aurea_video::{Decoder, Picture};

let mut reader = Reader::new(file, Track::Video)?;
let mut decoder = Decoder::vp9(1 << 24);
let mut packet = Vec::new();
while let Some(time) = reader.next_packet(&mut packet)? {
    if let Some(Picture::Frame(frame)) = decoder.decode(&[&packet])? {
        show(time, frame);
    }
}
```

The modules have the software decoders alone. `av1::decode_still` decodes the picture of an AVIF file.

`aurea-media` reads the packets out of files. `no_std` with `alloc`.

## License

Apache-2.0
