# Tauri 2 桌面版

## 从 0.1.119 或 0.2.0 升级

1. 在同一个操作系统用户下保留原版应用副本。先退出旧版 CodexAuth Switch。两个版本共用一套数据，请勿同时运行。
2. 可先使用新版可执行文件的 `--verify-store` 参数检查已有账号库。它读取索引、解密每个账号快照并比对身份。成功时返回 0，失败时返回 1。此入口不会启动监听器、联网、创建密钥、备份或写入文件。macOS 可能要求批准本应用访问钥匙串。
3. 正常打开安装版。首次通过已有索引校验后，应用在账号目录内创建 `before-tauri-v1`，保留索引、已加密账号文件及已有切换和恢复记录。`complete` 表示复制完成。随后才进行启动恢复和日常同步。发现无法解密的索引记录或账号身份不一致时会停止启动。
4. 检查账号顺序、备注、当前账号和设置。此升级无需切换账号或重启 Codex。

| 数据 | 兼容方式 |
| --- | --- |
| macOS | 沿用 `~/Library/Application Support/codex-auth-switcher`。读取本应用已有的 `codexauth-switch Safe Storage` 钥匙串项和 v10 密文。 |
| Windows | 沿用 `%APPDATA%\codex-auth-switcher`。通过当前用户的 DPAPI 读取与保存账号。 |
| Codex | 继续使用 `CODEX_HOME`，未配置时使用 `~/.codex`。切换事务保留原先的恢复日志格式。 |
| 跨设备 | 从旧版导出受密码保护的 `.codexauth` 文件，在新设备上导入。复制本机账号库不会迁移系统密钥。 |

**回退时**退出 Tauri 应用，再打开旧版副本。旧版可以直接读同一份 v1 数据。若账号在升级后更新过令牌，旧备份中的令牌可能已经失效。不要直接用旧快照覆盖最新登录状态。

**备份保留**　迁移备份只创建一次。它含有账号名称、设置和加密凭据，之后删除账号不会同步删除备份。请将其保存在本机受保护的目录内。确认无需回退后可以单独移除备份文件夹。

## 运行与测试

构建需要 Node.js 24 或更新版本、npm、稳定版 Rust，以及 macOS Command Line Tools 或 Windows MSVC 编译工具和 WebView2。当前 macOS 构建目标为 13 及以上。

| 命令 | 用途 |
| --- | --- |
| `npm ci` | 安装构建与回归测试依赖 |
| `npm start` | Tauri 调试窗口，使用临时账号目录，不连接实际 Codex 服务 |
| `npm run verify` | 旧版行为基线与界面模块回归测试 |
| `npm run test:ui` | 用原 Electron 测试程序验证共用界面和模拟交互 |
| `npm run test:tauri` | Rust 原生接口、加密互读、模拟切换、回滚、只读数据源和异常凭据测试 |
| `npm run smoke:tauri` | 使用临时目录启动系统 WebView，检查主窗口、额度页、浮窗和确认弹窗 |
| `npm run pack:tauri:mac` | 生成本机架构的开发用 DMG，使用本地临时签名，无 Apple 公证 |
| `npm run pack:tauri:win` | 生成 Windows NSIS 安装器 |

原有的 Electron 打包和发布流程继续保留。Tauri 的独立 CI 工作流只执行检查及构建，不发布安装包。

## 架构

- `src/ui` 保留原来的 HTML、CSS 和界面模块。`src-tauri/src/channels.json` 声明 39 个界面接口，`bridge.js` 负责转发调用和事件。Rust 根据调用窗口限制命令和参数，内部存储、密钥与系统操作不对 WebView 开放。
- `src-tauri/src` 实现 Tauri 生命周期、窗口、托盘、系统加密、迁移文件、日志、SQLite、HTTPS 和 Codex 进程通信。
- `engine.rs` 在独立线程上串行处理账号写入和后台任务。账号与凭据由 `auth.rs`、`store.rs`、`login.rs` 和 `portable.rs` 处理。`switching.rs` 和 `projects.rs` 负责切换事务和本机项目列表。
- `quota.rs`、`online.rs` 和 `schedule.rs` 负责额度与续期。`recovery.rs` 处理倒计时和恢复记录，`history.rs` 与 `windows_bridge.rs` 分别对接两端的 Codex 桌面版。续任务前记录发送状态，未确认的消息不会自动重发。`reset.rs` 仅在 Windows 启用重置卡消费。
- Tauri 安装包使用 Rust 后端和系统 WebView。旧版 Electron 代码保留用于回退、兼容性对照与测试，未打入 Tauri 应用。Rust 单元测试使用合成账号，迁移文件互读测试还会调用 Node.js 运行旧版加解密代码。
- 界面交互测试使用模拟数据。发布前还需在对应操作系统上验证实际登录、权限提示、托盘操作、网络错误、客户端重启和自动恢复。请用专用测试账号进行会改变登录状态或消耗额度的检查。

## English upgrade notes

Quit the previous switcher and keep a copy of its application bundle. Use the same OS user. The packaged executable accepts `--verify-store` to check indexed credentials without modifying the account store. A normal first launch with a valid existing index creates `before-tauri-v1` in the account directory before recovery and synchronization. This snapshot retains account metadata and encrypted credentials independently of later deletions.

To roll back, quit Tauri and reopen the previous app against the current v1 store. Preserve newer tokens. Use password-protected `.codexauth` exports to move accounts across devices. The development build uses a disposable profile. The Tauri packages run account management, quotas and recovery in Rust. Only the interface uses the system WebView. The existing Electron release workflow remains separate.
