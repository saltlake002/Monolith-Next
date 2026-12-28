# 桌面进程轻量性能诊断

`scripts/profile-desktop.ps1` 是面向 Windows PowerShell 5.1 的只读性能诊断脚本，用于按场景手动观测 `dist\Monolith.exe` 主桌面进程的 CPU、内存、线程、句柄、USER/GDI 趋势以及 GPU 内存占用。

脚本只读取操作系统级进程计数器：不采集剪贴板、窗口内容、像素或本地数据，不修改配置、环境变量或自启状态；仅在显式指定 `-CsvPath` 时写入 CSV 文件。

## 目标进程定位

默认不传 `-ProcessId` 时，脚本通过 `Win32_Process` 精确定位当前仓库 `dist\Monolith.exe` 对应的主桌面进程：

- 仅匹配规范化路径严格等于 `<repo>\dist\Monolith.exe` 的进程，排除安装目录（如 `C:\Program Files\Monolith\Monolith.exe`）、`target\` 产物、路径不可读的提权进程以及其他可执行文件。
- 仅允许主桌面启动模式（无参数，或仅包含 `--try`、`--desktop`、`--display`），自动排除 `--watch`、`--guard`、`--agent`、`--companion`、`--collector-worker`、`--collector-parent`、`--check-ai`、`--studio` 等子角色。
- 若同时存在多个符合条件的主桌面进程（例如常规模式与 `--try` 并行），脚本不会猜测，而是列出候选 PID 并要求通过 `-ProcessId` 指定。

## 用法

在仓库根目录运行（PowerShell 5.1）：

~~~powershell
# 默认定位 dist\Monolith.exe，采样 30 秒，间隔 1 秒
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\profile-desktop.ps1

# 指定场景标签、时长、间隔并导出 CSV（输出目录建议放在仓库外或 target/ 下）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\profile-desktop.ps1 `
  -Scenario idle-capsule -DurationSeconds 60 -IntervalSeconds 1 -CsvPath .\target\profile-idle.csv

# 指定进程号，仅输出摘要（适合长时采样）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\profile-desktop.ps1 `
  -ProcessId 12345 -DurationSeconds 120 -IntervalSeconds 2 -Quiet
~~~

### 主要参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| `-ProcessId` (`-Id`) | 自动定位 | 直接指定目标 PID，跳过 `dist\Monolith.exe` 自动筛选 |
| `-DurationSeconds` (`-Duration`, `-Seconds`) | `30` | 总采样时长（秒，范围 `1..86400`） |
| `-IntervalSeconds` (`-Interval`) | `1` | 采样间隔（秒，范围 `0.2..3600`，且不大于总时长） |
| `-CsvPath` (`-Csv`, `-OutputCsv`) | 不写入 | 可选 CSV 输出路径（UTF-8，含基准行 `Sample=0` 与全部间隔样本） |
| `-Scenario` | 空 | 可选场景名称，写入终端头部与 CSV `Scenario` 列便于对照 |
| `-ExecutablePath` | `dist\Monolith.exe` | 覆盖默认匹配的可执行文件路径 |
| `-Quiet` | 关闭 | 省略逐次采样行，只打印头部信息与最终汇总 |

`-Verbose` 可额外输出被跳过进程的具体排除原因。

## 推荐手动场景

手动运行脚本后，在采样窗口内执行单一场景，避免混合操作干扰判断：

1. **空闲胶囊**：桌面静置 30–60 秒，确认整机归一 CPU、单核 CPU 与内存处于低位且无漂移。
2. **控制中心与玻璃刷新**：反复展开/收起控制中心或悬停动画，对照默认软件路径与启动前手动启用 `MONOLITH_GPU_GLASS=1` 的 CPU 与 GPU 内存差异。
3. **截图、标注与贴图回归**：连续执行数次截图、贴图并全部关闭，重点检查 `USER/GDI Trend` 是否回落到基线（`flat` 或 `returned-to-baseline`），以及 `PrivateMiB`、`Handles` 是否持续单调上升。

## 指标与方法

- **整机归一 CPU (`CpuSystemPct`) / 单核 CPU (`CpuSingleCorePct`)**：通过 `GetProcessTimes`（回退 `Process.TotalProcessorTime`）与高精度计时器计算区间差值。单核 CPU 按单个逻辑核心折算（多线程并发时可超过 `100%`）；整机归一 CPU 为单核 CPU 除以逻辑处理器总数（与任务管理器口径一致）。汇总中同时给出区间均值与全程总计 `overall`。
- **私有内存 (`PrivateMiB`) / 工作集 (`WorkingSetMiB`)**：分别取 `PrivateMemorySize64`（私有提交字节）与 `WorkingSet64`（总工作集），按 `1 MiB = 1048576 B` 换算。
- **线程 (`Threads`) / 句柄 (`Handles`)**：取当前进程活跃线程数与内核句柄数。
- **USER / GDI 趋势**：以最小只读权限 `PROCESS_QUERY_LIMITED_INFORMATION` 打开进程句柄并调用 `GetGuiResources`。汇总给出起止值、净变化、最小/最大值及趋势标签（`flat`、`returned-to-baseline`、`rising`、`rising (monotonic)`、`falling`）和折算变化速率。
- **GPU 专用 / 共享内存 (`GpuDedicatedMiB` / `GpuSharedMiB`)**：通过语言无关的 CIM 类 `Win32_PerfRawData_GPUPerformanceCounters_GPUProcessMemory` 按 `pid_<PID>_%` 聚合该进程在所有物理适配器上的 `DedicatedUsage` 与 `SharedUsage`。

## 限制与柜台缺失

- **柜台缺失容错**：若目标机器缺少 GPU 性能计数器类、WMI/CIM 查询报错、目标进程尚未创建 GPU 上下文、或受限环境下无法加载 `GetGuiResources` / 打开进程句柄，脚本不会中止，而是将缺失项显示为 `N/A`（CSV 对应单元格留空），并在末尾 `Counter Notes` 说明原因。
- **单进程视角**：数据仅覆盖目标进程自身，不包含 `dwm.exe` 合成开销、显卡驱动内核开销以及独立运行的 Agent 或 `--watch` 守护进程。
- **离散采样与口径差异**：周期快照可能错过短于 `IntervalSeconds` 的瞬时尖峰；采样间隔过短（如 `< 0.5s`）时，脚本每次查询 CIM 自身也会引入少量系统负载。`PrivateMiB` 对应私有提交内存（Private Bytes），通常略高于任务管理器默认显示的“专用工作集”；GPU 内存为 WDDM 进程级报告值，不代表实际帧率或整机功耗。
- **进程提前退出**：若目标进程在采样期间退出，脚本会提前结束循环并输出已采集样本的汇总与 CSV。

## 桌面内部计数器

可选的进程环境变量 `MONOLITH_PROFILE=1` 在桌面启动时开启内部测量。默认关闭。只在已有消息循环唤醒时写入，最多十分钟，每秒至多一行，文件为桌面数据目录内的 `desktop-performance.csv`。每次开启都会覆盖上次记录。常规启动无需修改配置。

- `loop_turns`、`timers`、`edge_checks`、`view_refreshes`、`settle_us` 分别累计消息循环次数、到期定时器、贴边检查、每屏刷新调用和 UI 更新耗时。
- `glass_requests`、`unchanged`、`rendered`、`gpu_frames`、`glass_worker_us`、`failures` 来自背景玻璃采样线程，独立的涟漪和桌面合成器不计入。取两个时间点的差值可核查隐藏或游戏期间是否停止采样。`reserved_bytes` 为当前镜片资源预算。
- `last_capture_us` 从进入截图准备到提交冻结底图。它包含抓屏和申请焦点，不包含物理键盘延迟、随后绘制工具栏或屏幕扫描时间。未成功启动时保持上次值，初始为零。
- `game`、`invisible` 是采样瞬间的状态。没有窗口标题、截图、坐标、按键内容或剪贴板数据。
