# rustshell「纯 Rust 路线」分析（2026-12-22）

> 范围：回应「分析 rustshell 目录纯 rust 方案」。
> 方法：不采信文档自述，直接实测 `sources/` 源码耦合度、依赖清单（`.cargo` registry 源码核实）、git 历史，并对照 `../research/finalshell-rust-implementation.md`（2026-12-20 调研）、`docs/implementation-review.md`（2026-12-21 重评）与 `../rust`（myterm 纯 Rust 原型，2.7K 行实测产物）交叉验证。

## 0. 结论速览

| 问题 | 结论 |
|---|---|
| 「纯 Rust」指什么？ | 需分两层：**协议/核心层**（russh 替代 libssh2/ssh2）与 **UI 层**（egui/iced/winit+wgpu 替代 Tauri+WebView）。两层答案完全不同。 |
| 协议层纯 Rust  achieved 了吗？ | ✅ 已达成（russh 0.66 + russh-sftp 4.0，源码级无 C 依赖）。但**二进制级并非零 C**：russh 默认加密后端 aws-lc-rs→aws-lc-sys（BoringSSL 衍生 C 代码）、rusqlite bundled 编译 C 版 SQLite（见 §6）。 |
| UI 层转纯 Rust 可行吗？ | 技术上可行（myterm 原型已验证单窗口终端核心链路），但**工程量数量级上升**：前端 7,493 行全部重写 + 终端控件自绘（CJK/IME/高吞吐长尾）。维持 2026-12-21 重评的「否决正确」结论。 |
| 有没有中间路径？ | ✅ 有，且推荐：拆 `rustshell-core` crate——现有后端 **5,259 行（48%）已与 Tauri 零耦合**，抽出后 CLI/TUI/未来纯 Rust UI 都有选项，1–2 天工作量、零产品风险（见 §7）。 |

## 1. 「纯 Rust」的两层含义

**层 A：协议/核心层纯 Rust** —— 用 russh（纯 Rust 异步 SSH）替代 ssh2/libssh2（C 绑定）。rustshell 已按此执行并通过 P0.6 spike 实测（真实服务器：密码/公钥/keyboard-interactive 认证、终端吞吐、SFTP 基准 114.03 MB/s 反超 scp 98.3、e2e 往返）。这一层没有争议，重评已背书。

**层 B：UI 层纯 Rust 原生** —— 去掉 Tauri + WebView，用 egui/iced/Slint/winit+wgpu 自绘全部界面（调研 §5 的路线 2/3/5）。rustshell 当前是 Tauri 2 + React + xterm.js + ECharts，这一层才是「纯 Rust 方案」讨论的实质对象。本文以层 B 为主，§6 附带验证层 A 的纯度边界。

工作区背景：`../rust`（myterm，Rust+winit+wgpu+alacritty_terminal 单窗口终端原型）与 `../swiftterm`（Swift+SwiftTerm 原型）是两条 UI 路线的先行试验；rustshell 是层 B 选择 Tauri 路线后的完整实施。

## 2. 现状实测：转纯 Rust 路线的可复用性盘点

后端 `sources/src-tauri/src`：**38 个 .rs / 10,924 行**（本次实测；重评时点 11,117 行，差异来自编辑器移除等后续提交）。按 `tauri::` 引用实测拆分：

| 分类 | 行数 | 内容 | 换 UI 路线时的处置 |
|---|---|---|---|
| **Tauri 零耦合** | **5,259**（23 文件） | `ssh/client.rs`(778)、`ssh/term_bridge.rs`(396)、`ssh/proxy.rs`(291)、`ssh/events.rs`(83)、`sftp/cache.rs`(189)、`sftp/ops.rs`(119)、`monitor/parser.rs`(872)、`monitor/ring.rs`(131)、`netdiag/trace.rs`(321)、`store/*`(1,194)、`templates.rs`(254)、`creds.rs`(152)、`integration.rs`(405)、`state/error` 等 | **直接复用**（含 139 个后端测试的主体） |
| 域模块·仅事件耦合 | 3,625（5 文件） | `ssh/manager.rs`(897)、`sftp/pack.rs`(1,048)、`sftp/transfer.rs`(900)、`monitor/sampler.rs`(408)、`netdiag/ping.rs`(372) | 耦合面仅 `AppHandle`/`Emitter`/`tauri::ipc::Channel` 的事件发射（逐文件 grep 核实，每文件 ≤8 处）→ 抽象 `EventSink` trait 后可复用，**中等重构** |
| Tauri 胶水 | 2,040 | `ipc/*`(1,636，74 个 command 封装) + `lib.rs`(404) | **弃用重写**——纯 Rust UI 不需要 IPC 层，直接函数调用/通道 |

前端 `sources/web/src`：**7,493 行 TS/TSX**（组件 4,658 行/18 个 tsx、8 个 zustand store、`ipc/client.ts` 607 行手工封装）+ xterm.js/ECharts 依赖——**全部重写**，且 xterm.js 承担的终端仿真（VT 兼容、CJK 宽字符、IME、GPU 渲染）在纯 Rust 路线没有等价现成物（见 §4）。

**myterm 原型证据**（`../rust/Sources`，2,741 行）：winit 0.30 + wgpu 26 + alacritty_terminal 0.26 + fontdue 0.9，已跑通 PTY→VTE 仿真→字形图集渲染→窗口缩放/滚轮的**单窗口**终端链路；踩坑记录包括 NSPasteboard 写入必须 `declareTypes:owner:` 先行、macOS 原生菜单需 objc 运行时自装。但实测其覆盖面：**无 IME 预编辑**（`input.rs`/`render.rs` grep 无 preedit/IME 处理）、**无选区**（grep 无 selection）、字形图集仅 ASCII 32–126 固定 192 槽（CJK 仅用于 UI 字符栅格化，非终端宽字符列对齐）、无鼠标上报（仅滚轮）、无多标签/背压设计。**2.7K 行 ≈ 生产级终端控件的起点，不是终点。**

## 3. 纯 Rust UI 路线候选（复核调研 §5）

| 路线 | 终端控件 | 表格/树/停靠 | 图表 | CJK/IME | 许可 | 判定 |
|---|---|---|---|---|---|---|
| egui/eframe（路线 2） | 无现成，alacritty_terminal 自绘 widget（最大工程量） | egui_dock/egui_extras 可用但粗糙 | egui_plot/plotters，交互密度弱于 ECharts | 文本输入/CJK 历史偏弱，需重点验证（调研 §5） | MIT | 纯 Rust 里的务实首选 |
| iced（路线 3） | 同缺口更大，需 custom widget | 生态比 egui 小 | 需自绘 | 官方 IME 支持较好 | MIT | 强类型架构偏好者；生态风险更高 |
| Slint（路线 4） | 自定义 element，投入大 | .sls 声明式 | 有 | — | **GPL 或商业授权**（闭源分发付费） | 对本项目非首选 |
| winit+wgpu 全自绘（路线 5） | 天花板最高（myterm 已验证可行性） | 全部自建 | 全部自建 | 全部自证 | MIT | 工程量人月级起；适合终端体验为核竞争力的长期产品 |
| gpui/Xilem/Dioxus 桌面等 | — | — | — | — | — | 生态/案例薄，等于同时承担框架风险（调研 §5 原判断维持） |

## 4. 功能映射：FinalShell 级 UI 在纯 Rust 路线的缺口清单

以 rustshell 已交付功能为基准（README/USER_GUIDE 口径）：

| rustshell 现有功能 | 后端可复用 | 纯 Rust UI 侧缺口 | 难度 |
|---|---|---|---|
| SSH 终端（多标签/分屏/高吞吐） | term_bridge/manager 主体 | **xterm.js 替代物 = 自绘终端控件**：VT 长尾、CJK 宽字符列对齐、emoji ZWJ、IME 预编辑、选区/鼠标上报、`cat` 大文件背压（调研 §8.1/§8.2 列为重灾区） | 🔴 |
| 目录跟随（cd 跳转文件面板） | OSC 7 钩子已落地 | 仅消费事件，UI 联动 | 🟢 |
| SFTP 双面板/多选/断点续传/打包传输 | cache/ops/pack/transfer 全复用 | 表格控件 + 拖拽（egui_extras 起步，精细交互自建） | 🟡 |
| 传输队列（并发/暂停/重试/通知） | transfer.rs 复用 | 队列 UI + 系统通知（egui 无原生通知，需平台绑定） | 🟡 |
| 无插件监控（CPU/内存/磁盘/网络/GPU/进程/端口） | parser(872 行)/ring/sampler 复用 | 实时图表：egui_plot 可用，但缩放/十字线/tooltip 交互密度远低于 ECharts | 🟡 |
| 命令系统（补全输入框/模板/快捷栏/历史/批量） | templates.rs 复用 | 补全候选 UI、批量聚合回显 UI 自建 | 🟡 |
| 会话树/分组/拖拽排序 | store/dao 复用 | 树 + 拖拽排序自建（无现成 egui 组件） | 🟡 |
| 12 套主题/设置中心/日志导出 | settings 逻辑复用 | 视觉系统按 egui 重做 | 🟡 |
| keyring 凭据 | creds.rs 复用（含原生 feature 踩坑经验） | 无 | 🟢 |
| ping/traceroute | ping/trace 复用 | 结果表格 UI | 🟢 |
| 内置编辑器 | **已移除**（P5.1 用户决策） | 重评原话：「编辑器是纯 Rust 路线的最大受阻点（Rust 生态无 Monaco 级等价物）」——纯 Rust 路线若要做回此功能，难度更高 | 🔴 |

## 5. 工程量与风险评估

**工程量对比**（调研 §7 原估 + 本次复核）：Tauri 路线 MVP 4–8 周且 rustshell 已走到准 beta（P0–P6 完成、139 测试、macOS 实测通过，余下为打磨/交付链）；纯 Rust 路线在同一功能面上 = 前端 7,493 行重写（Rust UI 代码量通常 1.5–2×，另加交互打磨）+ 生产级终端控件（myterm 2.7K 行仅为单窗口起点，CJK/IME/选区/背压/多标签按 ×3–5 估）+ 表格/树/停靠/图表/对话框全套。**单人全职粗估 4–7 个月量级，且是在放弃已验证成果的前提下重走一遍验收。**重评结论「纯 Rust 路线工程量数量级上升——否决正确」维持。

**特有风险**（相对 Tauri 路线新增）：

1. **CJK/IME 自证成本**：xterm.js 免费提供的宽字符/IME/VT 兼容，自绘路线要逐条踩（myterm 尚未覆盖 IME 与选区即是例证）；
2. **异步↔UI 桥接**：russh 是 tokio 异步世界，egui/iced 是单线程事件循环，需显式通道 + 限频合并，背压处理不当即 `cat` 大文件卡 UI（调研 §8.3）；
3. **框架生态 churn**：egui 版本迭代快、iced API churn、表格/停靠组件成熟度低；Slint 有 GPL/商业许可问题；
4. **机会成本**：review §6 待办（自动重连、前端测试、CI、签名、三平台）在 Tauri 路线上是周级收尾，换路线则全部作废重来。

**共同风险**（两路线等价，纯 Rust 无缓解）：russh 版本 churn、agentless 解析跨发行版稳健性、macOS 签名公证/三平台分发。

## 6. 纯度边界检验：现路线在二进制级并非「零 C」

若「纯 Rust」的动机是内存安全/无 C 依赖，需知道当前事实（`.cargo` registry 源码核实）：

- **russh 0.66.2 默认 feature 含 `aws-lc-rs`** → 依赖 aws-lc-rs 1.20 + aws-lc-sys 0.48（BoringSSL 衍生的 C 代码，CMake 构建）。russh 提供的备选 `ring` feature 同样是 C/汇编实现。**russh 没有纯 Rust 加密后端。**
- **rusqlite 0.44 `bundled`** → libsqlite3-sys 0.41 把 SQLite 的 C amalgamation 编进二进制。

即：rustshell 目前的「纯 Rust」是**源码级协议层纯度**（SSH 逻辑无 C 绑定），不是二进制级零 C。若把零 C 当硬指标，需要同时换掉加密后端（需自行对接 RustCrypto，russh 无现成 feature，工程量与合规/性能风险都不小）与 SQLite（换 redb/sled 等纯 Rust 存储，失去 SQL 生态）——工程量与 UI 换路线同级，收益只剩「纯度叙事」。**不建议作为决策动因。**

## 7. 建议路径（按优先级）

1. **维持 Tauri 2 路线，收敛交付**：按 review §6 清单推进（自动重连接线、前端测试基建、CI 实跑、签名证书、三平台早验证）。这是剩余价值/成本比最高的方向。
2. **拆 `rustshell-core`（推荐，低成本）**：把 5,259 行零耦合代码 + 3,625 行事件耦合代码（`EventSink` trait 化，替换 `AppHandle`/`Emitter`/`Channel`）抽为 workspace 核心 crate，`ipc/` 降级为薄适配层，139 个测试随核心迁移。收益：核心可测试性↑；未来 CLI/TUI、纯 Rust UI、甚至第三方集成都保留选项；对现有产品零风险。预计 1–2 天。
3. **纯 Rust UI 如成为硬需求**（学习目的/体积敏感/长期终端产品）：不做大爆炸重写。先 PoC——把 myterm `render.rs`(913 行) 移植为 egui 终端 widget，验证 CJK 宽字符、IME 预编辑、`cat` 高吞吐三项，设 2 周止损点；通过后再按 §4 清单逐功能推进（egui + alacritty_terminal 是纯 Rust 内的务实组合）。
4. **二进制级零 C：不追求**（理由见 §6）。

## 8. 数据与来源

- 本次实测（2026-12-22）：`find src -name "*.rs" | xargs wc -l`（10,924 行/38 文件）；`grep -rln "tauri::" src` 耦合拆分（5,259 独立 / 3,625 事件耦合 / 2,040 胶水）；`sources/web/src` 7,493 行；`git log --oneline | wc -l` = 84；russh 0.66.2 `Cargo.toml` features 段与 aws-lc-sys/libsqlite3-sys 依赖核实。
- `../research/finalshell-rust-implementation.md`（2026-12-20）：五路线选型、crates.io 实测版本、路线图与风险清单。
- `docs/implementation-review.md`（2026-12-21）：选型重评、技术债清单、交付链状态。
- `PROGRESS.md`：P0.6 spike 实测记录、P2.8 SFTP 基准（114.03 MB/s）、P5.1 编辑器移除决策（「编辑器是纯 Rust 路线最大受阻点」）。
- `../rust/Sources`（myterm）：纯 Rust 终端原型源码与 README 踩坑记录。

*本文档为 2026-12-22 时点分析；数据以当时工作区实测为准。*