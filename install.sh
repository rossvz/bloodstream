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
    echo "bloodstream: missing $tool. Arch: sudo pacman -S --needed clang curl git | macOS: xcode-select --install" >&2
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
