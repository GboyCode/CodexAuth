# CapySwitch 桌面版

## 0.3 系列的账号和升级

先退出旧版 CodexAuth Switch，再用同一系统用户打开 CapySwitch。首次升级提示会分别显示发现的账号总数和需要新增的账号数。已识别的当前登录、已导入的账号和待导入的账号可能有重叠。确认导入后，检查备注、账号顺序和当前登录。macOS 可能要求授权访问钥匙串。有效凭证通常可以沿用，已过期或撤销的登录仍可能需要重新登录。

| 平台 | CapySwitch 账号根目录 | 本机保护方式 |
| --- | --- | --- |
| macOS | `~/Library/Application Support/coding-auth` | 钥匙串中的 `Coding Auth Safe Storage` 和本地 v10 密文 |
| Windows | `%APPDATA%\coding-auth` | 当前系统用户的 DPAPI |

- Codex 保存的账号位于根目录下的 `accounts/`。Codex 客户端当前登录仍在 `CODEX_HOME`，默认使用 `~/.codex`。
- Antigravity 的账号库位于 `antigravity/vault.json`，滚动备份位于 `antigravity/backups/`。Windows 启动时尝试从 `%LOCALAPPDATA%\Coding Auth\Antigravity` 迁移，保留旧文件。临时 CLI 会话与账号库分开管理。
- 原 CodexAuth 目录 `codex-auth-switcher` 是导入来源。旧版和新版各自保存账号快照，更新后的凭证不会自动同步回旧版。切回旧版前请核对当前登录，避免用过时的快照覆盖新凭证。
- 安装版的 `--verify-store` 可只读核对当前 Codex 账号索引与凭证。`before-tauri-v1` 保存迁移时的快照。删除账号不会自动擦除历史迁移备份或导出文件。
- 跨设备时使用带密码的 `.codingauth` 导出文件。应用内导入也支持旧 `.codexauth` 文件。请保管好导出文件与密码。

## Windows 安装

安装器为当前用户安装 `CapySwitch.exe`。可在安装时选择简体中文或英文。升级时会检查原安装目录和之前的 Coding Auth 安装信息。应用程序与账号目录各自独立，卸载程序保留账号数据。启动项可在主面板或托盘菜单设置。正常启动时读取系统状态，避免覆盖用户在任务管理器中的选择。

默认安装到 %LOCALAPPDATA%\Programs\CapySwitch。无人值守安装可用 /S，加 /R 在安装后启动。用 /LANG=en 或 /LANG=zh-CN 指定语言。指定安装目录时将 /D=完整路径 放在命令末尾，不加引号。安装器不会把 CodexAuth Switch 的目录当作新版程序目录。

## 历史记录 · 0.2.3 兼容性调整

- 自动切换后，如果在线核验确认备用账号额度仍不可用，应用会为尚未续发的任务查找下一个账号，重新显示可取消的倒计时。一次恢复不会回到已尝试的账号。额度未知时等待重试，无法确认发送结果时请人工检查原任务。
- Windows 主窗口恢复自定义标题栏。拖动标题栏可移动窗口，双击可最大化或还原，关闭按钮将窗口隐藏到托盘。macOS 继续使用系统标题栏。

## 运行与测试

构建需要 Node.js 24 或更新版本、npm、稳定版 Rust，以及 macOS Command Line Tools 或 Windows MSVC 编译工具和 WebView2。当前 macOS 构建目标为 13 及以上。

| 命令 | 用途 |
| --- | --- |
| `npm ci` | 安装构建与回归测试依赖 |
| `npm start` | Tauri 调试窗口，使用临时账号目录，不连接实际 Codex 服务 |
| `npm run verify` | Rust 格式、Clippy、原生测试和界面静态检查 |
| `npm run test:ui` | Playwright 验证界面和模拟交互。使用本机 Chrome 或先运行 `npx playwright install chromium` |
| `npm run test:tauri` | Rust 原生接口、加密互读、模拟切换、回滚、只读数据源和异常凭据测试 |
| `npm run smoke:tauri` | 使用临时目录启动系统 WebView，检查主窗口、额度页、浮窗和确认弹窗 |
| `npm run pack:tauri:mac` | 生成本机架构的开发用 DMG，使用本地临时签名，无 Apple 公证 |
| `npm run pack:tauri:win` | 生成 Windows NSIS 安装器 |

桌面 CI 在 Windows 和 macOS 上执行检查和构建。发布工作流要求版本标签与 `package.json`、`src-tauri/Cargo.toml` 和 `src-tauri/tauri.conf.json` 匹配、提交已合入 main 并有对应版本说明。Windows 保留 `CodexAuthSwitch-Setup-版本.exe` 文件名，macOS 分别生成 x64 和 arm64 的 DMG。

## 架构

- `src/ui` 保留原来的 HTML、CSS 和界面模块。`src-tauri/src/channels.json` 声明界面接口，`bridge.js` 负责转发调用和事件。Rust 根据调用窗口限制命令和参数，内部存储、密钥与系统操作不对 WebView 开放。
- `src-tauri/src` 实现 Tauri 生命周期、窗口、托盘、系统加密、迁移文件、日志、SQLite、HTTPS 和 Codex 进程通信。
- `engine.rs` 在独立线程上串行处理账号写入和后台任务。账号与凭据由 `auth.rs`、`store.rs`、`login.rs` 和 `portable.rs` 处理。`switching.rs` 和 `projects.rs` 负责切换事务和本机项目列表。
- `quota.rs`、`online.rs` 和 `schedule.rs` 负责额度与续期。`recovery.rs` 处理倒计时和恢复记录，`history.rs` 与 `windows_bridge.rs` 分别对接两端的 Codex 桌面版。续任务前记录发送状态，未确认的消息不会自动重发。`reset.rs` 仅在 Windows 启用重置卡消费。
- Windows 上通过 WinRT 读取当前用户的应用包，通过 Win32 枚举进程、校验进程身份和启动 Codex。`win_process.rs` 负责判断进程归属，`win_client.rs` 负责调用系统接口。自动切换遇到独立 CLI 会停止。手动确认后也要复核进程路径和创建时间。
- 旧版凭据兼容测试使用 `src-tauri/fixtures/legacy-v1.json`，内容为旧版生成的合成迁移文件和 macOS v10 密文。Windows DPAPI 依赖当前用户，使用本机加解密往返测试。运行原生测试无需 Node.js。
- 界面交互测试使用模拟数据。发布前还需在对应操作系统上验证实际登录、权限提示、托盘操作、网络错误、客户端重启和自动恢复。请用专用测试账号进行会改变登录状态或消耗额度的检查。

## English upgrade notes

Quit CodexAuth before opening CapySwitch. Use the same OS user and review the account import prompt. CapySwitch keeps its own encrypted snapshots under `coding-auth`. The previous `codex-auth-switcher` directory remains a separate import source. Later credential rotations do not sync back to the old store. Preserve your latest login when rolling back. For transfers, use password-protected `.codingauth` files. Legacy `.codexauth` files can be imported in the app.
