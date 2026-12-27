# Monolith Next · 开发入口

本目录记录新内核的实际交付进度。原始 [架构提案](design/architecture.md) 和 [实施与验收](design/verification.md) 保留当时的假设，阶段完成以本页和测试记录为准。

## 起点

| 本地提交 | 用途 |
|---|---|
| bae6161 | Gemini 玻璃外观参考。合成素材导出的三张 PNG 的 SHA-256 已存入 glass.sha256 |
| 60d0458 | 从旧工作区导入的 DeepSeek 灵动岛改动。原工作区未代为提交。该快照可单独审查 |
| ecd0a0a | 首批 S0 和 S1 工作。新 session 已接入现有 shell，沿用旧平台和渲染实现 |

[截图与灵动岛交互样稿](prototypes/index.html) 包含 Gemini 交付的六个离线页面。页面不读取真实剪贴板。DeepSeek 的硬件显示、文本和图片预览优化已接入桌面。

当前为独立 Git 仓库，分支 next，无远程。原版与 Next 共用程序标识和默认数据位置，独立源码目录不提供运行时隔离。验证构建不启动桌面、不部署、不切换自启。

## 已核查的边界

- 保留灵动岛、截图入岛、剪贴板拖放和副屏通信。旧任务栏的显示入口已收缩。BarLease 还影响 Agent 的 Pixel Bar 和播放状态，拆分前须验证桥接两端。此次仅抽查关键路径。
- crates/session 只依赖标准库。桌面状态、屏幕选择、触边意图、收起等待和光学刷新时机都可用显式输入测试。窗口创建、焦点、设备和图形资源留在 Windows 层。
- 全局控制中心快捷键在可用屏存在时注册，按指针所在受管屏选择目标，指针不在受管屏才查前台窗口。指向全屏视频时拒绝展开，另一屏仍可用。系统按全局组合键分发，视频所在屏上被拒绝的按键不会重新转发。识别到游戏时整体让位。
- 贴边只处理输入。顶部 6 个逻辑像素内可唤回，中心宽度两侧各放宽 12，深度不超过 5、连续停留至少 190 毫秒才触发软预览。采样频率影响实际触发时间。
- 每屏在布局后统一安排光学刷新。关闭时允许最后一帧，隐藏时撤销刷新期限，全屏和游戏抢占时停止并清理。无法排除自身窗口时退回纯色。隐藏后贴边检测仍会运行。软件取景、镜片映射、模糊和折射已移至单独的工作线程。默认软件路径由 UI 上传结果。实验性 D3D11 路径在后台计算并直接提交交换链。见 [桌面玻璃实现与测量](optics.md)。

## 可复验的检查

在仓库根目录运行

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -CheckGlass -Check -DebugBuild -StageOnly
node docs/next/design/verify.mjs
~~~

单独传 -CheckGlass 可只跑离线导出和比对。使用新输出目录，防止误读旧图。还原参考提交时给不同源码树分别设置 CARGO_TARGET_DIR。字体、驱动、系统版本会影响逐字节结果，出现差异先同机重放两版并保留图片，禁止直接覆盖基线。

2026-12-28 本机检查通过。三个静态参考图一致。Rust 常规测试通过，另有真实硬件基线和系统游戏记录两项环境测试被忽略。四项光学实验单独运行。OTA 工具 5 项通过。Node 的 28 项只检查设计模型。还需验证真机焦点、双屏不同缩放、游戏进出、动态画质和空闲开销。

## 后续顺序和所有权

1. 核心维护者继续验证双屏交互、全屏和锁屏抢占、应用到屏幕的延迟与空闲功耗。硬件光学已通过本机合成样本对照。默认软件路径保留，待验证多适配器与稳定运行成本。
2. 核心维护者负责原生截图冻结、选区、复制、入岛、拖拽和贴图。现有截图预览仍由外部截图触发。桥接、权限和发布也归核心维护者。
3. [DeepSeek 任务单](deepseek.md) 覆盖硬件卡片、剪贴板预览和兼容性回归，按三批执行。[Gemini 任务单](gemini.md) 覆盖六个离线交互页面和总体验收。两份工作单均直接使用 Monolith-Next 的 next 分支，脚本按各自的文件清单导出补丁。核心维护者单独审查并提交。

## 协作检查

在仓库根目录用 PowerShell 运行。Status 显示允许提交的文件范围，Check 检查交付内容，Export 导出相对当前 HEAD 的补丁并验证可应用性。补丁保存在 target/handoff。导出不会更改共享暂存区，不会自动应用或提交。名单限制导出的路径，无法阻止编辑器直接修改其他文件，审查时仍需检查实际差异。

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner ds -Mode Status
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner gemini -Mode Status
~~~
