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
        // Only test builds have a server so far.
        buildConfigField("String", "SERVER_URL", "\"\"")
        // What the links in invitations begin with.
        buildConfigField("String", "INVITE_URL", "\"https://clearito.eu\"")
        buildConfigField("boolean", "TEST_NUMBERS_ONLY", "false")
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
            buildConfigField("String", "SERVER_URL", "\"http://127.0.0.1:8080\"")
            buildConfigField("String", "INVITE_URL", "\"http://127.0.0.1:8080\"")
            // The emulator has real contacts, and nobody has asked them.
            buildConfigField("boolean", "TEST_NUMBERS_ONLY", "true")
        }
        // A second device on the same emulator.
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

    buildFeatures {
        compose = true
        buildConfig = true
    }
}

dependencies {
    implementation(libs.androidx.core.ktx)
    implementation(libs.androidx.activity.compose)
    implementation(libs.androidx.lifecycle.runtime.compose)
    implementation(libs.androidx.work.runtime)

    // Reads and draws QR codes, without the services of Google.
    implementation(libs.androidx.camera.camera2)
    implementation(libs.androidx.camera.lifecycle)
    implementation(libs.androidx.camera.view)
    implementation(libs.zxing)

    implementation(platform(libs.compose.bom))
    implementation(libs.compose.ui)
    implementation(libs.compose.material3)
    // UniFFI calls the Rust core through JNA.
    implementation(libs.jna) { artifact { type = "aar" } }

    testImplementation(libs.junit)
}
