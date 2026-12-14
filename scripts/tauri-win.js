// Preserve the update checker's published asset name without shipping old bundles.
const fs = require("node:fs");
const path = require("node:path");
const { version } = require("../package.json");
const { productName } = require("../src-tauri/tauri.conf.json");
const target = process.env.CARGO_TARGET_DIR || "src-tauri/target";
const source = path.join(target, "release/bundle/nsis", productName + "_" + version + "_x64-setup.exe");
const prefix = process.argv.includes("--workspace-only") ? "CodingAuth-Workspace-Setup-" : "CodingAuth-Setup-";
const asset = path.join("release", prefix + version + ".exe");
fs.mkdirSync("release", { recursive: true });
fs.copyFileSync(source, asset);
console.log("Created", asset);
