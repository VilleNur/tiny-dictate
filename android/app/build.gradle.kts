import java.io.File
import java.util.Properties

plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.plugin.compose")
}

fun expandTilde(path: String): String =
    if (path.startsWith("~/")) System.getProperty("user.home") + path.substring(1) else path

val signingOverride = System.getenv("TINY_DICTATE_SIGNING")?.trim()?.takeIf { it.isNotEmpty() }
val externalKeystorePropertiesFile =
    File(System.getProperty("user.home"), ".config/tiny-dictate-signing/keystore.properties")
val repoKeystorePropertiesFile = rootProject.file("keystore.properties")

val keystorePropertiesFile: File? = when {
    signingOverride != null -> {
        val candidate = File(expandTilde(signingOverride)).let {
            if (it.isAbsolute) it else rootProject.file(it.path)
        }
        if (candidate.isFile) {
            candidate
        } else {
            logger.warn("TINY_DICTATE_SIGNING file not found; keeping release build unsigned.")
            null
        }
    }
    externalKeystorePropertiesFile.isFile -> externalKeystorePropertiesFile
    repoKeystorePropertiesFile.isFile -> repoKeystorePropertiesFile
    else -> null
}

val keystoreProperties = Properties()
if (keystorePropertiesFile != null) {
    keystorePropertiesFile.inputStream().use { keystoreProperties.load(it) }
}

fun releaseSigningValue(propName: String, envName: String): String? =
    keystoreProperties.getProperty(propName)?.trim()?.takeIf { it.isNotEmpty() }
        ?: System.getenv(envName)?.trim()?.takeIf { it.isNotEmpty() }

val releaseStoreFilePath = releaseSigningValue("storeFile", "TINY_DICTATE_KEYSTORE_FILE")
val releaseStorePassword = releaseSigningValue("storePassword", "TINY_DICTATE_KEYSTORE_PASSWORD")
val releaseKeyAlias = releaseSigningValue("keyAlias", "TINY_DICTATE_KEY_ALIAS")
val releaseKeyPassword = releaseSigningValue("keyPassword", "TINY_DICTATE_KEY_PASSWORD")

val releaseSigningInputs = listOf(
    releaseStoreFilePath,
    releaseStorePassword,
    releaseKeyAlias,
    releaseKeyPassword
)
val hasReleaseSigning = releaseSigningInputs.all { it != null }
if (releaseSigningInputs.any { it != null } && !hasReleaseSigning) {
    logger.warn("Incomplete Android release signing configuration; keeping release build unsigned.")
}

android {
    namespace = "com.tinydictate.meeting"
    compileSdk {
        version = release(37) {
            minorApiLevel = 2
        }
    }

    defaultConfig {
        applicationId = "com.tinydictate.meeting"
        minSdk = 26
        targetSdk = 37
        versionCode = 2
        versionName = "0.2.1"

        ndk {
            abiFilters += listOf("arm64-v8a")
        }
    }

    if (hasReleaseSigning) {
        val rawStorePath = expandTilde(releaseStoreFilePath!!)
        val resolvedStoreFile = File(rawStorePath).let { f ->
            when {
                f.isAbsolute -> f
                keystorePropertiesFile != null &&
                    keystoreProperties.getProperty("storeFile")?.trim()?.isNotEmpty() == true ->
                    File(keystorePropertiesFile.parentFile, f.path)
                else -> rootProject.file(f.path)
            }
        }
        signingConfigs {
            create("release") {
                storeFile = resolvedStoreFile
                storePassword = releaseStorePassword
                keyAlias = releaseKeyAlias
                keyPassword = releaseKeyPassword
            }
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = false
            if (hasReleaseSigning) {
                signingConfig = signingConfigs.getByName("release")
            }
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro"
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    buildFeatures {
        compose = true
    }

    packaging {
        resources {
            excludes += "/META-INF/{AL2.0,LGPL2.1}"
        }
    }
}

dependencies {
    val composeBom = platform("androidx.compose:compose-bom:2026.12.00")
    implementation(composeBom)
    implementation("androidx.core:core-ktx:1.19.0")
    implementation("androidx.activity:activity-compose:1.13.1")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.10.0")
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")
}

tasks.named("preBuild").configure {
    doFirst {
        val licencesFile = file("src/main/assets/licences.txt")
        if (!licencesFile.isFile || licencesFile.length() == 0L) {
            throw GradleException(
                "Missing generated third-party licences asset: ${licencesFile.absolutePath}. Run ./android/build-apk.sh to generate it."
            )
        }
    }
}
