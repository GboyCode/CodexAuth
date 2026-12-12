const { native, next, streams } = require("./runtime.cjs");
function emitter() {
  const callbacks = {};
  function on(event, fn) {
    (callbacks[event] ??= []).push(fn);
  }
  return {
    on,
    once: on,
    emit(event, arg) {
      for (const f of callbacks[event] ?? []) f(arg);
    },
  };
}
function spawn(exe, args, opts) {
  const id = next();
  const output = emitter(),
    child = emitter();
  output.setEncoding = () => {};
  child.stdout = output;
  child.stdin = { ...emitter(), write: (s) => native("rpcWrite", id, s), end: () => native("rpcEnd", id) };
  child.kill = () => native("rpcStop", id);
  native("rpcStart", id, exe, opts.env.CODEX_HOME, args.includes("-c"));
  streams.set(id, (event, s) => {
    if (event === "line") {
      output.emit("line", s);
      output.emit("data", s + "\n");
    } else {
      streams.delete(id);
      child.emit(event, s);
    }
  });
  return child;
}
module.exports = { spawn, createInterface: ({ input }) => ({ ...input, close() {} }) };
module.exports.emitter = emitter;
