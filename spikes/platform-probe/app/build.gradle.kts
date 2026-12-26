// Throwaway spike app (SPIKE.md). Framework APIs only: no dependencies, no Rust, no zalor code.
plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.tnowad.zalor.probe"
    compileSdk = 36
    enableKotlin = false

    defaultConfig {
        applicationId = "io.github.tnowad.zalor.probe"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "phase0"
    }
}
