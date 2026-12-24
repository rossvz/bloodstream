#!/bin/sh
# Builds bloodstream and installs it to ~/.local/bin (or $PREFIX/bin).
set -eu

VERSION=0.0.22
cd "$(dirname "$0")"

case "$(uname -sm)" in
  "Linux x86_64" | "Linux aarch64" | "Darwin arm64") ;;
  *) echo "bloodstream: Blood has no compiler for $(uname -sm) (Apple Silicon or 64-bit Linux only)" >&2; exit 1 ;;
esac

PATH="$HOME/.blood/bin:$PATH"

for tool in clang curl git; do
  command -v "$tool" >/dev/null 2>&1 || {
    echo "bloodstream: missing $tool. Arch: sudo pacman -S --needed clang curl git alsa-lib pkgconf | macOS: xcode-select --install" >&2
    exit 1
  }
done

if ! command -v blood >/dev/null 2>&1; then
  echo "Installing the Blood $VERSION compiler into ~/.blood ..."
  tmp=$(mktemp)
  trap 'rm -f "$tmp"' EXIT
  curl -fsSL "https://raw.githubusercontent.com/anomalyco/blood/v$VERSION/tools/install/install.sh" -o "$tmp"
  sh "$tmp" --version "$VERSION"
fi

if [ "$(uname -s)" = Linux ] && [ ! -e /usr/include/alsa/asoundlib.h ]; then
  echo "bloodstream: missing the ALSA headers. Arch: sudo pacman -S --needed alsa-lib | Debian, Ubuntu: sudo apt install libasound2-dev" >&2
  exit 1
fi

# The player is written in Rust.
PATH="$PATH:$HOME/.cargo/bin"
if ! command -v cargo >/dev/null 2>&1; then
  echo "Installing the Rust compiler into ~/.cargo ..."
  rustup=$(mktemp)
  curl -fsSL https://sh.rustup.rs -o "$rustup"
  sh "$rustup" -y --profile minimal --no-modify-path
  rm -f "$rustup"
fi

echo "Building the player. The first time takes a minute or two ..."
(cd engine && cargo build --release --locked)
blood pkg fetch
blood build bloodstream.main --release -o bloodstream
dest="${PREFIX:-$HOME/.local}/bin"
mkdir -p "$dest"
install -m 755 bloodstream "$dest/bloodstream"
echo "Installed $dest/bloodstream"
case ":$PATH:" in
  *":$dest:"*) echo "Run: bloodstream login" ;;
  *) echo "Add $dest to your PATH, then run: bloodstream login" ;;
esac
