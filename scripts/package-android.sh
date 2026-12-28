#!/usr/bin/env bash
# Builds and signs the Android app for publishing and keeps the symbols that
# its crash reports need.
#
#   scripts/package-android.sh
#
# Builds and checks the release APK (verifyReleaseHygiene) from a clean
# checkout, signs it (asks for the key's password), then writes:
#   target/package-android/<version>/verso-<version>.apk, and COMMIT beside it
#   $VERSO_SYMBOLS_DIR/<versionCode>-<commit>-<start of the unsigned APK's SHA-256>/
#       the native libraries with symbols, R8's mapping.txt and that SHA-256
# The version is crates/verso-mobile's. scripts/release-android.sh publishes it.
#
# VERSO_ANDROID_KEY is the keystore, ~/.android-keys/verso-release.jks by
# default, with the key under the alias "verso". Every release must be signed
# with the same key: Android refuses an update signed with another.
#
# VERSO_SYMBOLS_DIR is ~/.local/share/verso/android-symbols by default: outside
# the checkout, so no clean or rebuild removes it. Nothing there is ever
# replaced. Back it up: without it, reports from that build can't be read.
# Read one with:
#   scripts/symbolicate-android.sh <report-dir> "$VERSO_SYMBOLS_DIR"
#
# It doesn't publish. Publish only an APK this script made.
set -euo pipefail

cd "$(dirname "$0")/.."

die() {
    echo "package-android.sh: $*" >&2
    exit 1
}
usage() {
    sed -n '2,/^set /p' scripts/package-android.sh | sed '$d' | sed 's/^# \{0,1\}//'
}

case "${1:-}" in
    "") ;;
    -h | --help) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
esac

[ -z "$(git status --porcelain --ignore-submodules=none)" ] ||
    die "the checkout has uncommitted changes, and the build is named after its commit"
KEY="${VERSO_ANDROID_KEY:-$HOME/.android-keys/verso-release.jks}"
[ -f "$KEY" ] || die "no signing key at $KEY"
TOOLS="$(printf '%s\n' "${ANDROID_HOME:-$HOME/Android/Sdk}"/build-tools/*/ | sort -V | tail -1)"
[ -x "$TOOLS/apksigner" ] || die "no Android build-tools (set ANDROID_HOME)"
NDK="$(sed -n 's/^ANDROID_NDK_VERSION=//p' mobile/toolchain.env)"
READELF="$(echo "${ANDROID_HOME:-$HOME/Android/Sdk}/ndk/$NDK"/toolchains/llvm/prebuilt/*/bin/llvm-readelf)"
[ -x "$READELF" ] || die "no NDK $NDK (set ANDROID_HOME)"
VERSION="$(cargo pkgid -p verso-mobile | sed 's/.*[#@]//')"
KEEP="${VERSO_SYMBOLS_DIR:-$HOME/.local/share/verso/android-symbols}"
BUILT=mobile/androidApp/build/outputs

# Explicit values, so that nothing in a gradle.properties changes a release.
mobile/gradlew -p mobile :androidApp:verifyReleaseHygiene -Pverso.rustProfile=mobile \
    -Pverso.abis=arm64-v8a,x86_64 -Pverso.minify=true -Pverso.checkApp=false

APK="$BUILT/apk/release/androidApp-release-unsigned.apk"
[ -f "$APK" ] || die "Gradle left no $APK"
CODE="$(sed -n 's/.*"versionCode": *\([0-9]*\).*/\1/p' "$BUILT/apk/release/output-metadata.json" | head -1)"
[ "${CODE:-0}" -gt 0 ] || die "the APK has no versionCode"
BUILD="$CODE-$(git rev-parse --short=12 HEAD)"
SYMBOLS="$BUILT/symbols/$BUILD/release"
[ -f "$SYMBOLS/mapping.txt" ] || die "Gradle left no symbols in $SYMBOLS"
SUM="$(sha256sum "$APK" | cut -d' ' -f1)"
TO="$KEEP/$BUILD-${SUM:0:12}"

mkdir -p "$KEEP"
TMP="$(mktemp -d "$KEEP/.new.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT
build_id() { "$READELF" --notes "$1" | sed -n 's/.*Build ID: //p'; }
for abi in arm64-v8a x86_64; do
    unzip -p "$APK" "lib/$abi/libverso_mobile.so" >"$TMP/packaged.so"
    id="$(build_id "$TMP/packaged.so")"
    [ -n "$id" ] && [ "$id" = "$(build_id "$SYMBOLS/$abi/libverso_mobile.so")" ] ||
        die "the symbols in $SYMBOLS/$abi aren't those of the APK"
done
rm "$TMP/packaged.so"

if [ ! -d "$TO" ]; then
    cp -R "$SYMBOLS/." "$TMP/"
    echo "$SUM  androidApp-release-unsigned.apk" >"$TMP/SHA256SUMS"
    chmod 755 "$TMP"
    mv -T "$TMP" "$TO"
fi

# Not in target/package/: an e-reader release may have the same version.
OUT="target/package-android/$VERSION"
SIGNED="$OUT/verso-$VERSION.apk"
rm -rf "$OUT" && mkdir -p "$OUT"
printf '\a' # the password prompt is next
echo "==> signing with $KEY"
"$TOOLS/apksigner" sign --ks "$KEY" --ks-key-alias verso --v4-signing-enabled false \
    --out "$OUT/signing.apk" "$APK" || die "signing failed"
"$TOOLS/apksigner" verify --print-certs "$OUT/signing.apk" | grep 'certificate SHA-256' ||
    die "the signed APK doesn't verify"
"$TOOLS/zipalign" -c -P 16 4 "$OUT/signing.apk" || die "the signed APK isn't aligned"
git rev-parse HEAD >"$OUT/COMMIT"
mv "$OUT/signing.apk" "$SIGNED"

echo "==> $SIGNED (versionCode $CODE)"
echo "==> symbols kept in $TO (back this up)"
