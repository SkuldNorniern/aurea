# aurea-audio

Decodes AAC (low complexity, up to 7.1) and Opus (mono and stereo) in software, to `f32` samples
from -1 to 1.

```rust
use aurea_audio::aac::Decoder;

let mut decoder = Decoder::new(&config)?;
let mut samples = Vec::new();
while let Some(packet) = next_packet() {
    decoder.decode(&packet, &mut samples)?;
    play(&samples, decoder.rate(), decoder.channels());
}
```

`opus::Decoder` works the same. It takes the number of channels, and always gives 48 kHz.

`aurea-media` reads the packets out of files. `no_std` with `alloc`.

## Playing

With the `play` feature, on Windows, macOS, iOS, Linux and Android:

```rust
use aurea_audio::play::{Sound, Stream};

let click = Sound::from_path("click.wav")?;
click.play();

let music = Sound::from_path("music.m4a")?.looping(true).volume(0.4).play();
music.pause();

let synth = Stream::new(48_000, 1)?;
synth.write(&samples);
```

Files are WAV, MP4 or M4A with AAC, and WebM with Opus. All that plays is mixed.

## License

Apache-2.0
