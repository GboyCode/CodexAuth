# Electron 主进程

入口 `src/main.js` 负责单实例、初始化顺序和退出。业务模块放在 `src/main/`，每个服务管理自己的定时器和监听器。新增加的长期任务需要在服务的 `dispose()` 中释放，并由入口的退出流程调用。

## 从功能定位代码

| 功能 | 从这里开始 | 相关模块 |
| --- | --- | --- |
| 渲染进程请求 | `ipc.js` | `src/preload.js`、`navigation.js`、`dialogs.js` |
| 登录、切换、导入导出 | `login.js`、`account-actions.js`、`portable.js` | `identity.js`、`vault.js`、`auth-watcher.js` |
| 索引写入与恢复 | `account-store.js` | `files.js`、`paths.js`、`src/accounts/` |
| 展示数据 | `app-state.js`、`view-source.js`、`account-views.js` | `preferences.js`、`settings.js`、`src/diagnostics.js` |
| 本地额度 | `dashboard.js`、`local-quota.js` | `quota-watchers.js`、`session-files.js`、`quota-logs.js`、`quota-cache.js`、`snapshots.js` |
| 在线额度与保活 | `quota-refresh.js`、`quota-actions.js` | `subscriptions.js`、`src/quota/` 下的 `online-accounts.js`、`online-http.js`、`online-usage.js`、`renewal.js`、`reset-actions.js` |
| 自动恢复 | `recovery.js` | `src/auto-recovery.js`、`src/recovery/`、`src/mac-recovery.js` |
| 客户端进程 | `codex-processes.js` | `commands.js`、`config.js` |
| 窗口、托盘与更新 | `windows.js`、`tray.js`、`updates.js` | `notifications.js`、`views.js` |
| 浮窗 | `widget.js` | `widget-dock.js`、`dock-geometry.js`、`widget-geometry.js` |

## 数据读取和调度

- `view-source.js` 只合并同一索引写入队列下同时发生的展示读取。写入入队、读取结束或读取失败后，下一次请求都会重新读取。切换和续期独立核对凭据。
- `session-files.js` 通过文件修改时间定位恢复写入的旧会话。首次读取建立索引，收到写入通知后只复查变动文件。手动强制刷新、结构变化或监听不可用时重新扫描。Windows 每 15 秒、macOS 每 5 分钟到期后在下一次需要文件列表时重新核对。macOS 优先查询 SQLite，只有回退到会话文件时才建立索引。
- `src/quota/auto-refresh.js` 负责定时器和调度状态，`refresh-policy.js` 负责重置时间、刷新条件和退避规则。批量同步先计算候选时间，再统一排序并拉开间隔。

## 维护约定

- 账号操作通过 `runAccountOperation` 串行执行。索引变更通过 `mutateIndex` 提交。已经持有队列的操作调用相应的内部函数，避免重复等待同一个队列。
- `runtime.js` 保存跨服务共享的运行状态和服务实例，`views.js` 保存窗口及托盘引用。各模块私有状态留在所属文件。模块之间保持单向依赖，托盘刷新通过 `notifications.bindTray` 注册。
- 将界面需要的字段投影到公开账号数据。诊断报告只保留允许的字段。不要把凭据、原始账号记录或恢复日志交给渲染进程。
- `npm run verify` 检查语法、主进程模块依赖、IPC、退出清理和业务回归。界面运行 `npm run test:ui`，macOS 另运行 `npm run macos:validate`。测试使用模拟账号与隔离目录。
