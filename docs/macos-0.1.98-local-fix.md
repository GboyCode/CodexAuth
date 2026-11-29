# macOS 0.1.98 本地修复记录

日期：2026-11-17（Asia/Taipei）。这是本地修复版，未推送或发布到 GitHub。

## 基线与问题

- 拉取分支：`macos`；核对远端提交：`f44f074598755c853c8536b3181485d796a1905c`。
- 核对时最新 macOS release：`macos-v0.1.97`；本机已安装版本：`0.1.96`。
- 添加账号：旧版本只查找 `Resources/codex` 和 `Resources/bin/codex`，本机实际 CLI 在 `ChatGPT.app/Contents/Resources/codex-cli/CodexCLI.app/Contents/MacOS/codex`。已增加新内嵌程序和 wrapper 路径，同时保留旧路径及用户 Applications 目录。
- 首次切换报错：关闭桌面后只等待 ChatGPT/Codex 主进程退出，紧接着凭证安全检查却同时检查后台 codex 进程，存在退出时序竞争。现在最多等待 10 秒让后台自然退出；超时仍拒绝修改凭证，不强杀独立 CLI。
- 已读取本机 0.1.96 的 app.asar，确认上述两处缺口也存在于已安装包。证据指向 macOS 兼容逻辑，不能证明是 Windows 打包导致。

## 验证

- 语法检查、账号安全、项目状态、平台支持、启动、更新检查及消息对话框测试通过。
- 登录回归覆盖 16 种安装路径组合、隔离环境、取消、超时、导入及回滚。
- 使用本机真实 CLI 在临时 CODEX_HOME 中成功取得官方 OAuth URL，然后取消并清理。没有打开浏览器、完成登录或导入账号。
- 新增退出回归测试使用模拟进程和虚拟时间，覆盖后台延迟退出、立即退出、超时及扫描失败；测试禁止启动真实系统进程。
- macOS 面板交互和原生窗口焦点测试通过，只使用虚拟账号/API。
- 打包后对比全部 62 个 src 文件/资源与本地源码一致，确认版本 0.1.98、ARM64 架构；应用深度严格签名校验通过。
- DMG 校验和有效；只读挂载后再次通过应用签名检查，确认包内 app.asar 与构建产物完全一致，版本及 Applications 安装链接正确，随后卸载镜像。
- 没有执行真实账号切换，也没有关闭或重启用户正在运行的 Codex。实际切换的端到端验证留待用户任务结束后进行。

## 本机打包

本机只有 Command Line Tools，没有 Xcode 26。可选配置 `build/macos-precompiled.cjs` 允许显式提供已编译的 CodexAuth 图标；默认 `npm run pack:mac` 不变。

本次仅从已安装的 0.1.96 复制 `Assets.car` 与 `icon.icns` 到 `release/precompiled-icons/`，应用代码和 Electron 运行时重新打包。原有 Finder 图标渲染、ICNS 和图案完整性验证全部保留并通过。

```sh
npm ci
npm run macos:validate
npm run account-login:validate
npm run account-safety:validate
CSC_IDENTITY_AUTO_DISCOVERY=false \
CODEXAUTH_ICON_RESOURCES="$PWD/release/precompiled-icons" \
./node_modules/.bin/electron-builder \
  --config build/macos-precompiled.cjs --mac dmg --arm64 --publish never
```

图标 SHA-256：

- Assets.car：`56ace6972ed57da6d166d3c8a965e7db2709428d392642e6b360e094b69454d3`
- icon.icns：`b9166d7990633752b329b0c1728405a9283ebf634d75a777dae1951b576dee1d`

输出：`release/CodexAuthSwitch-0.1.98-arm64.dmg`，适用于 Apple Silicon Mac。使用 ad-hoc 签名，未经 Apple 公证。未替换当前安装的应用。
