# mantissa

Float math from `core` alone. Results are the same with and without `std`, and on every target.

```rust
assert_eq!(mantissa::sqrt(16.0), 4.0);
assert_eq!(mantissa::hypot(3.0, 4.0), 5.0);
```

`f32` functions are at the root, `f64` ones in `double`. Written for [Aurea](https://docs.rs/aurea).

## License

Apache-2.0
