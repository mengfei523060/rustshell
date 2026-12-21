# ssh-agent / gpg-agent 转发方案（P7 候选）

> 状态：方案已评审待排期（2026-12-21 起草）。
> 来源：PLAN §10.3 延后项 10「ssh-agent 集成」升级为本特性，并扩展覆盖 gpg-agent（PGP）转发。
> 上游能力已对照 russh 0.66.2 本地源码验证：**全部走客户端公开 API，无需 fork russh**。

## 0. 目标与范围

两个**按会话**的开关（ConnectDialog 勾选，默认关）：

1. **ssh-agent 转发**：远端会话里 `$SSH_AUTH_SOCK` 指向本地 agent 隧道，远端 `git`/`ssh` 到其它机器可直接用本地私钥，私钥不落地远端。
2. **gpg-agent 转发**：远端 gpg 连接「远端标准 agent socket」时隧道回本地 gpg-agent **extra socket**，远端可用本地私钥签名/解密（含智能卡），私钥与 pinentry 留在本地。

非目标：不做 X11/图形转发；不做本地 agent 管理器（不代启 agent）；不代远端自启 agent。

## 1. 上游能力核实（russh 0.66.2，registry 源码）

| 能力 | 位置 | 说明 |
| --- | --- | --- |
| `Handler::server_channel_open_agent_forward(channel, reply)` | `src/client/mod.rs`（Handler trait 钩子组，约 :3000–3040） | 服务端开 `auth-agent@openssh.com` 通道时回调；`reply.accept()/reject()` 应答 |
| `Handler::server_channel_open_forwarded_streamlocal(channel, reply)` | 同上 | 服务端开 `forwarded-streamlocal@openssh.com` 通道（gpg 转发的入向连接） |
| `Session::agent_forward(want_reply)` | `src/client/session.rs:318/609` | 发全局请求 `auth-agent-req@openssh.com`，向服务端请求 agent 转发 |
| `Session::streamlocal_forward(reply_channel, socket_path)` | `src/client/session.rs:367` | 发 `streamlocal-forward@openssh.com`，`socket_path` = **远端**监听路径；reply 通道收 bool 成败 |
| `Session::cancel_streamlocal_forward(reply_channel, socket_path)` | `src/client/session.rs:393` | 断开时撤销远端监听 |
| 通道类型解析 | `src/parsing.rs:74-84` | `ChannelType::AgentForward`（无 payload）、`ForwardedStreamLocal(StreamLocalChannelInfo)` + reserved |

结论：协商、服务端发起通道的接收、应答全部是公开钩子；我们要写的只有**字节桥接**与**会话生命周期管理**。

## 2. 协议与机制依据

### 2.1 ssh-agent 转发

- 客户端发 `auth-agent-req@openssh.com` 后，服务端每来一个 agent 请求就开一条 `auth-agent@openssh.com` 通道；通道内原样承载 ssh-agent 协议（长度前缀消息流）。本地 agent 的 Unix socket 同样是流语义 → **纯双向字节桥接即可，无需解析协议**。
- **macOS GUI 应用的 SSH_AUTH_SOCK 坑**：从 Finder/Dock 启动的进程 env 里没有 `SSH_AUTH_SOCK`（它由 shell/launchd 会话注入）。解析顺序：
  1. 设置项「SSH agent socket 路径」手动覆盖；
  2. env `SSH_AUTH_SOCK`；
  3. `launchctl getenv SSH_AUTH_SOCK`（读 launchd 用户 env）；
  4. 都失败 → 状态栏提示「未检测到 ssh-agent，可在设置中指定 socket 路径」。

### 2.2 gpg-agent 转发（GnuPG wiki《AgentForwarding》，2024-06-08 修订）

- 本地用 **extra socket**：`gpgconf --list-dir agent-extra-socket`（当前版本默认创建；extra socket 权限更受限，pinentry 提示略有差异——安全上正是想要的）。
- 远端用**标准 socket 路径**：远端 `gpgconf --list-dir agent-socket`（会话建立后 exec 一次解析，5s 超时；fallback `$HOME/.gnupg/S.gpg-agent`、`$XDG_RUNTIME_DIR/gnupg/S.gpg-agent`）。
- 机制等价 `ssh -R <远端标准socket>:<本地extra socket>`：远端 gpg 连标准路径 → 隧道 → 本地 extra socket。
- 三个已知坑及对策：
  1. **远端 gpg 自启 agent 会删掉转发 socket**：我们在会话建立时就请求转发（socket 先存在），远端 gpg 见 socket 在不会自启；文档仍提示远端可用 `gpg --no-autostart` 保险。
  2. **远端仍需公钥**（`gpg -K` 列收件人、加密需要）：私钥不在远端，公钥本来就该在——FAQ 说明。
  3. **远端陈旧 socket** 导致 bind 失败：失败时提示 sshd 开 `StreamLocalBindUnlink yes` 或手动清理；**不自动 `rm -f` 远端标准路径**（会误杀远端用户自己在跑的 agent）。

## 3. RustShell 实现设计

### 3.1 存储（`sources/src-tauri/src/store/db.rs` 迁移 v5，只追加）

```sql
ALTER TABLE sessions ADD COLUMN forward_agent INTEGER NOT NULL DEFAULT 0;
ALTER TABLE sessions ADD COLUMN forward_gpg   INTEGER NOT NULL DEFAULT 0;
```

`MIGRATIONS` 数组下标 4（= v5），与 proxy_json 的 v4 同模式；DAO 读写同步加字段。

### 3.2 协商与会话接线（`ssh/manager.rs`、`ssh/client.rs`）

- `ConnectParams` 增加 `forward_agent: bool`、`forward_gpg: bool`。
- `SshHandler` 增加字段：`agent_sock: Option<PathBuf>`、`gpg_sock: Option<PathBuf>`、`session_id: String`、`fwd: Arc<ForwardRegistry>`（会话级注册表，存桥接任务 JoinHandle 与远端 gpg 路径缓存；会话关闭统一 cancel）。
- 认证 Ready 后（`do_connect` 组装处）：
  - `forward_agent` → `session.agent_forward(true)`；want_reply 收 false → 推 Status 提示「服务器不支持 agent 转发」，会话继续不中断。
  - `forward_gpg` → 先 exec 解析远端标准 socket 路径，再 `streamlocal_forward(Some(tx), remote_path)`；reply false → 提示「sshd 不支持 streamlocal 转发或远端 socket 被占（可开 StreamLocalBindUnlink）」。
- 会话断开/关闭 → `ForwardRegistry` cancel 全部桥接任务 + `cancel_streamlocal_forward`。

### 3.3 桥接模块（新增 `ssh/agent_bridge.rs`）

- `async fn bridge_unix(channel: russh::Channel<Msg>, sock: PathBuf)`：channel ↔ `tokio::net::UnixStream` 双向拷贝。实现时核实 russh `Channel<Msg>` 的异步读写 API（若实现 `futures::AsyncRead/AsyncWrite` 直接用 `copy_bidirectional`；否则按 `Msg::Data/Msg::Eof/Msg::Close` 手写循环）——两者皆可行，不阻塞设计。
- 钩子接线：
  - `server_channel_open_agent_forward` → accept → 桥到 `agent_sock`（解析顺序见 §2.1）。
  - `server_channel_open_forwarded_streamlocal` → accept → **校验目标路径 == 注册时的 gpg extra socket（白名单）** 后桥接；不匹配 reject（防任意路径桥接）。
- 每会话并发桥接上限 8，超出 `reply.reject("too many agent channels")`。
- 桥接任务挂进 `ForwardRegistry`，随会话关闭取消。

### 3.4 UI

- **ConnectDialog**：两个勾选框「转发 SSH agent」「转发 gpg-agent（PGP）」，tooltip 安全警告：*转发会把本地 agent 能力暴露给远端——远端 root 可请求用你的密钥签名/认证；仅对可信服务器开启*。
- **设置页**：只读展示本地探测结果（agent socket 路径、gpg extra socket 路径、gpgconf 是否可用）+「SSH agent socket 路径」手动覆盖项（macOS GUI 无 env 时用，见 §2.1）。

### 3.5 文档

- FAQ 新增一节：转发风险模型（远端 root ≈ 本地 agent 持有者）、gpg 远端需公钥、`--no-autostart`、`StreamLocalBindUnlink`、macOS SSH_AUTH_SOCK 缺失的处理。
- USER_GUIDE 增补两开关的使用场景（git over ssh、远端签名/解密）。

## 4. 验证计划

- **单元**：桥接帧透明性测试（本地 mock Unix socket 回长度前缀帧，验证字节透传与 EOF/Close 传播）；迁移 v5 幂等测试；gpg 白名单校验测试。
- **集成**（192.168.10.196 实测服务器）：
  - agent：开开关 → 远端 `echo $SSH_AUTH_SOCK; ssh-add -L` 列出本地密钥；远端 `git ls-remote` 私有仓库成功。
  - gpg：本地 agent 有测试密钥 → 远端 `gpg -K` 见密钥；`echo test | gpg --clearsign` 触发**本地** pinentry 并签名成功。
  - 负例：不支持转发的 sshd → UI 提示准确；远端陈旧 socket → 提示指向 StreamLocalBindUnlink。
- **回归**：现有 142 测试全绿 + 新增测试；AX 截图核对 ConnectDialog/设置页布局。

## 5. 里程碑与工作量

| 里程碑 | 内容 | 量级 |
| --- | --- | --- |
| M1 | ssh-agent 转发：迁移 v5 + 协商 + agent_bridge + 对话框 + 单测 | 中 |
| M2 | gpg-agent 转发：远端路径解析 + streamlocal 协商 + extra socket 白名单桥接 + 提示链 | 中 |
| M3 | 实测验证 + FAQ/USER_GUIDE + PROGRESS/PLAN 更新 | 小 |

M1→M2 共享桥接模块与 ForwardRegistry；三者各自可独立提交。

## 6. 已否决的替代方案

| 方案 | 否决原因 |
| --- | --- |
| socat 循环 TCP 中继（GnuPG wiki 的 OpenSSH<6.7 老办法） | 脆弱、需常驻进程、引入外部依赖 |
| fork russh 补钩子 | 无必要：公开 Handler 钩子已覆盖两种服务端发起通道 |
| 「gpg over ssh-agent 通道」 | gpg 客户端不说 ssh-agent 协议，语义不通 |
| 转发前自动 `rm -f` 远端标准 socket | 会误杀远端用户自己在跑的 gpg-agent；改为失败提示 |

## 7. 对 PLAN 的影响

PLAN §10.3 延后项 10 中「ssh-agent 集成」升级为本特性（P7 候选，M1–M3）；「SFTP sudo 支持」维持延后。