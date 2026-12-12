const { native } = require("./runtime.cjs");
const { statSync } = require("./filesystem.cjs");
const decompress = (kind) => (b) => Buffer.from(native("inflate", kind, b.toString("base64")), "base64");
async function open(p, mode) {
  return {
    stat: () => statSync(p),
    readFile: () => native("read", p),
    writeFile: (s) => native("write", p, s, true),
    read(buf, offset, size, at) {
      const bytes = Buffer.from(native("range", p, at, size), "base64");
      bytes.copy(buf, offset);
      return { bytesRead: bytes.length };
    },
    async sync() {},
    async close() {},
  };
}
module.exports = {
  open,
  constants: { X_OK: 1 },
  access: async (p) => {
    statSync(p);
  },
  readFile: async (p, encoding) => (encoding ? native("read", p) : Buffer.from(native("bytes", p), "base64")),
  writeFile: async (p, s) => native("write", p, s, false),
  rename: async (a, b) => native("rename", a, b),
  stat: async (p) => statSync(p),
  lstat: async (p) => statSync(p),
  readdir: async (p, opts) =>
    native("list", p).map((e) =>
      opts?.withFileTypes ? { name: e.name, isDirectory: () => e.dir, isFile: () => e.file } : e.name,
    ),
  rm: async (p, opts) => native("remove", p, !!opts?.recursive, !!opts?.force),
  copyFile: async (a, b) => native("copy", a, b),
  mkdir: async (p) => native("mkdir", p),
  mkdtemp: async (p) => native("temp", p),
  gunzipSync: decompress("gzip"),
  inflateSync: decompress("deflate"),
  brotliDecompressSync: decompress("br"),
};
