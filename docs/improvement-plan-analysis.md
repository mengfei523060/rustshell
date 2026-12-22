# rustshell 改进方案分析

> 基线：2026-12-22 对 `sources/` 源码、git 历史、构建产物、日志的实测核查（非自报）。
> 输入：[implementation-review.md](./implementation-review.md)（12-21）复核 + 12-22 签名/TCC 事故处置 + 两份 UI 路线分析（[pure-rust](./pure-rust-route-analysis.md) / [swiftterm](./swiftterm-ui-route-analysis.md)）。

## 0. 结论速览

- **产品主体已成熟**：P0–P5 代码完成、P6 7/9；Rust 后端 10,924 行 / ~140 测试 / ~70 IPC 命令，SFTP 114.03 MB/s 反超 scp，12 套主题、FAQ 11 条、用户指南 8 章齐备。改进重心不再是「堆功能」，而是**发布闭合 + 可靠性收口 + 质量基建**。
- **四条主线**：
  - **A 发布闭合**（v0.1.0 阻断项）：签名/公证、CI 激活、三平台验证、陈旧产物重建；
  - **B 可靠性缺口**（PLAN 承诺未落地）：自动重连、会话恢复、端口转发 GUI；
  - **C 质量基建**：前端测试、IPC 契约、解析器加固、性能回归基线；
  - **D 发布后候选**：P7 agent 认证/转发（方案已定稿）、ssh config 导入等。
- **三个用户拍板点**：① Developer ID 证书何时申请（外部依赖最长）；② 10 个未推送提交 + CI 文件移位可立即执行；③ UI 路线（Tauri 现状 vs swiftterm spike）决定 C 线前端投入。
- **路线无关性**：A/B 全部、C 的后端部分、core 抽取都是**路线无关投资**——无论 Tauri 现状还是切 swiftterm 都不浪费；只有前端测试/契约投入与路线决策耦合。

## 1. 现状基线（12-22 实测）

| 维度 | 实测状态 | 备注 |
|---|---|---|
| 阶段进度 | P0 5/6 · P1–P5 ✅ · P6 7/9 | P6 余：6.4 端口转发 GUI、6.6 签名（需证书）、6.7 自动更新 |
| 代码规模 | Rust 10,924 行；前端 7,493 行 | `find sources/src -name '*.rs'` / `web/src` ts+tsx 实测 |
| 测试 | Rust ~140 `#[test]`；前端 **0** | review 时点 142，现测 140（编辑器移除微调）；前端无 vitest |
| IPC | ~70 命令注册 | review 74（编辑器移除 sftp_read/write_file 前）；手工对齐 |
| git | 84 提交；**本地 main 领先 origin 10 提交未推送** | origin=github.com/mengfei523060/mshell-rust（私有/404，无法从外部确认 Actions） |
| CI | `sources/ci/ci.yml` 存在但**从未触发** | 文件在 `sources/ci/` 而非 `.github/workflows/`（文件头自注「入库时移至」）；三平台 check + docker sshd integration 矩阵齐备 |
| 集成测试 | `sources/tests/tests/e2e.rs` 就绪 | 本机无 docker 从未跑过；CI 未触发 → 零执行记录 |
| 签名 | 仅 ad-hoc；`sign_notarize.sh` + entitlements 就绪（3e10afc） | 12-20 / 12-22 两次 TCC「本地网络」被回收，**ad-hoc 签名每次内容重建都失权**（12-22 事故实证） |
| 发布产物 | `RustShell-0.1.0.dmg` **陈旧**：12-20 17:34、未签名、早于 12-21 重建与 12-22 重签 | 根目录 `.app` 为 12-22 重签版，可用 |
| unwrap 审计 | 非测试 35 处：33 处 manager.rs `lock().unwrap()`（Mutex 投毒标准模式）+ 2 处 `unwrap_or` | **风险低，无需专项清理**（对 review 的「unwrap 面大」担忧降级） |
| 安全配置 | `tauri.conf.json` `csp: null`；capabilities 最小化（core+dialog+notification）✅ | CSP 可收紧；keyring 原生后端无回归守卫 |
| 文档卫生 | 无 CHANGELOG、无 LICENSE（PLAN §4 结构列了 LICENSE） | PROGRESS 总进度表「0.5 CI 待远端仓库」已过时（远端已存在） |
| 性能 | 终端 104.88 MB/s、SFTP 114.03 MB/s 已实测 | 50 会话内存 <500MB、输入 RTT p95 <50ms **未验证** |

### 对 implementation-review 的两处修正

1. 「CI 无远端仓库无法触发」→ **过时**：origin 已配置（12-21 后），但 10 提交未推送 + workflow 文件位置不对，Actions 依然从未跑过。修复成本极低（移文件 + 推送）。
2. 「unwrap/expect 散布有 panic 风险」→ **降级**：实测 33/35 是 `Mutex::lock().unwrap()` 标准模式，非业务 panic 面。

## 2. 改进项分级

### A 发布闭合（v0.1.0 发布阻断）

| # | 项 | 依据 | 工作量 | 依赖 |
|---|---|---|---|---|
| A1 | **签名 + 公证（Developer ID）** | 12-22 事故实证：ad-hoc 签名下 TCC「本地网络」/keychain ACL 随每次重建失效，用户被迫反复点「允许」。Developer ID（稳定 Team ID + designated requirement）使权限**跨重建持久**，同时解决 Gatekeeper 与 keychain 漂移。脚本已就绪 | 脚本 0.5 天 + **证书外部等待**（Apple Developer $99/年，用户动作） | 证书申请 |
| A2 | **CI 激活** | `sources/ci/ci.yml` 移至 `.github/workflows/ci.yml` + 推送 10 提交 → 首次跑三平台 check + docker sshd e2e。闭合「集成测试零执行」 | **0.5 天** | 推送权限确认 |
| A3 | **Windows/Linux 验证** | PLAN 自标中风险（WebView/字体/IME 差异）；三平台从未构建。CI 至少先给出构建信号，理想加真机冒烟 | CI 构建即得；真机冒烟 1–2 天 | A2 |
| A4 | **发布产物重建** | DMG 为 12-20 未签名旧构建；签名流水线就绪后重建 .app + .dmg（+公证 staple） | 0.5 天 | A1 |
| A5 | **自动更新（6.7）** | 原缓建项；**没有稳定签名就不能做**（更新包同样要过 Gatekeeper），排序应在 A1 之后 | 1–2 天 | A1 |

### B 可靠性缺口（PLAN 承诺未落地）

| # | 项 | 依据 | 工作量 |
|---|---|---|---|
| B1 | **自动重连** | review §2.5 头号发现，12-22 复核**仍未接线**（`manager.rs:5/55/363` 注释仍写「P1.6 接线」）。状态机 `Reconnecting{attempt}`、取消 flag、`reconnect_session` 手动 IPC、keepalive 均已就绪，只缺「read loop EOF → 指数退避调度 → 上限 5 次 → Error 态」这段线。**用户价值最高的一项** | 0.5–1 天 |
| B2 | **会话恢复** | PLAN §3.11：标签页布局持久化 + 启动自动重连（可配置）。现状仅 SplitPane 高度存 localStorage，重启后无布局恢复、无自动重连。依赖 B1 | 1–2 天 |
| B3 | **端口转发 GUI（6.4）** | 原缓建项；端口转发核心功能已在（转发管理 IPC），缺 GUI 入口 | 1 天 |
| B4 | **权限体验增量** | CONNECT_NO_ROUTE 提示已含本地网络指引（7efb061 + FAQ §5，勿重复补）；增量：错误弹窗加「一键打开系统设置→本地网络」deep-link 按钮（`x-apple.systempreferences`），把 12-22 式人工排查变成产品内自助 | 0.5 天 |

### C 质量基建

| # | 项 | 依据 | 工作量 | 路线耦合 |
|---|---|---|---|---|
| C1 | **前端测试基建** | 前端 7,493 行 / 0 测试；vitest + 9 stores 纯函数测试 + `client.ts`（607 行）IPC 契约 mock | 2–3 天 | **高**——若切 swiftterm 路线则沉没；建议路线拍板后再投入，或只做 store 纯函数（低成本部分） |
| C2 | **IPC 契约** | ~70 命令手工对齐，后端签名变更只有运行时才暴露；评估 Tauri schema 生成或轻量契约测试 | 1–2 天 | 中（TS 侧） |
| C3 | **agentless 解析加固** | review #6：多发行版真实输出样本 + 解析失败优雅降级 | 1–2 天 | 无 |
| C4 | **性能回归基线入 CI** | 终端 104.88 MB/s、SFTP 114.03 MB/s 已有实测数 → 固化为回归基线；补验 50 会话内存 <500MB、输入 RTT p95 <50ms | 0.5–1 天 | 无 |
| C5 | **rustshell-core 抽取** | 5,259 行零耦合（review 实测），任何 UI 路线都复用；**no-regret 投资**，若路线决策临近可先做 | 1–2 天 | 无（正合各路线） |

### D 发布后候选（沿用 PLAN §10.3 次序，不扩范围）

| # | 项 | 状态 |
|---|---|---|
| D1 | P7 agent 认证（A1–A3）+ agent 转发（M1–M3） | 两份方案 12-21 **已定稿待排期**（russh 0.66.2 公开 API 验证，无需 fork） |
| D2 | ssh config 导入 | §10.3 长期项；**采用率杀手锏**（运维存量配置零成本迁移） |
| D3 | i18n en（6.3 偏离） | MVP 用户为中文运维，可延后 |
| D4 | 跳板机、OSC 133、2FA TOTP、zmodem 探测、多窗口、远程文件监视 | §10.3 长期清单，按需求触发 |

### E 工程卫生（小项，顺手做）

- 补 **LICENSE**（PLAN §4 结构要求；仓库若公开更必要）与 **CHANGELOG**；
- 更新 PROGRESS 总进度表「0.5 CI 待远端仓库」→ 远端已存在、待移位+推送；
- `tauri.conf.json` `csp: null` → 收紧 CSP（tauri:// 自有资源 + 必要 inline 样式白名单）；
- keyring 原生后端加回归守卫测试（防静默回退 mock）；
- manager.rs `lock().unwrap()` 可选换 `parking_lot`（消除投毒 panic 面，低优先）；
- WAL 168KB 未 checkpoint：SQLite 自动 checkpoint 阈值 ~4MB，**无需动作**。

## 3. 路线决策影响矩阵

| 改进项 | Tauri 现状 | 切 swiftterm 路线 | 结论 |
|---|---|---|---|
| A1–A5 签名/CI/三平台/产物/更新 | ✅ 有效 | ✅ 有效（后端产物通用） | **路线无关，先做** |
| B1 自动重连、B2 会话恢复、B3 转发 GUI | ✅ 有效 | ⚠️ B1/B2 逻辑可移植，GUI 重做 | B1/B2 后端部分路线无关 |
| C3 解析加固、C4 性能基线、C5 core 抽取 | ✅ 有效 | ✅ 有效 | **路线无关，先做** |
| C1 前端测试、C2 IPC 契约（TS 侧） | ✅ 有效 | ❌ 沉没成本 | **等路线拍板** |
| D1–D4 | ✅ | ⚠️ 部分重做 | 排期时再评估 |

> 纯 Rust 路线已于 12-22 关闭（原型 `../rust` 删除，见 [pure-rust 分析](./pure-rust-route-analysis.md)）；swiftterm 路线为**有条件 GO**（[swiftterm 分析](./swiftterm-ui-route-analysis.md)）。在路线拍板前，资源应全部投向路线无关项。

## 4. 建议执行顺序（两周视角）

**第 1 周（路线无关 + 外部依赖启动）**
1. A2 CI 激活（0.5 天）：移 workflow 文件 + 推送 10 提交 → 看首次三平台结果；
2. B1 自动重连续线（0.5–1 天）：用户价值最高、状态机已就绪；
3. A1 证书申请提交（用户动作，外部等待期并行其它项）；
4. E 工程卫生打包（LICENSE/CHANGELOG/CSP/PROGRESS 修正，0.5 天）。

**第 2 周（可靠性收口 + 验证）**
5. B2 会话恢复（1–2 天，依赖 B1）；
6. A3 三平台验证（CI 构建信号 + 有条件时真机冒烟）；
7. C4 性能回归基线（0.5–1 天）+ C3 解析加固启动；
8. B4 权限自助 deep-link（0.5 天）。

**证书到位后**
9. A1 签名+公证接线 → A4 产物重建 → A5 自动更新评估 → **v0.1.0 发布门**：A1–A4 + B1 + CI 绿。

**路线拍板后（决策点）**
10. C1 前端测试 / C2 IPC 契约 / C5 core 抽取按路线结果排期。

## 5. 需要用户拍板

| # | 决策 | 影响 |
|---|---|---|
| 1 | **Developer ID 证书**：现在申请？（$99/年） | A1 前置，外部依赖最长；不办则 TCC 反复失权问题无解，自动更新（A5）与分发（Gatekeeper）均不可行 |
| 2 | **推送 10 提交 + CI 文件移位**：确认可执行？ | A2，半天工作量，CI 从「从未触发」到首次运行 |
| 3 | **UI 路线**：Tauri 现状 vs swiftterm spike？ | 决定 C1/C2 与 GUI 类投入；拍板前只做路线无关项 |
| 4 | **v0.1.0 范围**：三平台首发，还是 macOS-first？ | 决定 A3 是发布门还是发布后项 |

**已拍板（2026-12-22，用户）**：① 证书缓办（A1 签名+公证、A5 自动更新、Gatekeeper 分发顺延，证书到位后按 §4「证书到位后」清单恢复）；② 已执行——旧仓库 `mshell-rust` 已被删除，重建为公开仓库 `mengfei523060/rustshell`，12 提交已推送；余 CI 移位提交阻于 PAT 缺 `workflow` scope，补齐后推送（详见 PROGRESS 12-22 13:00 记录）；③ Tauri 现状继续，先抽 `rustshell-core`（C5，两条路线都受益的无悔动作）；swiftterm 原生重写留档（docs/swiftterm-ui-route-analysis.md），原生体验成为优先项时先跑 Phase S spike（吞吐/IME 门禁，2–3 天）再决定投入；④ v0.1.0 macOS-first（A3 转为发布后项；CI 三平台构建保留为代码健康信号）。

## 6. 明确不做（范围蔓延防线）

- Zmodem / RDP / 云同步 / 海外加速（PLAN 已裁剪，维持）；
- 多窗口、崩溃遥测、工作区拆分（当前规模不需要，§10.3 按需求触发）；
- i18n en（MVP 用户为中文运维，D3 之前不做）；
- 大文件重构（`pack.rs` 1048 行等）：clippy 零告警、~140 测试护体，**不动**；
- unwrap 专项清理：实测 33/35 为 `lock().unwrap()` 标准模式，**不做**（E 项 parking_lot 为可选项）。

---

*产出：本文档为分析基线，不含代码改动。执行前请逐项确认 §5 决策点；PROGRESS.md 继续按「每步一条记录」纪律追加。*
