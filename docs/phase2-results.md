# Monolith 第二阶段实施与离线验收

2026-12-27 · Windows 11 x64 · 基线 `4e0922a` · [原实施方案](phase2-gemini.md)

三批代码已在本机完成。Windows 和 ESP32-P4 候选版均已编译，未安装、未刷写。原有启动项、快捷方式、硬件提权路径和串口协议保持原状。正式桌面与受保护安装件的 SHA-256 仍为第一阶段的 `A3BC6B520538B6CEBFF2A1B4BDE55780AC382A0BF4FF54ACCBBE4A6CB851801B`。

## 改动和使用方式

| 批次 | 本地提交 | 主要变化 |
| --- | --- | --- |
| A 桌面 | `98247d6` | 保留 Smooth 的系统玻璃。在机箱副屏页固定四项读数、五页切换、亮度、自动场景的顺序。按模式显示快捷操作，区分服务未启动、等待数据、演示、USB 离线、待确认和已连接。区分有效零值与缺失，外观同步分为单次和跟随 |
| B Studio | `c14184d` | 九页中文导航，保留 1–9 快捷键。断连清理预览，维护与画廊操作互斥。选择文件或拖入素材只暂存路径，核对目标后点“上传素材”。占用槽位的覆盖、删除和清空须在 4 秒内再次确认。切页、连接代次改变、槽位清单变化或超时会使确认失效 |
| C 实体副屏 | `acd2954` | 五个 88 × 76 触摸区保留，选中项改用圆角底色和短标记。AI 页把状态和计时移到矩阵上方，满一小时切换为时分，满百小时显示整小时。用量页把总量与周期相邻放置，处理大数缩写、长名称和缺失值 |

页面确认只覆盖模式及表盘。切换素材的请求不表示设备已显示对应图片。清除 AI 提醒不会授权任务。动态 GIF 对应 LIVE，静态图使用 01–10 或自动分配空槽。

## 验证结果

- Windows 的格式检查、协议生成物核对、桌面及共享库严格 Clippy、254 项默认 Rust 测试、5 项 Python OTA 工具测试及发布构建均通过。未执行默认忽略的管理员硬件长测与本机游戏历史测试。
- 桌面离屏测试覆盖中英文、深浅模式、透明开关、100% / 150% / 200% 三种缩放和五种页面。检查首屏位置、测量边界、控件可用性、焦点迁移及数据状态。导出 6 张示例。
- Studio 用 Direct2D 和 WIC 离屏绘制九页，另覆盖上传中、长路径、失败、覆盖确认、维护忙碌及两种断连场景，共 15 张图。额外测试覆盖导航按键、控件区域、槽位资格和旧确认失效。测试未对实机发送操作。
- ESP-IDF 6.1.1 构建成功。字形审计覆盖 8 个自定义字体及 Montserrat，缺字为零。QEMU 验证 72 张表盘帧和 10 张场景帧、滑动、动效、帧规划、协议向量、触摸区域及计时和数值边界。
- 先只改导航并导出原始帧。82 帧逐一对照，前 1844 行均相同，后 76 行均有变化。核对深浅两种主题的五个选中位置后更新 72 项整帧哈希。最终重新比对，72 张表盘及深浅主题的监控、音乐、画廊主体仍逐字节相同。AI 和用量页更新了布局与模拟数据，示例中的额度及任务不代表真实账户。
- 首轮固件整帧校验因底栏变化按预期报差异，最终原校验通过。ESP-IDF 曾提示当前终端 Unicode 环境，未影响构建。下方命令只为当前 PowerShell 设置 UTF-8。

## 离线复测

在项目根目录执行。每轮使用新目录，原始帧导出拒绝覆盖同名文件。每条命令退出码应为零。

~~~powershell
Set-Location D:\Project\Monolith
$dest = Join-Path $PWD ("target\phase2\retest-" + (Get-Date -Format yyyyMMdd-HHmmss))
$env:MONOLITH_EXPORT_DISPLAY = Join-Path $dest desktop
$env:MONOLITH_EXPORT_STUDIO = Join-Path $dest studio
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -Check -StageOnly
Set-Location firmware
. D:\Tool\Espressif\env_idf61.ps1
$env:PYTHONUTF8 = "1"
$env:IDF_TARGET = "esp32p4"
python "$env:IDF_PATH/tools/idf.py" build
python tools/check_lvgl_glyphs.py
python tools/check_ui_frames.py --export "$dest\firmware" --save-raw "$dest\firmware\faces82.raw"
~~~

本机证据目录为 `D:\Project\Monolith\target\phase2`。原始基线在 `before\firmware\faces82.raw`，最终候选在 `after\verified\faces82.raw`。每帧 440 × 1920 × 3 字节，顺序同 `firmware/tests/faces.sha256` 及后续深浅各五页。Windows 图位于 `after\desktop` 和 `after\studio`，固件图和日志位于 `after\verified`，Windows 日志为 `after\windows-check.log`。这些是本地构建证据，清理 target 会删除它们。

| 构建产物 | SHA-256 |
| --- | --- |
| `target\release\monolith.exe` | `2300B984EABB241C972FCA047810AC9D520CE58278534286E33707C153AABA70` |
| `firmware\build\case_subscreen_monitor.bin` | `938272F3688F937284BAAD0B30183EDBA73900D83DA1A611D208043DA34B992D` |

## 实机待验与回退

建议先单独验收 Windows 端，保留原固件。确认真实壁纸玻璃、实色回退、双屏不同 DPI、键鼠焦点、亮度松手单次提交、断线重连、硬件读数、画廊真实上传和维护互斥。再单独确认固件更新，检查五页触控、旋转、滑动、全屏画廊和长期刷新。系统睡眠、独占全屏及 [常驻开销复测](phase1.md) 仍需在部署后进行。离屏图使用模拟状态，无法验证真实桌面背景合成及设备响应。

当前无需回退。若后续分批部署，更新前留存原 Windows 安装件并核验设备备份。需要撤回时先回退最近更新的端。固件用对应设备已验证的旧固件或备份恢复，Windows 同时恢复桌面和受保护安装件，保留现有开机任务与共享配置。源码可按 C、B、A 的顺序分别撤销。
