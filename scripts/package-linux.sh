#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:?version required}"
TARGET_TRIPLE="${2:-x86_64-unknown-linux-gnu}"
BINARY="${3:-$ROOT/target/$TARGET_TRIPLE/release/glyph-gpui}"
STAGE="${RUNNER_TEMP:-/tmp}/glyph-package/Glyph"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$BINARY" "$STAGE/glyph-gpui"
cp "$ROOT/assets/icons/128x128.png" "$STAGE/glyph.png"
cat > "$STAGE/dev.glyph.reader.desktop" <<'DESKTOP'
[Desktop Entry]
Name=Glyph
Comment=Markdown reader and desktop toolbox
Exec=glyph-gpui %f
Icon=glyph
Terminal=false
Type=Application
Categories=Utility;Development;
MimeType=text/markdown;text/x-markdown;
DESKTOP
ARCHIVE="$ROOT/target/glyph-v$VERSION-$TARGET_TRIPLE.tar.gz"
rm -f "$ARCHIVE"
tar -C "$STAGE" -czf "$ARCHIVE" glyph-gpui glyph.png dev.glyph.reader.desktop
(cd "$(dirname "$ARCHIVE")" && sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256")
printf '%s\n' "$ARCHIVE"
printf '%s\n' "$ARCHIVE.sha256"
