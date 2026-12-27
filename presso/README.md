# presso

zlib and DEFLATE, both ways. `no_std` with `alloc`. Written for [Aurea](https://docs.rs/aurea).

```rust
use presso::zlib::{deflate, inflate};

let mut packed = Vec::new();
deflate(b"hello hello hello", &mut packed);

let mut text = Vec::new();
inflate(&packed, 17, &mut text)?;
assert_eq!(text, b"hello hello hello");
```

The size of the output is given to decode, and a stream of another size is an error.

## License

Apache-2.0
