# Mobile

## With the aurea command

```bash
cargo install aurea-cli
aurea new my-app          # an app with its Android and iOS projects
cd my-app
aurea run                 # on this computer, restarted on every change
aurea run --android       # on a device, or the first emulator, booted if none runs
aurea run --ios           # on an iPhone or iPad simulator, on a Mac
```

On Android and iOS, `run` builds a debug app for one device, installs it and shows its log, then repeats on file changes. `--release` builds optimized, `--device` picks a device or simulator.

## Samples

| | Project | App code |
| --- | --- | --- |
| Android | [`android/`](android/) (Gradle) | [`examples/android_demo.rs`](../examples/android_demo.rs) |
| iOS and iPadOS | [`ios/`](ios/) (Xcode) | [`examples/ios_demo.rs`](../examples/ios_demo.rs) |

## Android

Needs the Android SDK with the NDK version `app/build.gradle.kts` pins, and the Rust targets `aarch64-linux-android` and `x86_64-linux-android`.

```bash
cd mobile/android
./gradlew installDebug                    # CPU drawing
./gradlew installDebug -Paurea.gpu=true   # GPU through ZenGPU's Vulkan, the CPU if it cannot start
```

Set up an app of your own:

```kotlin
import groovy.json.JsonSlurper

// ...pluginManagement, dependencyResolutionManagement, rootProject.name...
include(":app")

val aureaCargo = JsonSlurper().parseText(
    providers.exec {
        commandLine("cargo", "metadata", "--format-version", "1", "--manifest-path", file("../../Cargo.toml").path)
    }.standardOutput.asText.get(),
) as Map<*, *>
val aurea = (aureaCargo["packages"] as List<*>).map { it as Map<*, *> }.first { it["name"] == "aurea" }
include(":aurea")
project(":aurea").projectDir = File(aurea["manifest_path"] as String).parentFile.resolve("mobile/android/aurea")
```

```kotlin
extra["aurea.manifest"] = rootProject.file("../../Cargo.toml")
apply(from = project(":aurea").file("aurea-identity.gradle"))

extra["aurea.cargo.manifest"] = rootProject.file("../../Cargo.toml")
extra["aurea.cargo.lib"] = "android_demo"
extra["aurea.cargo.features"] = if (findProperty("aurea.gpu") == "true") "mobile,zengpu" else "mobile"
extra["aurea.cargo.abis"] = listOf("arm64-v8a", "x86_64")
extra["aurea.cargo.profile"] = "release"
apply(from = project(":aurea").file("aurea-cargo.gradle"))
```

`aurea.cargo.abis` defaults to `arm64-v8a`; `aurea-cargo.gradle` knows `arm64-v8a` and `x86_64`. The app's identity comes from `[package.metadata.aurea]` in its Cargo.toml: `name`, `id`, `version` (`"auto"` or a string) and optional `build`.

## iOS and iPadOS

Needs Xcode and the Rust target for where it runs: `aarch64-apple-ios` for devices, `aarch64-apple-ios-sim` for the Apple silicon simulator (`x86_64-apple-ios` on Intel).

Open `mobile/ios/AureaSmoke.xcodeproj`, pick your team under Signing & Capabilities, and run. A free personal team works on your own devices; its apps last seven days, and the first launch needs Settings → General → VPN & Device Management → Trust. From the command line:

```bash
cd mobile/ios
xcodebuild -scheme AureaSmoke -destination 'platform=iOS,name=<device>' \
    -allowProvisioningUpdates DEVELOPMENT_TEAM=<team id> build
```

`AUREA_FEATURES=zengpu` draws on the GPU. If `com.aurea.smoke` is taken for your team, pass another with `PRODUCT_BUNDLE_IDENTIFIER=`.

Own app: the scripts in `mobile/ios/aurea` are what the sample's [`build-rust.sh`](ios/build-rust.sh) runs.
