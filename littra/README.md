# littra

Unicode text algorithms: line breaks (UAX #14), right to left text (UAX #9), grapheme clusters and emoji. `no_std` with `alloc`. Written for [Aurea](https://docs.rs/aurea).

```rust
use littra::line::{Break, breaks};

let found: Vec<_> = breaks("one two").collect();
assert_eq!(found, [(4, Break::Allowed), (7, Break::Mandatory)]);
```

## License

Apache-2.0
