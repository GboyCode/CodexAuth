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
if [[ "${1:-}" != --bundle-only ]]; then
  npm run build:tauri -- "${target[@]}" -- --locked
fi
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleShortVersionString raw "$plist")" = "$version"
plutil -replace LSUIElement -bool true "$plist"
# Ship the tracked CapySwitch icon. A local Electron Assets.car can override it.
cmp src-tauri/icons/icon.icns "$app/Contents/Resources/icon.icns"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
exe=$(plutil -extract CFBundleExecutable raw "$plist")
if [[ "$arch" == "$(node -p 'process.arch')" ]]; then
  "$app/Contents/MacOS/$exe" --smoke-test
fi
mkdir -p release
stage=$(mktemp -d)
trap 'rm -f "$stage/Applications" "$stage/.VolumeIcon.icns" "$stage/Upgrade.txt"; rm -r "$stage/CapySwitch.app"; rmdir "$stage"' EXIT
ditto "$app" "$stage/CapySwitch.app"
ln -s /Applications "$stage/Applications"
cp docs/releases/upgrade.txt "$stage/Upgrade.txt"
cp src-tauri/icons/icon.icns "$stage/.VolumeIcon.icns"
if command -v SetFile >/dev/null; then SetFile -a C "$stage"; fi
hdiutil create -ov -volname "CapySwitch" -srcfolder "$stage" -format UDZO "$image"
hdiutil verify "$image" >/dev/null
node scripts/compat-installer.js "$image"
echo "Verified $image"
