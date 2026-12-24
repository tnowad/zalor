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
        // 35, not 36: the edge-to-edge opt-out in the theme stops working at 36.
        targetSdk = 35
        versionCode = 1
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
