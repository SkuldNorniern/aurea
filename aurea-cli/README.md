# aurea-cli

The `aurea` command, for [Aurea](https://docs.rs/aurea) apps.

```bash
cargo install aurea-cli
aurea new my-app
aurea run            # restarts on code changes
aurea run --android  # or --ios, from a Mac
```

`aurea new` makes an app for the desktop, Android and iOS, with its Gradle and Xcode projects. A build that fails leaves the running app alone.

## License

Apache-2.0
