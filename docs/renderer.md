# 渲染进程模块导览

主窗口和浮窗使用原生 ES 模块。HTML 先加载语言、额度格式化等共享脚本，再由入口注册交互并读取首屏数据。模块通过 [bridge.js](../src-tauri/src/bridge.js) 提供的 `window.codexAuth` 调用 Rust 后端。原生窗口限制导航和命令权限。

| 功能 | 从这里开始 |
| --- | --- |
| 主窗口初始化、状态通知、窗口显隐 | [app.mjs](../src/ui/app.mjs) |
| 账号卡片、详情与操作菜单 | [accounts.mjs](../src/ui/panel/accounts.mjs)、[details.mjs](../src/ui/panel/details.mjs)、[actions.mjs](../src/ui/panel/actions.mjs) |
| 登录、导入和导出 | [login.mjs](../src/ui/panel/login.mjs)、[transfer.mjs](../src/ui/panel/transfer.mjs) |
| 设置、诊断与操作反馈 | [settings.mjs](../src/ui/panel/settings.mjs)、[status.mjs](../src/ui/panel/status.mjs)、[feedback.mjs](../src/ui/panel/feedback.mjs) |
| 额度页面、全部账号总览与批量刷新 | [dashboard.mjs](../src/ui/panel/dashboard.mjs)、[overview.mjs](../src/ui/panel/overview.mjs)、[batch.mjs](../src/ui/panel/batch.mjs) |
| 浮窗、菜单栏面板与快捷操作 | [widget.mjs](../src/ui/widget.mjs)、[layout.mjs](../src/ui/widget/layout.mjs)、[controls.mjs](../src/ui/widget/controls.mjs) |
| 浮窗账号行、详情弹层与拖动排序 | [accounts.mjs](../src/ui/widget/accounts.mjs)、[popover.mjs](../src/ui/widget/popover.mjs)、[reorder.mjs](../src/ui/widget/reorder.mjs) |
| 共用列表、额度条与刷新调度 | [ui.mjs](../src/ui/shared/ui.mjs)、[meters.mjs](../src/ui/shared/meters.mjs)、[refresh.mjs](../src/ui/shared/refresh.mjs) |

## 更新规则

- 两个页面分别通过各自的 `context.mjs` 持有页面状态与控件引用。入口把渲染和刷新函数传给事件模块，避免业务模块反向导入入口。
- 账号 ID 决定卡片复用和排序。点击操作从最新快照查找账号。展开详情、打开菜单和拖动期间需要保留操作目标。
- 每个刷新队列只执行一次读取，同时最多保留一次后续读取。定时轮询复用正在执行的请求。手动刷新保留强制查询标记。隐藏窗口时停止轮询，回到前台再同步。
- 账号操作提交新快照后，主窗口丢弃此前发出的旧读取结果。额度总览也按请求顺序过滤过期结果，包括失败响应。
- [shared-quota.js](../src/ui/shared-quota.js) 负责额度与时间文案。仅缓存格式化器，在线状态、到期和重置时间按当前时间计算。
- 主进程在索引写入成功后发送 `account-quota` 通知。按账号 ID 更新额度或订阅字段，同时记录读取期间到达的变更，避免旧快照覆盖新值。批量刷新期间暂停重复拉取完整总览，结束后统一核对。
- macOS 界面使用主进程每分钟发出的额度通知。Windows 用量页和浮窗仍保留可见时的轮询。

## 验证

`npm run verify` 检查模块依赖、语法、文案和刷新队列。`npm run test:ui` 在隔离环境中加载实际页面，验证账号操作、额度、语言、焦点与拖动。批量测试在Playwright 浏览器页面中用 100、500、1000 个模拟账号核对总览读取次数、逐行更新、卡片复用和隐私显示。`npm run smoke:tauri` 另测系统 WebView 和原生窗口通信。
