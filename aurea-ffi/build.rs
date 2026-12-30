//! Compiles the native GUI sources and emits link flags for the target.
use cc::Build;
use pkg_config::Config as PkgConfig;
use std::env;
use std::fs::read_dir;
use std::path::{Path, PathBuf};
use std::process::{self, Command};

/// Whether the native sources are compiled for this target. docs.rs only documents, and its
/// machines have none of the platform SDKs. Apple's native layer needs Xcode; off a Mac only a
/// type-check can run, which needs no objects.
fn builds_native_layer(target: &str, host: &str) -> bool {
    if env::var_os("DOCS_RS").is_some() {
        return false;
    }
    if target.contains("apple") && !host.contains("apple") {
        println!(
            "cargo:warning=aurea-ffi: {target} built on {host}: native sources skipped, so this only type-checks"
        );
        return false;
    }
    true
}

fn main() {
    let manifest_dir =
        PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo"));
    let root = {
        let p = manifest_dir
            .canonicalize()
            .expect("manifest dir exists and is readable");
        // cl.exe rejects \\?\ extended-path prefix in -I flags on Windows.
        let s = p.to_string_lossy();
        PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s).to_string())
    };
    let native = root.join("native");
    let target = env::var("TARGET").expect("TARGET is set by cargo");
    let host = env::var("HOST").unwrap_or_default();
    if !builds_native_layer(&target, &host) {
        return;
    }
    let is_windows = target.contains("windows");
    let is_linux = target.contains("linux") && !target.contains("android");

    fn add_sources(build: &mut Build, root: &Path, sources: &[&str]) {
        for source in sources {
            if source_enabled(source) {
                build.file(root.join(source));
            }
        }
    }

    fn rerun_for(root: &Path, paths: &[&str]) {
        for path in paths {
            println!("cargo:rerun-if-changed={}", root.join(path).display());
        }
    }

    /// Watches a whole directory tree of native sources and headers.
    ///
    /// Listing only the `.c` files meant a header edit rebuilt nothing: a
    /// constant could be corrected and the stale object file kept, so the fix
    /// appeared not to work.
    fn rerun_for_tree(root: &Path, dir: &str) {
        let base = root.join(dir);
        println!("cargo:rerun-if-changed={}", base.display());
        let Ok(entries) = read_dir(&base) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                rerun_for_tree(&base, name);
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("c" | "h" | "m" | "mm")
            ) {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }

    let common_c: &[&str] = &[
        "native/common/platform.c",
        "native/common/shortcuts.c",
        "native/common/menu_table.c",
    ];

    let windows_c: &[&str] = &[
        "native/common/platform_dispatch.c",
        "native/platform/windows.c",
        "native/platform/windows/windows_ops.c",
        "native/platform/windows/utils.c",
        "native/platform/windows/window.c",
        "native/platform/windows/window_state.c",
        "native/platform/windows/chrome.c",
        "native/platform/windows/clipboard.c",
        "native/platform/windows/menu.c",
        "native/platform/windows/menu_font.c",
        "native/platform/windows/dialog.c",
        "native/platform/windows/print.c",
        "native/platform/windows/drop.c",
        "native/platform/windows/tray.c",
        "native/platform/windows/ime.c",
        "native/platform/windows/pen.c",
        "native/platform/windows/pen_off.c",
        "native/platform/windows/wintab.c",
        "native/platform/windows/text.c",
        "native/platform/windows/text_off.c",
        "native/platform/windows/raw.c",
        "native/platform/windows/raw_off.c",
        "native/platform/windows/touch.c",
        "native/platform/windows/touch_off.c",
        "native/platform/windows/ime_off.c",
        "native/platform/windows/gesture.c",
        "native/platform/windows/gesture_off.c",
        "native/platform/windows/drop_off.c",
        "native/platform/windows/menu_off.c",
        "native/platform/windows/occlusion.c",
        "native/platform/windows/monitor.c",
        "native/platform/windows/elements/common.c",
        "native/platform/windows/elements/fonts.c",
        "native/platform/windows/elements/accessible.c",
        "native/platform/windows/elements/box_layout.c",
        "native/platform/windows/elements/button.c",
        "native/platform/windows/elements/label.c",
        "native/platform/windows/elements/box.c",
        "native/platform/windows/elements/split_view.c",
        "native/platform/windows/elements/scroll_view.c",
        "native/platform/windows/elements/text_common.c",
        "native/platform/windows/elements/text_editor.c",
        "native/platform/windows/elements/text_view.c",
        "native/platform/windows/elements/canvas.c",
        "native/platform/windows/elements/slider.c",
        "native/platform/windows/elements/checkbox.c",
        "native/platform/windows/elements/spin_box.c",
        "native/platform/windows/elements/progress_bar.c",
        "native/platform/windows/elements/combo_box.c",
        "native/platform/windows/elements/tab_bar.c",
        "native/platform/windows/elements/sidebar_list.c",
        "native/platform/windows/elements/table.c",
        "native/platform/windows/elements/row_list.c",
        "native/platform/windows/elements/widgets_off.c",
    ];

    let windows_cpp: &[&str] = &["native/platform/windows/elements/image_view.cpp"];

    let ios_sources: &[&str] = &[
        "native/platform/ios.m",
        "native/platform/ios/ios.m",
        "native/platform/ios/main.m",
        "native/platform/ios/app_delegate.m",
        "native/platform/ios/view_controller.m",
        "native/platform/ios/window.m",
        "native/platform/ios/utils.m",
        "native/platform/ios/host.m",
        "native/platform/ios/drop.m",
        "native/platform/ios/drop_off.m",
        "native/platform/ios/touch.m",
        "native/platform/ios/touch_off.m",
        "native/platform/ios/pen.m",
        "native/platform/ios/pen_off.m",
        "native/platform/ios/text.m",
        "native/platform/ios/text_off.m",
        "native/platform/ios/ime.m",
        "native/platform/ios/ime_off.m",
        "native/platform/ios/tray.m",
        "native/platform/ios/accessibility.m",
        "native/platform/ios/embed.m",
        "native/platform/apple/gamepad.m",
        "native/platform/ios/documents.m",
        "native/platform/ios/sheets.m",
        "native/platform/ios/elements/button.m",
        "native/platform/ios/elements/label.m",
        "native/platform/ios/elements/box.m",
        "native/platform/ios/elements/canvas.m",
        "native/platform/ios/elements/image_view.m",
        "native/platform/ios/elements/slider.m",
        "native/platform/ios/elements/checkbox.m",
        "native/platform/ios/elements/progress_bar.m",
        "native/platform/ios/elements/combo_box.m",
        "native/platform/ios/elements/text.m",
        "native/platform/ios/elements/scroll_view.m",
        "native/platform/ios/elements/split_view.m",
        "native/platform/ios/elements/tab_bar.m",
        "native/platform/ios/elements/sidebar_list.m",
        "native/platform/ios/elements/table.m",
        "native/platform/ios/elements/row_list.m",
    ];

    let macos_sources: &[&str] = &[
        "native/common/platform_dispatch.c",
        "native/platform/macos.m",
        "native/platform/macos/macos_ops.m",
        "native/platform/macos/window.m",
        "native/platform/macos/chrome.m",
        "native/platform/macos/monitor.m",
        "native/platform/macos/pen.m",
        "native/platform/macos/pen_off.m",
        "native/platform/macos/raw.m",
        "native/platform/macos/raw_off.m",
        "native/platform/macos/gesture.m",
        "native/platform/macos/gesture_off.m",
        "native/platform/macos/drop.m",
        "native/platform/macos/drop_off.m",
        "native/platform/macos/text.m",
        "native/platform/macos/text_off.m",
        "native/platform/macos/ime.m",
        "native/platform/macos/ime_off.m",
        "native/platform/macos/keyboard.m",
        "native/platform/macos/clipboard.m",
        "native/platform/macos/menu.m",
        "native/platform/macos/menu_off.m",
        "native/platform/macos/tray.m",
        "native/platform/macos/dialog.m",
        "native/platform/macos/print.m",
        "native/common/print_cups.c",
        "native/platform/macos/utils.m",
        "native/platform/macos/elements/button.m",
        "native/platform/macos/elements/label.m",
        "native/platform/macos/elements/box.m",
        "native/platform/macos/elements/text_common.m",
        "native/platform/macos/elements/text_editor.m",
        "native/platform/macos/elements/text_view.m",
        "native/platform/macos/elements/canvas.m",
        "native/platform/macos/elements/image_view.m",
        "native/platform/macos/elements/slider.m",
        "native/platform/macos/elements/checkbox.m",
        "native/platform/macos/elements/spin_box.m",
        "native/platform/macos/elements/progress_bar.m",
        "native/platform/macos/elements/combo_box.m",
        "native/platform/macos/elements/tab_bar.m",
        "native/platform/macos/elements/sidebar_list.m",
        "native/platform/macos/elements/table.m",
        "native/platform/macos/elements/row_list.m",
        "native/platform/macos/elements/split_view.m",
        "native/platform/macos/elements/scroll_view.m",
        "native/platform/macos/swiftui_host.m",
        "native/platform/macos/elements/widgets_off.m",
        "native/platform/apple/gamepad.m",
    ];

    let linux_sources: &[&str] = &[
        "native/common/platform_dispatch.c",
        "native/platform/linux.c",
        "native/platform/linux/linux_ops.c",
        "native/platform/linux/utils.c",
        "native/platform/linux/window.c",
        "native/platform/linux/chrome.c",
        "native/platform/linux/monitor.c",
        "native/platform/linux/occlusion.c",
        "native/platform/linux/clipboard.c",
        "native/platform/linux/ime.c",
        "native/platform/linux/keyboard.c",
        "native/platform/linux/menu.c",
        "native/platform/linux/dialog.c",
        "native/platform/linux/print.c",
        "native/common/print_cups.c",
        "native/platform/linux/control.c",
        "native/platform/linux/pen.c",
        "native/platform/linux/pen_off.c",
        "native/platform/linux/touch.c",
        "native/platform/linux/touch_off.c",
        "native/platform/linux/raw.c",
        "native/platform/linux/raw_off.c",
        "native/platform/linux/drop.c",
        "native/platform/linux/drop_off.c",
        "native/platform/linux/gesture.c",
        "native/platform/linux/gesture_off.c",
        "native/platform/linux/text.c",
        "native/platform/linux/text_off.c",
        "native/platform/linux/ime_off.c",
        "native/platform/linux/menu_off.c",
        "native/platform/linux/tray.c",
        "native/platform/linux/tray_off.c",
        "native/platform/linux/elements/button.c",
        "native/platform/linux/elements/label.c",
        "native/platform/linux/elements/box.c",
        "native/platform/linux/elements/split_view.c",
        "native/platform/linux/elements/scroll_view.c",
        "native/platform/linux/elements/text_common.c",
        "native/platform/linux/elements/text_undo.c",
        "native/platform/linux/elements/text_editor.c",
        "native/platform/linux/elements/text_view.c",
        "native/platform/linux/elements/canvas.c",
        "native/platform/linux/elements/image_view.c",
        "native/platform/linux/elements/slider.c",
        "native/platform/linux/elements/checkbox.c",
        "native/platform/linux/elements/spin_box.c",
        "native/platform/linux/elements/progress_bar.c",
        "native/platform/linux/elements/combo_box.c",
        "native/platform/linux/elements/tab_bar.c",
        "native/platform/linux/elements/sidebar_list.c",
        "native/platform/linux/elements/table.c",
        "native/platform/linux/elements/row_list.c",
    ];

    let mut build = Build::new();
    build.include(&native).warnings(true);
    define_features(&mut build);

    // A function used without a declaration is an error, not a warning.
    //
    // C lets a missing declaration through as "returns int", which on a
    // 64-bit target truncates a returned pointer to 32 bits. Not a style
    // point: a menu label helper called without its header compiled cleanly
    // and then crashed the process.
    if build.get_compiler().is_like_msvc() {
        // C4013: 'f' undefined; assuming extern returning int.
        build.flag("/we4013");
    } else {
        build.flag("-Werror=implicit-function-declaration");
    }

    let is_ios = target.contains("apple-ios");
    let is_android = target.contains("android");

    let android_sources: &[&str] = &[
        "native/common/platform.c",
        "native/platform/android.c",
        "native/platform/android/android.c",
        "native/platform/android/window.c",
    ];

    if is_windows {
        add_sources(&mut build, &root, common_c);
        add_sources(&mut build, &root, windows_c);
        build
            .define("_WIN32", None)
            .define("_WIN32_WINNT", "0x0A00")
            .define("WINVER", "0x0A00");

        link_windows_libs();

        rerun_for(&root, common_c);
        rerun_for(&root, windows_c);
        rerun_for(&root, windows_cpp);
    }

    if is_ios {
        let simulator = target.ends_with("-sim") || target.starts_with("x86_64-apple-ios");
        link_ios(simulator);

        add_sources(&mut build, &root, common_c);
        add_sources(&mut build, &root, ios_sources);
        // Simulator objects carry their own platform; built with the device
        // flag they fail to link into a simulator app. `TARGET_OS_*` comes
        // from <TargetConditionals.h>, so it is not defined here.
        let min_version = if simulator {
            "-mios-simulator-version-min=13.0"
        } else {
            "-mios-version-min=13.0"
        };
        build
            .include(native.join("platform/ios"))
            .define("__APPLE__", None)
            .flag("-x")
            .flag("objective-c")
            .flag("-fmodules")
            .flag("-fobjc-arc")
            .flag(min_version)
            .flag("-Wno-error=unused-command-line-argument");

        rerun_for(&root, common_c);
        rerun_for(&root, ios_sources);
    } else if target.contains("apple-darwin") {
        link_macos_frameworks();

        add_sources(&mut build, &root, common_c);
        add_sources(&mut build, &root, macos_sources);
        // same floor rustc links for, else cc takes the SDK version and the
        // availability errors below never fire
        println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
        let min = env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "11.0".into());
        build
            .flag(format!("-mmacosx-version-min={min}"))
            .define("__APPLE__", None)
            .flag("-x")
            .flag("objective-c")
            .flag("-fmodules")
            .flag("-fobjc-arc")
            .flag("-Werror=unguarded-availability")
            .flag("-Werror=unguarded-availability-new")
            .flag("-Wno-error=unused-command-line-argument");

        rerun_for(&root, common_c);
        rerun_for(&root, macos_sources);
    }

    if is_linux {
        configure_linux_build(&mut build);
        add_sources(&mut build, &root, common_c);
        add_sources(&mut build, &root, linux_sources);
        rerun_for(&root, common_c);
        rerun_for(&root, linux_sources);
    }

    if is_android {
        add_sources(&mut build, &root, android_sources);
        build
            .include(native.join("platform/android"))
            .define("__ANDROID__", None)
            .flag("-std=c17");
        rerun_for(&root, android_sources);
    }

    build.compile("native_gui");

    // Without `widgets` no C++ source is left, and an empty archive cannot be made.
    if is_windows && windows_cpp.iter().any(|source| source_enabled(source)) {
        let mut cpp_build = Build::new();
        cpp_build
            .cpp(true)
            .include(&native)
            .define("_WIN32", None)
            .define("_WIN32_WINNT", "0x0A00")
            .define("WINVER", "0x0A00");
        gnu_cpp_flags(&mut cpp_build, &target);
        define_features(&mut cpp_build);
        add_sources(&mut cpp_build, &root, windows_cpp);
        cpp_build.compile("native_gui_cpp");
    }

    let common_headers: &[&str] = &[
        "native/common/types.h",
        "native/common/errors.h",
        "native/common/input.h",
        "native/common/platform_api.h",
        "native/common/platform_ops.h",
        "native/common/rust_callbacks.h",
    ];

    let windows_headers: &[&str] = &[
        "native/platform/windows.h",
        "native/platform/windows/utils.h",
        "native/platform/windows/window.h",
        "native/platform/windows/menu.h",
        "native/platform/windows/menu_font.h",
        "native/platform/windows/elements.h",
    ];

    let macos_headers: &[&str] = &[
        "native/platform/macos.h",
        "native/platform/macos/window.h",
        "native/platform/macos/menu.h",
        "native/platform/macos/utils.h",
        "native/platform/macos/tray.h",
        "native/platform/macos/elements.h",
    ];

    let linux_headers: &[&str] = &[
        "native/platform/linux.h",
        "native/platform/linux/utils.h",
        "native/platform/linux/window.h",
        "native/platform/linux/menu.h",
        "native/platform/linux/elements.h",
    ];

    // Every native source and header, not a hand-kept list. A missing entry
    // is invisible until an edit to that file quietly changes nothing:
    // `elements/common.h` was absent, so correcting a constant in it kept the
    // stale object and the fix looked like it had failed.
    rerun_for_tree(&root, "native");
    let _ = (
        common_headers,
        windows_headers,
        macos_headers,
        linux_headers,
    );
}

/// GNU builds of the C++ file: nothing in it throws or uses RTTI, and without these flags GCC links
/// libstdc++, a DLL the program would then need beside it.
fn gnu_cpp_flags(build: &mut Build, target: &str) {
    if target.contains("windows-gnu") {
        build
            .flag_if_supported("-fno-exceptions")
            .flag_if_supported("-fno-rtti")
            .cpp_link_stdlib(None);
    }
}

/// Windows system libraries. Only `ime` needs imm32 and only `dialog` needs comdlg32; OLE serves
/// dialogs and accessibility too.
fn link_windows_libs() {
    for lib in [
        "user32", "gdi32", "shell32", "gdiplus", "ole32", "oleacc", "oleaut32", "uuid", "advapi32",
        "uxtheme", "msimg32",
    ] {
        println!("cargo:rustc-link-lib={lib}");
    }
    if feature_on("CARGO_FEATURE_IME") {
        println!("cargo:rustc-link-lib=imm32");
    }
    if feature_on("CARGO_FEATURE_DIALOG") || feature_on("CARGO_FEATURE_PRINT") {
        println!("cargo:rustc-link-lib=comdlg32");
    }
    if feature_on("CARGO_FEATURE_PRINT") {
        println!("cargo:rustc-link-lib=winspool");
    }
}

/// Whether the cargo feature env var `name` is set, i.e. the feature is on.
/// `@available` in the Objective-C compiles to `__isPlatformVersionAtLeast`, which lives in
/// clang's runtime. rustc doesn't link that runtime, and LTO drops Rust's own copy, so a release
/// build fails to link without it. `-bundle` hands the archive to the final link, which takes
/// only what is used.
fn link_clang_runtime(name: &str) {
    let Ok(out) = Command::new("xcrun")
        .args(["clang", "--print-resource-dir"])
        .output()
    else {
        return;
    };
    if !out.status.success() {
        return;
    }
    let dir = Path::new(String::from_utf8_lossy(&out.stdout).trim()).join("lib/darwin");
    if dir.join(format!("lib{name}.a")).is_file() {
        println!("cargo:rustc-link-search=native={}", dir.display());
        println!("cargo:rustc-link-lib=static:-bundle={name}");
    }
}

/// The frameworks the macOS host links, GameController only with pads.
fn link_macos_frameworks() {
    for framework in [
        "Cocoa",
        "Carbon",
        "CoreVideo",
        "IOSurface",
        "QuartzCore",
        "UserNotifications",
        "ImageIO",
        "CoreServices",
        "CoreText",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    if feature_on("CARGO_FEATURE_GAMEPAD") {
        println!("cargo:rustc-link-lib=framework=GameController");
    }
    link_clang_runtime("clang_rt.osx");
}

/// What the iOS host links: UIKit, Foundation and clang's runtime for the device or simulator.
fn link_ios(simulator: bool) {
    println!("cargo:rustc-link-lib=framework=UIKit");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-link-lib=framework=MobileCoreServices");
    link_clang_runtime(if simulator {
        "clang_rt.iossim"
    } else {
        "clang_rt.ios"
    });
}

fn feature_on(name: &str) -> bool {
    env::var_os(name).is_some()
}

/// Feature gating, one scheme for every platform:
///
/// - A feature's own sources (`pen.c`, `wintab.c`, ...) build only while the feature is on, and
///   carry its code, including any window-message handler it needs.
/// - A `*_off.c` stub next to them builds only while the feature is off. It defines the same entry
///   points as no-ops (or the "not handled" answer), so shared code calls them unconditionally.
///   The stub is mapped in `off_stub_feature`.
/// - Shared sources and headers have no `NG_INPUT_*`/`NG_FEATURE_*` test. The ops tables are the
///   exception: they keep their `#ifdef` around entries.
///
/// Each feature that is on becomes a macro for every native compile: `NG_INPUT_*` for the input
/// parts, `NG_FEATURE_*` for the rest. Only the ops tables and the Apple sources still test them.
fn define_features(build: &mut Build) {
    let features = [
        ("CARGO_FEATURE_TEXT_INPUT", "NG_INPUT_TEXT"),
        ("CARGO_FEATURE_IME", "NG_INPUT_IME"),
        ("CARGO_FEATURE_RAW_MOUSE", "NG_INPUT_RAW_MOUSE"),
        ("CARGO_FEATURE_PEN", "NG_INPUT_PEN"),
        ("CARGO_FEATURE_TOUCH", "NG_INPUT_TOUCH"),
        ("CARGO_FEATURE_GESTURES", "NG_INPUT_GESTURES"),
        ("CARGO_FEATURE_DROP_FILES", "NG_INPUT_DROP_FILES"),
        ("CARGO_FEATURE_CLIPBOARD", "NG_FEATURE_CLIPBOARD"),
        ("CARGO_FEATURE_FILES", "NG_FEATURE_FILES"),
        ("CARGO_FEATURE_MENU", "NG_FEATURE_MENU"),
        ("CARGO_FEATURE_TRAY", "NG_FEATURE_TRAY"),
        ("CARGO_FEATURE_DIALOG", "NG_FEATURE_DIALOG"),
        ("CARGO_FEATURE_EMBED", "NG_FEATURE_EMBED"),
        ("CARGO_FEATURE_WIDGETS", "NG_FEATURE_WIDGETS"),
    ];
    for (name, define) in features {
        if feature_on(name) {
            build.define(define, None);
        }
    }
}

/// A source dedicated to one feature is compiled only while that feature is on.
fn source_enabled(source: &str) -> bool {
    if let Some(feature) = off_stub_feature(source) {
        return !feature_on(feature);
    }
    if widget_source(source) {
        return feature_on("CARGO_FEATURE_WIDGETS");
    }
    let feature = match source {
        "native/platform/windows/pen.c" | "native/platform/windows/wintab.c" => "CARGO_FEATURE_PEN",
        "native/platform/windows/text.c" => "CARGO_FEATURE_TEXT_INPUT",
        "native/platform/windows/raw.c" => "CARGO_FEATURE_RAW_MOUSE",
        "native/platform/windows/touch.c" => "CARGO_FEATURE_TOUCH",
        "native/platform/windows/ime.c"
        | "native/platform/linux/ime.c"
        | "native/platform/macos/ime.m"
        | "native/platform/ios/ime.m" => "CARGO_FEATURE_IME",
        "native/platform/windows/gesture.c" => "CARGO_FEATURE_GESTURES",
        "native/platform/windows/drop.c"
        | "native/platform/linux/drop.c"
        | "native/platform/macos/drop.m"
        | "native/platform/ios/drop.m" => "CARGO_FEATURE_DROP_FILES",
        "native/platform/linux/pen.c"
        | "native/platform/macos/pen.m"
        | "native/platform/ios/pen.m" => "CARGO_FEATURE_PEN",
        "native/platform/linux/touch.c" | "native/platform/ios/touch.m" => "CARGO_FEATURE_TOUCH",
        "native/platform/linux/raw.c" | "native/platform/macos/raw.m" => "CARGO_FEATURE_RAW_MOUSE",
        "native/platform/linux/gesture.c" | "native/platform/macos/gesture.m" => {
            "CARGO_FEATURE_GESTURES"
        }
        "native/platform/linux/text.c"
        | "native/platform/macos/text.m"
        | "native/platform/ios/text.m" => "CARGO_FEATURE_TEXT_INPUT",
        "native/platform/windows/clipboard.c"
        | "native/platform/linux/clipboard.c"
        | "native/platform/macos/clipboard.m" => "CARGO_FEATURE_CLIPBOARD",
        "native/platform/windows/menu.c"
        | "native/platform/linux/menu.c"
        | "native/platform/macos/menu.m"
        | "native/common/menu_table.c" => "CARGO_FEATURE_MENU",
        "native/platform/windows/tray.c"
        | "native/platform/linux/tray.c"
        | "native/platform/macos/tray.m"
        | "native/platform/ios/tray.m" => "CARGO_FEATURE_TRAY",
        "native/platform/ios/accessibility.m" => "CARGO_FEATURE_ACCESSIBILITY",
        "native/platform/windows/dialog.c"
        | "native/platform/linux/dialog.c"
        | "native/platform/macos/dialog.m" => "CARGO_FEATURE_DIALOG",
        "native/platform/windows/print.c"
        | "native/platform/linux/print.c"
        | "native/platform/macos/print.m"
        | "native/common/print_cups.c" => "CARGO_FEATURE_PRINT",
        "native/platform/macos/swiftui_host.m" | "native/platform/ios/embed.m" => {
            "CARGO_FEATURE_EMBED"
        }
        "native/platform/apple/gamepad.m" => "CARGO_FEATURE_GAMEPAD",
        _ => return true,
    };
    feature_on(feature)
}

/// The `*_off.c` stub compiled while `feature` is off, by source path.
fn off_stub_feature(source: &str) -> Option<&'static str> {
    Some(match source {
        "native/platform/windows/pen_off.c" => "CARGO_FEATURE_PEN",
        "native/platform/windows/text_off.c" => "CARGO_FEATURE_TEXT_INPUT",
        "native/platform/windows/raw_off.c" => "CARGO_FEATURE_RAW_MOUSE",
        "native/platform/windows/touch_off.c" => "CARGO_FEATURE_TOUCH",
        "native/platform/windows/ime_off.c" => "CARGO_FEATURE_IME",
        "native/platform/windows/gesture_off.c" => "CARGO_FEATURE_GESTURES",
        "native/platform/windows/drop_off.c" => "CARGO_FEATURE_DROP_FILES",
        "native/platform/windows/menu_off.c" => "CARGO_FEATURE_MENU",
        "native/platform/windows/elements/widgets_off.c"
        | "native/platform/macos/elements/widgets_off.m" => "CARGO_FEATURE_WIDGETS",
        "native/platform/linux/pen_off.c"
        | "native/platform/macos/pen_off.m"
        | "native/platform/ios/pen_off.m" => "CARGO_FEATURE_PEN",
        "native/platform/linux/touch_off.c" | "native/platform/ios/touch_off.m" => {
            "CARGO_FEATURE_TOUCH"
        }
        "native/platform/linux/raw_off.c" | "native/platform/macos/raw_off.m" => {
            "CARGO_FEATURE_RAW_MOUSE"
        }
        "native/platform/linux/drop_off.c"
        | "native/platform/macos/drop_off.m"
        | "native/platform/ios/drop_off.m" => "CARGO_FEATURE_DROP_FILES",
        "native/platform/linux/gesture_off.c" | "native/platform/macos/gesture_off.m" => {
            "CARGO_FEATURE_GESTURES"
        }
        "native/platform/linux/text_off.c"
        | "native/platform/macos/text_off.m"
        | "native/platform/ios/text_off.m" => "CARGO_FEATURE_TEXT_INPUT",
        "native/platform/linux/ime_off.c"
        | "native/platform/macos/ime_off.m"
        | "native/platform/ios/ime_off.m" => "CARGO_FEATURE_IME",
        "native/platform/linux/menu_off.c" | "native/platform/macos/menu_off.m" => {
            "CARGO_FEATURE_MENU"
        }
        "native/platform/linux/tray_off.c" => "CARGO_FEATURE_TRAY",
        _ => return None,
    })
}

/// A native control's source, which `widgets` gates. The layout, canvas and helpers the other
/// elements and the window share stay in every build.
fn widget_source(source: &str) -> bool {
    let Some((_, file)) = source.split_once("/elements/") else {
        return false;
    };
    let stem = file.split('.').next().unwrap_or(file);
    !matches!(
        stem,
        "accessible" | "box" | "box_layout" | "canvas" | "common" | "fonts"
    )
}

/// Adds the headers of the pkg-config package `name`, one that comes with GTK's. Exits the process
/// when it is missing.
fn include_gtk_part(build: &mut Build, name: &str) {
    match PkgConfig::new().probe(name) {
        Ok(library) => {
            for include in library.include_paths {
                build.include(include);
            }
        }
        Err(error) => {
            println!("cargo:warning={name} development files not found: {error}");
            println!("cargo:warning=They come with libgtk-3-dev (apt) and gtk3-devel (dnf).");
            process::exit(1);
        }
    }
}

/// Probes for GTK3 (and optionally X11-XCB) via pkg-config and configures
/// `build`'s include paths / defines accordingly. Exits the process with an
/// actionable message if pkg-config or GTK3 dev files are missing.
fn configure_linux_build(build: &mut Build) {
    if !Command::new("pkg-config")
        .arg("--version")
        .status()
        .is_ok_and(|status| status.success())
    {
        println!("cargo:warning=pkg-config not found. Please install pkg-config.");
        process::exit(1);
    }

    match PkgConfig::new().atleast_version("3.22").probe("gtk+-3.0") {
        Ok(gtk) => {
            for include in gtk.include_paths {
                build.include(include);
            }
            for (name, value) in gtk.defines {
                build.define(&name, value.as_deref());
            }
            build
                .define("GDK_VERSION_MIN_REQUIRED", "GDK_VERSION_3_22")
                .define("GDK_VERSION_MAX_ALLOWED", "GDK_VERSION_3_22")
                .define("GLIB_VERSION_MIN_REQUIRED", "GLIB_VERSION_2_56")
                .define("GLIB_VERSION_MAX_ALLOWED", "GLIB_VERSION_2_56")
                .flag("-Werror=deprecated-declarations");
        }
        Err(error) => {
            println!("cargo:warning=GTK3 development files not found: {}", error);
            println!("cargo:warning=On Ubuntu/Debian, install them with:");
            println!("cargo:warning=    sudo apt-get install libgtk-3-dev");
            println!("cargo:warning=On Fedora:");
            println!("cargo:warning=    sudo dnf install gtk3-devel");
            println!("cargo:warning=On Arch Linux:");
            println!("cargo:warning=    sudo pacman -S gtk3");
            process::exit(1);
        }
    }

    // Fontconfig and its part of Pango, which GTK draws with.
    include_gtk_part(build, "pangoft2");
    include_gtk_part(build, "fontconfig");
    include_gtk_part(build, "x11");
    if feature_on("CARGO_FEATURE_PRINT") {
        // GtkPrintUnixDialog's header lives in its own pkg-config package.
        include_gtk_part(build, "gtk+-unix-print-3.0");
    }

    if PkgConfig::new().probe("x11-xcb").is_ok() {
        build.define("AUREA_HAVE_X11_XCB", None);
    } else {
        println!("cargo:warning=X11-XCB development files not found; XCB GPU surfaces disabled");
    }
}
