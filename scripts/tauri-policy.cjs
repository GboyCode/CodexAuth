// Bundle the shared, trusted business rules for Rust's private QuickJS context.
// Neither this bundle nor the host bindings are shipped as webview resources.
const path = require("node:path");
const root = path.join(__dirname, "../src-tauri/policy");
const modules = {
  "node:fs/promises": "files",
  "node:fs": "filesystem",
  "node:crypto": "digest",
  "node:sqlite": "sqlite",
  "node:path": "paths",
  "node:util": "commands",
  "node:os": "paths",
  "node:child_process": "processes",
  "node:readline": "processes",
  "node:net": "pipes",
  "node:zlib": "files",
  "node:https": "network",
  "node:url": "paths",
  electron: "platform",
};
const adapters = {
  "quota/local-records": "records",
  "main/notifications": "notifications",
  "main/dialogs": "dialogs",
  "main/windows": "windows",
  "main/commands": "commands",
  "portable-credentials": "portable",
  "windows-dpapi-worker": "vault",
};
const src = path.resolve(__dirname, "../src");
require("esbuild")
  .build({
    entryPoints: [path.join(root, "main.cjs")],
    bundle: true,
    format: "iife",
    target: "es2022",
    outfile: path.resolve(process.argv[2], "policy.js"),
    platform: "neutral",
    mainFields: ["main"],
    plugins: [
      {
        name: "native",
        setup(build) {
          build.onResolve({ filter: /.*/ }, (args) => {
            const id = path.relative(src, path.resolve(args.resolveDir, args.path)).split(path.sep).join("/");
            const name = Object.hasOwn(modules, args.path) ? modules[args.path] : adapters[id];
            if (name) return { path: path.join(root, name + ".cjs") };
          });
        },
      },
    ],
  })
  .catch(() => (process.exitCode = 1));
const fs = require("node:fs");
const preload = fs.readFileSync(path.join(src, "preload.js"), "utf8");
const channels = Object.fromEntries(
  [...preload.matchAll(/^\s*(\w+): .*?ipcRenderer\.invoke\("([^"]+)"/gm)].map((m) => [m[1], m[2]]),
);
if (Object.keys(channels).length !== 39) throw Error("Update the Tauri command contract after a preload change");
fs.writeFileSync(path.resolve(process.argv[2], "channels.json"), JSON.stringify(channels));
