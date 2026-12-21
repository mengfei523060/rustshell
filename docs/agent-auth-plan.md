# ssh-agent / gpg-agent 认证方案（P7 候选）

> 状态：方案已定稿待排期（2026-12-21）。范围经用户确认：pgp-agent = gpg-agent SSH 模式（统一 agent 协议客户端）；agent 转发纳入本期（见 docs/agent-forwarding-plan.md，M1–M3）。
> 本文档覆盖 **agent 认证**（agent 作为认证源，私钥零落盘）；**转发**（把本地 agent 暴露给远端）是独立特性，见 docs/agent-forwarding-plan.md。两者共用 socket 探测模块（§3.3）。

## 0. 目标与范围

- 会话认证新增第四种方式「Agent」：私钥由外部 agent 持有（macOS launchd ssh-agent、1Password、Secretive、KeePassXC、gpg-agent SSH 模式、Windows pageant/Win32-OpenSSH），应用不读私钥文件。
- **gpg-agent 统一覆盖**：`enable-ssh-support` 开启时 gpg-agent 暴露 agent 协议兼容 socket，gpg 子密钥/智能卡（YubiKey OpenPGP app）以 identity 形式出现——同一套客户端代码，零额外依赖。
- 非目标：不做 agent 管理页（不代启停 agent、不 `add_identity` 推密钥，可后议）；PGP 文件签名/加密是独立特性（需 sequoia 等重依赖），不在本期。

## 1. 上游能力核实（russh 0.66.2 registry 源码，无需 fork）

| 能力 | 位置 | 说明 |
| --- | --- | --- |
| `AgentClient::connect_env()` | `src/keys/agent/client.rs:75` | 按 `SSH_AUTH_SOCK` 连接 |
| `AgentClient::connect_uds(path)` | 同上 :65 | 自定义 socket（gpg ssh socket、1Password 等） |
| `AgentClient::connect_pageant()` / `connect_named_pipe()` | 同上 :96/:104 | Windows 命名管道现成 |
| `request_identities()` | 同上 :290 | → `Vec<AgentIdentity{ public, comment }>`，identity picker 数据源 |
| `Handle::authenticate_publickey_with(user, key, hash_alg, signer)` | `src/client/mod.rs:561` | 以 `AgentClient` 为 `Signer` 做公钥认证；文档明确 signer 失败后 handle 仍可继续试其他方式 → 天然支持多 identity 逐个尝试 |
| 模块门控 | `src/keys/mod.rs:82` | `pub mod agent;` 无 feature 门控，默认 feature 即可用 |

结论：协商、签名、identity 枚举全是公开 API；我们要写的只有**编排**（探测/过滤/重试循环）与 **UI**。

## 2. 现状锚点

- `Auth` 枚举：`sources/src-tauri/src/ssh/client.rs:38`（Password/KeyFile/KeyboardInteractive 三分支）；认证执行 `client.rs:379-400`。
- 参数组装：`sources/src-tauri/src/ssh/manager.rs:235` `assemble_auth`（密码只从钥匙串注入）。
- 持久化：`sources/src-tauri/src/store/dao.rs:18` `AuthType` 字符串入库；`sources/src-tauri/src/store/db.rs:23` sessions 表（`auth_type`、`key_path` 列）。
- 前端：`sources/web/src/components/session/ConnectDialog.tsx:433` 认证 select；`sources/web/src/ipc/client.ts:16` `AuthType` 联合类型。

## 3. 设计

### 3.1 数据模型

- `AuthType::Agent`（串 `"agent"`）+ `Auth::Agent { socket: Option<PathBuf>, identity: Option<String> }`。
- `key_path` 复用存 socket 路径（NULL = 自动探测）；迁移新增 `agent_identity TEXT`（identity comment，NULL = 尝试全部）。
- 迁移编号实施时顺排（转发方案若先占 v5，agent 认证取 v6；两特性列互不依赖，可各自落地）。
- 旧库零破坏：`auth_type` 为字符串，旧值解析不变。

### 3.2 认证流程

连 agent → `request_identities` → 按 `identity` 过滤（未配置则全量）→ 逐个 `authenticate_publickey_with` → 全败 → `SshError::Auth`（附服务器允许方法，复用现有 AUTH 错误链）。

### 3.3 socket 探测（与转发方案 §2.1 共用，新模块 `ssh/agent_detect.rs`）

解析顺序：

1. 会话/设置项手动覆盖路径；
2. env `SSH_AUTH_SOCK`；
3. macOS `launchctl getenv SSH_AUTH_SOCK`（GUI 应用经 Finder/launchd 启动不继承 shell env，`connect_env()` 在打包 app 里基本失效——必须有这条）；
4. 候选 glob：`/private/tmp/com.apple.launchd.*/Listeners`（launchd）、`~/.1password/agent.sock`、`~/.gnupg/S.gpg-agent.ssh`、`$XDG_RUNTIME_DIR/gnupg/S.gpg-agent.ssh`；
5. 全失败 → 中文提示「未检测到 agent，可在会话/设置中指定 socket 路径」。

### 3.4 UI

- ConnectDialog 认证 select 加「Agent」；socket 输入框（留空 = 自动）+「探测」按钮（列出候选与 identity 数）；identity 下拉（新 IPC `agent_list_identities(socket?)`，默认「尝试全部」）。
- `web/src/lib/errors.ts` AUTH 表补三条文案：未检测到 agent / agent 被锁 / 无匹配 identity。
- SessionTree/会话详情展示认证方式为「Agent」。

### 3.5 文档

- FAQ 增节：gpg `enable-ssh-support` 开启方法、1Password/Secretive socket 路径、macOS GUI env 坑的处理。
- USER_GUIDE 增补 agent 认证使用场景（git over ssh、智能卡登录）。

## 4. 验证计划

- 单元：`AuthType` 序列化往返；identity 过滤逻辑；探测候选顺序（假 HOME 注入）；mock `AgentStream` 的认证循环（全败/第二把成功两条路径）。
- 实测（192.168.10.196）：launchd ssh-agent + `ssh-add` 测试密钥 → 连接成功；gpg-agent SSH 模式 → 成功；负例：无 agent → 提示准确。
- 回归：现有测试全绿 + `tsc && vite build` 通过。

## 5. 里程碑与工作量

| 里程碑 | 内容 | 量级 |
| --- | --- | --- |
| A1 | 后端：枚举/迁移/assemble 分支/client agent 循环/探测模块 + 单测 | 中 |
| A2 | 前端：向导选项/探测按钮/identity picker/errors 文案 | 中 |
| A3 | 实测 + FAQ/USER_GUIDE + PROGRESS/PLAN 更新 | 小 |

A1→A2 可独立提交；与转发 M1–M3 在代码层独立（仅共用探测模块），可并行排期。

## 6. 已否决的替代方案

| 方案 | 否决原因 |
| --- | --- |
| 手写 agent 协议客户端 | russh 已有完整 `AgentClient`，重复造轮 |
| shell out `ssh`/`ssh-add` 二进制 | 外部依赖、错误处理不可控，违背纯 Rust 路线 |
| 仅 `connect_env()` | macOS GUI 启动 env 缺失，打包 app 里不可用，探测链必需 |
| identity 挤进 `key_path` 复用 | 语义过载；独立迁移列更清晰 |

## 7. 对 PLAN 的影响

PLAN §10.3 延后项 10「ssh-agent 集成」升级为本方案（P7 候选，A1–A3）；与转发方案（M1–M3）合并为 agent 集成特性包；「SFTP sudo 支持」维持延后。
