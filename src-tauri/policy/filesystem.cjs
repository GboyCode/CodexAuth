const { native, streams, next } = require("./runtime.cjs");
const statSync = (p) => {
  const s = native("stat", p);
  return { ...s, isFile: () => s.file, isDirectory: () => s.dir };
};
function watch(p, opts, cb) {
  const id = next();
  const listeners = {};
  native("watch", id, p, !!opts.recursive);
  streams.set(id, (event, name) => (event === "error" ? listeners.error?.() : cb(event, name)));
  return {
    on: (name, fn) => {
      listeners[name] = fn;
    },
    close() {
      streams.delete(id);
      native("unwatch", id);
    },
  };
}
module.exports = {
  statSync,
  watch,
  constants: { X_OK: 1 },
  readdirSync: (p) => native("list", p).map((e) => e.name),
  openSync: (p) => p,
  closeSync() {},
  fstatSync: statSync,
  readSync(p, buf, offset, size, at) {
    const bytes = Buffer.from(native("range", p, at, size), "base64");
    bytes.copy(buf, offset);
    return bytes.length;
  },
};
