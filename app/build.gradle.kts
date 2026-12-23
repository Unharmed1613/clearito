plugins {
    alias(libs.plugins.android.application)
    alias(libs.plugins.kotlin.compose)
}

android {
    namespace = "eu.clearito.app"
    compileSdk {
        version = release(37) { minorApiLevel = 1 }
    }

    defaultConfig {
        applicationId = "eu.clearito.app"
        minSdk = 29
        targetSdk = 37
        versionCode = 1
        versionName = "0.1"
        manifestPlaceholders["appLabel"] = "@string/app_name"
        // The Rust core exists only for these.
        ndk { abiFilters += listOf("arm64-v8a", "x86_64") }
    }

    signingConfigs {
        getByName("debug") {
            storeFile = rootProject.file("keystore/debug.keystore")
            storePassword = "android"
            keyAlias = "androiddebugkey"
            keyPassword = "android"
        }
    }

    buildTypes {
        debug {
            signingConfig = signingConfigs.getByName("debug")
            // Own package id, so the debug build installs next to a store version.
            applicationIdSuffix = ".debug"
        }
        // A second participant on the same emulator. Only for stage 1.
        create("debug2") {
            initWith(getByName("debug"))
            applicationIdSuffix = ".debug2"
            manifestPlaceholders["appLabel"] = "dev clearito 2"
        }
    }

    sourceSets { named("debug2") { setRoot("src/debug") } }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures { compose = true }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)

    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    // UniFFI calls the Rust core through JNA.
    implementation(libs.jna) { artifact { type = "aar" } }
}
