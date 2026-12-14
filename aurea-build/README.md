# aurea-build

Reads an [Aurea](https://docs.rs/aurea) app's identity from its `Cargo.toml`: name, bundle id, icon, file types.

```toml
[package.metadata.aurea]
name = "My App"
id = "dev.example.myapp"
icon = "brand/myapp"
version = "auto"

[build-dependencies]
aurea-build = "0.1"
```

Call `aurea_build::identity()` from `build.rs`. Missing keys fall back to the package.

## License

Apache-2.0
