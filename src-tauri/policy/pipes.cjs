const { native, streams, next } = require("./runtime.cjs");
const { emitter } = require("./processes.cjs");
module.exports = {
  createConnection: (path) => {
    const socket = emitter(),
      id = next();
    native("pipeStart", id, path);
    socket.write = (bytes) => native("pipeWrite", id, bytes.toString("base64"));
    socket.destroy = () => {
      streams.delete(id);
      native("pipeClose", id);
    };
    streams.set(id, (event, v) => socket.emit(event, event === "data" ? Buffer.from(v, "base64") : v));
    return socket;
  },
};
