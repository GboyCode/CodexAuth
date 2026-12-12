const { task } = require("./runtime.cjs");
const { emitter } = require("./processes.cjs");
function request(url, options, callback) {
  const req = emitter();
  let done = false;
  req.destroy = (e) => {
    if (!done) {
      done = true;
      req.emit("error", e);
    }
  };
  req.end = async (body) => {
    try {
      const result = await task("http", url, options.method || "GET", options.headers, body);
      if (done) return;
      const response = {
        ...emitter(),
        resume() {},
        destroy() {},
        statusCode: result.status,
        headers: result.headers,
      };
      callback(response);
      response.emit("data", Buffer.from(result.text));
      response.emit("end");
      done = true;
    } catch (e) {
      req.destroy(e);
    }
  };
  req.setTimeout = () => {};
  return req;
}
module.exports = {
  request,
  get(url, options, cb) {
    const req = request(url, options, cb);
    req.end();
    return req;
  },
};
