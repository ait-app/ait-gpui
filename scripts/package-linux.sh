#!/bin/sh
# Produce a relocatable desktop archive for native builds or a prebuilt ELF.
set -eu
cd "$(dirname "$0")/.."
target=${CARGO_TARGET_DIR:-target}
version=$(awk -F '"' '/^version = "/ { print $2; exit }' Cargo.toml)
if [ "$#" -eq 0 ]; then
    if [ "$(uname -s)" != Linux ]; then
        echo "Supply a Linux ait-gpui executable or run this on Linux." >&2
        exit 1
    fi
    cargo build --locked --release --target-dir "$target"
    binary="$target/release/ait-gpui"
elif [ "$#" -eq 1 ]; then
    binary=$1
else
    echo "Usage: $0 [path/to/linux/ait-gpui]" >&2
    exit 1
fi

linux_arch() {
    case "$(LC_ALL=C file -Lb "$1")" in
        *"ELF 64-bit"*"executable"*"x86-64"*) echo x86_64 ;;
        *"ELF 64-bit"*"executable"*"aarch64"*) echo aarch64 ;;
        *) echo "Expected an x86-64 or arm64 Linux ELF executable at $1" >&2; return 1 ;;
    esac
}

arch=$(linux_arch "$binary")
name="ait-gpui-$version-linux-$arch"
if [ -z "${AITD_BIN:-}" ]; then
    name="$name-client"
elif [ "$(linux_arch "$AITD_BIN")" != "$arch" ]; then
    echo "AITD_BIN must match the Linux client architecture." >&2
    exit 1
fi
output="$target/release/bundle"
mkdir -p "$output"
stage=$(mktemp -d "$output/.linux.XXXXXXXX")
trap 'rm -rf -- "$stage"' EXIT
app="$stage/$name"
icon="$app/share/icons/hicolor/1024x1024/apps"
licenses="$app/share/licenses/ait-gpui"
mkdir -p "$app/bin" "$icon" "$licenses" "$app/share/applications"
install -m 755 "$binary" "$app/bin/ait-gpui"
install -m 644 assets/dev.ait.gpui.desktop "$app/share/applications/"
install -m 644 assets/icon.png "$icon/dev.ait.gpui.png"
install -m 644 LICENSE assets/LICENSE-LUCIDE assets/LICENSE-STIX "$licenses/"
if [ -n "${AITD_BIN:-}" ]; then
    install -m 755 "$AITD_BIN" "$app/bin/aitd"
fi

# Do not publish the builder's user or group name. Only replace an existing
# package after the complete new archive has been written.
case "$(tar --version)" in
    *bsdtar*) set -- --uid=0 --gid=0 --uname=root --gname=root ;;
    *) set -- --owner=0 --group=0 --numeric-owner ;;
esac
COPYFILE_DISABLE=1 tar --format=ustar "$@" -czf "$stage/$name.tar.gz" -C "$stage" "$name"
mv "$stage/$name.tar.gz" "$output/$name.tar.gz"
echo "$output/$name.tar.gz"
