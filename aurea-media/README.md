# aurea-media

Reads the packets of MP4, WebM and WAV files, for a decoder such as `aurea-video` or `aurea-audio`. H.264, VP8, VP9, AAC, Opus and plain samples.

```rust
use aurea_media::{Track, webm::Reader};

let mut reader = Reader::new(file, Track::Sound)?;
let mut packet = Vec::new();
while let Some(time) = reader.next_packet(&mut packet)? {
    decode(time, &packet);
}
```

A reader follows one track, so open two for picture and sound. `Source` reads a file in parts. `no_std` with `alloc`.

## License

Apache-2.0
