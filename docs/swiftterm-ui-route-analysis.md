# rustshell UI 层换 swiftterm 方案分析

日期：2026-12-22 · 范围：`rustshell`（Tauri 2 + React 实施）→「swiftshell 方案」（Swift/AppKit 壳 + SwiftTerm 引擎 + 复用 russh 核心，cdylib + UniFFI 桥接）
姊妹篇：`pure-rust-route-analysis.md`（2026-12-22，纯 Rust GUI 路线，结论为否决并建议抽 rustshell-core——本方案采纳了该建议的后端部分）

---

## 0. 结论（TL;DR）

**有条件可行（conditional GO）**：终端引擎、后端复用、FFI 桥接三大支柱都有实证或成熟存量支撑，工程量比 swiftterm/REFACTOR-PLAN.md 原估算（53–81 人日）显著缩水到 **约 25–39 人日**，因为 SSH/SFTP/监控/存储后端已全部现成。但方案有一个产品级分水岭和两个工程级未验证点：

| 判定项 | 结论 |
|---|---|
| 产品前提 | **macOS-first 是硬前提**。rustshell 原定三平台（Win/macOS/Linux）目标被此方案放弃，需用户确认 |
| 最大收益 | SwiftTerm（MIT、成熟 xterm 兼容引擎）一次性解决纯 Rust GUI 路线的最大受阻点（终端控件/CJK/IME 自绘）；后端 95% 复用 |
| 最大风险 | UniFFI 桥接的终端字节流吞吐与 IME 实测——**未验证**，必须 spike 后再全量投入 |
| 无悔动作 | 抽 `rustshell-core` crate（1–2 天）对任何路线都增值：本方案的桥接、乃至未来 Tauri Win/Linux 壳复用同一核心 |
| 缺失文档 | REFACTOR-PLAN.md 更新注记引用的定稿 `../swiftshell/PLAN.md` **不存在**；本文可作其可行性底稿 |

---

## 1. 方案定义与出处

### 1.1 方案内容

swiftshell 方案 = 三层替换/复用：

```
┌─────────────────────────────────────────────────┐
│ Swift App（AppKit 壳 + SwiftUI 面板，macOS 14+）│  ← 替换 Tauri WebView + 7,493 行 React
│   终端引擎：SwiftTerm v1.99.6（vendored, MIT）  │  ← 替换 xterm.js
│   会话树/文件表/设置：NSOutlineView/NSTableView │
├───────────────── UniFFI（进程内 cdylib）────────┤  ← 替换 Tauri IPC（74 command）
│ rustshell-core crate（russh 0.66 + russh-sftp） │  ← 复用现 Rust 后端
│   ssh/sftp/monitor/netdiag/store/creds/templates│     + EventSink trait 化事件出口
└─────────────────────────────────────────────────┘
```

### 1.2 出处与现状证据（本机核实，2026-12-22）

- **决策记录**：`swiftterm/REFACTOR-PLAN.md` 顶部 2026-12-22 更新注记——「§3.3 的 SSH 核心选型（A/B/C）已被 swiftshell 方案取代——界面用本项目引擎与壳层、后端复用 rustshell 的 russh 核心（rustshell-core crate），桥接定为进程内 cdylib + UniFFI。定稿见 ../swiftshell/PLAN.md」。该注记取代了原方案的三个 SSH 后端选项（A：swift-nio-ssh+自写 SFTP/agent；B：libssh2 C shim；C：系统 ssh trampoline 兜底）。
- **缺失**：`../swiftshell/` 目录及其 PLAN.md 在工作区不存在（ls/mdfind/find 核实）。
- **原型痕迹**：本机曾运行过 `swiftshell` v0.2.0（build 2，bundleID `dev.local.swiftshell`）——2026-12-21 12:39 有多份崩溃报告（`~/Library/Logs/DiagnosticReports/swiftshell-2026-12-21-*.ips`），`~/Library/Application Support/swiftshell/` 留有 connections.json（1 台 192.168.10.196:22/dream2）与 quick-commands.json（系统/Git 两组，与 rustshell templates 概念对应）。**即该方案已有一个带 SSH 连接的 Swift 原型在跑过，但源码目录不在工作区**——动手前需先确认其下落，避免重复造。
- **路线收敛信号**：`../rust`（myterm Rust+wgpu 原型）于本日 11:55–12:03 间被删除；swiftterm 原型 bundle 为 `myterm`（12-18 有崩溃报告）。纯 Rust GUI 路线已被实践侧放弃，与本方案的方向一致。

---

## 2. 可行性三支柱

### 2.1 终端引擎：SwiftTerm v1.99.6（支柱成立）

- **授权与维护**：MIT；GitHub 最新 release 即 v1.99.6（2026-12-08 发布，12-15 内仍有提交）——活跃维护，与 swiftterm 目录 vendored 版本一致（`Sources/.build/vendor/SwiftTerm`，132 个 .swift）。
- **本地实证**：myterm 原型已用它做出可运行的 macOS 终端 app（Metal 渲染、本地 PTY、设置窗、复制粘贴），构建链 swiftc 直编 + pkgbuild ad-hoc 已打通。
- **关键论据——引擎存量能力远未被壳层使用**（REFACTOR-PLAN §1.3 盘点，全部现成）：
  - 查找：`TerminalViewSearch.swift`（findNext/findPrevious/searchMatchSummary/clearSearch）+ `Mac/MacTerminalView.swift:3233` performFindPanelAction
  - 选择：`SelectionService.swift`；scrollback：`TerminalOptions.swift:434`（默认 10,000 行，原型已用）
  - **OSC 133**（`SemanticPrompt.swift`，shell integration/语义提示符地基）与 **OSC 7501**（`ProgramStatus.swift`，idle/working/done/blocked/error——远端命令状态）
  - `hostCurrentDirectoryUpdate` delegate（原型已实现但为空——cwd 跟踪的地基）
  - Kitty 图形/剪贴板/键盘协议；`HeadlessTerminal.swift`（无头测试/离屏仿真的证据：核心是字节状态机，不绑定本地 PTY）
- **结论**：改造主体在**会话模型、SSH 接线与 UI 壳**，不在终端仿真。REFACTOR-PLAN 原话：「壳只用了 <5% 的引擎接口」。

### 2.2 后端复用：rustshell 核心（支柱成立，与前次分析结论收敛）

前次纯 Rust 路线分析（同日）实测的耦合结构，恰好就是本方案需要的拆分图：

| 层 | 规模 | 本方案处置 |
|---|---|---|
| 零 Tauri 耦合 | 5,259 行 / 23 文件（ssh/client.rs 778、ssh/term_bridge.rs 396、ssh/proxy.rs 291、ssh/events.rs 83、sftp/cache.rs 189、sftp/ops.rs 119、monitor/parser.rs 872、monitor/ring.rs 131、netdiag/trace.rs 321、store/* 1,194、templates.rs 254、creds.rs 152、integration.rs 405） | **原样进 rustshell-core** |
| 仅事件耦合（AppHandle/Emitter/Channel，每文件 ≤8 处） | 3,625 行 / 5 文件（ssh/manager.rs 897、sftp/pack.rs 1,048、sftp/transfer.rs 900、monitor/sampler.rs 408、netdiag/ping.rs 372） | **EventSink trait 化**后原样进 core（1–2 天，前次分析估算） |
| Tauri 胶水 | 2,040 行（ipc/* 1,636 / 74 command；lib.rs 404） | **删除**，替换为 UniFFI API 面 |
| 质量资产 | 139 后端测试、SFTP 114.03 MB/s（P2.8 CHUNK 256KiB 优化，反超 scp 98.3）、84 commits | **全部随 core 迁移** |

即：russh 连接/认证/代理/跳板、SFTP 队列与打包传输、agentless 监控采样、网络诊断、SQLite 存储、keyring 凭据、模板——**P2/P3/P4 的后端全部现成且有测试**。这正是 REFACTOR-PLAN 原估算里最贵的部分（P2 SSH 15–25 天 + P3 监控 4–6 天 + P4 SFTP 8–12 天），在本方案下缩为「UI 接线」。

### 2.3 桥接：UniFFI（支柱基本成立，一处需实测）

- **项目状态**：mozilla/uniffi-rs，MPL-2.0，5.2k stars，仓库 2026-12-21 仍有推送——活跃。
- **async 支持**：官方支持将 Rust async fn / Future 转为 Swift `async/await`（用户指南 futures 章节），含 `async_runtime` 属性、取消语义、async trait 方法——覆盖「Swift 侧 await 一次 SFTP 传输/监控采样」的需求。
- **对象/回调模型**：interface object（`SessionHandle`）+ callback interface（Rust→Swift 事件推送）是 UniFFI 常规用法，可承载 74 个 IPC command 的 API 面重组（见 §3.4）。
- **待实测点**：终端字节流的**持续高吞吐**场景（`find /` 输出洪水、`cat` 大文件）下，UniFFI 回调/轮询的开销与 Swift 主线程调度抖动。单次调用微秒级、配 32–64KB 批量应无压力，但**必须 spike 验证**（§5 R1）。
- 版本策略：pin 具体版本（UniFFI 0.x 无稳定性承诺）；vendored SwiftTerm 不改源码（REFACTOR-PLAN 既定纪律，保上游同步）。

---

## 3. 关键设计决策

### 3.1 终端字节流：建议「拉模型为主，回调唤醒可选」

旧架构（Tauri）：russh channel → term_bridge.rs → Tauri 事件/Channel → xterm.js 渲染；UTF-8 carry 逻辑存在（面向 web 前端的字符串事件）。
新架构：VT 仿真在 SwiftTerm（Swift 侧），**Rust core 只搬字节**，与旧架构分工相同：

- **下行**（远端→屏幕）：推荐 Swift 侧后台队列按 30–60Hz 或「有数据即取」调用 `read_output(session, max_bytes) -> Data`（拉模型），配 ≥32KB 或 ≤16ms 批量。理由：避免回调线程→主线程 marshaling 的调度不确定性，背压天然（Swift 取多快，Rust 队列攒多快），与渲染帧率对齐。若实测延迟不够再叠加 UniFFI callback 唤醒。
- **上行**（键盘→远端）：keyDown/marked text → SwiftTerm 解析 → `write_input(session, Data)`（UniFFI 同步调用，core 内入非阻塞队列即可）。
- **resize**：SwiftTerm sizeChanged delegate → `resize(session, cols, rows)` → russh channel.window_change。

### 3.2 UTF-8 carry 可以删（简化机会，需验证）

term_bridge.rs 的 carry 逻辑是为「切干净的字符串发给 web 前端」。SwiftTerm 的 VT 解析器是字节状态机，跨 chunk 的部分序列/多字节字符天然可续（HeadlessTerminal 与本地 PTY 路径均为二进制 feed，myterm 原型已证分块 feed 工作）。**删 carry 是简化，但列入 spike 验证项**。

### 3.3 tokio runtime 归属

rustshell-core 在 `cdylib_init`（或首次调用）时创建多线程 tokio runtime 并持有；UniFFI 函数经其派发；Swift 主线程永不阻塞（async fn 或 fire-and-forget + 回调）。连接中断/传输取消用 UniFFI 取消语义或 token 模式。凭据（keyring 3.6，需 apple-native feature）与存储（rusqlite bundled）**留在 Rust 侧**——复用现有实现与测试，不在 Swift 重写成 Security.framework。

### 3.4 API 面重组：74 个 IPC command → UniFFI 命名空间

按现有前端 store 的领域分组即可：

| UniFFI 接口 | 覆盖（现 ipc/* 领域） |
|---|---|
| `SessionService` / `SessionHandle`（interface object） | 连接管理、ssh/manager、term_bridge、terminal 读写/resize、events |
| `SftpService` | sftp/ops、cache、pack、transfer 队列与进度 |
| `MonitorService` | sampler/parser/ring，高频样本节流 1–2Hz 上推 |
| `NetDiagService` | ping/trace |
| `SettingsService` / `CredService` | store/*、templates、creds |

事件出口统一为 `EventSink` trait（前次分析方案）：core 内 5 个事件耦合文件只认 trait；UniFFI 层把 trait 实现为 callback interface，Swift 侧收回调后 dispatch 到主线程。

### 3.5 UI 壳技术选型（沿用 REFACTOR-PLAN §3.3 结论）

SwiftUI 为主 + AppKit 桥接：终端必须走 AppKit 路径（NSViewRepresentable 包 SwiftTerm 的 NSView；焦点/IME——marked text、全角、key repeat——是 AppKit 强项）；会话树用 NSOutlineView（自带拖拽）、文件表用 NSTableView（排序/多选成熟）；分屏为自绘 PaneTree（二叉树，同连接多 channel，zoom/equalize/swap）；监控图表 Swift Charts；命令栏/补全为自定义 NSView（Tab 三态补全：路径→服务器目录、首词→PATH 命令、否则 cwd 路径——对标 finallyshell 917 行实现）。保守备选全 AppKit 开发慢 2–3 倍，不推荐。

---

## 4. 与备选路线对比

| 维度 | 保持 Tauri（现状） | 纯 Rust GUI（egui/iced） | **swiftshell 方案** | 直接采用 finallyshell |
|---|---|---|---|---|
| 平台 | Win/macOS/Linux | 三平台 | **仅 macOS**（SwiftTerm 有 iOS 动向，壳层 AppKit 锁死桌面 Apple 平台） | 三平台 |
| 终端引擎 | xterm.js（WebView 内） | 自绘（**最大受阻点**） | SwiftTerm v1.99.6（MIT，成熟，本地已证） | libghostty-vt（C） |
| 后端 | 现有 100% | 100% | rustshell-core ~95%（抽 crate 1–2 天） | — |
| 工程量 | 0（已准 beta） | 4–7 月（前次分析否决） | **25–39 人日**（§6） | 0 |
| 质感 | WebView 质感；菜单/Keychain/通知需桥 | 全部自制 | **原生**：Metal、真 AppKit 控件、系统 Keychain、原生菜单/Dock 进度 | 原生（Go+MyGo） |
| 许可 | — | — | MIT/MPL-2.0 全兼容 | **PolyForm Noncommercial 1.0.0（禁商用）** |
| 状态 | 在用 | 已放弃（../rust 原型已删） | 方案已记录，PLAN.md 缺失，有 v0.2.0 原型痕迹 | 仅作 UX 对标 |

**分水岭**：若三平台是硬需求 → 保持 Tauri（或「先抽 core、短期 Tauri 壳、长期再上 Swift 壳」的双轨）；若目标是打磨一个原生 macOS 的 FinalShell 级工具 → 本方案是最短路径。finallyshell 因许可只能当 UX 参照（REFACTOR-PLAN §2 已详析其交互，法律边界：只对标界面/功能，不复制代码/脚本/资源）。

---

## 5. 风险清单与缓解

| # | 风险 | 等级 | 缓解 |
|---|---|---|---|
| R1 | UniFFI 桥接终端吞吐/主线程抖动（`find /` 洪水、大文件 cat） | **高（未实测）** | Phase S spike：洪水测试 + 32–64KB 批量 + 拉模型；不达标再降级为共享内存 ring buffer 或纯 C ABI |
| R2 | RemoteTerminalView 需自建（SwiftTerm 主线是本地 PTY） | 中 | 核心是字节状态机（HeadlessTerminal 为证）；feed/resize/input 三接口，spike 内完成 |
| R3 | CJK/IME/marked text 经 SwiftTerm 的实测 | **高（无本地证据）** | spike 专项：中文输入、全角字符、大段粘贴、key repeat；REFACTOR-PLAN 称 marked text 走 AppKit 路径，需实证 |
| R4 | tokio ↔ UniFFI 线程模型/取消语义（传输中拔线） | 中 | 官方 async/取消支持；core 内 token 模式；spike 覆盖断开场景 |
| R5 | 删 UTF-8 carry 后跨 chunk 解析 | 低 | spike 验证项；不成立则保留 carry（成本极小） |
| R6 | 双语言构建/签名/崩溃排查（cargo+UniFFI codegen+swiftc；notarization 含原生库；符号化跨语言） | 中 | 构建脚本一次打通；dSYM 双份管理；沿用 myterm 的 pkgbuild ad-hoc 起步 |
| R7 | 平台收窄（macOS-only）与三平台原目标冲突 | **产品决策** | 用户拍板；rustshell-core 与 UI 无关，未来 Tauri Win/Linux 壳可复用同一核心（抽 core 是无悔投资） |
| R8 | 上游耦合：SwiftTerm 升级、UniFFI 版本漂移 | 低 | vendored 不改源码（既定纪律）；UniFFI pin 版本 |
| R9 | swiftshell v0.2.0 已有原型下落不明（本机跑过、崩溃过、源码缺失） | 中 | **先找回/确认**，避免重复实现已有功能 |

---

## 6. 成本估算（对比 REFACTOR-PLAN 原 53–81 人日）

后端复用使原 P2/P3/P4 大幅缩水，新增桥接与双语言成本：

| 阶段 | 内容 | 估算 |
|---|---|---|
| Phase S（spike 门禁） | rustshell-core 骨架（EventSink trait）+ UniFFI cdylib + Swift 接线连通 1 台真机；R1/R2/R3/R4/R5 全项验证 | **2–3 天** |
| Phase 1 | 会话模型 + 垂直标签 + RemoteTerminalView + 分屏 PaneTree + 连接存储/凭据复用 + 设置窗（复用 myterm Settings.swift） | 8–12 天 |
| Phase 2 | SFTP UI（NSTableView 文件面板 + 传输进度面板，后端队列/进度事件复用） | 5–8 天 |
| Phase 3 | 监控 UI（Swift Charts，复用 sampler/parser）+ 网络诊断 UI | 3–5 天 |
| Phase 4 | 命令栏（Tab 三态补全）+ 快速命令（templates 复用）+ shell integration（OSC 133/7501 接线） | 3–5 天 |
| Phase 5 | 打包/签名/公证/Sparkle 更新/i18n/编辑器（NSTextView，可选——原生编辑器远比原 egui 路线便宜）/导入 | 4–6 天 |
| **合计** | | **25–39 人日** |

对照：REFACTOR-PLAN 原估算含自建 SSH 后端（P2 15–25 天）、监控（P3 4–6）、SFTP（P4 8–12）——这三块在本方案下变成 UI 接线。省下的 20–40 天即「复用 rustshell-core」的直接价值。

---

## 7. 建议路径

1. **无悔动作（无论最终是否走本路线）**：抽 `rustshell-core`（1–2 天：EventSink trait 化 5 个事件耦合文件，剥离 ipc/ 与 lib.rs）。收益：本方案的桥接基础；Tauri 现状可继续用同一 core（ipc/ 改为调 core）；未来任何 UI 路线（含 Win/Linux Tauri 壳）共享同一后端与 139 个测试。
2. **找回 swiftshell v0.2.0 原型**（R9）：确认源码/构建产物下落，评估已有功能面。
3. **Phase S spike（2–3 天）作为门禁**：R1 吞吐、R3 IME 两项不过 → 停，回 Tauri 路线继续打磨；过 → 按 §6 分期投入。
4. **产品决策前置**：向用户确认 macOS-first 是否接受（R7）。不接受 → 走双轨（core + Tauri 壳），本方案文档留存为 Apple 平台后手。
5. 分期实施按 §6 表推进，每期以「真机可用」为验收粒度；每阶段结束跑 core 的 139 测试回归。

---

## 8. 开放问题（需用户/后续确认）

1. `../swiftshell/PLAN.md`（REFACTOR-PLAN 引用的定稿）缺失——本文档可否充当其底稿，或另写完整 PLAN？
2. swiftshell v0.2.0 原型（dev.local.swiftshell，12-21 曾运行并崩溃）的源码在哪？是否可复用？
3. macOS-only 是否接受（本方案与三平台原目标的根本取舍）？
4. `../rust` 原型（Rust+wgpu myterm）本日已删——确认纯 Rust GUI 路线正式关闭（本文按关闭处理）。

---

## 附：本文引用的本机证据锚点

- `swiftterm/REFACTOR-PLAN.md`（281 行；顶部 2026-12-22 更新注记 = swiftshell 方案决策记录；§1.3 SwiftTerm 存量资产；§2 finallyshell UX 详析；§3.3 UI 选型；§4 P0–P6 估算；§5 风险）
- `swiftterm/Sources/myterm/main.swift`（281 行）+ `Settings.swift`（194 行）+ `Sources/.build/vendor/SwiftTerm`（v1.99.6，132 .swift）
- `rustshell/docs/pure-rust-route-analysis.md`（同日；耦合实测数据来源）
- `rustshell/PROGRESS.md`（P0–P6 记录；沙箱构建偏离说明）
- `rustshell/docs/implementation-review.md`（2026-12-21；Tauri 路线重评、缺口清单）
- `~/Library/Logs/DiagnosticReports/swiftshell-2026-12-21-*.ips`（bundleID dev.local.swiftshell，v0.2.0 build 2）
- `~/Library/Application Support/swiftshell/{connections,quick-commands}.json`
- GitHub：migueldeicaza/SwiftTerm releases（v1.99.6，2026-12-08）；mozilla/uniffi-rs（pushed 2026-12-21，MPL-2.0）+ 官方 async 文档（futures.html）
- `/Users/dream/Downloads/ai/finallyshell/README.md`（Go+MyGo、libghostty-vt、三平台、PolyForm Noncommercial 1.0.0）
