#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="${1:?version required}"
BINARY="${2:-$ROOT/target/release/glyph-gpui}"
STAGE="${RUNNER_TEMP:-/tmp}/glyph-package"
APP="$STAGE/Glyph.app"
rm -rf "$STAGE"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BINARY" "$APP/Contents/MacOS/glyph-gpui"
cp "$BINARY" "$STAGE/glyph-gpui"
cp "$ROOT/assets/icons/icon.icns" "$APP/Contents/Resources/glyph.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Glyph</string>
  <key>CFBundleDisplayName</key><string>Glyph</string>
  <key>CFBundleIdentifier</key><string>dev.glyph.reader</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>glyph-gpui</string>
  <key>CFBundleIconFile</key><string>glyph.icns</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>UTExportedTypeDeclarations</key>
  <array>
    <dict>
      <key>UTTypeIdentifier</key><string>net.daringfireball.markdown</string>
      <key>UTTypeDescription</key><string>Markdown Document</string>
      <key>UTTypeConformsTo</key><array><string>public.plain-text</string></array>
      <key>UTTypeTagSpecification</key>
      <dict>
        <key>public.filename-extension</key><array><string>md</string><string>markdown</string><string>mdown</string><string>mkd</string><string>mkdn</string></array>
        <key>public.mime-type</key><string>text/markdown</string>
      </dict>
    </dict>
  </array>
  <key>CFBundleDocumentTypes</key>
  <array>
    <dict>
      <key>CFBundleTypeName</key><string>Markdown Document</string>
      <key>CFBundleTypeRole</key><string>Viewer</string>
      <key>LSItemContentTypes</key><array><string>net.daringfireball.markdown</string></array>
    </dict>
  </array>
</dict>
</plist>
PLIST
if [ -n "${APPLE_CERTIFICATE_BASE64:-}" ]; then
  KEYCHAIN="${RUNNER_TEMP:-/tmp}/glyph-signing.keychain-db"
  CERT="${RUNNER_TEMP:-/tmp}/glyph-certificate.p12"
  printf '%s' "$APPLE_CERTIFICATE_BASE64" | base64 --decode > "$CERT"
  security create-keychain -p "$APPLE_CERTIFICATE_PASSWORD" "$KEYCHAIN"
  security set-keychain-settings -lut 21600 "$KEYCHAIN"
  security unlock-keychain -p "$APPLE_CERTIFICATE_PASSWORD" "$KEYCHAIN"
  security import "$CERT" -k "$KEYCHAIN" -P "$APPLE_CERTIFICATE_PASSWORD" -T /usr/bin/codesign
  security list-keychain -d user -s "$KEYCHAIN"
  codesign --force --deep --options runtime --sign "Developer ID Application: ${APPLE_TEAM_NAME:-Glyph Contributors}" "$APP"
else
  codesign --force --deep --sign - "$APP"
fi
ARCHIVE="$ROOT/target/glyph-v$VERSION-universal-apple-darwin.zip"
rm -f "$ARCHIVE"
(cd "$STAGE" && zip -qry "$ARCHIVE" Glyph.app glyph-gpui)
(cd "$(dirname "$ARCHIVE")" && sha256sum "$(basename "$ARCHIVE")" > "$(basename "$ARCHIVE").sha256")
DMG="$ROOT/target/glyph-v$VERSION-universal-apple-darwin.dmg"
DMG_STAGE="${RUNNER_TEMP:-/tmp}/glyph-dmg"
rm -rf "$DMG_STAGE"
mkdir -p "$DMG_STAGE"
cp -R "$APP" "$DMG_STAGE/Glyph.app"
ln -s /Applications "$DMG_STAGE/Applications"
rm -f "$DMG"
hdiutil create -volname "Glyph" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG"
(cd "$(dirname "$DMG")" && sha256sum "$(basename "$DMG")" > "$(basename "$DMG").sha256")
if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_APP_SPECIFIC_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
  xcrun notarytool submit "$DMG" --apple-id "$APPLE_ID" --password "$APPLE_APP_SPECIFIC_PASSWORD" --team-id "$APPLE_TEAM_ID" --wait
  xcrun stapler staple "$DMG"
fi
printf '%s\n' "$ARCHIVE"
printf '%s\n' "$ARCHIVE.sha256"
printf '%s\n' "$DMG"
printf '%s\n' "$DMG.sha256"
