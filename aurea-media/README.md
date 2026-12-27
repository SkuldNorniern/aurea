# aurea-media

Reads the packets of MP4, WebM, WAV, MP3, FLAC and Ogg files, for a decoder such as `aurea-video` or `aurea-audio`.

```rust
use aurea_media::{Track, webm::Reader};

let mut reader = Reader::new(file, Track::Sound)?;
let mut packet = Vec::new();
while let Some(time) = reader.next_packet(&mut packet)? {
    decode(time, &packet);
}
```

A reader of MP4 or WebM follows one track, so open two for picture and sound. `Tracks` lists the sound and subtitles of a file, and `Subtitles` reads them, or a WebVTT, SubRip or TTML file. `Source` reads a file in parts. `no_std` with `alloc`.

`stream::Buffer` takes fragmented MP4, WebM and MPEG-TS as they download, cut anywhere. With the `std` feature, `stream::MediaSource` shares such buffers with a player, and `Stream` loads HLS and DASH into one with the HTTP client of the app, with the sound and subtitles that are picked. Low latency works in HLS, and in DASH with a loader that gives bytes as they come (`Loader::load_into`, `Loader::another`). Streams encrypted as `cenc` or `cbcs`, or as WebM has it, play with keys from the app. Widevine, PlayReady and FairPlay do not work.

## License

Apache-2.0
