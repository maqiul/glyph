#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:?version required}"
TARGET_TRIPLE="${2:-x86_64-unknown-linux-gnu}"
BINARY="${3:-$ROOT/target/$TARGET_TRIPLE/release/glyph-gpui}"
ARCH="$(dpkg --print-architecture)"
STAGE="${RUNNER_TEMP:-/tmp}/glyph-deb"
PKG="$STAGE/glyph_${VERSION}_${ARCH}"
rm -rf "$STAGE"
mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/usr/share/applications" "$PKG/usr/share/icons/hicolor/128x128/apps" "$PKG/usr/share/mime/packages"
install -m 755 "$BINARY" "$PKG/usr/bin/glyph-gpui"
install -m 644 "$ROOT/assets/icons/128x128.png" "$PKG/usr/share/icons/hicolor/128x128/apps/glyph.png"
cat > "$PKG/usr/share/applications/dev.glyph.reader.desktop" <<'DESKTOP'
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
cat > "$PKG/usr/share/mime/packages/glyph.xml" <<'MIME'
<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="text/markdown">
    <comment>Markdown document</comment>
    <glob pattern="*.md"/>
    <glob pattern="*.markdown"/>
    <glob pattern="*.mdown"/>
    <glob pattern="*.mkd"/>
    <glob pattern="*.mkdn"/>
  </mime-type>
  <mime-type type="text/x-markdown">
    <sub-class-of type="text/plain"/>
    <glob pattern="*.md"/>
    <glob pattern="*.markdown"/>
  </mime-type>
</mime-info>
MIME
cat > "$PKG/DEBIAN/control" <<CONTROL
Package: glyph
Version: $VERSION
Section: utils
Priority: optional
Architecture: $ARCH
Maintainer: Glyph Contributors
Description: Markdown reader and desktop toolbox
CONTROL
cat > "$PKG/DEBIAN/postinst" <<'POSTINST'
#!/bin/sh
set -e
update-mime-database /usr/share/mime
update-desktop-database /usr/share/applications || true
POSTINST
chmod 755 "$PKG/DEBIAN/postinst"
ARCHIVE="$ROOT/target/glyph_${VERSION}_${ARCH}.deb"
rm -f "$ARCHIVE"
dpkg-deb --build "$PKG" "$ARCHIVE"
(cd "$(dirname "$ARCHIVE")" && sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256")
printf '%s\n' "$ARCHIVE"
printf '%s\n' "$ARCHIVE.sha256"
