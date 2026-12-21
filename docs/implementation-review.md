# rustshell 实现方案重新分析（2026-12-21）

> 范围：用户选定「全面复盘重评估 + 技术选型重审」。
> 方法：不采信 PLAN/PROGRESS 的自述，直接对照 `sources/` 源码、依赖清单、测试与 git 历史复核。
> 结论先行：**路线 1（Tauri 2 + Web 前端 + russh）经实施验证是正确的；架构主体成立；但存在一处计划承诺未落地的功能缺口（自动重连）、一处系统性质量空白（前端零测试）、以及交付链三处未闭合（CI/签名/三平台实跑）。**

---

## 0. 结论速览

| 维度 | 判定 | 一句话 |
|---|---|---|
| 技术路线 | ✅ 正确 | Tauri 2 + russh + xterm.js 的红利全部兑现，无更优替代被忽视 |
| 架构主体 | ✅ 成立 | 双连接、任务模型、IPC 契约、agentless 监控均按设计落地且可运行 |
| 功能完成度 | 🟡 ~95% | P0–P6 完成；**自动重连未实现**（计划承诺）；P7 仅方案 |
| 测试质量 | 🟡 偏科 | 后端 142 测试扎实；**前端 0 测试**（无 vitest/jest） |
| 交付链 | 🔴 未闭合 | CI 从未实跑、签名等证书、Windows/Linux 未实跑 |
| 可发布性 | 🟡 准 beta | macOS 本机可用且实测通过；三平台安装包与公证未就绪 |

**三个最值得立即处理的发现**（详见 §5/§6）：
1. **断线不会自动重连**——PLAN §2.1/§3.11 承诺「指数退避、上限 5 次」，但 `manager.rs` 注释仍写「P1.6 接线」，实际只有手动 `reconnect`。断线后用户必须手动点重连。
2. **前端零测试**——142 个测试全在后端；React 层（9 个 store、627 行 IPC client、全部组件）无任何测试基建。
3. **交付三未闭合**——集成测试 crate 写好了但本机无 docker 从未实跑；CI 无远端仓库无法触发；签名/公证等证书。

---

## 1. 现状盘点（实测数据，非自述）

| 项 | 数值 | 来源 |
|---|---|---|
| git 提交 | 76 | `git log --oneline \| wc -l` |
| Rust 代码 | 41 模块 / 11,117 行 | `find src -name '*.rs'` |
| 前端代码 | 7,857 行（TS/TSX） | `sources/web/src` |
| IPC 命令 | 74 个 | `lib.rs generate_handler!` |
| 后端测试 | **142**（全过） | `#[test]/#[tokio::test]` 精确计数 |
| 前端测试 | **0**（无 vitest/jest） | `find src -name '*.test.*'` 为空 |
| 前端状态 | 9 个 zustand store（1,374 行） | `sources/web/src/stores` |
| 阶段 | P0–P6 完成；P7 仅方案 | PROGRESS.md + timeline |

**后端测试分布**（说明后端质量并非虚数）：parser 19、templates 13、dao 13、client 11、ping 10、pack 10、manager 9、trace 8、integration 7、ring 6、term_bridge 6、proxy 5、sampler 5、transfer 5、cache/ops 各 4、events 3、creds/logs 各 2。解析器与协议层覆盖最厚——这正是最容易出错的地方，投入合理。

**最大源文件**（复杂度集中点，重构候选）：`sftp/pack.rs` 1049、`ssh/manager.rs` 907、`sftp/transfer.rs` 900、`store/dao.rs` 862、`monitor/parser.rs` 787、`ssh/client.rs` 783。

---

## 2. 架构重评

### 2.1 每会话双连接（终端 + 数据）—— ✅ 正确，代价可控

终端连接与 SFTP/监控数据连接分离（`manager.rs` `sessions` + `data_conns` 两张表，数据连接懒建立、独立状态）。复核确认：大文件传输不会阻塞终端交互，监控可独立重连。**代价**：每会话两条 SSH 连接，连接生命周期管理复杂度上升（`open_sftp`/`close_sftp`/`monitor_handle` 各自处理旧连接清理）。判定：收益（队头阻塞消除）远大于代价，维持。

### 2.2 任务/线程模型 —— ✅ 成立

tokio 全异步；每会话一个采样 task；读循环（通道→UTF-8 carry→聚合→有界队列）+ 事件转发器（队列→前端 emit）分离。`term_bridge.rs` 的 carry 机制正确处理了跨 chunk 多字节码点（有测试 `read_loop_preserves_multibyte_across_chunks`）。`russh Handle` 不可 Clone 用 Arc 共享的处理正确。

### 2.3 IPC 契约 —— 🟡 面偏大，缺契约测试

74 个 command + Channel 推送。命令面偏大但按域分组清晰（sessions/credentials/settings/logs/terminal/sftp/transfer/monitor/netdiag/pack/integration）。**问题**：前后端契约靠人肉对齐（`client.ts` 627 行手工封装），无类型生成、无契约测试——后端改签名时前端只能靠运行期发现。Tauri 2 有 schema 生成能力（P5 已更新过 notification ACL），可考虑把 command 签名导出为 TS 类型。

### 2.4 agentless 监控 —— ✅ 产品正确的取舍，工程上偏脆

采样器设计成熟（超时丢弃、连续 3 轮熔断、>10 会话降频、标签页不可见暂停），复用数据连接零服务器安装，对齐 FinalShell 卖点。**但**：依赖解析远端 `/proc`、`ps`、`ss/netstat`、`df` 输出，跨发行版/语言环境脆弱（`parser.rs` 787 行 + 19 测试就是在还这笔债）。判定：路线对，但需补「解析失败降级」与多发行版样本测试（当前测试多为构造样本，非真实多发行版输出）。

### 2.5 断线恢复 —— 🔴 计划承诺未落地（本次重评最重要发现）

- PLAN §2.1/§3.11 明确：「`Reconnecting`（指数退避，上限 5 次）的自动重连」。
- 实际：`manager.rs:5/55/375` 注释仍写「P1.6 接线读循环后实现/接线」；`reconnect()` 只设 `attempt:1` 后调一次 `connect`，**无退避循环、无自动触发**；读循环 EOF/错误后只通知前端「终端退出」，不触发重连。
- 现状能力：keepalive（30s×3，有测试）能**检测**离线并置 Error 态，但**不恢复**。用户须手动重连。
- 判定：这是功能缺口而非 bug——状态机、取消标志、连接流程都齐了，只差「读循环结束→按退避 schedule 重连→上限 5 次→失败转 Error」这段接线。建议列为 P7 前的最高优先补丁。

---

## 3. 技术选型重审（逐项判定 + 被否替代）

| 选型 | 判定 | 复核依据 / 被否替代 |
|---|---|---|
| **Tauri 2 + Web 前端** | ✅ 正确 | 兑现 xterm/Monaco/ECharts 三大控件红利；research §5 五路线中唯一能低成本对齐 FinalShell 全 UI 的。代价：WebView 三平台差异、~11MB 包、IPC 面。纯 Rust 路线（egui/iced/Slint/winit）需自绘终端与编辑器，工程量数量级上升——否决正确。 |
| **russh 0.66** | ✅ 正确，需锁版本 | 唯一严肃的纯 Rust SSH（内存安全、无 C 依赖）。替代 ssh2/libssh 引入 C 绑定与内存安全缺口，否决正确。**风险**：russh 迭代快、API 有 churn，sftp 拆在 russh-sftp 4.0 独立 crate；当前 `0.66` 锁次版本是对的，升级需跑全量测试。 |
| **xterm.js 6** | ✅ 无替代 | Web 生态事实标准，CJK/IME/VT 兼容是路线 1 核心红利。无第二选项。 |
| **React 18 + zustand** | ✅ 够用 | 18 稳定；19 已 stable 但非必需，升级收益低、回归风险中。zustand 轻量适配多 store。维持。 |
| **rusqlite（bundled）** | ✅ 正确 | bundled 避免三平台系统 SQLite 差异，代价是包体增大——对桌面应用可接受。 |
| **keyring 3.6** | ✅ 正确 + 已踩坑 | 平台原生 feature 必须显式开（否则静默回退内存 mock，密码不落盘）。已在 Cargo.toml 注释 + PLAN §1.3 固化。属「已偿还的债」，但需防回归（见 §5）。 |
| **agentless 监控** | ✅ 产品正确 | 零服务器安装是核心卖点；工程偏脆（§2.4）。 |
| **双连接** | ✅ 正确 | 见 §2.1。 |
| **Monaco / ECharts** | ✅ 合适 | Monaco 懒加载控制包体；ECharts 用于主面板，侧栏迷你曲线手写 SVG 零依赖（细节加分）。 |

**选型总评**：无一项需要推翻。唯一需要持续管理的是 russh 版本 churn 与 agentless 解析的跨发行版稳健性。

---

## 4. 计划假设 vs 实施现实

**已验证成立**：xterm.js 中文/IME 正常；Tauri 2 全链路（连接→终端→传文件→监控）跑通；russh-sftp 4.0 offset 支持断点续传（P5.3 落地）；agentless 监控数值与 top 一致；keepalive 30s×3；双连接无队头阻塞；SFTP 实测 114.0 MB/s 反超 scp 98.3（P2.8 基准，CHUNK 32→256KiB）。

**被证伪 / 踩坑后偿还**（均已固化进文档/代码注释）：keyring 不开原生 feature 静默 mock；`fmtKb` 容量单位错位一档（P6.16）；`icon_as_template` 自 Tauri 2.13 deprecated 改 `icon_templated`；tokio-socks 0.4 依赖 tokio 0.3 与项目 tokio 1.x 类型冲突（必须 0.5）；macOS 从 Dock 启动无 `SSH_AUTH_SOCK` env；error 65 = 未签名二进制无「本地网络」权限（ad-hoc 签名 + 重启解决）；OSC 7 跟随钩子需显式安装 + source；连接状态需 `session_state` IPC 补拉。

**仍未验证**（风险敞口）：自动重连（**未实现**，§2.5）；CI 集成测试（本机无 docker 从未实跑）；Windows/Linux 构建与 WebView 行为（仅 macOS 实测）；50+ 会话内存 <500MB 目标；三平台安装包产物。

---

## 5. 技术债与风险清单（按优先级）

| # | 项 | 级别 | 说明 |
|---|---|---|---|
| 1 | 自动重连未实现 | 🔴 功能缺口 | PLAN 承诺、状态机已备、差接线；断线须手动重连 |
| 2 | 前端零测试 | 🔴 质量空白 | 9 store + IPC client + 组件无基建；契约靠人肉 |
| 3 | CI/集成测试未实跑 | 🔴 交付 | docker sshd 方案就绪但无远端仓库触发、本机无 docker |
| 4 | 签名/公证未闭合 | 🟠 发布 | 脚本+entitlements 就绪（P6.6），等 Developer ID 证书 |
| 5 | 三平台未实跑 | 🟠 发布 | 仅 macOS 验证；Win/Linux WebView/字体/IME 未知 |
| 6 | agentless 解析脆 | 🟡 工程 | 跨发行版 /proc/ps/netstat 格式；缺真实样本回归 |
| 7 | russh 版本 churn | 🟡 工程 | 已锁 0.66；升级需全量回归 |
| 8 | keyring mock 回归风险 | 🟡 工程 | feature 已固化注释，需测试兜底防误删 |
| 9 | 无崩溃遥测 | 🟢 可选 | 有日志导出+panic 兜底，无 opt-in 崩溃上报 |
| 10 | 单体 crate | 🟢 可选 | 当前规模可接受；增长后可拆 workspace |

---

## 6. 下一步建议（优先级路线图）

1. **P7-before：补自动重连**（最高用户价值，缺口最小）——读循环结束→指数退避 schedule→上限 5 次→失败转 Error；复用现有 `Reconnecting{attempt}` 状态机与取消标志。预计半天到一天。
2. **前端测试基建**（最大质量空白）——引 vitest，优先覆盖 9 个 store 与 `client.ts` IPC 封装的契约（mock `@tauri-apps/api`）。
3. **闭合交付链**——建远端仓库触发 CI；跑通 docker sshd 集成测试；推进签名证书。
4. **P7 agent 转发**（方案已交付 `docs/agent-forwarding-plan.md`）——M1 ssh-agent → M2 gpg-agent → M3 实测。
5. **三平台早期验证**——至少在 Windows/Linux 各跑一次终端链路，暴露 WebView 差异。
6. **agentless 解析加固**——补多发行版真实输出样本测试 + 解析失败降级路径。

---

*本文档为 2026-12-21 时点的重评快照；数据以当时 `sources/` 与 git 历史为准。*