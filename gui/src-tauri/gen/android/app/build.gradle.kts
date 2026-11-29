import java.util.Properties
import org.jetbrains.kotlin.gradle.dsl.JvmTarget

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("rust")
}

val tauriProperties = Properties().apply {
    val propFile = file("tauri.properties")
    if (propFile.exists()) {
        propFile.inputStream().use { load(it) }
    }
}

// Release signing (docs/releases.md): the .jks and its passwords come from the environment, never from the repo, a
// file or a command line. Without HEALTH_ANDROID_KEYSTORE a release build is left unsigned.
val releaseKeystore: String? = System.getenv("HEALTH_ANDROID_KEYSTORE")

android {
    compileSdk = 37
    signingConfigs {
        if (releaseKeystore != null) {
            create("release") {
                fun need(name: String) = System.getenv(name) ?: error("$name is not set (docs/releases.md)")
                storeFile = file(releaseKeystore)
                storePassword = need("HEALTH_ANDROID_KEYSTORE_PASSWORD")
                keyAlias = need("HEALTH_ANDROID_KEY_ALIAS")
                // a .jks made by keytool has one password for the store and the key unless set apart
                keyPassword = System.getenv("HEALTH_ANDROID_KEY_PASSWORD") ?: storePassword
            }
        }
    }
    namespace = "com.zuchiangmai.health"
    defaultConfig {
        manifestPlaceholders["usesCleartextTraffic"] = "false"
        applicationId = "com.zuchiangmai.health"
        minSdk = 31
        targetSdk = 37
        versionCode = tauriProperties.getProperty("tauri.android.versionCode", "1").toInt()
        versionName = tauriProperties.getProperty("tauri.android.versionName", "1.0")
    }
    buildTypes {
        getByName("debug") {
            manifestPlaceholders["usesCleartextTraffic"] = "true"
            isDebuggable = true
            isJniDebuggable = true
            isMinifyEnabled = false
            packaging {
                jniLibs.keepDebugSymbols.add("*/arm64-v8a/*.so")
                jniLibs.keepDebugSymbols.add("*/armeabi-v7a/*.so")
                jniLibs.keepDebugSymbols.add("*/x86/*.so")
                jniLibs.keepDebugSymbols.add("*/x86_64/*.so")
            }
        }
        getByName("release") {
            if (releaseKeystore != null) {
                signingConfig = signingConfigs.getByName("release")
            }
            // phones only: every Android 12+ phone (minSdk 31) is arm64; x86 is for emulators. Set here, not only by
            // `--target`, since Tauri leaves earlier builds' libraries in jniLibs and they would be packed too.
            ndk {
                abiFilters += listOf("arm64-v8a")
            }
            optimization {
               enable = true
            }
            proguardFiles(
                *fileTree(".") {
                  include("**/*.pro")
                  exclude("build/**")
                }.files.toTypedArray()
            )
        }
    }
    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_1_8
        targetCompatibility = JavaVersion.VERSION_1_8
    }
    buildFeatures {
        buildConfig = true
    }
}

kotlin {
    compilerOptions {
        jvmTarget = JvmTarget.JVM_1_8
    }
}

rust {
    rootDirRel = "../../../"
}

dependencies {
    implementation("androidx.webkit:webkit:1.14.0")
    implementation("androidx.appcompat:appcompat:1.7.1")
    implementation("androidx.activity:activity-ktx:1.10.1")
    implementation("com.google.android.material:material:1.12.0")
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    testImplementation("junit:junit:4.13.2")
    androidTestImplementation("androidx.test.ext:junit:1.1.4")
    androidTestImplementation("androidx.test.espresso:espresso-core:3.5.0")
}

apply(from = file("tauri.build.gradle.kts"))
