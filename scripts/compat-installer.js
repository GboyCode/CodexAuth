// Both names must identify the same signed bytes. CodexAuth clients check the
// exact asset URL, including the original basename, before offering an update.
const assert = require("node:assert/strict");
const { copyFileSync, readFileSync, writeFileSync } = require("node:fs");
const { basename, dirname, join } = require("node:path");
const { createHash } = require("node:crypto");
const { version } = require("../package.json");

const source = process.argv[2];
const file = basename(source);
assert([
  `CapySwitch-Setup-${version}.exe`,
  `CapySwitch-${version}-arm64.dmg`,
  `CapySwitch-${version}-x64.dmg`,
].includes(file), "Unexpected platform, name or version");
const alias = file.replace(/^CapySwitch-/, "CodexAuthSwitch-");
const target = join(dirname(source), alias);
const bytes = readFileSync(source);
assert(bytes.length > 0, "Empty installer");
copyFileSync(source, target);
assert(bytes.equals(readFileSync(target)), "Compatibility installer differs");
const digest = createHash("sha256").update(bytes).digest("hex");
writeFileSync(source + ".sha256", [file, alias].map(n => digest + "  " + n + "\n").join(""));
console.log(digest, file, alias);
