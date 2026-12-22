# rustshell 实施方案（路线 1：Tauri 2 + Web 前端 + russh 后端）

> 版本：v1.1 · 2026-12-20（同日二轮评审修订，优化清单见 §10）
> 目标：用 Rust 复刻 FinalShell 的核心体验——SSH 终端 + SFTP 文件管理 + 无插件（agentless）监控 + 网络诊断 + 会话管理，一体化同屏。
> 前置调研：`../research/finalshell-rust-implementation.md`

## 0. 范围界定

### 0.1 纳入范围（对齐 FinalShell）

| 模块 | 内容 |
|---|---|
| 会话管理 | 会话树/文件夹分组、CRUD、连接测试、历史命令 |
| SSH 终端 | 多标签、密码/公钥/keyboard-interactive 认证、known_hosts、resize、配色主题、命令补全输入框、命令模板、快捷命令、批量下发 |
| SFTP 文件管理 | 浏览/上传/下载/拖拽、目录缓存与预取、打包传输、断点续传、传输队列 |
| 目录同步跟随 | 终端 `cd` → 文件管理器跳转（OSC 7 集成钩子） |
| 监控（agentless） | CPU/内存/磁盘/网络实时曲线、top 进程、端口连接、系统信息——服务器零安装 |
| 网络诊断 | ping 延迟/丢包持续监控、traceroute |
| 编辑器 | 内置 Monaco：远程文件打开/编辑/保存回服务器 |
| 基础设施 | 凭据入系统钥匙串、SQLite 会话库、代理（SOCKS5/HTTP）、设置持久化、三平台打包 |

### 0.2 明确剔除（用户决策，2026-12-20）

| 剔除项 | 理由与影响 |
|---|---|
| **Zmodem（rz/sz）** | Rust 生态无成熟实现，工程量与收益不成比例。替代：SFTP 传输 + 文档说明；后续可在终端流中探测 `rz`/`sz` 序列做接管（远期可选项，不在本方案内） |
| **Windows 远程桌面（RDP）** | Rust 无生产级 RDP 客户端（FreeRDP 绑定不成熟）。客户端只做 SSH |
| **云端同步** | 官方云不可复刻；会话数据仅本地存储（SQLite + 钥匙串）。用户可自行用文件级备份 |
| **海外加速** | 官方私有中继通道，封闭依赖服务器。保留「代理配置」（SOCKS5/HTTP）作为唯一网络优化手段 |

### 0.3 成功标准

- 三平台（Windows x64 / macOS arm64+x64 / Linux x64）安装包可用；
- 对齐 FinalShell 核心工作流：连接 → 终端操作 → 同屏传文件 → 看监控，全程不切换工具；
- 终端高吞吐（`cat` 大文件、编译日志）不卡顿、不断流；
- 内存占用与启动速度显著优于 Java 系同类产品（重写动机）。

## 1. 技术选型（含实测版本，2026-12-20）

### 1.1 总体形态

```
┌────────────────────────────────────────────────────────┐
│ WebView 前端（React + TypeScript + Vite）               │
│  xterm.js 终端 │ Monaco 编辑器 │ ECharts 图表 │ 自绘 UI  │
├─────────────── Tauri 2 IPC（command + Channel 流）──────┤
│ Rust 后端（tokio 异步）                                  │
│  SessionManager │ russh SSH │ russh-sftp │ 监控采样      │
│  SQLite │ keyring │ 子进程探测（ping/traceroute）        │
└────────────────────────────────────────────────────────┘
```

### 1.2 前端依赖

| 包 | 版本 | 用途 |
|---|---|---|
| `@xterm/xterm` | 5.5.0 | 终端仿真渲染（VT 兼容/CJK/IME 现成，路线 1 核心红利） |
| `@xterm/addon-fit` | 0.11.0 | 容器尺寸自适应 cols/rows |
| `@xterm/addon-search` | 最新 | 终端内查找 |
| `@monaco-editor/react` + `monaco-editor` | 最新 | 内置编辑器（语法高亮/折叠/查找替换）；**懒加载**（打开编辑器时才动态 import，数 MB 级 bundle 不应拖累启动） |
| `echarts` | 最新 | 监控曲线、流量图；**按需引入**（`echarts/core` + 折线图等按需 register，控制 bundle 体积） |
| `zustand` | 最新 | 前端状态（会话/标签/传输队列） |
| `react` + `vite` + `typescript` | 18+/7+/5+ | 基础框架 |

### 1.3 Rust 后端依赖（Cargo.toml）

| crate | 版本 | 用途 |
|---|---|---|
| `tauri` | 2.x | 应用框架、IPC、打包 |
| `tauri-plugin-dialog` | 2.x | 原生文件选择对话框（下载路径、密钥文件） |
| `tokio` | 1.x（full） | 异步运行时：SSH 连接、采样、传输全部异步 |
| `russh` | 0.66.x | SSH 客户端：shell/exec 通道、认证、端口转发、自定义 stream（代理） |
| `russh-sftp` | 4.0.x | SFTP 客户端（russh 官方配套） |
| `rusqlite`（bundled） | 最新 | 会话/模板/历史存储 |
| `keyring` | 3.6.x | 系统钥匙串（CredentialBuilder API） |
| `tokio-socks` | 最新 | SOCKS5 代理建链 |
| `tar` + `flate2`/`async-compression` | 最新 | 打包传输的本地侧解包/打包 |
| `serde` / `serde_json` | 1.x | IPC 序列化、配置 |
| `anyhow` / `thiserror` | 1.x | 错误处理 |
| `tracing` + `tracing-subscriber` | 0.1/0.3 | 日志（写应用日志目录，供排障） |
| `uuid`、`chrono` | 最新 | ID 与时间戳 |

**明确不用**：alacritty_terminal/termwiz（终端仿真由前端 xterm.js 承担，后端只搬字节流）；libssh2/ssh2（russh 纯 Rust 足够，避免 C 依赖）。

## 2. 架构设计

### 2.1 连接模型：每会话双连接

每个「服务器会话」有 **两条独立 SSH 连接**（终端连接常驻，数据连接懒建立）：

- **终端连接**（连接会话时建立）：承载 shell 交互通道。低延迟优先，永不参与大流量传输。
- **数据连接**（懒建立）：首次使用 SFTP/监控/打包传输时才建立；承载 SFTP 子系统 + 监控 exec 采样 + 打包传输 exec。大文件传输与终端互不阻塞（避免单 TCP 连接的队头阻塞）；可独立重连/关闭（如用户关掉监控面板后断开省资源，下次使用再建）。

懒建立动机：只开终端的用户不产生第二条连接——轻量用户的资源与服务器端 sshd 压力（MaxStartups/MaxSessions 限制）减半。

`SessionManager` 统一管理两条连接的状态机：

```
Disconnected → Connecting → Authenticated → Ready
                                │ 任意态可 → Reconnecting（指数退避，上限 5 次）
                                └ 用户关闭/进程退出 → Closed
```

### 2.2 线程/任务模型

- tokio 多任务：每个 SSH 连接 = 若干 task（读循环、写循环、监控采样定时器、传输 task）；
- UI 更新一律经 **Tauri 2 `Channel`**（`tauri::ipc::Channel<T>`）推送：保序、比全局事件便宜，官方文档明确用于「下载进度、日志流、流式响应」场景；
- SQLite 访问走 `spawn_blocking` 或独立 DB task，绝不阻塞协议 task；
- 背压原则：**网络读侧尽快收**（进终端桥接缓冲），**推送侧限频合并**（终端数据 16–30ms 或 32KB 聚合一次；监控数据 1Hz 推送）。

### 2.3 后端模块划分

```
src-tauri/src/
├── main.rs / lib.rs          # 入口、Tauri builder、命令注册
├── state.rs                  # AppState：SessionManager + Store + 配置（Arc<Mutex>/Arc<RwLock> 或 actor 化）
├── error.rs                  # 统一错误类型 → IPC 可序列化
├── ipc/                      # tauri command 层（薄，只做参数校验与转发）
│   ├── sessions.rs           # 会话 CRUD、连接测试
│   ├── terminal.rs           # term_open/input/resize/close
│   ├── sftp.rs               # 文件操作与传输
│   ├── monitor.rs            # 监控订阅
│   ├── netdiag.rs            # ping/traceroute
│   ├── commands.rs           # 模板/快捷命令/批量/历史
│   ├── transfer.rs           # 传输队列管理
│   └── settings.rs           # 设置与主题
├── ssh/
│   ├── client.rs             # russh 连接：认证 Handler、known_hosts、代理 stream 包装
│   ├── manager.rs            # SessionManager：双连接生命周期、重连、事件广播
│   └── term_bridge.rs        # shell 通道 ↔ Channel<TermEvent>：PTY 请求、UTF-8 边界处理、限频聚合
├── sftp/
│   ├── ops.rs                # list/stat/mkdir/rm/rename/read/write
│   ├── transfer.rs           # 传输队列、并发控制、进度、断点续传（offset 读写）
│   └── pack.rs               # 打包传输：远端 tar 流 ↔ 本地解包
├── monitor/
│   ├── sampler.rs            # 定时 exec 采样调度（合并命令包）
│   ├── parser.rs             # /proc、df、ps、ss 输出解析（含发行版回退链）
│   └── ring.rs               # 环形缓冲（每指标固定容量，供图表回放）
├── netdiag/
│   ├── ping.rs               # 系统 ping 子进程 + 跨平台参数/输出解析
│   └── trace.rs              # traceroute 子进程 + 解析
├── store/
│   ├── mod.rs                # SQLite 连接、迁移
│   └── dao.rs                # sessions/templates/quick/history/settings 增删改查
├── creds.rs                  # keyring 封装：set/get/delete 会话密码
├── templates.rs              # 命令模板参数替换（占位符语法）
└── integration.rs            # OSC 7 集成钩子的生成/安装/卸载脚本内容
```

### 2.4 前端模块划分

```
src/
├── main.tsx / App.tsx        # 布局骨架：Sidebar │ Tab 工作区 │ StatusBar
├── stores/                   # zustand slices
│   ├── sessions.ts           # 会话树、选中、连接状态
│   ├── tabs.ts               # 标签页、分屏布局（终端上/SFTP 下比例）
│   ├── terminal.ts           # 每标签 xterm 实例注册表、cwd 状态
│   ├── files.ts              # 当前路径、文件列表缓存、传输队列
│   ├── monitor.ts            # 监控数据流（ring buffer 前端镜像）
│   └── settings.ts           # 主题/字号/间隔等
├── ipc/
│   ├── client.ts             # invoke 类型化封装（与后端 command 一一对应）
│   └── channels.ts           # Channel 封装：TermEvent/ProgressEvent/MonitorEvent/PingEvent 解码
├── components/
│   ├── layout/               # Sidebar、TabBar、SplitPane、StatusBar
│   ├── session/              # SessionTree、ConnectDialog（向导：主机/端口/用户/认证）、GroupEditor
│   ├── terminal/             # TerminalView.tsx（xterm 封装：open/input/resize/主题/OSC7 钩子）
│   ├── files/                # FileBrowser（表格列：名称/大小/类型/时间/权限/所有者）、PathPicker、TransferPanel、DragDropZone
│   ├── monitor/              # MonitorPanel（ECharts 曲线）、ProcessList、NetInfo、SysInfo
│   ├── commands/             # CommandInput（补全输入框）、TemplateEditor、QuickPanel、BatchBar
│   ├── editor/               # RemoteEditor（Monaco + 保存回传 + 冲突检测）
│   └── settings/             # SettingsView、ThemeGallery
└── themes/                   # 配色方案 JSON（name → bg/fg/cursor/ansi[16]）
```

### 2.5 IPC 契约（command + Channel）

**原则**：一问一答用 `command`（invoke）；高频/流式用 `Channel` 作命令参数传入。

#### Command 清单

| 命令 | 签名（参数 → 返回） | 说明 |
|---|---|---|
| `list_sessions` | () → Vec\<Session\> | 含分组与连接状态快照 |
| `save_session` | Session → Session | 新建/更新 |
| `delete_session` | id | 级联清理钥匙串条目 |
| `test_connection` | SessionDraft → TestResult | 连接+认证探测，不回显 |
| `term_open` | sessionId, cols, rows, **onData: Channel\<TermEvent\>** → () | 打开终端连接（shell 通道 + PTY） |
| `term_input` | sessionId, data: String | 键盘输入（含 IME 提交后的文本） |
| `term_resize` | sessionId, cols, rows | 触发 PTY SIGWINCH |
| `term_close` | sessionId | 关闭 shell 通道 |
| `sftp_list` | sessionId, path → Vec\<FileEntry\> | 目录列表（带缓存层） |
| `sftp_mkdir` / `sftp_remove` / `sftp_rename` | … → () | 文件操作 |
| `sftp_download` | sessionId, remote, localDir, **onProgress: Channel\<ProgressEvent\>** → taskId | 入队即返回，进度走 Channel |
| `sftp_upload` | sessionId, local[], remoteDir, **onProgress** → taskId | 同上，支持拖拽多文件 |
| `sftp_read_file` | sessionId, path, maxBytes → FileContent | 编辑器打开（限流，如 10MB） |
| `sftp_write_file` | sessionId, path, content, expectMtime → () | 编辑器保存（带冲突检测） |
| `pack_transfer` | sessionId, remotePaths, mode(download\|upload), localDir, **onProgress** → taskId | tar 打包传输 |
| `transfer_list` / `transfer_cancel` / `transfer_retry` | … | 队列管理 |
| `monitor_start` | sessionId, intervalMs, **onData: Channel\<MonitorEvent\>** → () | 开始采样推送 |
| `monitor_stop` | sessionId | 停止 |
| `ping_start` | sessionId\|host, intervalSec, **onData: Channel\<PingEvent\>** → () | 持续 ping |
| `ping_stop` / `traceroute_once` | … | 停止/单次路由追踪 |
| `batch_exec` | sessionIds[], command, **onResult: Channel\<BatchResult\>** → () | 批量执行（exec 通道，聚合回显） |
| `list_templates` / `save_template` / `delete_template` | … | 命令模板 CRUD |
| `run_template` | templateId, sessionIds[], params → BatchResult | 模板填参执行 |
| `list_quick` / `save_quick` / `delete_quick` | … | 快捷命令 CRUD |
| `list_history` | sessionId?, limit → Vec\<HistoryItem\> | 历史命令 |
| `get_settings` / `set_settings` | … | 设置 |
| `set_credential` / `clear_credential` | sessionId, password → () | 钥匙串写入 |
| `install_integration` | sessionId → () | 向远端 .bashrc/.zshrc 安装目录跟随钩子（幂等、可卸载） |

#### Channel 消息类型（serde，camelCase）

```rust
#[derive(Clone, serde::Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum FrontEvent {
    Term  { sessionId: String, kind: TermKind, data: String },   // kind: Data|Exit|Error
    Prog  { taskId: String, kind: ProgKind, done: u64, total: u64,
            speedBps: u64, error: Option<String> },              // ProgKind: Progress|Done|Failed
    Mon   { sessionId: String, sample: MonitorSample },          // 1Hz 快照
    Ping  { sessionId: String, rttMs: Option<f64>, loss: Option<f64>, seq: u64 },
    Batch { sessionId: String, kind: BatchKind, text: String },  // BatchKind: Stdout|Stderr|Exit
}
```

### 2.6 SQLite Schema

```sql
CREATE TABLE sessions (
  id          TEXT PRIMARY KEY,            -- uuid
  name        TEXT NOT NULL,
  group_id    TEXT,                        -- 文件夹分组（可空）
  host        TEXT NOT NULL,
  port        INTEGER NOT NULL DEFAULT 22,
  user_name   TEXT NOT NULL,
  auth_type   TEXT NOT NULL,               -- password | key | keyboard_interactive
  key_path    TEXT,                        -- auth_type=key 时私钥路径
  proxy_json  TEXT,                        -- {"type":"socks5|http","host":...,"port":...,"user":...} 可空
  sort_order  INTEGER DEFAULT 0,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);
CREATE TABLE groups    (id TEXT PRIMARY KEY, name TEXT NOT NULL, sort_order INTEGER DEFAULT 0);
CREATE TABLE templates (id TEXT PRIMARY KEY, name TEXT NOT NULL, body TEXT NOT NULL, params_json TEXT);
CREATE TABLE quick_cmds(id TEXT PRIMARY KEY, title TEXT NOT NULL, body TEXT NOT NULL, sort_order INTEGER DEFAULT 0);
CREATE TABLE history   (id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT, cmd TEXT NOT NULL, ts INTEGER NOT NULL);
CREATE TABLE settings  (k TEXT PRIMARY KEY, v TEXT NOT NULL);   -- JSON 值
CREATE INDEX idx_history_session ON history(session_id, ts DESC);
```

密码/私钥 passphrase **不入库**：keyring 条目 `service="rustshell", username=<session_id>`。

## 3. 关键技术设计

### 3.1 终端数据流（核心链路）

```
xterm.js ──term_input(command)──▶ term_bridge ──▶ russh shell channel stdin
xterm.js ◀─Channel<TermEvent>── term_bridge ◀── russh shell channel stdout
```

russh 侧伪代码（API 以 0.66 文档为准）：

```rust
// ssh/term_bridge.rs
let mut channel = session.channel_session().await?;
channel.request_pty("xterm-256color", cols, rows, 0, 0, &Default::default())?;
channel.exec()?;                      // 或 shell()
// 读循环：读满即推，但做两件事——
//  1) UTF-8 边界：尾部不完整多字节序列留在 carry buffer，下个 chunk 拼接后再推
//     （xterm.js write 接收 String，避免 base64 膨胀）
//  2) 限频聚合：累积 ≥32KB 或 ≥16ms 才 channel.send() 一次
```

前端侧：

```ts
const ch = new Channel<FrontEvent>();
ch.onmessage = ev => { if (ev.type === 'term') term.write(ev.data); };
await invoke('term_open', { sessionId, cols, rows, onData: ch });
term.onData(d => invoke('term_input', { sessionId, data: d }));  // 高频输入可前端微批
new FitAddon().fit();  // 容器 resize → term_resize
```

**输入链路**：`term_input` 每次按键一个 invoke，前端必须微批——10–20ms 聚合击键再发送；粘贴场景按 ≤64KB 分片（否则粘贴一段文本产生数百次 IPC 调用）。

**scrollback**：运维场景需要长历史上翻，xterm.js 默认 1000 行不够；设 10000–50000（可配置，内存代价约 2–10MB/标签）。

**验收要点**：`yes` / `cat 大文件` / 编译日志滚动 5 分钟，CPU 占用平稳、无断流、无乱码（含中文输出）；输入 RTT p95 < 50ms。

### 3.2 认证与 known_hosts

- 自定义 `russh::client::Handler`：
  - `check_password` / 公钥签名 / keyboard-interactive 回调（密码从 keyring 取出注入，绝不经过前端明文回传——`set_credential` 一次性写入后即离开 IPC）；
  - 主机密钥校验：读 `~/.ssh/known_hosts` 比对；未知主机 → 前端弹指纹确认框 → 用户接受后追加保存；不匹配 → 拒绝连接并告警（中间人防护，不可省）。
- **算法兼容长尾**：默认启用现代算法集；对老服务器（CentOS 7 时代）提供会话级「兼容模式」开关，追加 `diffie-hellman-group14-sha1`、`ssh-rsa` 等；仍失败时错误信息给出明确指引（如升级服务端或改用密钥）。

### 3.3 目录同步跟随（cd → 文件管理器跳转）

FinalShell 的标志性交互，实现分三层：

1. **解析层**：xterm.js `term.parser.registerOscHandler(7, handler)` 捕获 OSC 7（`file://host/path` URL），前端更新该标签的 cwd → FileBrowser 导航。
2. **集成层**：多数发行版默认 shell 不发 OSC 7。提供一键「启用目录跟随」：`install_integration` 向远端 `~/.bashrc` / `~/.zshrc` 追加带标记的幂等钩子块（`# >>> rustshell >>>` … `# <<< rustshell <<<`，可卸载）：
   - bash：`PROMPT_COMMAND` 追加 `printf '\e]7;file://%s%s\e\\' "$(hostname)" "$PWD"`
   - zsh：`precmd()` 同上
   - fish：`function fish_prompt` 包装
3. **兜底层**：无钩子时用户仍可在文件管理器手动导航；SFTP 面板导航时反向高亮终端无要求（不做反向联动，避免复杂度）。

### 3.4 agentless 监控采样

**合并采样包**（一次 exec 拿全指标，减少通道开销），每 N 秒（默认 3s，可配）执行：

```sh
sh -c '
echo ==STAT==;  head -1 /proc/stat
echo ==MEM==;   grep -E "^(MemTotal|MemAvailable|SwapTotal|SwapFree):" /proc/meminfo
echo ==NET==;   cat /proc/net/dev
echo ==DF==;    df -P -l -x tmpfs -x devtmpfs 2>/dev/null || df -P -l
echo ==UP==;    uptime
echo ==LOAD==;  cat /proc/loadavg
echo ==PS==;    ps -eo pid,pcpu,pmem,rss,comm --sort=-pcpu 2>/dev/null | head -11
echo ==PORT==;  ss -tunlp 2>/dev/null | head -40 || netstat -tunlp 2>/dev/null | head -40
'
```

- **解析器**（`monitor/parser.rs`）：按 `==TAG==` 分节解析；CPU 率与网卡速率需**两次采样差分**（首样本仅建基线）；`ps`/`ss` 字段差异做回退链（不同发行版/ busybox）。
- **非 Linux 目标**（如 macOS 服务器）：`/proc` 不存在 → 采样包自动降级为 `vm_stat`/`top -l 1` 变体（P3 阶段可选，MVP 只保证 Linux）。
- **存储与推送**：每指标环形缓冲（如 1200 点 ≈ 1 小时@3s）；采样完成即推送（`MonitorEvent`，周期 = 采样间隔），不做中间 1Hz 冗余推送；前端需要更平滑曲线时自行插值。
- **资源保护**：标签页不可见时暂停该会话采样（前端通知 `monitor_stop`）；会话数 >10 时自动拉长间隔。

### 3.5 ping / traceroute

- 子进程方案（跨平台一致、无需 root）：
  - macOS/Linux：`ping -c 1 -t 3 <host>`；Windows：`ping -n 1 -w 3000 <host>`
  - 解析 RTT：正则匹配 `time[=<]\s*([\d.]+)\s*ms`（兼容中文 Windows 输出「时间=xxms」——按数字+ms 匹配而非关键字）；丢包 = 超时/无回包计数。
  - traceroute：`traceroute -m 30 -w 2 <host>`（Windows 无内置 traceroute → 提示用 `tracert`，解析其输出；两者都失败则标记不可用）。
- 持续 ping 以 `PingEvent` 推送，会话树节点显示实时 RTT 小徽标与丢包率；`ping -D` 时间戳不用（平台差异大）。

### 3.6 SFTP 传输与打包

- **队列**：应用层任务队列（默认并发 3），`taskId` 关联 `ProgressEvent`；支持暂停/取消/重试。传输活跃时监控采样共享数据连接可能延后——采样超时直接丢弃该轮、不排队积压；必要时设置里可配传输限速。
- **断点续传**：下载中断后以已收字节为 offset 续读。russh-sftp 的读接口支持指定 offset（4.0 API，实施时以 crate 文档核实；若不支持则在应用层用「临时文件 + offset 打开」实现）。上传续传同理（远端临时文件 append 语义需验证，MVP 可先只做下载续传）。
- **打包传输**：目录级操作用 exec 通道走 tar 流：
  - 下载：远端 `tar czf - <dir>` → 本地流式解包（`tar-rs` + `flate2`）
  - 上传：本地打包 `tar cz` → 远端 `tar xzf -`
  - 进度 = 已传输字节/预估总量（下载侧总量未知 → 只显示速度+字节数）。
- **目录缓存与预取**：`sftp_list` 结果进 LRU 缓存（key=会话+路径，TTL 60s）；用户进入目录 A 时后台预取 A 的兄弟目录 stat；右键「刷新」强制失效。

### 3.7 内置编辑器（已删除，2026-12-21，见 §9 决策记录）

- 打开：`sftp_read_file`（限 10MB，超限提示用外部编辑器/下载）→ Monaco 按扩展名加载语言；
- 保存：先 `stat` 比对 mtime+size 与打开时快照，不一致 → 弹冲突提示（覆盖/放弃/另存）；一致 → 写远端临时文件 `.<name>.rustshell-tmp` → rename 原子替换；
- 大文件/二进制：MIME 判定为二进制则拒绝打开并提示。

### 3.8 命令系统

- **模板**：`body` 含 `{占位符}`，`params_json` 定义占位符列表（名称/默认值/是否必填）；`run_template` 做字符串替换后执行；`templates.rs` 单测覆盖转义与缺失参数。
- **快捷命令面板**：`quick_cmds` 表，前端侧边抽屉展示，点击 → 填入当前终端（写入 shell 通道，不自动回车，用户可改）。
- **批量执行**：`batch_exec` 对选中会话各开 **exec 通道**（非 shell 通道）执行命令，聚合 `BatchResult`（stdout/stderr/exit code 按会话分组）回传前端聚合视图；适合「所有机器 df -h」类运维动作。与「广播到终端」区分：后者直接把命令+回车写入各 shell 通道（交互型场景），P4 两个都做。
- **补全输入框**：本地命令输入框（终端外），数据源 = 该会话 history + 快捷命令 + 模板名；前端模糊匹配下拉；回车 → 写入终端。历史入库时机：term_bridge 检测 shell 集成标记或用户显式发送时记录（MVP：批量/模板执行必入库，终端输入 P4 再加 OSC 133 标记采集）。

### 3.9 代理支持

- 会话级 `proxy_json`；建链时按类型包装 TCP stream：
  - SOCKS5：`tokio-socks` 的 `Socks5Stream::connect`；
  - HTTP CONNECT：手写 CONNECT 握手（发 `CONNECT host:port`，等 `200`）约 50 行；
- 包装后的 stream 交给 russh（russh 的 session 配置接受自定义 stream 类型）。
- 代理认证（用户名/密码）支持；钥匙串同密码规则。

### 3.10 主题与外观

- 主题 JSON：`{ name, bg, fg, cursor, accent, ansi: [16 色] }`；同时驱动 xterm.js theme 与 CSS 变量（终端/侧栏/表格联动）；
- MVP 内置 12 套精选配色（深色为主），结构上支持用户导入导出 JSON 扩展（对齐 FinalShell「100+ 配色」以可扩展性兑现，数量后补）；
- 字号 8–28、行距、字体族选择（前端字体栈 + 等宽校验）。

### 3.11 Keepalive、断线重连与会话恢复

- **Keepalive**：空闲连接会被 NAT/防火墙/会话超时掐断，双保险——
  1. 应用层：russh 客户端周期性发送 SSH keepalive 请求（不支持时以周期 `exec true` 兜底），默认 30s，连续 3 次无响应判断开；
  2. TCP 层：socket 开启 TCP keepalive（尽力而为，平台参数差异大）。
- **重连**：判断开后终端连接与数据连接各自指数退避重连（1s→2s→4s…上限 30s，最多 5 次）；前端显示重连横幅；断线期间的终端输入缓冲（≤256KB，溢出丢弃并提示）。
- **会话恢复**（FinalShell 用户预期）：标签布局（会话列表、分屏比例、活动标签）持久化到 settings；应用启动按用户配置（关/按需/全部）自动重连上次会话；数据连接恢复后仍懒建立。

## 4. 项目结构

```
rustshell/
├── README.md / PLAN.md / LICENSE
├── package.json / vite.config.ts / tsconfig.json   # 前端工程
├── index.html
├── src/                  # 前端源码（见 §2.4）
├── src-tauri/
│   ├── Cargo.toml
│   ├── tauri.conf.json   # 窗口/图标/打包配置（bundle targets: dmg, nsis, deb, appimage）
│   ├── capabilities/     # Tauri 2 权限声明（core:default + dialog 等）
│   ├── icons/
│   ├── migrations/       # SQL 迁移脚本（含 schema_version 表）
│   └── src/              # 后端源码（见 §2.3）
├── tests/                # 集成测试（docker sshd）
└── .github/workflows/ci.yml
```

初始化命令（P0 第一步）：

```sh
npm create tauri-app@latest rustshell -- --template react-ts --manager npm --yes
cd rustshell && npm install @xterm/xterm @xterm/addon-fit @xterm/addon-search \
  @monaco-editor/react monaco-editor echarts zustand
cd src-tauri && cargo add tokio --features full russh russh-sftp rusqlite keyring \
  tokio-socks tar flate2 serde serde_json anyhow thiserror tracing tracing-subscriber uuid chrono
cargo add tauri-plugin-dialog
```

## 5. 分阶段实施计划

> 单人全职估算，总计约 12–13 周。每阶段有独立验收门，未过不进下一阶段。

### Phase 0：环境与骨架（第 1 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 0.1 | 工具链：rustup（stable）、node ≥20、平台依赖（macOS: Xcode CLT；Linux: `libwebkit2gtk-4.1-dev build-essential libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`；Windows: WebView2 Runtime，Win10+ 内置） | `cargo --version`、`npm -v`、`npm create tauri-app` 可用 |
| 0.2 | `create-tauri-app` 生成 react-ts 骨架，改名 rustshell；装 §1.2/§1.3 全部依赖 | `npm run tauri dev` 三平台各自能起空窗口 |
| 0.3 | 搭 §2.3/§2.4 目录骨架（空模块 + `mod` 声明）；引入 tracing（日志写应用数据目录） | 结构编译通过，日志文件出现 |
| 0.4 | 主窗口布局骨架：Sidebar │ TabBar │ 工作区 │ StatusBar 四区 + 暗色基础样式 | 静态布局截图确认 |
| 0.5 | CI 骨架：GitHub Actions 矩阵（ubuntu/macos/windows）跑 `cargo check` + `npm run build` + `cargo test` | 三平台 CI 绿 |
| 0.6 | **russh 兼容性 spike**（全方案最大风险，必须最先做）：纯 Rust CLI（无前端）连真实服务器——密码/ed25519/RSA 公钥（含 OpenSSH 新格式）/keyboard-interactive 认证、现代+老式算法协商、`cat 100MB` 终端吞吐、SFTP 大文件速率 | 产出《算法支持矩阵》与吞吐基线；russh 有致命短板时在此决策 ssh2 回退，避免前端投入后返工 |

**验收门 M0**：三平台开发模式启动，空壳四区布局，CI 绿。

### Phase 1：会话 + SSH + 终端 MVP（第 2–4 周）★ 核心

| # | 步骤 | 产出/验收 |
|---|---|---|
| 1.1 | SQLite 层：迁移框架 + §2.6 schema（先 sessions/groups/settings 三表）+ DAO + `spawn_blocking` 封装 | DAO 单测（CRUD、排序、分组） |
| 1.2 | 会话树 UI：树/文件夹、右键 CRUD、拖拽排序；ConnectDialog 向导（主机/端口/用户/认证方式/密钥选择） | 本地库增删改查可视化验证 |
| 1.3 | keyring 封装：`set_credential`/取用/删除；ConnectDialog 密码只进钥匙串不落库；加密私钥 passphrase 同机制（会话级缓存，可选「记住」） | 钥匙串条目肉眼可见；重启应用密码仍在；加密私钥可用 |
| 1.4 | russh 连接核心：Handler（密码/公钥/keyboard-interactive 三分支，公钥覆盖 ed25519/RSA）、known_hosts 校验与指纹确认框、连接状态机（§2.1）、keepalive（§3.11） | `test_connection` 对真实服务器成功/失败路径全覆盖 |
| 1.5 | term_bridge：PTY 请求（xterm-256color + 初始尺寸）、读循环（UTF-8 carry buffer + 32KB/16ms 聚合）、`term_input`/`term_resize`/`term_close` | 单元测试：UTF-8 分片拼接、聚合窗口 |
| 1.6 | 前端 TerminalView：xterm 实例管理（每标签一实例）、FitAddon、Channel 接线、主题初版（3 套） | **验收：连真实服务器，双向交互流畅** |
| 1.7 | 多标签：标签栏开关/关闭/切换（切换时 xterm 实例保活不重连）、断线重连提示 | 5 标签并发连接稳定 30 分钟 |
| 1.8 | 错误体验：连接失败/认证失败/主机密钥变更的分类提示（错误码 → 中文文案表） | 手工构造四类错误逐一验证 |

**验收门 M1**：多标签连真实服务器日常操作（vim/htop/编译）无卡顿；杀服务器网络后重连提示正确。

### Phase 2：SFTP + 目录同步（第 5–6 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 2.1 | 数据连接：SessionManager 第二连接 + SFTP 子系统打开；连接状态独立展示 | 终端与 SFTP 并存互不影响 |
| 2.2 | `sftp_list`/stat/mkdir/remove/rename + FileBrowser 表格组件（列齐全、排序、右键菜单、双击进目录/打开文件） | 远程目录浏览操作全集 |
| 2.3 | 上传/下载：`tauri-plugin-dialog` 选路径、拖拽上传区、`ProgressEvent` 进度条、并发队列（默认 3）+ TransferPanel | 百文件目录传输进度正确、可取消 |
| 2.4 | 目录缓存 + 预取（§3.6）+ 手动刷新 | 大目录（万级文件）二次进入秒开 |
| 2.5 | OSC 7 解析（registerOscHandler）+ 前端 cwd 状态 + FileBrowser 跟随 | 手工发 OSC 7 序列验证跳转 |
| 2.6 | `install_integration`：bash/zsh/fish 钩子生成、幂等安装（标记块）、卸载命令；设置页开关 | 在真实服务器启用后 `cd` 即跟随；重复安装不重复追加 |
| 2.7 | 分屏布局：终端上/SFTP 下可拖比例（SplitPane），布局持久化 | 对齐 FinalShell 同屏形态 |
| 2.8 | SFTP 吞吐基准：大文件（1GB）单通道速率 vs 服务器侧 scp 基线；差距 >2× 时实施并行多通道分片（大文件切段多通道并行下载、本地合并） | 基准报告存档；分片并行按需启用 |

**验收门 M2**：终端 `cd /var/log` → 文件管理器 1 秒内跳到该目录；上传下载稳定。

### Phase 3：监控与网络诊断（第 7–8 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 3.1 | 采样调度：数据连接上的定时 exec（§3.4 合并命令包）+ 首样本基线 + 差分计算 | 采样 task 单测（给定固定输出 → 期望指标） |
| 3.2 | 解析器全套：/proc/stat、meminfo、net/dev、df、loadavg、ps、ss（含回退链） | 解析 fixture 单测 ≥15 组（含 busybox/老版本格式） |
| 3.3 | 环形缓冲 + `MonitorEvent` 1Hz 推送 + 不可见标签自动暂停 | 30 分钟采样内存平稳（<50MB/会话） |
| 3.4 | MonitorPanel：ECharts 四联曲线（CPU/内存/网络/磁盘）+ top 进程表 + 端口连接表 + 系统信息卡 | 与服务器 `top`/`free` 交叉核对数值一致 |
| 3.5 | ping 持续监控：子进程 + 解析 + `PingEvent` + 会话树 RTT 徽标 + 丢包率 | 拔线/弱网（tc 或 WiFi 关断）场景验证 |
| 3.6 | traceroute_once：跨平台子进程 + 结果表格（Windows tracert 分支） | 三平台各跑通一次 |

**验收门 M3**：监控面板数值与服务器端命令一致；ping 断线 10 秒内告警显示。

### Phase 4：命令系统与批量（第 9 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 4.1 | 模板 CRUD + 占位符替换 + 参数填写弹窗 + `run_template`（可多选会话） | 模板单测（转义/缺失参数/特殊字符） |
| 4.2 | 快捷命令面板：侧边抽屉、点击填入终端、CRUD | — |
| 4.3 | `batch_exec`：exec 通道并发执行 + `BatchResult` 聚合视图（按会话分组、exit code 着色） | 5 台机器并发 `df -h` 结果完整 |
| 4.4 | 广播到终端模式（写入各 shell 通道 + 回车） | 交互型批量可用 |
| 4.5 | 命令输入框：history/模板/快捷三源模糊补全下拉；history 入库（批量/模板必入，终端输入先以「显式发送」记录） | 补全命中率主观验证 |
| 4.6 | PathPicker：输入框旁调出远程路径浏览（复用 FileBrowser 数据层） | 选路径回填输入框 |

**验收门 M4**：「选 5 台机器 → 模板下发 → 聚合查看结果」全流程走通。

### Phase 5：编辑器 + 打包传输 + 传输完善（第 10–11 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 5.1 | RemoteEditor：Monaco 打开远程文件（语言映射）、保存回传（临时文件+rename 原子替换）、mtime 冲突检测 | 改配置→保存→服务器生效；并发修改冲突提示 |
| 5.2 | 打包传输：远端 tar 流下载解包 / 本地打包上传；进度与速度显示 | 千文件目录传输显著快于逐文件（对比验证） |
| 5.3 | 下载断点续传（offset 续读，russh-sftp API 核实）；上传续传视 API 支持情况决定 | 中断大文件下载后续传成功 |
| 5.4 | 传输队列完善：暂停/重试/失败列表/完成通知（系统通知） | — |

**验收门 M5**：编辑器改远端 nginx.conf 保存生效；1GB 文件中断续传成功。

### Phase 6：打磨与发布（第 12–13 周）

| # | 步骤 | 产出/验收 |
|---|---|---|
| 6.1 | 代理支持：SOCKS5/HTTP CONNECT + 会话级配置 UI + 代理认证 | 经代理连接成功/失败路径验证 |
| 6.2 | 主题系统：12 套内置配色 + 导入导出 JSON；终端/侧栏联动 | — |
| 6.3 | 设置中心：默认 shell 类型、采样间隔、传输并发数、字体字号、语言（zh/en） | — |
| 6.4 | 端口转发 GUI（本地/远程/动态，russh 能力）——FinalShell 有隧道管理，纳入 | 建隧道后本地端口可连远端服务 |
| 6.5 | 打包：tauri.conf bundle targets（dmg/nsis/deb/appimage）+ 图标 + 版本号 | 三平台安装包产出 |
| 6.6 | 签名：macOS 开发者签名 + 公证（notarytool）；Windows 代码签名（有证书则做，否则 SmartScreen 提示文档）；Linux 无签名要求 | mac 双击直开无 Gatekeeper 拦截 |
| 6.7 | 自动更新（tauri-plugin-updater + 静态 JSON manifest，可先 GitHub Releases） | 旧版本检测→更新→重启 |
| 6.8 | 日志与排障：tracing 滚动文件、一键导出日志；崩溃兜底 | — |
| 6.9 | 文档：README、用户手册（连接/传输/监控/模板）、FAQ（老服务器兼容、代理） | — |

**验收门 M6（v0.1.0 发布）**：三平台安装包 + 签名 + 自动更新通道就绪；§0.3 成功标准全项核对。

## 6. 测试策略

| 层级 | 内容 | 工具/方法 |
|---|---|---|
| 单元测试（Rust） | 监控解析器（fixture ≥15 组）、ping/traceroute 解析、模板替换、UTF-8 carry buffer、SQLite DAO | `cargo test`，CI 每 push 跑 |
| 集成测试（Rust） | russh 全链路：对 docker sshd 容器（预置测试用户+密钥）跑 连接→认证→shell→SFTP 往返 | `tests/` + docker compose；CI 起容器 |
| 前端测试 | stores 逻辑、IPC 封装 mock | vitest |
| 手工矩阵 | Win10/Win11、macOS arm64/x64、Ubuntu；真实云主机 + 老版本 CentOS 7（算法兼容）；弱网/断线 | 每阶段验收门执行并记录 |
| 性能基准 | 终端吞吐（`cat 100MB` 滚动帧率/CPU）、50 会话内存、传输速度 | P6 记录基线，防回归 |

## 7. 风险与缓解

| 风险 | 等级 | 缓解 |
|---|---|---|
| xterm.js 中文 IME 预编辑体验 | 中 | xterm.js 5.5 内置 composition 支持；P1 即做中文输入验证；异常则评估 IME addon |
| 老服务器 SSH 算法协商失败 | 中 | 会话级兼容模式（追加旧算法）+ 明确错误指引；保留「用系统 ssh 排查」文档 |
| WebView 三平台行为差异（字体/快捷键/IME） | 中 | 早期（P0/P1）就在三平台跑通终端链路；样式用 CSS 变量隔离 |
| 终端高吞吐下 IPC 成瓶颈 | 中 | Channel 聚合推送（§3.1）；基准测试纳入 CI 手工门 |
| russh-sftp 4.0 offset/续传 API 不确定 | 低 | P5 前 spike 验证；不支持则降级为「重传」并文档说明 |
| 多会话资源占用（50+ 连接） | 低 | 监控自动降频/暂停、数据连接可关、连接池上限提示 |
| macOS 公证/Windows 签名成本 | 低 | P6 处理；无证书时先 ad-hoc + 文档 |
| known_hosts 解析边界（ed25519 多算法行、hashed 条目） | 低 | 支持常见行格式 + 指纹确认兜底；不匹配一律拒绝 |

## 8. 里程碑汇总

| 里程碑 | 周 | 内容 | 验收门 |
|---|---|---|---|
| M0 | W1 | 骨架 + CI | 三平台空壳启动 |
| M1 | W4 | 会话 + SSH + 终端多标签 | 真实服务器日常操作流畅 |
| M2 | W6 | SFTP + 目录同步 | 同屏传文件 + cd 跟随 |
| M3 | W8 | 监控 + 网络诊断 | 数值与 top 一致、断线告警 |
| M4 | W9 | 命令系统 + 批量 | 模板批量下发全流程 |
| M5 | W11 | 编辑器 + 打包传输 + 续传 | 改配置生效、1GB 续传 |
| M6 | W13 | 打磨 + 签名 + 发布 | v0.1.0 三平台安装包 |

## 9. 决策记录

| 日期 | 决策 | 理由 |
|---|---|---|
| 2026-12-20 | 选路线 1（Tauri 2 + Web 前端） | 最快对齐 FinalShell 全功能；xterm.js/Monaco/ECharts 免除三大自研控件；Rust 专注协议层 |
| 2026-12-20 | 剔除 Zmodem、RDP、云端同步、海外加速 | 用户决策（m00044）；前两者 Rust 无成熟生态，后两者依赖 FinalShell 官方私有服务器 |
| 2026-12-20 | 每会话双连接（终端 + 数据） | 避免大文件传输与终端交互队头阻塞；监控/SFTP 可独立重连 |
| 2026-12-20 | 终端仿真用 xterm.js，后端不引 VT 库 | 路线 1 核心红利；后端只搬字节流，职责最小 |
| 2026-12-20 | 监控走 agentless exec 采样 | 对齐 FinalShell「服务器零安装」卖点；无需服务端配套 |
| 2026-12-20 | v1.1 评审修订：keepalive/spike 先行/数据连接懒建立/输入批处理/Monaco 懒加载等 10 项采纳 | 二轮评审，见 §10 |
| 2026-12-21 | 新增 ssh-agent/gpg-agent 转发方案（P7 候选，M1–M3） | russh 0.66 客户端 Handler 已原生提供 `server_channel_open_agent_forward` / `server_channel_open_forwarded_streamlocal` 钩子与 `agent_forward` / `streamlocal_forward` 协商 API，无需 fork；详见 docs/agent-forwarding-plan.md |
| 2026-12-21 | 新增 agent 认证方案（ssh-agent/gpg-agent 作认证源，P7 候选，A1–A3） | 范围经用户确认：pgp-agent = gpg-agent SSH 模式（统一 agent 协议）；agent 转发纳入本期；russh 0.66 `keys::agent::client::AgentClient` + `authenticate_publickey_with` 现成，详见 docs/agent-auth-plan.md |
| 2026-12-21 | 删除内置编辑器（P5.1 Monaco，用户决策） | 编辑器是纯 Rust 路线的最大受阻点（Rust 生态无 Monaco 级等价物）且与「下载→本地编辑→上传」工作流重叠；移除前端组件/store/样式/Monaco 依赖 + 后端 sftp_read_file/sftp_write_file 命令与 ops 读写函数，IPC 面收窄 2 个 |
| 2026-12-22 | Developer ID 证书缓办（改进方案 §5①） | 用户决策「证书先不弄」；A1 签名+公证、A5 自动更新、Gatekeeper 分发顺延，证书到位后按改进方案 §4「证书到位后」清单恢复 |
| 2026-12-22 | UI 路线：Tauri 现状继续，先抽 rustshell-core（改进方案 §5③） | 用户决策；core 抽取（C5）是两条 UI 路线都受益的无悔动作；swiftterm 原生重写留档（docs/swiftterm-ui-route-analysis.md），原生体验成为优先项时先跑 Phase S spike（吞吐/IME 门禁）再决定投入 |
| 2026-12-22 | v0.1.0 范围：macOS-first（改进方案 §5④） | 用户决策；证书缓办无法公证，Win/Linux 从未实机验证；CI 三平台构建保留为代码健康信号，A3 转为发布后项 |

## 10. 方案评审与优化清单（v1.1）

> 2026-12-20 对 v1.0 的二轮评审。分三档：**已采纳**（已修订进正文对应章节）、**裁剪线**（时间紧张时的应急方案，按序裁）、**远期**（v1.0 后候选）。

### 10.1 已采纳（已修订进相关章节）

| # | v1.0 的问题 | 优化 | 位置 |
|---|---|---|---|
| 1 | 无 keepalive，空闲连接被 NAT/防火墙掐断 | keepalive 双保险（应用层 30s + TCP 层）+ 断线判定与重连策略 | 新增 §3.11 |
| 2 | russh 兼容性是全方案最大不确定性，却排在 UI 投入之后 | P0 增加 CLI spike：先出算法矩阵与吞吐基线，必要时决策回退 | P0 步骤 0.6 |
| 3 | 双连接连接即建，轻量用户浪费一半资源 | 数据连接懒建立（首次用 SFTP/监控/传输才建） | §2.1 |
| 4 | term_input 逐击键 invoke，粘贴场景 IPC 爆炸 | 前端 10–20ms 微批 + 粘贴 64KB 分片 | §3.1 |
| 5 | scrollback 默认 1000 行不满足运维场景 | scrollback 1 万–5 万可配，说明内存代价 | §3.1 |
| 6 | Monaco/ECharts 全量加载拖累启动与内存 | Monaco 懒加载、ECharts 按需引入 | §1.2 |
| 7 | SFTP 吞吐无保障（russh-sftp 纯 Rust 速率不确定） | P2 基准测试 + 并行多通道分片兜底 | P2 步骤 2.8 |
| 8 | 会话恢复缺失（FinalShell 用户预期） | 标签布局持久化 + 启动自动重连（可配置） | §3.11 |
| 9 | 监控采样 3s 却按 1Hz 推送，冗余 | 采样完成即推送，前端自行插值 | §3.4 |
| 10 | 传输与监控共享数据连接互相阻塞 | 采样超时丢弃该轮 + 传输限速可配 | §3.6 |

### 10.2 裁剪线（时间紧张时按序砍，应急用）

| # | 项 | 砍掉的影响 |
|---|---|---|
| 1 | 断点续传（P5.3） | 降级为「重传 + 临时文件清理」，文档说明 |
| 2 | 自动更新（P6.7） | 手动下载更新，不阻塞核心体验 |
| 3 | 广播到终端模式（P4.4） | batch_exec 聚合模式已覆盖主场景 |
| 4 | 主题导入导出（P6.2） | v0.1 内置 12 套配色 |
| 5 | 端口转发 GUI（P6.4） | 保留隧道能力、GUI 延后 |

### 10.3 远期（v1.0 后候选，按价值排序）

| # | 项 | 价值 |
|---|---|---|
| 1 | `~/.ssh/config` 导入 | 迁移采纳的杀手级功能——用户已有 Host 配置，一键导入降低启动成本 |
| 2 | 跳板机/bastion | 运维场景常见；sessions 表预留扩展位 |
| 3 | OSC 133 语义区高亮（命令边界/exit code 着色） | 与 OSC 7 同一钩子链路，终端可读性增强 |
| 4 | 2FA/TOTP 动态码输入 UI | keyboard-interactive 场景补全 |
| 5 | Zmodem 探测接管（终端流探测 rz/sz 序列 + 弹窗接管） | 低成本补偿已剔除的 Zmodem 功能 |
| 6 | 性能回归自动化（吞吐/内存基准进 CI） | 防长期回归 |
| 7 | Tauri capabilities 最小权限审计 | 防未来窗口/插件扩展误用命令 |
| 8 | 多窗口 | FinalShell 支持多窗口；Tauri 多窗复杂度高，单窗成熟后再评估 |
| 9 | 远程文件变更监听（编辑期间远端变化提示） | 编辑器体验增强 |
| 10 | ssh-agent 集成、SFTP sudo 支持 | 高级用户场景，需谨慎设计；ssh-agent/gpg-agent 认证（docs/agent-auth-plan.md，A1–A3）与转发（docs/agent-forwarding-plan.md，M1–M3）两方案均已定稿（P7 候选待排期），SFTP sudo 仍延后 |

### 10.4 其他评审结论（维持现状）

- **双连接 vs 单连接多路复用**：维持双连接——队头阻塞是真实问题，懒建立已消除轻量用户成本。
- **xterm.js vs 自绘终端**：维持 xterm.js——CJK/IME/VT 兼容是路线 1 的核心红利。
- **验收量化建议**：各验收门追加量化指标——输入 RTT p95 <50ms、终端 10MB/s 吞吐不卡、50 会话内存 <500MB、SFTP 速率 ≥ scp 的 50%（或分片并行后达标）。
- **时间线**：单人 12–13 周为乐观估计，建议预留 20% buffer；spike（0.6）若暴露 russh 大问题，整体 +2 周。
