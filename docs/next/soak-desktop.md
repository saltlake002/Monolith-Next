# 桌面长时资源浸泡检查（Soak Check）

`scripts/soak-desktop.ps1` 构建在现有 [profile-desktop.ps1](profile-desktop.md) 之上，面向 Windows PowerShell 5.1，对已安装或本地暂存的 Monolith 主桌面进程执行可重复的只读长时资源浸泡检查。

脚本严格保持只读：

- 不模拟键鼠输入、不触碰窗口焦点或界面控件。
- 不修改配置文件、注册表、环境变量或自启状态。
- 不启动、重启或终止任何进程。
- 不读取剪贴板、屏幕像素、窗口标题或用户数据目录内容。
- 实时采样仅写入 CSV（默认落盘到 `%TEMP%\monolith-soak\`，不污染仓库目录；也可通过 `-CsvPath` 指定路径）。

## 目标进程定位与 PID 身份/重启守卫

实时模式下，脚本先定位唯一的主桌面进程，再将其显式 PID 交给 `scripts/profile-desktop.ps1` 采样，全程执行显式身份与重启守卫：

- **默认路径集合（`-Target`）**：
  - `Auto`（默认）：扫描已安装路径（`%LOCALAPPDATA%\Programs\Monolith\Monolith.exe`、`%ProgramFiles%\Monolith\Monolith.exe`）与仓库暂存路径（`<repo>\dist\Monolith.exe`）。仅当唯一命中主桌面进程时启动；若同时命中多个（例如已安装版与 `dist\Monolith.exe` 并存），脚本不会猜测，而是列出候选 PID、路径与启动时间后以退出码 `4` 退出。
  - `Installed`：仅匹配已安装桌面路径（用户安装目录或 `Program Files`）。
  - `Staged`：仅匹配当前仓库 `dist\Monolith.exe`。
  - 也可通过 `-ProcessId <PID>` 或 `-ExecutablePath <path>` 直接指定目标。
  - 自动排除 `--watch`、`--guard`、`--agent`、`--companion`、`--collector-worker`、`--collector-parent`、`--check-ai`、`--studio` 等子角色进程。若已安装桌面以管理员权限运行而当前终端未提权，`Win32_Process` 无法读取其命令行且 `GetGuiResources` 可能被拒绝；请以同级权限运行或显式传入 `-ProcessId`。
- **PID 身份与重启守卫**：
  - 采样前记录目标进程的 `ProcessId`、`ExecutablePath` 与高精度创建时间（`GetProcessTimes` 的 100ns UTC `CreationFileTime`），并以最小只读权限 `PROCESS_QUERY_LIMITED_INFORMATION` 持有进程句柄。
  - 采样结束后核验原句柄未退出（`GetExitCodeProcess == STILL_ACTIVE`），且当前 `ProcessId` 的创建时间与可执行路径与采样前完全一致（防止进程崩退后 Windows 复用相同 PID）。
  - 若检测到目标提前退出，脚本会继续扫描同路径下新启动的主桌面进程，以区分“提前退出”与“发生重启”。
  - 同时校验 CSV 完整性：仅包含单一 `ProcessId`（且与预期一致）、`Sample` 严格递增、`ElapsedSec` 与 `Timestamp` 单调不回退、实际采集时长覆盖预期时长。离线分析模式（`-InputCsv`）同样执行 CSV PID 与单调性校验，并支持 `-ExpectedProcessId` 与 `-ExpectedDurationSeconds`。

## 统计方法与缺失计数器语义

脚本基于 `profile-desktop.ps1` 导出的 CSV，剔除预热阶段（`ElapsedSec < WarmupSeconds`）后，对 6 项核心资源指标分别计算：

1. `Handles`（内核句柄数）
2. `GdiObjects`（GDI 对象数）
3. `UserObjects`（USER 对象数）
4. `PrivateMiB`（私有提交内存，MiB）
5. `GpuDedicatedMiB`（GPU 专用内存，MiB）
6. `GpuSharedMiB`（GPU 共享内存，MiB）

### 预热后早期/晚期中位数与滚动窗口

- 仅使用 `ElapsedSec >= WarmupSeconds` 的有效样本。
- 将预热后有效样本按均匀步长切分为 `RollingWindows`（默认 `5`）个等宽滚动窗口，窗口宽度为 `EdgeWindowFraction`（默认 `25%`，至少 2 个样本且保证首尾窗口不重叠）：
  - 第 1 个滚动窗口即**早期窗口（Early Window）**，其样本中位数为 `EarlyMed`。
  - 最后一个滚动窗口即**晚期窗口（Late Window）**，其样本中位数为 `LateMed`。
  - 中位数抗单点尖峰干扰，输出净增量 `Delta = LateMed - EarlyMed` 以及按首尾窗口中点时间差折算的每小时增速 `Rate/hr`。

### 持续增长告警（Sustained Growth）

仅当某指标**同时满足**以下条件时触发 `ALERT`：

1. **增量越界**：`Delta = LateMed - EarlyMed >= ThresholdDelta`（默认：`Handles +25`、`GDI +10`、`USER +10`、`Private +16 MiB`、`GPU Dedicated +16 MiB`、`GPU Shared +16 MiB`）。
2. **滚动趋势持续上升**：相邻滚动窗口中位数的上升步数占比达到 `MinRisingFraction`（默认 `>= 50%`，5 窗口时至少 2 步上升），且上升步数严格大于下降步数。
3. **后半段未企稳**：后半程增量 `LateMed - MidWindowMed > 0`。

借此区分“持续泄漏（`sustained-growth`）”与“一次性缓存抬升后保持平稳（`step-plateau (not sustained)`）”或“短暂尖峰后回落（`flat` / `within-threshold`）”。

### 缺失计数器一律记为 `UNKNOWN`

- CSV 中留空、`N/A`、`unknown`、缺失列，或某指标在预热后的有效样本数少于 `MinPostWarmupSamples`（默认 `6`）、覆盖率低于 `MinCounterCoverage`（默认 `50%`）、或早期/晚期边缘窗口有效样本不足 2 个时，该指标明确标记为 `UNKNOWN`。
- `UNKNOWN` 绝不按 `0` 填充，也不会静默计为 `PASS`；当无告警但存在 `UNKNOWN` 指标时，脚本以退出码 `2` 明确提醒观测覆盖不完整。

## 退出码

优先级自高到低为 `4 > 3 > 1 > 2 > 0`：

| 退出码 | 结论 | 含义 |
|---|---|---|
| `0` | `PASS` | PID 身份/重启守卫通过，6 项指标均有效且无持续增长 |
| `1` | `ALERT` | PID 守卫通过，至少 1 项指标检测到持续增长 |
| `2` | `UNKNOWN` | PID 守卫通过且可用指标无告警，但至少 1 项指标缺失或有效覆盖不足 |
| `3` | `PID_GUARD_FAILED` | 进程提前退出、重启、PID 复用身份变化，或 CSV PID/单调性/时长校验失败 |
| `4` | `ERROR` | 参数非法、未找到或命中多个目标进程、缺少输入文件或运行期 I/O 错误 |

## 用法

在仓库根目录通过 Windows PowerShell 5.1 运行：

~~~powershell
# 1. 标准长时浸泡（默认 30 分钟：1800s，每 5s 采样，预热 180s）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\soak-desktop.ps1

# 2. 明确指向已安装桌面（排除 dist\Monolith.exe）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\soak-desktop.ps1 -Target Installed

# 3. 快速烟雾模式（默认 60s，每 2s 采样，预热 10s；可叠加自定义参数）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\soak-desktop.ps1 -Smoke

# 4. 指定目标 PID、自定义时长与 CSV 路径（并输出逐行采样）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\soak-desktop.ps1 `
  -ProcessId 12345 -DurationSeconds 900 -IntervalSeconds 5 -WarmupSeconds 90 `
  -CsvPath .\target\soak-900s.csv

# 5. 离线复算已有 CSV（支持自定义预热、阈值与预期 PID/时长守卫）
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\soak-desktop.ps1 `
  -InputCsv .\target\soak-900s.csv -WarmupSeconds 90 -ExpectedProcessId 12345 -ExpectedDurationSeconds 900
~~~

### 主要参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| `-ProcessId` (`-Id`) | 自动定位 | 实时模式直接指定目标 PID |
| `-Target` | `Auto` | 实时模式自动发现范围：`Auto`（已安装 + 暂存）、`Installed`（仅已安装）、`Staged`（仅 `dist\Monolith.exe`） |
| `-ExecutablePath` | 无 | 实时模式精确匹配指定可执行文件路径 |
| `-Smoke` | 关闭 | 启用短时烟雾默认配置：`60s` 时长、`2s` 间隔、`10s` 预热（仍可被显式参数覆盖） |
| `-DurationSeconds` | `1800` | 总采样时长（秒，默认 30 分钟；`-Smoke` 时默认 `60`） |
| `-IntervalSeconds` | `5` | 采样间隔（秒；`-Smoke` 时默认 `2`） |
| `-WarmupSeconds` | `180` / 自动 `10%` | 预热时长（秒）；未显式指定时，标准 1800s 为 `180s`，`-Smoke` 为 `10s`，自定义时长或离线分析默认按总时长的 `10%` 自动计算 |
| `-CsvPath` | `%TEMP%\monolith-soak\...` | 实时模式 CSV 输出路径 |
| `-Scenario` | `soak` / `soak-smoke` | 写入 CSV `Scenario` 列的标签 |
| `-ShowSamples` | 关闭 | 实时模式下同时打印 `profile-desktop.ps1` 的逐次采样行 |
| `-InputCsv` | 无 | 离线分析模式：直接读取已有 CSV（不启动实时采样） |
| `-ExpectedProcessId` | 无 | 离线模式可选：校验 CSV 中 `ProcessId` 与此值一致 |
| `-ExpectedDurationSeconds` | 无 | 离线模式可选：校验 CSV 采集时长覆盖预期时长 |
| `-RollingWindows` | `5` | 滚动窗口个数（`3..20`） |
| `-EdgeWindowFraction` | `0.25` | 早期/晚期与滚动窗口宽度占预热后样本比例（`0.10..0.50`） |
| `-MinPostWarmupSamples` | `6` | 单指标有效评判所需的最小预热后样本数 |
| `-MinCounterCoverage` | `0.50` | 单指标预热后有效样本最低覆盖率 |
| `-MinRisingFraction` | `0.50` | 判定持续增长所需的滚动窗口上升步数最低占比 |
| `-MaxHandlesDelta` | `25` | `Handles` 持续增长阈值 |
| `-MaxGdiDelta` | `10` | `GdiObjects` 持续增长阈值 |
| `-MaxUserDelta` | `10` | `UserObjects` 持续增长阈值 |
| `-MaxPrivateMiBDelta` | `16.0` | `PrivateMiB` 持续增长阈值 |
| `-MaxGpuDedicatedMiBDelta` | `16.0` | `GpuDedicatedMiB` 持续增长阈值 |
| `-MaxGpuSharedMiBDelta` | `16.0` | `GpuSharedMiB` 持续增长阈值 |
