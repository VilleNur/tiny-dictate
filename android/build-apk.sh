#!/usr/bin/env bash
set -euo pipefail

# Builds libtiny_dictate_android.so + libtd_jni.so (arm64-v8a) and packages the Android APK.
# Leaves installed SDK/NDK/JDK/rustup toolchains untouched (Cargo uses CARGO_HOME's cache).
#
# Usage:
#   ./android/build-apk.sh                 # Build debug APK
#   ./android/build-apk.sh --release       # Build release APK (signed if ~/.config/tiny-dictate-signing/keystore.properties, TINY_DICTATE_SIGNING, android/keystore.properties, or env vars are set)
#   ./android/build-apk.sh --push-models   # Copy desktop models/ to USB/ADB phone (debug builds only; uses run-as)

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ANDROID_DIR="$ROOT_DIR/android"

# Auto-detect local toolchain under $HOME/Android when not already set in the environment.
if [[ -z "${JAVA_HOME:-}" && -d "$HOME/Android/jdk" ]]; then
    export JAVA_HOME="$HOME/Android/jdk"
fi
export ANDROID_HOME="${ANDROID_HOME:-$HOME/Android/Sdk}"
if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    if [[ -d "$ANDROID_HOME/ndk/29.0.14206865" ]]; then
        export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/29.0.14206865"
    elif [[ -d "$ANDROID_HOME/ndk" ]]; then
        export ANDROID_NDK_HOME="$(ls -d "$ANDROID_HOME/ndk"/* | sort -V | tail -n 1)"
    fi
fi
if [[ -z "${RUSTUP_HOME:-}" && -d "$HOME/Android/rustup" ]]; then
    export RUSTUP_HOME="$HOME/Android/rustup"
fi
if [[ -z "${CARGO_HOME:-}" && -d "$HOME/Android/cargo" ]]; then
    export CARGO_HOME="$HOME/Android/cargo"
fi
export PATH="${CARGO_HOME:+$CARGO_HOME/bin:}${JAVA_HOME:+$JAVA_HOME/bin:}$PATH"

if [[ "${1:-}" == "--push-models" ]]; then
    ADB="$ANDROID_HOME/platform-tools/adb"
    if [[ ! -x "$ADB" ]]; then
        ADB="$(command -v adb)"
    fi
    if [[ ! -d "$ROOT_DIR/models" ]]; then
        echo "ERROR: Local models directory not found at $ROOT_DIR/models." >&2
        exit 1
    fi
    echo "[android] Pushing local models/ to device app storage via 'adb shell run-as com.tinydictate.meeting' (debug builds only)..."
    "$ADB" shell "mkdir -p /data/local/tmp/td-models"
    "$ADB" push "$ROOT_DIR/models/." /data/local/tmp/td-models/
    if ! "$ADB" shell "run-as com.tinydictate.meeting sh -c 'mkdir -p files/models && cp /data/local/tmp/td-models/* files/models/'"; then
        "$ADB" shell "rm -rf /data/local/tmp/td-models" || true
        echo "ERROR: 'run-as com.tinydictate.meeting' failed. Android only allows 'run-as' on debug builds." >&2
        echo "For release builds, download models inside the app (Live / Settings & Voices over Wi-Fi; SHA-256 verified)." >&2
        exit 1
    fi
    "$ADB" shell "rm -rf /data/local/tmp/td-models"
    echo "[android] Done! Restart the app to use your desktop models offline."
    exit 0
fi

if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "$ANDROID_NDK_HOME" ]]; then
    echo "ERROR: Android NDK not found. Set ANDROID_NDK_HOME or install an NDK under \$ANDROID_HOME/ndk." >&2
    exit 1
fi

TOOLCHAIN="$ANDROID_NDK_HOME/toolchains/llvm/prebuilt/linux-x86_64/bin"
LINKER="$TOOLCHAIN/aarch64-linux-android26-clang"
AR_BIN="$TOOLCHAIN/llvm-ar"
if [[ ! -x "$LINKER" ]]; then
    echo "ERROR: NDK clang linker not found at $LINKER" >&2
    exit 1
fi

echo "[android] Using JAVA_HOME=${JAVA_HOME:-<system>}"
echo "[android] Using ANDROID_HOME=$ANDROID_HOME"
echo "[android] Using ANDROID_NDK_HOME=$ANDROID_NDK_HOME"
echo "[android] Building Rust crate tiny-dictate-android for aarch64-linux-android..."

export CC_aarch64_linux_android="$LINKER"
export AR_aarch64_linux_android="$AR_BIN"
export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$LINKER"

# Strip build-machine paths from panic/debug strings in the compiled ARM64 library.
REMAP_FLAGS="--remap-path-prefix=$ROOT_DIR=/src --remap-path-prefix=$HOME=/build"
if [[ -n "${CARGO_HOME:-}" ]]; then
    REMAP_FLAGS="$REMAP_FLAGS --remap-path-prefix=$CARGO_HOME=/cargo"
fi
if [[ -n "${RUSTUP_HOME:-}" ]]; then
    REMAP_FLAGS="$REMAP_FLAGS --remap-path-prefix=$RUSTUP_HOME=/rustup"
fi
export RUSTFLAGS="${RUSTFLAGS:-} $REMAP_FLAGS"

cargo build \
    --manifest-path "$ROOT_DIR/Cargo.toml" \
    -p tiny-dictate-android \
    --target aarch64-linux-android \
    --release

JNILIBS_DIR="$ANDROID_DIR/app/src/main/jniLibs/arm64-v8a"
mkdir -p "$JNILIBS_DIR"
cp "$ROOT_DIR/target/aarch64-linux-android/release/libtiny_dictate_android.so" "$JNILIBS_DIR/"

echo "[android] Compiling JNI bridge (libtd_jni.so) with NDK clang..."
"$LINKER" \
    -shared -fPIC -O2 -Wall -Wextra -Werror \
    "-ffile-prefix-map=$ROOT_DIR=/src" \
    "-ffile-prefix-map=$HOME=/build" \
    -Wl,-soname,libtd_jni.so \
    -I"$ROOT_DIR/crates/tiny-dictate-android/include" \
    "$ANDROID_DIR/app/src/main/cpp/jni_bridge.c" \
    -L"$JNILIBS_DIR" \
    -ltiny_dictate_android -llog \
    -o "$JNILIBS_DIR/libtd_jni.so"

STRIP_BIN="$TOOLCHAIN/llvm-strip"
if [[ -x "$STRIP_BIN" ]]; then
    echo "[android] Stripping debug symbols from ARM64 native libraries..."
    "$STRIP_BIN" --strip-unneeded "$JNILIBS_DIR/libtiny_dictate_android.so" "$JNILIBS_DIR/libtd_jni.so"
fi

echo "[android] Staged native libraries in $JNILIBS_DIR"

echo "[android] Generating third-party licences asset..."
ASSETS_DIR="$ANDROID_DIR/app/src/main/assets"
mkdir -p "$ASSETS_DIR"
LICENCES_TMP="$ASSETS_DIR/licences.txt.tmp.$$"
TREE_TMP="$ASSETS_DIR/licences.tree.tmp.$$"
META_TMP="$ASSETS_DIR/licences.meta.tmp.$$"
rm -f "$LICENCES_TMP" "$TREE_TMP" "$META_TMP"
if ! cargo tree --locked --offline \
    --manifest-path "$ROOT_DIR/crates/tiny-dictate-android/Cargo.toml" \
    --target aarch64-linux-android \
    -e normal \
    --prefix none \
    --format "{p}" > "$TREE_TMP"; then
    rm -f "$LICENCES_TMP" "$TREE_TMP" "$META_TMP"
    echo "ERROR: Failed to resolve Android crate dependency tree." >&2
    exit 1
fi
if ! cargo metadata --locked --offline --format-version 1 --filter-platform aarch64-linux-android --manifest-path "$ROOT_DIR/Cargo.toml" > "$META_TMP" 2>/dev/null; then
    if ! cargo metadata --locked --format-version 1 --filter-platform aarch64-linux-android --manifest-path "$ROOT_DIR/Cargo.toml" > "$META_TMP"; then
        rm -f "$LICENCES_TMP" "$TREE_TMP" "$META_TMP"
        echo "ERROR: Failed to read Cargo metadata for licences asset." >&2
        exit 1
    fi
fi
if ! python3 "$ANDROID_DIR/licences.py" "$ROOT_DIR/THIRD_PARTY.md" "$TREE_TMP" < "$META_TMP" > "$LICENCES_TMP"; then
    rm -f "$LICENCES_TMP" "$TREE_TMP" "$META_TMP"
    echo "ERROR: Failed to generate third-party licences asset." >&2
    exit 1
fi
rm -f "$TREE_TMP" "$META_TMP"
if [[ ! -s "$LICENCES_TMP" ]]; then
    rm -f "$LICENCES_TMP"
    echo "ERROR: Generated third-party licences asset is empty." >&2
    exit 1
fi
mv "$LICENCES_TMP" "$ASSETS_DIR/licences.txt"

# Point Gradle at the SDK without modifying anything outside this repo.
echo "sdk.dir=$ANDROID_HOME" > "$ANDROID_DIR/local.properties"

GRADLE_TASK="assembleDebug"
IS_RELEASE=0
if [[ "${1:-}" == "--release" ]]; then
    GRADLE_TASK="assembleRelease"
    IS_RELEASE=1
    rm -f "$ANDROID_DIR/app/build/outputs/apk/release/"*.apk
fi

cd "$ANDROID_DIR"
if [[ ! -x "./gradlew" ]]; then
    echo "ERROR: $ANDROID_DIR/gradlew is missing." >&2
    exit 1
fi
./gradlew "$GRADLE_TASK"

if [[ "$IS_RELEASE" -eq 1 ]]; then
    RELEASE_DIR="$ANDROID_DIR/app/build/outputs/apk/release"
    APP_VERSION="$(sed -n 's/^[[:space:]]*versionName = "\(.*\)"/\1/p' "$ANDROID_DIR/app/build.gradle.kts" | head -n 1)"
    if [[ -z "$APP_VERSION" ]]; then
        echo "ERROR: Could not determine versionName from android/app/build.gradle.kts." >&2
        exit 1
    fi

    SIGNING_CONFIGURED=0
    if [[ -n "${TINY_DICTATE_SIGNING:-}" || -f "$HOME/.config/tiny-dictate-signing/keystore.properties" || -f "$ANDROID_DIR/keystore.properties" ]]; then
        SIGNING_CONFIGURED=1
    elif [[ -n "${TINY_DICTATE_KEYSTORE_FILE:-}" && -n "${TINY_DICTATE_KEYSTORE_PASSWORD:-}" && -n "${TINY_DICTATE_KEY_ALIAS:-}" && -n "${TINY_DICTATE_KEY_PASSWORD:-}" ]]; then
        SIGNING_CONFIGURED=1
    fi

    if [[ -f "$RELEASE_DIR/app-release.apk" ]]; then
        SIGNED_APK="$RELEASE_DIR/tiny-dictate-${APP_VERSION}.apk"
        cp "$RELEASE_DIR/app-release.apk" "$SIGNED_APK"

        APKSIGNER="$(ls -d "$ANDROID_HOME"/build-tools/*/apksigner 2>/dev/null | sort -V | tail -n 1 || true)"
        if [[ -z "$APKSIGNER" || ! -x "$APKSIGNER" ]]; then
            APKSIGNER="$(command -v apksigner || true)"
        fi
        if [[ -z "$APKSIGNER" || ! -x "$APKSIGNER" ]]; then
            echo "ERROR: apksigner not found under \$ANDROID_HOME/build-tools or PATH; cannot verify signed release APK." >&2
            exit 1
        fi

        if ! VERIFY_OUT="$("$APKSIGNER" verify --print-certs "$SIGNED_APK" 2>&1)"; then
            echo "ERROR: apksigner verification failed for $SIGNED_APK:" >&2
            echo "$VERIFY_OUT" >&2
            exit 1
        fi

        CERT_DN="$(printf '%s\n' "$VERIFY_OUT" | sed -n 's/.*certificate DN: //p' | head -n 1)"
        CERT_SHA256="$(printf '%s\n' "$VERIFY_OUT" | sed -n 's/.*certificate SHA-256 digest: //p' | head -n 1)"
        if [[ -z "$CERT_SHA256" ]]; then
            echo "ERROR: apksigner did not report a signing certificate SHA-256 for $SIGNED_APK." >&2
            exit 1
        fi

        echo "[android] Release APK is SIGNED and verified: $SIGNED_APK"
        echo "[android] Certificate DN: ${CERT_DN:-<unknown>}"
        echo "[android] Certificate SHA-256: $CERT_SHA256"
    elif [[ "$SIGNING_CONFIGURED" -eq 1 ]]; then
        echo "ERROR: Release signing is configured, but Gradle did not produce a signed app-release.apk." >&2
        exit 1
    elif [[ -f "$RELEASE_DIR/app-release-unsigned.apk" ]]; then
        echo "[android] Release APK is UNSIGNED: $RELEASE_DIR/app-release-unsigned.apk"
        echo "[android] Configure ~/.config/tiny-dictate-signing/keystore.properties (or TINY_DICTATE_SIGNING) to build a signed release APK."
    else
        echo "ERROR: No release APK found under $RELEASE_DIR/." >&2
        exit 1
    fi
else
    echo "[android] Debug APK ready: $ANDROID_DIR/app/build/outputs/apk/debug/app-debug.apk"
fi
