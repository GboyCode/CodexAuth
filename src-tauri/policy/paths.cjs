const { native, env } = require("./runtime.cjs");
const path = {
  homedir: () => env.home,
  join: (...parts) => native("join", parts),
  dirname: (p) => native("parent", p),
  basename: (p, suffix) => native("name", p, suffix),
  resolve: (p) => native("resolve", p),
  pathToFileURL: (p) => ({ href: native("fileUrl", p) }),
  win32: { isAbsolute: (p) => /^(?:[a-z]:[\\/]|[\\/])/i.test(p) },
};
path.posix = { ...path, isAbsolute: (p) => p.startsWith("/") };
module.exports = path;
