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

## License

Apache-2.0
