// The shell around libzalor_android.so, which ../../build-apk.sh builds into src/main/jniLibs.
plugins {
    id("com.android.application")
}

android {
    namespace = "io.github.tnowad.zalor"
    compileSdk = 36
    ndkVersion = "28.2.13676358"
    // No Kotlin sources (the two classes are Java): without this the Kotlin standard library is packed anyway.
    enableKotlin = false

    defaultConfig {
        applicationId = "io.github.tnowad.zalor"
        minSdk = 26
        // On screens of 600 dp and up, 36 ignores orientation and size limits: the manifest has
        // none (tests/manifest.rs). 37 adds a permission for the local network (compatibility.md).
        targetSdk = 36
        // From build-apk.sh: minutes since the epoch of the commit built, so it only goes up.
        versionCode = providers.gradleProperty("zalorVersionCode").getOrElse("1").toInt()
        versionName = providers.gradleProperty("zalorVersion").getOrElse("dev")
    }

    // The debug key signs the APK, but it is not debuggable: `adb run-as` on a debuggable build
    // reads the app's private files, the login session among them.
    buildTypes {
        getByName("debug") {
            isDebuggable = false
        }
    }
}

dependencies {
    // FileProvider (FileActions.java).
    implementation("androidx.core:core:1.13.1")
}
