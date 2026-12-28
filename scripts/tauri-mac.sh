#!/bin/bash
# Developer-only, ad-hoc signed Apple Silicon or Intel build.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(node -p 'require("./package.json").version')
arch=$(node -p 'process.arch')
target=(--bundles app)
out="src-tauri/target"
if [[ -n "${TAURI_TARGET:-}" ]]; then
  case "$TAURI_TARGET" in
    x86_64-apple-darwin) arch=x64 ;;
    aarch64-apple-darwin) arch=arm64 ;;
    *) echo "Unsupported macOS target" >&2; exit 2 ;;
  esac
  target+=(--target "$TAURI_TARGET")
  out="$out/$TAURI_TARGET"
fi
app="$out/release/bundle/macos/CapySwitch.app"
image="release/CapySwitch-$version-$arch.dmg"
node scripts/validate-icon-assets.js
if [[ "${1:-}" != --bundle-only ]]; then
  npm run build:tauri -- "${target[@]}" -- --locked
fi
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleShortVersionString raw "$plist")" = "$version"
plutil -replace LSUIElement -bool true "$plist"
test "$(plutil -extract CFBundleIconFile raw "$plist")" = icon.icns
cmp src-tauri/icons/icon.icns "$app/Contents/Resources/icon.icns"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
exe=$(plutil -extract CFBundleExecutable raw "$plist")
if [[ "$arch" == "$(node -p 'process.arch')" ]]; then
  "$app/Contents/MacOS/$exe" --smoke-test
fi
mkdir -p release
work=$(mktemp -d)
stage="$work/stage"
volume="$work/volume"
mounted=0
cleanup() {
  if [[ "$mounted" == 1 ]]; then
    hdiutil detach -quiet "$volume" || return 1
  fi
  rm -rf "$stage"
  rm -f "$work/writable.dmg" "$work/ready.dmg"
  if [[ -d "$volume" ]]; then rmdir "$volume"; fi
  rmdir "$work"
}
trap cleanup EXIT
mkdir "$stage" "$volume"
ditto "$app" "$stage/CapySwitch.app"
ln -s /Applications "$stage/Applications"
cp docs/releases/upgrade.txt "$stage/Upgrade.txt"
cp src-tauri/icons/icon.icns "$stage/.VolumeIcon.icns"
# hdiutil copies .VolumeIcon.icns but drops the source directory's Finder flags.
# Set the custom icon bit on the writable volume before compressing it.
hdiutil create -quiet -volname "CapySwitch" -srcfolder "$stage" -format UDRW "$work/writable.dmg"
hdiutil attach -quiet -nobrowse -mountpoint "$volume" "$work/writable.dmg"
mounted=1
SetFile -a C "$volume"
hdiutil detach -quiet "$volume"
mounted=0
hdiutil convert -quiet "$work/writable.dmg" -format UDZO -o "$work/ready.dmg"
hdiutil verify "$work/ready.dmg" >/dev/null

mkdir -p "$volume"
hdiutil attach -quiet -readonly -nobrowse -mountpoint "$volume" "$work/ready.dmg"
mounted=1
if [[ "$(GetFileInfo -aC "$volume")" != 1 ]]; then
  echo "Missing Finder custom icon flag on the compressed volume" >&2
  exit 1
fi
cmp src-tauri/icons/icon.icns "$volume/.VolumeIcon.icns"
cmp src-tauri/icons/icon.icns "$volume/CapySwitch.app/Contents/Resources/icon.icns"
codesign --verify --deep --strict "$volume/CapySwitch.app"
hdiutil detach -quiet "$volume"
mounted=0
mv "$work/ready.dmg" "$image"
node scripts/compat-installer.js "$image"
echo "Verified $image"
