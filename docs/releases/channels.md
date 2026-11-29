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
