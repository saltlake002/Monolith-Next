# DeepSeek 工作单 v2　从 DS-02 接着做，连续做到 DS-09

**你现在要打开的唯一工程是 `D:\Project\Monolith-Next`，分支是 `next`。就在这个目录原地改下面列出的文件。**

旧版工作单里“独立副本”四个字已撤销。Codex 已经从旧项目建立了 Monolith-Next。你无需再创建任何工程、目录副本、克隆、工作树或分支。本文覆盖旧版关于只做一项、改动范围、提交方式的要求。只把本文作为本轮任务书，架构文档作为参考。

**先读这一页，再直接执行。** 你负责 3 批 9 项。DS-01 的现有代码已通过本机验收。核对它还在，然后执行 DS-02 至 DS-09。每批结束检查一次，全部完成后统一交一个补丁。不用每完成一个小项就等用户回复。

## 第一步　复制执行以下 PowerShell

~~~powershell
Set-Location -LiteralPath 'D:\Project\Monolith-Next'
Get-Location
git rev-parse --show-toplevel
git branch --show-current
git rev-parse HEAD
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner ds -Mode Status
~~~

预期根目录为 D:/Project/Monolith-Next，斜杠方向和盘符大小写可不同，分支为 next。记录此时 HEAD。Codex 会继续提交其他文件，因此不用匹配任何固定哈希。

- 输出里 exists 代表文件已存在，new 代表允许你创建。若当前终端又回到了别的目录，每段命令开头都重新执行 Set-Location。编辑工具也要使用下表的完整绝对路径，避免改到 D:\Project\Monolith。
- 看到 island.rs 的 M 和 telemetry.rs 的 A 或 ?? 是预期现象，这是你上次已经写出的 DS-01。先执行下方核对命令。看到别处的改动也正常，不要替别人处理。不要执行 git stash、reset、clean、restore、checkout、switch、add、commit、pull、push 或创建 worktree。最终脚本会自行把新文件包含在补丁里。
- 目录确实不存在、分支不是 next 或缺少本页脚本时，只报告上述命令输出，不自行新建另一套工程。若某个目标函数有其他人的新改动，仅跳过冲突的那一项，保留现场，继续没有依赖的项。不要在一个失败的步骤上反复重建环境。
- 每次只改当前任务指定的函数。不得自动格式化全仓库，不动其他文件、依赖、Cargo.lock、翻译表、Agent、原生截图、存储策略、热键、线程、窗口、光学公式和基准图。不得启动、停止、部署应用或改开机任务。可以运行本文规定的构建测试。所有测试使用内存合成样本，不读真实剪贴板或用户历史。

## 文件清单

| 代号 | 唯一可写的绝对路径 | 可改范围 |
|---|---|---|
| A | `D:\Project\Monolith-Next\crates\shell\src\views\island.rs` | 硬件卡片文字、折线的数据准备和紧凑 CPU 文案，保留已有 mod telemetry |
| B | `D:\Project\Monolith-Next\crates\shell\src\views\island\telemetry.rs` | 纯函数与测试 |
| C | `D:\Project\Monolith-Next\crates\core\src\stash.rs` | 只改 StashItem::line 函数体和它的测试 |
| D | `D:\Project\Monolith-Next\crates\shell\src\views\clips.rs` | 增加 mod preview，修改 closer 的纯文本预览分支、framed、shot_size、shot 的图片选择与绘制 |
| E | `D:\Project\Monolith-Next\crates\shell\src\views\clips\preview.rs` | 新建预览纯函数和测试，可创建缺少的 clips 子目录 |
| F | `D:\Project\Monolith-Next\crates\core\tests\next_stash.rs` | 新建集成测试，只能调用 smooth_core 公开接口 |

## 第一批　硬件数据显示

### DS-01　核对已有成果

~~~powershell
Set-Location -LiteralPath 'D:\Project\Monolith-Next'
Select-String -Path .\crates\shell\src\views\island.rs -Pattern 'mod telemetry|telemetry::label'
Get-Content -Encoding UTF8 .\crates\shell\src\views\island\telemetry.rs
~~~

应有一次 mod telemetry 和 sensors 内的一次 telemetry::label(deg, power)。B 中应有 label 与 9 组测试。均存在则记录“沿用 DS-01”，直接进入 DS-02，禁止回退成空函数或复制第二份模块。若已提交也沿用。

仅当确实缺失时补齐。B 的 `pub(super) fn label(degrees: Option<f32>, watts: Option<f32>) -> String` 独立过滤两项。温度接受所有有限值，功耗只接受非负有限值。按 Rust 零位小数格式，精确负零显示为 0。两项都有效时用“ · ”连接，缺一项只显示另一项，都缺时显示“—”。

| 摄氏度 | 瓦 | 期望 |
|---|---|---|
| 48 | 54 | 48° · 54W |
| 48.7 | 54.2 | 49° · 54W |
| 无 | 92 | 92W |
| 51 | 无 | 51° |
| 无 | 无 | — |
| NaN | 0 | 0W |
| 正无穷 | 负无穷 | — |
| -3 | -1 | -3° |
| -0.0 | -0.0 | 0° · 0W |

### DS-02　处理两种负载单位，避免 NaN、双重乘百和虚假零值

文件 A、B。先在 B 实现 `pub(super) fn load_label(percent: Option<f32>, fraction: Option<f32>) -> String`，再接入 A。硬件 h.cpu、h.gpu 单位是 0 至 100。本机 st.stats.cpu 单位是 0 至 1。优先合法硬件百分数，只有 CPU 且 st.cpu 非空时才提供本机比例作为后备，GPU 后备永远为 None。丢弃非有限和越界值。数值有效时按零位小数显示并带 %，精确负零显示 0%，都不可用显示 —。

1. A 的 sensors 中删除预先把本机比例与硬件百分比混在一起的 cpu 局部量。把硬件值与后备值分开传给 B，不通过比较“CPU”字符串判断数据来源。保持两个卡片的样式、绘制坐标、点击动作和温度功耗标题。
2. 在 A 查找 h.cpu_temp.map_or_else 所在紧凑胶囊。有效温度仍然优先，温度不可用时走同一负载规则。温度可用时保留 temp 或复用 B 的 label，若 temp 已无调用可移除该私有函数。不要改动音乐、AI 或通知分支。
3. 测试表至少覆盖以下组合。第一个参数是百分数，第二个是比例。

| percent | fraction | 期望 |
|---|---|---|
| 32 | 0.7 | 32% |
| 0.5 | 无 | 0%（按 Rust 默认零位舍入） |
| 0 | 0.9 | 0% |
| -0.0 | 无 | 0% |
| 100 | 无 | 100% |
| 无 | 0.375 | 38% |
| NaN | 0.23 | 23% |
| 101 | 1 | 100% |
| -1 | 1.1 | — |
| 正无穷 | 无 | — |
| 无 | 无 | — |

### DS-03　减少折线绘制分配，保留正常图形

文件 A、B。在 B 写 `pub(super) fn sparkline<'a>(history: &std::collections::VecDeque<f32>, out: &'a mut [f32; 24]) -> &'a [f32]`。A 的 sensors 在栈上准备数组，替换每次 collect Vec 的代码。不得更改图形绘制器。

- 只看末尾最多 24 个采样。取末端连续合法的一段，遇到非有限数或不在 0 至 1 之间的值就中断，避免把缺测两端连起来。输出仍按旧到新排序，源队列不可写。最新点失效时返回空切片。
- 与当前公式逐位一致。先用 0.12_f32 为起点取最大值，再乘 1.15，逐项除以这个结果。少于两点不画线和圆点。末端圆点使用返回切片最后一项。宽度、颜色、坐标、线宽 1.7 和圆点 2.3 均保持。
- 测试空队列、单点、全零、恰好 24 点、25 点截掉最旧、环绕存储、末项 NaN、中间断点、越界值。再用 60 个确定性合法采样与原 Vec 写法逐项比较 to_bits。生产函数内部不得 collect 或使用堆容器。

完成后执行文末“批次检查”，继续第二批。

## 第二批　剪贴板和截图预览

### DS-04　列表标题减少临时字符串

文件 C。只优化 StashItem::line。保持现有可见文本完全一致，保留先 trim_start、再取前 400 个 Unicode 标量、最后压缩空白的次序。单遍写入一个 String，跳过前导空白，内部连续空白输出一个 ASCII 空格，末尾空白不输出。不生成 head 字符串、词数组或中间 join。Text 取文本，Code 只取 code，Files 和 Image 返回空串。

用旧表达式作测试参考，覆盖空串、全空白、中英文和 emoji、制表符和 CRLF、400 与 401 个字符、恰好在第 400 位出现空白、超长首部空白、验证码和两种非文本。禁止改变 words、find、搜索边界、序列化、删改和历史保留规则。

### DS-05　避免长文本预览先展开整个字符串

文件 D、E。在 D 头部只声明一次 mod preview，在 E 实现以下两个 pub(super) 纯函数。

- `short_text(text: &str) -> bool`。严格等价于 trim 后不超过 90 个 Unicode 标量且不超过三行。用 chars().take(91) 与 lines().take(4) 或同等短路方案。保持链接和色值分支优先。
- `text_excerpt(text: &str) -> String`。先按原实现只去两端 CR 和 LF，普通空格保留。扫描时一个 tab 展开为四个 ASCII 空格，展开后只保留前 1600 个 Unicode 标量，到上限即停。不可对完整原文先 replace，不按字节切片，不自动添加省略号。
- 只替换 closer 中相应条件和构造预览文本的一行。保留真实复制、粘贴与搜索原文。用旧表达式对照测试 90/91 字符、三行/四行、空白、中文加 emoji、1599 个字后接 tab、连续 tab、头尾空格、CRLF 和 10 万个字符。大样本只用于测试，不存盘。

### DS-06　修正缺尺寸与极端宽高比

文件 D、E。E 中新增 `shot_height(size: Option<(u32,u32)>) -> f32`，由 D 的 shot_size 给出图片尺寸。使用父模块已有 SHOT_W、SHOT_PAD、SHOT_FOOT 常量。无尺寸或任一维为零时比例回退 0.6。有效时先把高宽转为 f32 再相除，内宽 360 乘比例，限制到 96 至 250 后 round，最后加上下内边距、8 和底部工具条。仍返回 380 宽。

| 图片宽×高 | 整卡高度 |
|---|---|
| 无、0×0、0×200、200×0 | 284 |
| 1920×1080 | 271 |
| 100×100、1×4000 | 318 |
| 4000×1 | 164 |

再写 `fit_size(image: (u32,u32), area: (f32,f32)) -> Option<(f32,f32)>`，让 framed 和 shot 复用原等比缩放，放大最多 2 倍。任一源尺寸为零，容器非有限、非正或小于 1 DIP 时返回 None。正常时保持居中，framed 保留原舍入且两维夹到 1 至容器上限，shot 保留原浮点精度。仅跳过无效图片绘制，不要提前退出整个 shot 丢掉拖拽与工具按钮。测试横图、竖图、1×1、非常狭长、零尺寸与非有限容器，合法结果不得超过容器。

### DS-07　大截图尚未载入时先显示已有缩略图

文件 D、E。参照 closer 现有的 BIG 与 preview 图标键。shot 优先调用 st.icon 查大图，有有效大图直接绘制，缺失或零尺寸才尝试同一路径的 preview 缩略图。两者都没有时保留原底板和操作区。可复用的选图逻辑应让 closer 与 shot 一致。

- 在 E 封装可注入的惰性选择函数。用闭包或 Option::or_else，保证大图命中时不调用小图加载。键名遵循 D 中已有的 BIG 前缀和 `preview:{p}`。不新建加载线程、不读文件、不扩充缓存、不写入剪贴板。
- 用合成数据与调用计数测试大图命中、小图兜底、两者缺失、零尺寸大图、下一次大图到达后自动优先。预览替代只触及显示，Act::Edit、菜单、s.take 和文件路径继续使用原项目 ID 与原图。
- 复查上一项的布局测试仍通过。此项完成后执行“批次检查”，继续第三批。

## 第三批　截图识别与旧数据兼容性

### DS-08　截图去重的边界回归

仅文件 F。用 `use smooth_core::stash::{ShotOffers, is_shot};` 和 Instant、Duration。全程构造时间偏移，禁止 sleep、访问桌面和读取真实应用。不同场景用新的 ShotOffers::default()。

1. ID 7 在 0 ms 接受，1249 ms 拒绝，1250 ms 接受。证明拒绝不会重置起算点。
2. ID 7 在 0 ms、ID 8 在 1 ms 都接受。相同 ID 的重复通知没有二次反馈。
3. 单次接受后 recent 在 4999 ms 为真，在 5000 ms 为假。未接受过时为假。
4. is_shot 覆盖含空格的混合大小写 PixPin.exe 完整路径、SnippingTool、普通浏览器、资源管理器和空进程名。辅助进程配 60 秒为真、61 秒为假、无按键为假。浏览器即使一秒前按过键也为假。这里的单位为秒。

这些用例描述现有外部截图识别行为。不得用它们限制将来的内部主动截图，也不得改变阈值。

### DS-09　旧剪贴板格式与图片引用的回归

仍然只写 F。使用 smooth_core::stash 公开类型和已有 serde_json。每个场景构造独立 Stash，文件名都是虚构字符串，不能操作磁盘。

- 旧 JSON 缺 picture。用 `{"items":[{"id":7,"at":5,"pinned":true,"kind":{"Image":"old.png"}}],"next":7}` 读入，验证 ID、固定状态、picture 为空。再插入不同文本，确认新 ID 不与 7 重复，序列化再读仍可找到旧项。
- 同图再次 push 仍是原 ID、原固定状态、更新时间。先带 shot=true 后传 shot=false 时截图标志保留，尺寸和字节数采用新值。重复推入不返回待删除文件。
- clear 保留固定图片和固定文本。普通 Image 的文件名进入返回值，Files 里的原始图片路径不能进入。再次 clear 返回空。删除不存在 ID 返回空。
- 查询用纯英文固定样本和中文组合样本。验证固定项在前、同组内较新在前、多关键字取交集、Sort::Pictures 包含图片文件、Sort::Files 不包含独立 Image。测试不依赖全局语言切换。
- 只新增测试，若发现现有行为与期望冲突，记录最小复现、期望、实际和相关函数名，报告待核心维护者确认。不要削弱断言、标忽略或修改业务代码把测试强行做绿。

## 批次检查

第一批、第二批、第三批各跑一次。第一次遇到未格式化文件只格式化你自己改过的具体文件。Rust 子模块格式化时用 `rustfmt --edition 2021 --config skip_children=true 文件的实际路径`。不要把“文件的实际路径”当作命令参数。

~~~powershell
Set-Location -LiteralPath 'D:\Project\Monolith-Next'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner ds -Mode Check
$LASTEXITCODE
~~~

期望退出码 0，三次 Matched bae6161，常规测试无 failed。Check 包含格式、协议、OTA、Clippy、Rust 工作区测试和调试构建，不安装。Cargo 等锁时等正常完成，不结束其他进程。若报错来自你的改动，修正后重跑。若来自其他人的文件，记录错误所在路径和测试名，继续能独立完成的部分。严禁更新 glass.sha256。

## 最终交付

~~~powershell
Set-Location -LiteralPath 'D:\Project\Monolith-Next'
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner ds -Mode Status
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\next-handoff.ps1 -Owner ds -Mode Export
$LASTEXITCODE
~~~

Export 仅收集 A 至 F 在当前 HEAD 之外的改动，自动包含未跟踪新文件，临时索引与共享暂存区分开。看到 Verified 后复制其后的完整补丁路径。留在当前目录里的改动原样保留，不撤销、不重复应用补丁。若 HEAD 在导出时变化，先确认自己的函数仍是预期内容再导出。只需回复下面四项。

1. DS-01 到 DS-09 的通过、阻塞或沿用情况，每项一行。
2. 三批检查的退出码和三张图比对结果。没有跑过的检查明确说明。
3. 脚本输出的基线哈希、included 文件清单和 Verified 补丁路径。
4. 剩余风险和复现方式。没有后续阻塞就结束，不自行扩项。
