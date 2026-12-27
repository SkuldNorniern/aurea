# aurea-math

Float math from `core` alone. Results are the same with and without `std`, and on every target.

```rust
assert_eq!(aurea_math::sqrt(16.0), 4.0);
assert_eq!(aurea_math::hypot(3.0, 4.0), 5.0);
```

`f32` functions are at the root, `f64` ones in `double`.

## License

Apache-2.0
