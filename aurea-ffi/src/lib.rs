//! Rust <-> native ABI declarations for Aurea, and the build of its native layer: Win32 on Windows,
//! AppKit on macOS, GTK3 on Linux, UIKit on iOS and the NDK on Android.
//! Apps use `aurea`, not this crate.
//!
//! Handles are opaque pointers from the platform layer. Most `ng_platform_create_*` calls return
//! one the caller owns, and the doc of each call says how it is freed. `ng_platform_create_submenu`
//! is the exception: the parent menu owns its result.
//!
//! # Safety
//!
//! Every function here is `unsafe` to call. Pass only handles the platform layer gave you and that
//! are still alive, and pointers valid for the length the doc names. Memory returned by the
//! platform is freed with the matching `free` call, not by Rust's allocator.

#[cfg(all(any(target_os = "ios", target_os = "android"), not(feature = "mobile")))]
compile_error!(
    "Aurea's iOS and Android hosts are experimental: enable the `mobile` feature to build them"
);

mod codes;
mod declarations;

pub use codes::*;
pub use declarations::*;

#[cfg(test)]
mod tests {
    use std::fs::read_to_string;

    /// The quoted paths of the `let {name}: &[&str] = &[ ... ];` list in build.rs.
    fn listed(build: &str, name: &str) -> Vec<String> {
        let from = build
            .find(&format!("let {name}:"))
            .expect("list in build.rs");
        let list = &build[from..from + build[from..].find("];").expect("list end")];
        list.split('"')
            .skip(1)
            .step_by(2)
            .map(String::from)
            .collect()
    }

    // iOS builds no platform_dispatch.c, so every call it gives the others needs its own definition
    #[test]
    fn every_platform_call_is_defined_for_ios() {
        let root = env!("CARGO_MANIFEST_DIR");
        let build = read_to_string(format!("{root}/build.rs")).expect("build.rs");
        let sources: String = ["common_c", "ios_sources"]
            .iter()
            .flat_map(|name| listed(&build, name))
            .map(|path| read_to_string(format!("{root}/{path}")).expect("ios source"))
            .collect();
        let api = read_to_string(format!("{root}/native/common/platform_api.h")).expect("api");
        let missing: Vec<&str> = api
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .filter(|word| word.starts_with("ng_platform_"))
            .filter(|name| {
                !sources.lines().any(|line| {
                    let line = line.trim_end();
                    line.contains(&format!(" {name}("))
                        && (line.ends_with('{') || line.ends_with("{}"))
                })
            })
            .collect();
        assert!(missing.is_empty(), "no iOS definition: {missing:?}");
    }
}
