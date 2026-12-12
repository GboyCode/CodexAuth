// Load the production CommonJS graph in an isolated Electron fixture. The cache is
// per test so timers, window handles and account queues never leak across scenarios.
const fs = require("node:fs");
const path = require("node:path");
const vm = require("node:vm");
const { createRequire } = require("node:module");
const root = path.resolve(__dirname, "../src");
const realRequire = createRequire(path.join(root, "main.js"));

function loadMain(context, entry = "main") {
  const cache = new Map();
  const external = context.require ?? realRequire;
  function bind(key, get, set) {
    if (Object.hasOwn(context, key)) throw Error("Duplicate fixture binding: " + key);
    Object.defineProperty(context, key, { configurable: true, get, set });
  }
  function load(id) {
    if (cache.has(id)) return cache.get(id).exports;
    const file = path.join(root, id + ".js");
    const source = fs.readFileSync(file, "utf8");
    const module = { exports: {} };
    cache.set(id, module);
    function localRequire(name) {
      if (!name.startsWith(".")) return external(name);
      const target = path.posix.join(path.posix.dirname(id), name);
      return target.startsWith("main/") ? load(target) : external("./" + target);
    }

    // Allow fixtures to override an adapter even when its caller is in the same
    // module. Keep private test bindings out of the shipping modules' public API.
    const hooks = [...source.matchAll(/^(?:async )?function (\w+)\(/gm)].map(match => match[1]);
    const state = {
      "main/updates": ["updateChecker", "updateCheckRequested"],
      "main/tray": ["renderMacTrayQuotaIcon"],
      "main/widget": ["widgetResizeSession"],
    };
    const bindings = [...hooks, ...state[id] ?? []].filter(name => name !== "dispose");
    const expose = bindings.map(name =>
      `bind("${name}", () => ${name}, value => { ${name} = value; if (Object.hasOwn(module.exports, "${name}")) module.exports.${name} = value; });`
    ).join("\n");
    const run = vm.compileFunction(source + "\n" + expose,
      ["require", "module", "__dirname", "bind"], { filename: file, parsingContext: context });
    run(localRequire, module, path.dirname(file), bind);
    if (id === "main/runtime" || id === "main/views") {
      for (const key of Object.keys(module.exports)) {
        bind(key === "settings" ? "runtimeSettings" : key, () => module.exports[key], v => { module.exports[key] = v; });
      }
    }
    return module.exports;
  }
  return load(entry);
}

module.exports = { loadMain };
