# mantissa

Float math from `core` alone. Results are the same with and without `std`, and on every target.

```rust
assert_eq!(mantissa::sqrt(16.0), 4.0);
assert_eq!(mantissa::hypot(3.0, 4.0), 5.0);
```

`f32` functions are at the root, `f64` ones in `double`.

- `f32`: over 859 million inputs each, every one-argument function is within 1 ulp of the `f64` result rounded to `f32`, and differs from it less than once in a million.
- `f64`: most functions are within 4 ulp of `std`, `powf` within 2. Each function's docs give its bound.
- Loops over a slice of `f32` vectorize for `exp`, `ln`, `tanh`, `atan` and a few others. A single `exp` or `ln` call is slower than glibc's.

Written for [Aurea](https://docs.rs/aurea).

## License

Apache-2.0
