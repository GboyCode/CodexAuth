# Rust 后端模块导览

代码位于 [src-tauri/src](../src-tauri/src/)。应用由 `main.rs` 调用 `desktop::launch` 启动，原生窗口通过 `bridge.js` 和 `channels.json` 提交请求。`desktop.rs` 验证窗口和参数，`engine.rs` 在工作线程上串行处理账号操作。

| 功能 | 入口 | 相关模块 |
| --- | --- | --- |
| 启动、单实例、退出 | `desktop.rs` | `engine.rs`、`windows.rs`、`tray.rs` |
| 身份、加密与索引 | `store.rs` | `auth.rs`、`crypto.rs`、`data.rs` |
| 官方登录与文件迁移 | `login.rs` | `portable.rs`、`services.rs` |
| 切换、回滚、本地项目 | `switching.rs` | `projects.rs`、`processes.rs` |
| Windows 客户端进程 | `win_client.rs` | `win_process.rs` |
| 额度、续期与订阅 | `schedule.rs` | `online.rs`、`quota.rs`、`cache.rs` |
| 倒计时、任务恢复、重置卡 | `recovery.rs` | `jobs.rs`、`history.rs`、`windows_bridge.rs`、`reset.rs` |
| 界面数据与更新 | `state.rs` | `updates.rs` |

## 维护要点

- 索引修改通过 `Store::edit` 提交，落盘前检查是否有其他程序写入。切换前保存加密恢复记录，写入后核对结果。
- 界面只接收公开字段。原始登录文件、账号密文和恢复记录留在后端。
- Windows 进程识别结合安装目录、父子关系和创建时间。确认后用同一个进程句柄复核身份、退出和等待，避免误操作复用的 PID。
- 开发版与 `--smoke-test` 使用临时数据目录。`--verify-store` 对本机账号库执行只读核验。可用 [测试与构建说明](tauri.md) 中的命令执行回归检查。
