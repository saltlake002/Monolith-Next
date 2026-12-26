# Monolith Desktop

一个 Windows 11 x64 桌面和一块 ESP32-P4 机箱副屏。两个前端可以独立运行，连接后共享硬件数据、AI 活动摘要与音频频谱。本仓库自带源码、依赖锁和设备协议，不需要在旁边放原仓库。

## 从哪里开始

- 桌面程序在 [crates/shell](crates/shell/src/main.rs)。CPU 组件显示温度，展开后看 GPU、功耗、显存或游戏帧率。AI 组件显示运行数或待处理标记，展开后看持续时间和今日 Token。设置 → 常规 → Monolith Studio 可以打开已运行的 Agent 控制台。
- 副屏 Agent 在 [host-agent-rs](host-agent-rs/src/main.rs)，负责本机硬件采集、USB、Studio、场景切换和 AI 信标。管理员采集端与普通权限的桌面分离。
- [monolith-ai](crates/ai/src/lib.rs) 统一 T3 额度窗口、时间和活动状态的解释。[monolith-bridge](crates/bridge/src/lib.rs) 在当前登录会话内传递最新数据。
- [firmware](firmware/README.md)、[protocol](protocol/schema.json) 和 [simulator](simulator/live.py) 保留现有设备链路。新桌面功能无需修改副屏协议。

## 构建

本机使用 Rust stable x86_64-pc-windows-gnu、llvm-tools、rustfmt、Clippy 和 Python 3.12。运行以下命令会检查并生成两个 Release 程序，不会停止进程、安装程序或连接串口。

~~~powershell
Set-Location D:\Project\Monolith
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -Check
~~~

单独使用 -DebugBuild 可快速生成调试版。构建脚本使用当前用户的 GNU 工具链和 LLD。-Check 覆盖格式、设备协议生成物、OTA 工具单测、桌面与两个新共享库的严格 Clippy，以及全工作区默认 Rust 测试。

### 只读诊断

~~~powershell
Set-Location D:\Project\Monolith
.\target\release\case-subscreen-agent.exe --check-ai
~~~

native 只计 Desktop / CLI，mirror 是原生库中 T3 的副本。T3 投影查询成功时，以 t3_codex 为准，即使结果为零。查询不可用才回退 mirror。codex_active 是去重结果。诊断不输出对话内容，不开启 Webhook，不连接设备。

### 兼容性与试用

保留 smooth.exe、case-subscreen-agent.exe 的原文件名、单实例规则及默认配置目录 %LOCALAPPDATA%\Smooth 和 %LOCALAPPDATA%\CaseSubscreen。原版还在运行时，直接双击可能只会激活旧程序。原版不认识共享数据通道，完整联动需要同一 Windows 会话内的新版本两端。

用新数据目录单独试用桌面，默认不接管任务栏和快捷键。试用仍会读取启用的本机数据源。若原任务栏替代程序在运行，两条悬浮栏可能重叠。试用结束时在同一 PowerShell 窗口执行下面的退出命令。

~~~powershell
$env:SMOOTH_HOME = Join-Path $env:LOCALAPPDATA 'Monolith\Trial'
& 'D:\Project\Monolith\target\release\smooth.exe' --try
~~~

~~~powershell
& 'D:\Project\Monolith\target\release\smooth.exe' --quit
Remove-Item Env:SMOOTH_HOME
~~~

正式接管时，桌面使用普通权限运行。确认旧程序已退出再切换，避免同时争用桌面或 USB。任务栏异常时可用与启动时相同的配置目录执行 smooth.exe --restore。手动安装、开机自启和固件写入不属于构建流程。

### 固件离线验证

~~~powershell
Set-Location D:\Project\Monolith\firmware
. D:\Tool\Espressif\env_idf61.ps1
$env:IDF_TARGET = 'esp32p4'
python "$env:IDF_PATH/tools/idf.py" build
python tools/check_lvgl_glyphs.py
python tools/check_ui_frames.py
~~~

ESP-IDF 6.1.1 构建输出在 firmware/build。QEMU 在本机的 D:\Tool\qemu 目录。上述命令不会刷写硬件。

见 [架构与取舍](docs/architecture.md) 了解来源、数据边界和实机验收项目。
