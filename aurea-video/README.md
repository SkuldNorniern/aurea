# aurea-video

Decodes VP8 in software, and reads WebM and MP4 files. Frames are YUV 4:2:0, `Frame::to_rgba` converts them.

```rust
use aurea_video::{vp8::Decoder, webm::Reader};

let mut reader = Reader::new(file)?;
let mut decoder = Decoder::new(1 << 24);
let mut packet = Vec::new();
while let Some(time) = reader.next_packet(&mut packet)? {
    if let Some(frame) = decoder.decode(&packet)? {
        show(time, frame);
    }
}
```

`mp4::Reader` gives H.264 packets, for a decoder of your own. `Source` reads a file in parts,
`Reader::seek` goes to a key frame. No sound. `no_std` with `alloc`.

## License

Apache-2.0
