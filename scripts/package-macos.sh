#!/bin/sh
# Package the current Cargo target. Pass AITD_BIN to include an existing daemon.
set -eu
cd "$(dirname "$0")/.."
if [ "$(uname -s)" != Darwin ]; then
    echo "Packaging requires macOS and Xcode command line tools." >&2
    exit 1
fi

target=${CARGO_TARGET_DIR:-target}
version=$(awk -F '"' '/^version = "/ { print $2; exit }' Cargo.toml)
cargo build --locked --release --target-dir "$target"
architectures=$(lipo -archs "$target/release/ait-gpui")
case "$architectures" in
    arm64|x86_64) arch=$architectures ;;
    "x86_64 arm64"|"arm64 x86_64") arch=universal ;;
    *) echo "Unsupported architecture: $architectures" >&2; exit 1 ;;
esac
archive="Ait-GPUI-$version-macos-$arch"
if [ -z "${AITD_BIN:-}" ]; then
    archive="$archive-client"
else
    for cpu in $architectures; do
        if [ ! -x "$AITD_BIN" ] || ! lipo "$AITD_BIN" -verify_arch "$cpu"; then
            echo "AITD_BIN must point to a macOS daemon for $cpu." >&2
            exit 1
        fi
    done
fi
output="$target/release/bundle/osx"
installed="$output/Ait GPUI.app"
mkdir -p "$output"

if [ -e "$installed" ] || [ -L "$installed" ]; then
    if [ -L "$installed" ] || [ ! -f "$installed/Contents/Info.plist" ] ||
       [ "$(plutil -extract CFBundleIdentifier raw "$installed/Contents/Info.plist")" != dev.ait.gpui ]; then
        echo "An unrelated bundle already occupies $installed" >&2
        exit 1
    fi
fi

# Stage from scratch so previous helpers and stray files cannot enter the ZIP.
stage=$(mktemp -d "$output/.macos.XXXXXXXX")
cleanup_stage() {
    if [ -d "$stage/previous" ] && [ ! -e "$installed" ]; then
        mv "$stage/previous" "$installed" || return 1
    fi
    rm -rf -- "$stage"
}
trap cleanup_stage EXIT
app="$stage/Ait GPUI.app"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$target/release/ait-gpui" "$contents/MacOS/ait-gpui"
install -m 644 assets/icon.icns assets/LICENSE-LUCIDE assets/LICENSE-STIX LICENSE "$contents/Resources/"
if [ -n "${AITD_BIN:-}" ]; then
    mkdir -p "$contents/Helpers"
    install -m 755 "$AITD_BIN" "$contents/Helpers/aitd"
    codesign --force --sign - "$contents/Helpers/aitd"
fi
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Ait GPUI</string>
    <key>CFBundleDisplayName</key><string>Ait GPUI</string>
    <key>CFBundleIdentifier</key><string>dev.ait.gpui</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>dev.ait.gpui.agent</string>
            <key>CFBundleURLSchemes</key><array><string>ait-gpui</string></array>
        </dict>
    </array>
    <key>CFBundleDocumentTypes</key>
    <array>
        <dict>
            <key>CFBundleTypeName</key><string>Project folder</string>
            <key>CFBundleTypeRole</key><string>Editor</string>
            <key>LSHandlerRank</key><string>Alternate</string>
            <key>LSItemContentTypes</key><array><string>public.folder</string></array>
        </dict>
    </array>
    <key>CFBundleExecutable</key><string>ait-gpui</string>
    <key>CFBundleIconFile</key><string>icon.icns</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSMicrophoneUsageDescription</key><string>When you start dictation or a voice conversation, Ait sends microphone audio to the selected host for speech processing.</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSHumanReadableCopyright</key><string>Copyright © 2026 Necokeine</string>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
ditto -c -k --norsrc --keepParent "$app" "$stage/$archive.zip"
if [ -d "$installed" ]; then
    mv "$installed" "$stage/previous"
fi
mv "$app" "$installed"
mv "$stage/$archive.zip" "$target/release/bundle/$archive.zip"
echo "$target/release/bundle/$archive.zip"
echo "$installed"
