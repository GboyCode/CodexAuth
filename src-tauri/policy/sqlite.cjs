const { native } = require("./runtime.cjs");
class DatabaseSync {
  constructor(path, opts) {
    if (!opts?.readOnly) throw Error("Only read-only database access is available");
    this.id = native("dbOpen", path);
  }
  prepare(sql) {
    const all = (...args) => native("dbQuery", this.id, sql, args);
    return { all, get: (...args) => all(...args)[0], run: all };
  }
  exec(sql) {
    native("dbExec", this.id, sql);
  }
  close() {
    native("dbClose", this.id);
  }
}
module.exports = { DatabaseSync };
