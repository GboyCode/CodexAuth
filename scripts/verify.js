const { spawnSync } = require("node:child_process");
const fs = require("node:fs");
const path = require("node:path");
const root = path.resolve(__dirname, "..");

function run(...args) {
  const result = spawnSync(process.execPath, args, { cwd: root, stdio: "inherit" });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error("Failed: node " + args.join(" "));
}

const integration = new Set(["main-modules", "account-safety", "account-login", "switch-transaction", "auto-recovery",
  "recovery-scan", "usage-reading", "startup", "desktop-quota", "online-accounts", "subscription-client"]);
const mode = process.argv[2];
if (mode === "lint") {
  const files = fs.readdirSync(path.join(root, "src"), { recursive: true }).filter(name => /\.m?js$/.test(name));
  for (const file of files) run("--check", path.join("src", file));
  console.log("Syntax checked:", files.length, "source files");
} else {
  let count = 0;
  for (const file of fs.readdirSync(__dirname).sort()) {
    const name = /^validate-(.+)\.js$/.exec(file)?.[1];
    // Electron, build assets and native platform checks have dedicated jobs.
    if (!name || /^(icon-|mac-|macos-)|-interactions$/.test(name)) continue;
    if (integration.has(name) !== (mode === "integration")) continue;
    // Never scan a developer's real sessions during automated tests.
    run(path.join("scripts", file), ...(name === "quota-estimate" ? [path.join(__dirname, "fixtures", "sessions")] : []));
    count++;
  }
  console.log(mode, "checks passed:", count);
}
