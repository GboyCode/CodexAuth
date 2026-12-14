# 平台发布

Windows 和 macOS 共用开发分支 `main`。发布时从同一提交构建 Windows x64 安装程序、Intel Mac 和 Apple Silicon Mac 的 DMG。

1. 在 `main` 更新 `package.json` 和锁文件中的版本，并在 `docs/releases/<版本号>.md` 写一份发布说明。
2. 推送该提交，再推送同版本的纯数字标签，例如 `0.1.103`。
3. Release 工作流验证版本和提交归属，并在 Windows 和 macOS 运行器上并行构建。两端构建均成功后，工作流使用同一提交发布两个更新渠道。

| 客户端 | Release 标签 | 安装包 |
| --- | --- | --- |
| Windows | 纯数字版本，标记 GitHub Latest | x64 EXE |
| macOS | 工作流生成的 `macos-v<版本号>` | x64 / arm64 DMG |

已安装的客户端继续使用各自的更新入口。平台差异通过运行时平台判断和对应的原生模块维护。

## 0.3.0 升级渠道

保留 GboyCode/CodexAuth 仓库路径和两个渠道的标签规则。旧版客户端会核对资源名称及完整下载地址。构建脚本在最终打包后复制兼容文件并生成 SHA-256 清单，发布前在两个渠道校验。

| 平台 | 新版安装包 | 旧版更新检查匹配的副本 |
| --- | --- | --- |
| Windows | `CapySwitch-Setup-<版本>.exe` | `CodexAuthSwitch-Setup-<版本>.exe` |
| macOS | `CapySwitch-<版本>-<架构>.dmg` | `CodexAuthSwitch-<版本>-<架构>.dmg` |

只推送 capyswitch 分支会运行双端检查。正式发布后，支持该渠道的旧客户端在下次成功检查并发现更高版本时显示原有更新提示。旧版界面文案和图标已固化，升级介绍放在 Release、Windows 安装向导、DMG 内的 Upgrade.txt 和 CapySwitch 首次启动引导中。

发布前在干净的 Windows 和 macOS 测试用户下，用测试账号分别验证旧版退出、当前登录已刷新、导入、部分失败重试及启动项交接。另用测试 Google 账号验证 agy 登录取消、切换、额度刷新及重启。保留原账号库，回退前先退出 CapySwitch，避免两个应用同时管理同一客户端。
