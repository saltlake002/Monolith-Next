# Monolith Desktop

Windows 11 x64 桌面与 ESP32-P4 机箱副屏共用一个入口 [Monolith.exe](dist/Monolith.exe)。主界面沿用 Smooth 的 Windows Composition 实时玻璃、动态取色、弹簧动画和多屏布局。Windows 关闭透明效果时会使用实色背景。

## 先试用

在普通权限 PowerShell 中运行。试用默认使用独立目录 %LOCALAPPDATA%\Monolith\Trial，不注册全局快捷键，不自动启动副屏服务或同步外观。若已设置 SMOOTH_HOME，则该目录优先。试用会读取本机数据源，若同时运行正式实例，两者的灵动岛可能重叠。

~~~powershell
Set-Location D:\Project\Monolith
.\dist\Monolith.exe --try --display
~~~

结束试用可从界面退出，或在同一环境中运行下列命令。

~~~powershell
.\dist\Monolith.exe --quit --try
~~~

试用仍能控制已经运行的兼容 Agent。手动点击启动、改配置或操作设备会产生实际效果。没有 Agent 时面板只提供本机概览和启动按钮。旧版 Agent 运行时保留 Studio 入口，完整控制需要新版 Agent。

## 日常使用

- 正式切换前先退出原版 Smooth 与旧副屏 Agent，避免桌面、串口和开机启动项冲突。普通权限双击 Monolith.exe 使用原桌面配置，桌面始终显示顶部灵动岛；不再提供完整任务栏形态，也没有桌面模式切换。Windows 任务栏、开始菜单和系统快捷键保留。已有 Agent 会继续运行。配置了 MonolithAgent 计划任务时，桌面会让计划任务启动副屏服务，避免普通权限实例抢先占用串口。没有此任务时桌面会启动自己的副屏服务，退出桌面时一并关闭。
- 单击顶部胶囊或按 **Ctrl + Alt + Space** 打开控制中心，右击胶囊进入设置。若快捷键被占用，仍可用鼠标打开；试用模式不注册该快捷键。全屏时胶囊自动避让，快捷键暂停。控制中心可查看 CPU、GPU 与 AI 状态、搜索应用和命令、控制播放与音量、切换副屏自动场景。
- 点击控制中心右上角的搜索按钮进入搜索，可启动应用或执行内置命令。点击音乐卡片里的封面（无播放时为卡片右侧的主面板按钮）进入主面板，可使用媒体控制、计时与专注，以及已开启的暂存箱、待办、通知和日历。通知、验证码、截图和音量变化仍以顶部胶囊短暂提示。
- 点击控制中心的 CPU 或 GPU 卡片进入处理器详情（含 GPU 读数），点击 AI 卡片查看 AI 详情；也可在搜索中选择“内存”“存储”“网络”等命令结果打开对应详情。从控制中心底部的副屏卡片或 **设置 → 机箱副屏** 进入副屏设置，也可运行 Monolith.exe --display；设置页顶部的 CPU、GPU、内存和 AI 概览同样可以点击查看详情。
- 灵动岛隐藏后，将鼠标移到屏幕上沿即可唤回。在上沿中央停留约四分之一秒，控制中心会自动展开，移开后收起。点击或快捷键打开的面板仍可保持展开。可在 **设置 → 灵动岛** 调整自动隐藏。
- 实时玻璃模式在胶囊和控制中心可见时读取外沿四条窄带的颜色，按弧面方向重映射到边缘。取色数据只在内存中用于绘制，不保存或上传。纯色模式、壁纸模式和全屏避让时不做桌面取色。
- 玻璃面板提供监控、音乐、画廊、AI、用量五页切换，支持亮度、表盘、旋转、温度提醒、自动场景、空闲延时和图库槽位。确认状态仅指页面与表盘。清除 AI 提醒不会批准任务。
- 打开“自动切换场景”后，可选游戏、AI 或音乐优先，手动停留可选 8 秒、30 秒、2 分钟或 10 分钟。临时锁页可选 5、15 或 60 分钟，也可提前解除。夜间降亮单独开启，23 时至次日 7 时将亮度限制在 35% 以内。
- 控制中心的 AI 卡片会显示活动任务、今日用量和额度；点击卡片查看详情。启用 T3 任务通知后，可从列表进入对应会话。额度按本地缓存更新，耗尽时标注服务和窗口。运行 Monolith.exe --check-ai 可只读核对来源、活动数和额度状态。
- “同步外观”立即应用桌面的深浅模式和强调色。“跟随桌面外观”默认关闭，开启后在桌面外观改变或新 Agent 上线时同步。手动修改会保留到下次同步。玻璃效果用于 Windows 桌面，副屏保留原生 LVGL 界面。
- 高级操作保留在 Monolith Studio，包括图库上传、设备诊断、硬件权限与固件维护。Studio 中的开机任务只管理副屏服务。桌面开机启动由常规设置管理。
- --desktop 只启动桌面，--agent 独立启动副屏服务，--agent --studio 打开高级控制台，--quit 退出当前配置的桌面，--restore 恢复旧版隐藏的 Windows 任务栏。配置仍存放在 %LOCALAPPDATA%\Smooth 和 %LOCALAPPDATA%\CaseSubscreen。卸载保留共享数据。

## CPU 温度、频率和功耗

本机 Ryzen 处理器通过 PawnIO 读取这些数据。普通权限下 CPU 使用率仍有值，其余三项可能缺失。桌面及托盘以普通权限运行，独立的代理与采集进程通过 MonolithAgent 登录任务获得管理员权限。只有受保护的安装副本参与高权限启动。

在 Monolith 根目录执行下列命令可安装并立即接管副屏服务。Windows 会请求管理员授权。执行前请结束图库上传和固件升级。该命令不会重启桌面或修改旧项目的计划任务。

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\host-agent-rs\scripts\install_autostart.ps1 -Mode Install -ExePath .\dist\Monolith.exe -StartTask
~~~

任务使用 C:\Program Files\Monolith\Monolith.exe --autostart。桌面的“随 Windows 启动”控制当前用户的 Run 项。Studio 的自启选项单独管理 MonolithAgent。更新开发版后，可在 Studio 中更新安装件，或重新运行上方命令。旧版 CaseSubscreenAgent 需要保持禁用，避免发生单实例冲突。

## 构建与只读诊断

本机使用 Rust stable x86_64-pc-windows-gnu、llvm-tools、rustfmt、Clippy 和 Python 3.12。构建无需原仓库，不安装程序、不接管桌面、不连接串口。

~~~powershell
Set-Location D:\Project\Monolith
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -Check
.\dist\Monolith.exe --check-ai
.\dist\Monolith.exe --agent --demo --once
~~~

-Check 覆盖格式、设备协议生成物、OTA 工具单测、桌面与共享库的严格 Clippy 和工作区默认 Rust 测试。发布目录只需一个 exe。target\release 中另有兼容旧安装流程的 case-subscreen-agent.exe。-DebugBuild 生成调试版，不更新 dist。-StageOnly 只生成 target 下的构建产物，适用于 dist 正在使用的情况。

--check-ai 的 native 只计 Desktop 和 CLI，mirror 是原生库中的 T3 副本。T3 投影查询成功时以 t3_codex 为准，失败才回退 mirror。codex_active 是去重结果。诊断不输出对话内容，不开启 Webhook，不连接设备。--agent --demo --once 输出一帧模拟数据后退出。

## 固件离线验证

~~~powershell
Set-Location D:\Project\Monolith\firmware
. D:\Tool\Espressif\env_idf61.ps1
$env:IDF_TARGET = 'esp32p4'
python "$env:IDF_PATH/tools/idf.py" build
python tools/check_lvgl_glyphs.py
python tools/check_ui_frames.py
~~~

ESP-IDF 6.1.1 构建输出位于 firmware/build。本机 QEMU 位于 D:\Tool\qemu。上述命令不会刷写硬件。

见 [第三阶段场景、AI 和桌面联动](docs/phase3.md) 了解优先级、提醒规则与实机验收方法。

见 [第二阶段实施与离线验收](docs/phase2-results.md) 了解界面改动、画廊上传和候选版本验证结果。

见 [第一阶段实测与复测方法](docs/phase1.md) 了解开销、故障恢复和验证边界。

见 [架构与取舍](docs/architecture.md) 了解来源、数据边界和实机验收项目。
