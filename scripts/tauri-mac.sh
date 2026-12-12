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
app="$out/release/bundle/macos/CodexAuth Switch.app"
image="release/CodexAuthSwitch-$version-$arch.dmg"
if [[ "${1:-}" != --bundle-only ]]; then
  npm run build:tauri -- "${target[@]}" -- --locked
fi
plist="$app/Contents/Info.plist"
test "$(plutil -extract CFBundleShortVersionString raw "$plist")" = "$version"
plutil -replace LSUIElement -bool true "$plist"
assets="${CODEXAUTH_ICON_RESOURCES:-$PWD/release/precompiled-icons}"
if [[ -f "$assets/Assets.car" ]]; then
  cp "$assets/Assets.car" "$app/Contents/Resources/Assets.car"
  plutil -replace CFBundleIconName -string Icon "$plist"
fi
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
exe=$(plutil -extract CFBundleExecutable raw "$plist")
if [[ "$arch" == "$(node -p 'process.arch')" ]]; then
  "$app/Contents/MacOS/$exe" --smoke-test
fi
mkdir -p release
stage=$(mktemp -d)
trap 'rm -f "$stage/Applications"; rm -r "$stage/CodexAuth Switch.app"; rmdir "$stage"' EXIT
ditto "$app" "$stage/CodexAuth Switch.app"
ln -s /Applications "$stage/Applications"
hdiutil create -ov -volname "CodexAuth Switch" -srcfolder "$stage" -format UDZO "$image"
hdiutil verify "$image" >/dev/null
echo "Verified $image"
