# DS-01　灵动岛硬件卡片的缺失值显示

可直接将本文件作为任务。只在 Monolith-Next 的独立副本里做这一项，交付可审查的差异。不要发布、安装、启动桌面或修改开机任务。

## 背景和完成标准

控制中心的 CPU 和 GPU 卡片共用一段绘制逻辑。当前只有功耗时会出现「— · 92W」，传入非有限值还可能把 NaN 画出来。只修复两张卡片标题右侧的温度与功耗组合，维持正常数据的字号、位置、舍入和文案。胶囊、折线、百分比、点击行为全部保持原样。

## 文件范围

- 可新建 `crates/shell/src/views/island/telemetry.rs`，只放纯函数和单元测试。
- 可修改 `crates/shell/src/views/island.rs` 两处。在文件头声明子模块，在包含 cpu_cell 和 gpu_cell 的循环中将构造 label 的一行改成调用。保留原 temp 函数，紧凑胶囊仍在使用。
- 其他文件仅可读。不得动 session、app、overlay、compose、采集器、Agent、协议、翻译文件、依赖和基准哈希。若目标循环已迁出，说明实际位置并停止，不扩大修改范围。

## 实施顺序

1. 运行 git status --short 与 git rev-parse HEAD，记下基线。两处目标文件若有他人未提交改动，停止并报告。不要清理工作区。
2. 在新模块声明 pub(super) fn label(degrees: Option<f32>, watts: Option<f32>) -> String。先写表驱动测试并接入模块。占位函数可临时返回空串，确认测试会失败。
3. 对两个字段独立过滤。温度只排除非有限数，功耗排除非有限数和负数。零是有效数据，将负零格式化为 0。沿用 Rust 的零位小数格式，避免整数强转截断。两项有效时只在中间加空格、间隔号、空格。都缺失时返回一个长破折号。
4. 仅替换上述 label 表达式，核对绘制参数完全不变。禁止读取系统、时间、文件、网络和全局状态，无需新依赖。
5. 执行下方检查。若图像不一致，附上差异文件路径，不更新基线。若已有无关失败，报告复现命令和原始错误，不顺手改其他文件。

| 摄氏度 | 瓦 | 期望文本 |
|---|---|---|
| 48 | 54 | 48° · 54W |
| 48.7 | 54.2 | 49° · 54W |
| 缺失 | 92 | 92W |
| 51 | 缺失 | 51° |
| 缺失 | 缺失 | — |
| NaN | 0 | 0W |
| 正无穷 | 负无穷 | — |
| -3 | -1 | -3° |
| -0.0 | -0.0 | 0° · 0W |

## 验收与交付

在项目根目录用 PowerShell 执行

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -Check -CheckGlass -DebugBuild -StageOnly
git diff --check
git status --short
git diff -- crates/shell/src/views/island.rs
~~~

报告基线、改动文件、用例数量、构建退出码、三张图比对结果、已知限制。新文件必须包含在交付差异中。只交一份独立补丁或一个本地提交，不推送。回退只撤销本任务提交。无权自行合并进 next。
