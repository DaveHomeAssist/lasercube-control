#!/usr/bin/env bash
# Package the native macOS app: Laser Live.app (tao + wry shell around the
# supervised engine), a DMG with an /Applications shortcut, and a CLI tarball.
#
# Usage:
#   scripts/package-macos.sh VERSION ENGINE_BIN SHELL_BIN OUTDIR ARTIFACT_NAME
#
#   VERSION        e.g. 1.6.0 or 0.0.0-abc1234 (goes into Info.plist)
#   ENGINE_BIN     target/release/lasercube-control
#   SHELL_BIN      shell/target/release/lasercube-shell
#   OUTDIR         e.g. dist
#   ARTIFACT_NAME  e.g. laser-live-macos-arm64
#
# Produces:
#   OUTDIR/dmg-stage/Laser Live.app
#   OUTDIR/ARTIFACT_NAME.dmg
#   OUTDIR/ARTIFACT_NAME.tar.gz   (folder ARTIFACT_NAME/ with both binaries + docs)
#
# Bundle layout:
#   Contents/MacOS/lasercube-shell    CFBundleExecutable (the window + tray shell)
#   Contents/MacOS/lasercube-control  the engine. The shell finds it next to
#                                     itself. It also keeps the documented
#                                     Terminal USB command working:
#     "/Applications/Laser Live.app/Contents/MacOS/lasercube-control" serve --allow-usb ...
#
# Signing (optional, default is unsigned / ad-hoc):
#   MACOS_SIGN_IDENTITY   e.g. "Developer ID Application: Name (TEAMID)". When
#                         set (non-empty), signs with that identity, hardened
#                         runtime (--options runtime), secure timestamp, and
#                         packaging/macos/entitlements.plist. The identity must
#                         already be in a keychain on the search list.
#   Notarization (only with MACOS_SIGN_IDENTITY), all three non-empty:
#   APPLE_NOTARY_APPLE_ID, APPLE_NOTARY_PASSWORD (app-specific password),
#   APPLE_NOTARY_TEAM_ID  -> xcrun notarytool submit --wait, then stapler staple
#                            on the DMG.
# Empty variables are treated as unset, so CI can pass missing secrets through.
set -euo pipefail

if [[ $# -ne 5 ]]; then
  echo "usage: $0 VERSION ENGINE_BIN SHELL_BIN OUTDIR ARTIFACT_NAME" >&2
  exit 2
fi

VERSION="$1"
ENGINE_BIN="$2"
SHELL_BIN="$3"
OUTDIR="$4"
ARTIFACT="$5"

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PLIST_TEMPLATE="$REPO_ROOT/packaging/macos/Info.plist.in"
ENTITLEMENTS="$REPO_ROOT/packaging/macos/entitlements.plist"

SIGN_IDENTITY="${MACOS_SIGN_IDENTITY:-}"
NOTARY_APPLE_ID="${APPLE_NOTARY_APPLE_ID:-}"
NOTARY_PASSWORD="${APPLE_NOTARY_PASSWORD:-}"
NOTARY_TEAM_ID="${APPLE_NOTARY_TEAM_ID:-}"

for f in "$ENGINE_BIN" "$SHELL_BIN" "$PLIST_TEMPLATE"; do
  if [[ ! -f "$f" ]]; then
    echo "ERROR: missing $f" >&2
    exit 1
  fi
done

# Sign one Mach-O or bundle. Ad-hoc unless MACOS_SIGN_IDENTITY is set.
sign_path() {
  local target="$1"
  if [[ -n "$SIGN_IDENTITY" ]]; then
    codesign --force --options runtime --timestamp \
      --entitlements "$ENTITLEMENTS" \
      --sign "$SIGN_IDENTITY" "$target"
  else
    codesign --force --sign - "$target"
  fi
}

copy_docs() {
  local dest="$1"
  cp "$REPO_ROOT/README.md" "$REPO_ROOT/STATUS.md" "$REPO_ROOT/THIRD-PARTY-NOTICES" "$dest/"
  cp -R "$REPO_ROOT/tools/walkthrough" "$dest/walkthrough"
}

mkdir -p "$OUTDIR"
OUTDIR="$(cd "$OUTDIR" && pwd)"
STAGE_DIR="$OUTDIR/dmg-stage"
APP="$STAGE_DIR/Laser Live.app"
DMG="$OUTDIR/$ARTIFACT.dmg"
TARBALL="$OUTDIR/$ARTIFACT.tar.gz"
TAR_STAGE="$OUTDIR/$ARTIFACT"

rm -rf "$STAGE_DIR" "$TAR_STAGE" "$DMG" "$TARBALL"

echo "== Building $APP (version $VERSION)"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$SHELL_BIN" "$APP/Contents/MacOS/lasercube-shell"
cp "$ENGINE_BIN" "$APP/Contents/MacOS/lasercube-control"
chmod +x "$APP/Contents/MacOS/lasercube-shell" "$APP/Contents/MacOS/lasercube-control"
copy_docs "$APP/Contents/Resources"
sed "s/@VERSION@/${VERSION//\//-}/g" "$PLIST_TEMPLATE" > "$APP/Contents/Info.plist"
printf 'APPL????' > "$APP/Contents/PkgInfo"
plutil -lint "$APP/Contents/Info.plist"

if [[ -n "$SIGN_IDENTITY" ]]; then
  echo "== Signing with identity (hardened runtime): $SIGN_IDENTITY"
  # Inside-out: the nested engine first, then the bundle (main executable).
  sign_path "$APP/Contents/MacOS/lasercube-control"
  sign_path "$APP"
else
  echo "== Ad-hoc signing (no MACOS_SIGN_IDENTITY)"
  codesign --force --deep --sign - "$APP"
fi
# Strict verify so a broken signature fails the build instead of shipping.
codesign --verify --deep --strict --verbose=2 "$APP"

echo "== Building $DMG"
ln -s /Applications "$STAGE_DIR/Applications"
hdiutil create \
  -volname "Laser Live" \
  -srcfolder "$STAGE_DIR" \
  -ov -format UDZO \
  "$DMG"

if [[ -n "$SIGN_IDENTITY" ]]; then
  codesign --force --timestamp --sign "$SIGN_IDENTITY" "$DMG"
  codesign --verify --verbose=2 "$DMG"
  if [[ -n "$NOTARY_APPLE_ID" && -n "$NOTARY_PASSWORD" && -n "$NOTARY_TEAM_ID" ]]; then
    echo "== Notarizing $DMG"
    xcrun notarytool submit "$DMG" \
      --apple-id "$NOTARY_APPLE_ID" \
      --password "$NOTARY_PASSWORD" \
      --team-id "$NOTARY_TEAM_ID" \
      --wait
    xcrun stapler staple "$DMG"
    xcrun stapler validate "$DMG"
  else
    echo "== Skipping notarization (APPLE_NOTARY_APPLE_ID / APPLE_NOTARY_PASSWORD / APPLE_NOTARY_TEAM_ID not all set)"
  fi
fi

echo "== Building $TARBALL"
mkdir -p "$TAR_STAGE"
cp "$ENGINE_BIN" "$TAR_STAGE/lasercube-control"
cp "$SHELL_BIN" "$TAR_STAGE/lasercube-shell"
chmod +x "$TAR_STAGE/lasercube-control" "$TAR_STAGE/lasercube-shell"
# Standalone copies get their own signatures (a bundle main executable's
# signature is bound to its Info.plist, so it is not reused outside the .app).
sign_path "$TAR_STAGE/lasercube-control"
sign_path "$TAR_STAGE/lasercube-shell"
codesign --verify --strict "$TAR_STAGE/lasercube-control"
codesign --verify --strict "$TAR_STAGE/lasercube-shell"
copy_docs "$TAR_STAGE"
tar -czf "$TARBALL" -C "$OUTDIR" "$ARTIFACT"

echo "== Done"
ls -l "$DMG" "$TARBALL"
