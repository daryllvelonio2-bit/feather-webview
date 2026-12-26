plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
}

android {
    namespace = "org.feather.host"
    compileSdk = 36

    defaultConfig {
        applicationId = "org.feather.host"
        minSdk = 29
        targetSdk = 35
        versionCode = 4
        versionName = "0.2.1"
        // arm64-v8a only: physical Android devices (mobile-first,
        // ADR-006). Verification runs on the physical handset via
        // scrcpy virtual display; no emulator ABI is packaged.
        ndk { abiFilters += listOf("arm64-v8a") }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
    kotlinOptions {
        jvmTarget = "17"
    }

    // Native engine library: built by CI (cargo ndk) into jniLibs before
    // the Gradle assemble step; packaging fails loudly if it is absent.
    sourceSets {
        getByName("main") {
            jniLibs.srcDirs("src/main/jniLibs")
        }
    }
}

dependencies {
}
