#!/bin/bash
# Developer-only, ad-hoc signed Apple Silicon or Intel build.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(node -p 'require("./package.json").version')
arch=$(node -p 'process.arch')
app="src-tauri/target/release/bundle/macos/CodexAuth Switch.app"
image="release/CodexAuthSwitch-$version-$arch.dmg"
if [[ "${1:-}" != --bundle-only ]]; then
  npm run build:tauri -- --bundles app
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
"$app/Contents/MacOS/$exe" --smoke-test
mkdir -p release
stage=$(mktemp -d)
trap 'rm -f "$stage/Applications"; rm -r "$stage/CodexAuth Switch.app"; rmdir "$stage"' EXIT
ditto "$app" "$stage/CodexAuth Switch.app"
ln -s /Applications "$stage/Applications"
hdiutil create -ov -volname "CodexAuth Switch" -srcfolder "$stage" -format UDZO "$image"
hdiutil verify "$image" >/dev/null
echo "Verified $image"
