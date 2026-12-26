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
        // Spike S3/S4: installs beside the user's zalor.
        applicationIdSuffix = ".spike"
        minSdk = 26
        // 36 needs a look at the large-screen rules first (orientation and size limits ignored).
        targetSdk = 35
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
