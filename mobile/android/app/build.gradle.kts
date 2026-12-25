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
        versionCode = 3
        versionName = "0.2.0"
        // arm64-v8a for devices; x86_64 so the CI emulator (M1 proof leg,
        // PR #12) can install/launch the same APK.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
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
