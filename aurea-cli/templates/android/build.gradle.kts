plugins {
    // AGP 9 compiles Kotlin itself; no separate Kotlin plugin.
    id("com.android.application") version "9.4.1" apply false
    id("com.android.library") version "9.4.1" apply false
}

// aurea's Android module lives in the aurea crate, read-only when it comes from crates.io and
// shared between apps: its build goes under this project's own.
project(":aurea") {
    layout.buildDirectory.set(rootProject.layout.buildDirectory.dir("aurea"))
}
