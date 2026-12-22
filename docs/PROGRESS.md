# rustshell 执行记录（PROGRESS）

> 依据：[PLAN.md](./PLAN.md) v1.1 · 开始执行：2026-12-20
> 记录纪律：每步一条记录——状态（✅ 完成 / 🚧 进行中 / ⛔ 阻塞 / ⬜ 未开始）、时间、产出、偏离与遗留。

## 目录与产物约定（用户决策，2026-12-20）

- 所有代码置于 `sources/` 下分类存放：
  - `sources/src-tauri/` Rust 后端（Tauri 2）
  - `sources/web/` 前端（React + Vite + TS）
  - `sources/spike/` russh 兼容性验证 CLI（P0.6）
  - `sources/scripts/` 构建脚本（`build_app.sh`：构建并把 .app 复制到根目录）
  - `sources/ci/` CI 工作流（2026-12-22 已移至 `.github/workflows/ci.yml`）
  - `sources/tests/` 集成测试
- 最终 `.app` 产物放 **rustshell 根目录**（`bash sources/scripts/build_app.sh` 产出）。
- 偏离 1：P0.2 不用 `create-tauri-app`（交互模板与固定布局），改为手工等价骨架以适配 sources/ 分类。
- 偏离 2（预案）：集成测试原计划 docker sshd；本机无 docker，改用用户提供的测试服务器或开启本机 Remote Login（见阻塞 B1）。
- 偏离 3（2026-12-20，环境）：会话沙箱禁止写 `~/.cargo`（registry EPERM）且 `~/.npm` 权限异常 → cargo 用 `CARGO_HOME=/Users/dream/ai/shell/.cargo`、npm 用 `--cache=/Users/dream/ai/shell/.npm-cache`（均在工作区内，已验证可行）。后续所有 cargo/npm 命令沿用此约定；`.cargo/`、`.npm-cache/` 在 rustshell 仓库外，不入库。
- 偏离 4（2026-12-20，环境）：tauri CLI 项目发现要求 `tauri.conf.json` 在 cwd 或其子目录——sources/ 布局（web/ 与 src-tauri/ 兄弟）下从 web/ 运行报 "Couldn't recognize the current folder as a Tauri project"；且 beforeDev/BuildCommand 钩子在 sources/（tauri 目录父目录）执行、无 package.json（ENOENT）→ 已从 tauri.conf.json 移除两钩子；开发态 vite 手动起 + `tauri dev --no-dev-server`（CLI 从 src-tauri/ 运行）；build_app.sh 改为先 `npm run build` 再从 src-tauri/ 调 CLI。

## 总进度

| 阶段 | 状态 | 进度 |
|---|---|---|
| P0 环境与骨架 | ✅ 完成 | 6/6（0.5 CI 工作流已入库 `.github/workflows/`，12 提交已推送至重建仓库 `mengfei523060/rustshell`；余 CI 移位提交待 PAT `workflow` scope，见 12-22 13:00 记录；0.6 spike 成功路径已实测 ✅） |
| P1 会话+SSH+终端 MVP | ✅ 代码完成 | 8/8（端到端验证待登录实测） |
| P2 SFTP 文件管理 | ✅ 代码完成 | 8/8（2.8 吞吐基准已实测：114.03 MB/s 反超 scp，无需分片） |
| P3 监控与网络诊断 | ✅ 代码完成 | 6/6（运行时验收待 GUI/B1） |
| P4 命令系统 | ✅ 代码完成 | 6/6（运行时验收 M4 待 GUI/B1） |
| P5 编辑器与传输完善 | ✅ 完成 | 4/4（5.1–5.4 全部完成） |
| P6 打磨与发布 | 🚧 进行中 | 7/9（6.1 代理、6.2 主题、6.3 设置中心、6.5 打包 .app、6.8 日志、6.9 文档 + 兼容模式开关完成；6.4/6.7 PLAN 延后、6.6 需证书） |

## 阻塞与风险

| # | 项 | 影响 | 状态 |
|---|---|---|---|
| B1 | 无真实 SSH 测试服务器：本机 sshd 未开（22 端口关闭）、无 docker | 0.6 spike 无法实跑；P1/P2 集成测试同样受影响 | ✅ 已解除（2026-12-20 先开启本机「远程登录」实测 spike 失败路径；16:50 用户提供测试服务器 192.168.10.196:22 账号 dream2——spike 成功路径/终端吞吐/SFTP 基准/e2e 密码认证+SFTP 往返全部实测通过） |

## 分步记录

### 2026-12-20 · 执行日 1

#### P0 环境与骨架

- ✅ **0.1 工具链与环境检查**（10:47）
  - cargo 1.100.1 / rustc 1.100.1 / node v26.14.0 / npm 11.21.3 / git 2.54.0 / Xcode CLT ✓
  - macOS 27.2.1（arm64）；crates.io sparse index（index.crates.io）与 registry.npmjs.org 均 200 可达
  - 缺：pnpm（改用 npm）、docker（触发阻塞 B1）
- ✅ **目录骨架 + git 仓库**（10:49，11:05 补全）：`sources/{src-tauri,web,spike,scripts,ci,tests}` 分类目录；`git init -b main` + 占位身份（--local：RustShell Dev <rustshell.user@example.com>）+ 2 commits（578ba19 骨架；fix: .gitignore 通用 `target/` + `git rm --cached` 清理误跟踪的 spike/target 1974 文件）。教训：`.gitignore` 初版只写 `sources/src-tauri/target/`，spike 独立 cargo 项目的 target/ 被 add -A 误收
- ✅ **0.2 项目脚手架**（10:53–11:06）
  - 后端：Cargo.toml（tauri 2 / tokio / serde / tracing 等，russh 系 P1 再加）、build.rs、tauri.conf.json、capabilities/default.json、main.rs、lib.rs（app_info 命令 + tracing 初始化）
  - 前端：package.json、vite.config.ts（端口 1420）、tsconfig×2、index.html、main.tsx、App.tsx、styles.css、ipc/client.ts
  - npm 依赖装好（@xterm/xterm + addon-fit/addon-search、echarts、zustand、monaco、@monaco-editor/react）；`tauri icon` 全套图标生成（icns/ico/PNG 各尺寸/iOS/Android）
  - src-tauri `cargo check --all-targets` 通过（修复：tauri 2.x `app.path().app_log_dir()` 返回 `Result<PathBuf, Error>`，改 match + stderr 回退）
- ✅ **0.3 后端模块骨架 + tracing**（10:53–11:06）：按 PLAN §2.3 建 21 个模块占位（ipc×8、ssh×3、sftp×3、monitor×3、netdiag×2、store×2）+ state/error/creds/templates/integration；tracing 写应用日志目录。`cargo check --all-targets` 通过 ✅
- 🚧 **0.4 四区布局 + IPC 往返**（10:53–11:10）：App.tsx 四区骨架（Sidebar│TabBar│工作区│StatusBar）暗色样式；`app_info` command 验证 invoke+serde 往返。运行时验证：vite 已起（:1420，pty-1）；首次 `tauri dev --no-dev-server` 编译通过（26s）但应用 panic——会话沙箱禁写 ~/Library，tracing-appender 创建日志目录失败即 panic。✅ 已修：lib.rs 日志初始化改为 app_log_dir + create_dir_all 链式 Result，失败回退 stderr（日志初始化绝不拖垮应用）。重新启动验证中
- ✅ **0.5 CI 工作流**（10:53；16:34 补集成测试）：`sources/ci/ci.yml` 三平台矩阵（cargo check + npm build + cargo test）+ **integration job**（docker build/run sshd 容器 + nc 就绪等待 + `cargo test --manifest-path sources/tests/Cargo.toml` + 失败容器日志）已写；check job Linux 依赖补 `libdbus-1-dev/pkg-config`（keyring sync-persistent 需要）。**集成测试 crate `sources/tests/`（rustshell-e2e）已完成**（commit 198d903）：russh 0.66/russh-sftp 4.0 与主程序对齐；4 个 e2e 测试（密码认证+exec / 公钥认证+exec / SFTP 写读比对+元数据+删除 / 错误密码拒绝）；`sshd/Dockerfile`（debian slim + testuser：testpass + 烘焙 ed25519 测试公钥，一次性凭据）+ `docker-compose.yml`（127.0.0.1:2222 只绑回环 + /dev/tcp healthcheck）+ README；`cargo check --all-targets` 通过。**本机无 docker 未实跑，CI 首次运行验证**。激活待远端仓库（尚未配置 GitHub remote）→ **2026-12-22 更新**：remote 已配置并推送，工作流移入 `.github/workflows/ci.yml`，首跑结果待 GitHub 侧确认
  - ✅ **真实服务器实测**（16:52–16:56，192.168.10.196:22 dream2）：`password_auth_and_exec`/`sftp_roundtrip`/`wrong_password_rejected` **3/3 通过**（`key_auth_and_exec` 跳过——烘焙测试密钥仅预置于 docker 容器，真实服务器未配公钥，属预期）；顺带修复测试缺陷：exec 用户名断言硬编码 `testuser` → 改用 `RUSTSHELL_E2E_USER` env（commit 537de0d）。公钥认证路径在 GUI/产品侧可用（ConnectDialog 支持 key 模式），容器 e2e 由 CI 覆盖
- 🚧 **0.6 russh spike**（10:53–11:06）
  - 按 russh 0.66.2 真实 API 重写；`cargo check` / `cargo build --release` 通过（二进制 `sources/spike/target/release/russh-spike`；遗留 2 个 `mut` 冗余警告）
  - ✅ **失败路径实测**（11:06，本机 127.0.0.1:22 账号 dream）：连接→算法协商（kex=mlkem768x25519-sha256、key=Ed25519、cipher=chacha20-poly1305@openssh.com、mac=hmac-sha2-512-etm@openssh.com）→握手 57ms→空密码被 sshd 拒绝（`AuthResult::Failure` partial_success=false）→错误输出正确
  - ✅ 代码清理（11:09）：cargo fix 修 2 处 `mut` 冗余；stty 调用加 `stderr(null)` 消除非 tty 噪音；release 重建无警告
  - ✅ **成功路径实测**（16:52–16:55，测试服务器 192.168.10.196:22，账号 dream2，密码认证——用户提供）：
    - `check`：协商 kex=mlkem768x25519-sha256、hostkey=Ed25519、cipher=chacha20-poly1305@openssh.com、mac=hmac-sha2-512-etm@openssh.com；握手 33.8ms；认证成功累计 146ms；exec 输出 SPIKE_OK（Linux sky-7900xtx 7.0.0-48-generic Ubuntu x86_64）
    - `bench` 终端吞吐：100MB cat = 1.00s → **104.88 MB/s**
    - `sftp-bench` 1GB 下载（256KiB 分块）：9.42s → **114.03 MB/s**
  - 遗留：`--compat` 老式算法追加实测（需老服务器）；keyboard-interactive prompt echo=false 隐藏输入未做

#### P1 会话+SSH+终端 MVP

- ✅ **1.1 SQLite 存储层**（11:13–11:16）
  - 新增 `sources/src-tauri/src/store/db.rs`：迁移框架（PRAGMA user_version；MIGRATIONS 数组只增不改；每迁移独立事务且版本号同事务提交，防"表已建版本没动"）；打开时 WAL + foreign_keys + busy_timeout=5000；`Db{conn: Arc<Mutex<Connection>>}` + `with()`（spawn_blocking 短锁，锁不跨 await）；`open`/`open_in_memory`
  - 重写 `store/dao.rs`：v1 迁移只建 sessions/groups/settings 三表（templates/quick_cmds/history 留 P4/P5 迁移 v2+）；同步 DAO 函数（list/get/create/update/delete/reorder sessions、groups CRUD、delete_group 置 NULL、settings 键值 ON CONFLICT）；AuthType enum（password|key|keyboard_interactive，与 IPC JSON 一致）；id=UUID v4、时间戳=UTC 毫秒、port 默认 22、sort_order=MAX+1
  - `store/mod.rs`：Db 薄异步方法层（IPC command 直接调用）
  - lib.rs setup：DB 状态注册——路径 `RUSTSHELL_DATA_DIR` 环境变量 > `app_data_dir`（沙箱禁写 ~/Library，环境变量是沙箱内测试的唯一途径）；初始化失败仅 tracing::error 不阻塞启动
  - Cargo.toml：`rusqlite = { version = "0.44", features = ["bundled"] }`。注意：PLAN 中"rusqlite 3.x"为笔误， crates.io 最新 0.44（已实测 3.x 不存在）
  - 单元测试 8 个（内存库）：迁移幂等、会话 CRUD、port 默认 22、更新不存在报错、排序+拖拽重排、分组删除置 NULL、settings 覆写、auth_type 序列化、`Db::with` 异步链路
  - ✅ **`cargo test --lib` 8/8 通过**（11:16）：迁移幂等、会话 CRUD、port 默认 22、更新不存在报错、排序+拖拽重排、分组删除置 NULL、settings 覆写、auth_type IPC 序列化、`Db::with` 异步链路。修复两处 rusqlite 0.44 API 问题：`InvalidColumnType` 第三参须为 `Type`（改 row_to_session 为 anyhow::Result + 手动行迭代）；`transaction()` 需 `&mut Connection`（DAO 统一 `&Connection`，改 `unchecked_transaction()`）
  - 遗留警告：store 方法 dead_code（IPC 未接线，P1.2 接线后消失）；`migration_count` 仅测试用

- 🚧 **1.2 会话树 UI + ConnectDialog 向导**（11:13–11:25，代码完成待目视确认）
  - 后端 `sources/src-tauri/src/ipc/sessions.rs`：8 个 IPC 命令（list_sessions/list_groups/save_session 按 id 有无分新建更新/delete_session/reorder_sessions/save_group/delete_group/reorder_groups）；`SessionDraft` DTO（camelCase）→ `SessionInput`；错误类型 `Result<T, String>`（tauri 2 的 IpcResponse 要求错误可序列化，anyhow::Error 不行；`{:#}` 保留上下文链；P1.8 再换结构化错误码）
  - dao.rs 补 `get_group`（save_group 重命名后返回完整 Group 行）；mod.rs 补 `Db::get_group`；lib.rs invoke_handler 注册 8 命令
  - 前端：`ipc/client.ts` 加 Session/Group/SessionDraft 类型 + 9 个 invoke 封装；`stores/sessions.ts`（zustand：load/saveSession/removeSession/reorder/saveGroup 返回 Group|null/removeGroup/reorderGroups）；`components/session/SessionTree.tsx`（树渲染+右键菜单 CRUD+内联重命名+HTML5 拖拽排序/跨组移动）；`components/session/ConnectDialog.tsx`（新建会话向导：名称/主机/端口/用户/认证方式，密码字段禁用待 1.3 keyring）；App.tsx 侧栏接入 + 状态栏会话数；styles.css 追加树/菜单/模态样式
  - ✅ 验证：`cargo` 编译通过（仅剩 settings/migration_count 等未接线 dead_code 警告）；前端 `tsc --noEmit` + `npm run build`（vite 6.4.6，157.7 KB js）通过；`tauri dev --no-dev-server` 启动成功——日志「数据库迁移完成：v1」「SQLite 就绪」，窗口运行中（pid 47732）
  - 🔧 修复：日志初始化在沙箱下仍 panic——`create_dir_all` 对已存在目录返回 Ok 但 `rolling::daily` 创建日志文件被拒即 panic；改为探针文件（OpenOptions append 试探 → 成功才用 rolling appender，失败回退 stderr）
  - ✅ GUI 目视验证完成（17:10–17:15，cua 授权后）：向导渲染/键入/校验/测试连接错误提示均实测（见下「GUI 目视验证」节）；会话树空态渲染已验证；保存后会话节点渲染经种子 DB 副本验证（05 截图，树节点+footer「会话 1」正常）

- ✅ **1.3 keyring 封装（密码只进钥匙串）**（11:23–11:50，代码完成+测试通过，运行时目视验收待用户）
  - `sources/src-tauri/src/creds.rs`：service="rustshell"、username=session_id 的钥匙串封装——`set_credential`（空密码本地拒绝）/`get_credential`（NoEntry→None）/`has_credential`（只回存在性）/`clear_credential`（幂等）；全同步阻塞，IPC 层 spawn_blocking
  - ⚠️ **关键教训：keyring 3.6 默认回退内存 mock 后端**——不启用平台 feature 时 macOS/Windows/Linux 全部走 `mock`（密码不落盘、进程退出即失，且"先查不存在→写→读"序列会假失败）。Cargo.toml 必须写 `keyring = { version = "3.6", features = ["apple-native", "windows-native", "linux-native-sync-persistent"] }`；Linux 的 sync-persistent 需 CI 装 libdbus-1-dev（P6 记入）
  - `sources/src-tauri/src/ipc/credentials.rs`：3 个 IPC 命令 `set_credential`/`clear_credential`/`has_credential`（lib.rs 注册）；`ipc/sessions.rs` delete_session 级联清理钥匙串（失败仅 warn 不阻塞删除）
  - 前端：`ipc/client.ts` +3 封装；`stores/sessions.ts` saveSession 改返回 `Session|null`（拿后端生成的 id 再写密码）；`ConnectDialog.tsx` 密码字段启用（公钥认证隐藏）、编辑时查存在性提示「已存密码（留空保持不变）」、提交后仅密码非空才 set_credential、写钥匙串失败单独报错（会话已保存）
  - ✅ 验证：`cargo test --lib` 10/10 通过（含 creds 往返/覆盖/幂等删除/空密码拒绝）；测试带钥匙串可用性预检——沙箱内 securityd 写被拒（EPERM）时自动跳过写入类用例并告警，非沙箱环境跑完整往返（已实测通过：写→读→覆盖→删→重复删）；`tsc` + `vite build` 通过
  - ⚠️ 沙箱限制：agent 会话沙箱拒绝钥匙串**写**操作（查询可用），故沙箱内启动的 App 实例保存密码会报「钥匙串写入失败」；验收需非沙箱实例（已用提权后台任务启动 `tauri dev --no-dev-server`）
  - ⏳ 待办：用户验收——新建连接填密码保存 → 「钥匙串访问」搜 rustshell 可见条目 → 重启 App 密码仍在

- 🚧 **1.4 russh 连接核心（认证三分支/known_hosts/状态机/keepalive）**（12:05–12:22，代码完成+24/24 单测通过；真实服务器验证待用户提供测试服务器）
  - `sources/src-tauri/src/ssh/client.rs`（全文重写）：`SshHandler`（check_server_key 走 russh `check_known_hosts_path`）；三策略 `HostKeyPolicy{AcceptNew(默认)/Strict/Off}`——**AcceptNew 不自动写 known_hosts**：密钥入 pending sink + 返回 `HostKeyError::UnknownNew`（含 OpenSSH 同款 `SHA256:` 指纹+算法名），等前端确认框 → `confirm_host_key` IPC 才落盘；`Auth{Password/KeyFile{path,passphrase}/KeyboardInteractive{password}}` 三分支（PLAN §1.4，无 agent）；`SshError{Transport/HostKey/Other}` + `HostKeyError{Unknown/UnknownNew/Changed/UnsupportedCertificate/Io}`；`connect()`：kex → 三分支认证 → `Session{handle,session_id,host,port}`；KI 以密码逐 prompt 应答（MFA 不支持→明确报错）；`build_config`：keepalive 30s×3、inactivity 60s（§3.11）；`legacy_preferred()` 兼容模式（kex 前置 DH_G14/G1/GEX_SHA1、key 前置 Dsa、cipher 后置 AES-CBC、mac 后置 HMAC-SHA1 系——老服务器兼容，§3.2）；`fingerprint_of`、`default_known_hosts_path`（$HOME/.ssh/known_hosts）
  - `sources/src-tauri/src/ssh/manager.rs`（新增）：`SessionManager{states,sessions,errors,pending_host_keys}`（Mutex<HashMap>，Default）；`ConnState` 状态机 Disconnected/Connecting/Authenticated/Ready/Closed/Error{message}/Reconnecting{attempt}（§2.1）；`assemble_auth`（草稿密码优先，否则 keyring `spawn_blocking` 读取，§2.2；空凭据明确报错）；`connect/disconnect/reconnect/test/do_connect`；`test()` 探测不回显（成功→ok+known=true+立即 drop 句柄；UnknownNew→存 pending+pending=true）；`confirm_host_key`（learn 落盘默认路径）/`reject_host_key`/`pending_host_key`（前端确认框数据源）
  - `sources/src-tauri/src/ipc/sessions.rs`（追加）：`TestDraft` DTO + 7 命令 `test_connection/connect_session/disconnect_session/reconnect_session/conn_states/confirm_host_key/reject_host_key`（lib.rs 注册；`test_connection` 支持 session_id 或草稿两种入参，port 默认 22）
  - `lib.rs` setup：`app.manage(ssh::manager::SessionManager::default())`（DB 失败也可用）
  - ✅ **`cargo test --lib` 24/24 通过**（新增 14：client 9——match/accept-new 暂存后确认/strict 拒绝/off 放行/changed 拒绝/非标端口 [host]:port/指纹格式/keepalive 配置/兼容模式；manager 5——状态机默认与迁移/Error 记录/pending 往返/confirm 无记录报错/disconnect 幂等）；`cargo check --all-targets` 零错误（前向 API 加 `#[allow(dead_code)]` 注明 P1.5/P2 使用）
  - 🔧 修复记录：`russh::Preferred` 在 crate 根不在 client 模块；`TRIPLE_DES_CBC` 被 `cipher-3des` feature 门控（默认不可用→从兼容列表移除）；闭包内 `.await` → 模块级 `async fn keyring_get`；`do_connect` 返回 Session 被 move → 改 `Result<(),SshError>`；**ssh-key 0.7.1 `PublicKey` PartialEq 派生含 comment**——known_hosts 解析只取 base64 注释必丢，测试密钥带注释会假报 KeyChanged（生产无此问题：服务器推送与记录均无注释）
  - ✅ 前端接线完成（12:47–12:50，见 P1.4b）；⏳ 仅剩：真实服务器 test_connection 成功/失败路径实测（等用户提供测试服务器，阻塞项 B1）
- ✅ **1.4b 前端指纹确认框 + 连接链路接线**（12:47–12:50）
  - `sources/web/src/components/session/HostKeyConfirmDialog.tsx`（新增）：首连指纹确认模态框——host:port + 算法 + `SHA256:` 指纹展示、中间人攻击警示文案；「确认并保存」→ confirmHostKey（落盘 known_hosts）+ onConfirmed 回调（恢复被中断的连接/测试动作）；「拒绝」→ rejectHostKey（丢弃暂存公钥）
  - `sources/web/src/components/session/ConnectDialog.tsx`（扩展）：新增「测试连接」按钮（test_connection 草稿探测：成功显示延迟 ms；失败按错误分类展示标题+详情+建议；首连 pending → 弹指纹确认框 → 确认后自动重测）；新增「保存并连接」主按钮（persist 保存+凭据入钥匙串 → connect_session → HOSTKEY_PENDING 时取 pending_host_key 弹确认框 → 确认后自动重连 → openTab 打开终端标签）；validate 改判别联合 `{ok:true,port}|{ok:false,error}`（TS 收窄）
  - `sources/web/src/components/terminal/TerminalView.tsx`（扩展）：term_open 失败 HOSTKEY_PENDING → 查会话 host/port → pendingHostKey → 弹确认框 → 确认后重试 term_open（startRef 重入）；错误条改用 parseError 分类展示（标题+详情+建议；security 级红框）
  - `sources/web/src/ipc/client.ts`（追加）：ConnState/HostKeyInfo/TestResult/TestDraft 类型 + 8 封装（testConnection/connectSession/disconnectSession/reconnectSession/connStates/confirmHostKey/rejectHostKey/pendingHostKey）
  - `src-tauri/src/ipc/sessions.rs`（追加）：`pending_host_key` 命令（前端确认框数据源；lib.rs 注册）
  - `sources/web/src/styles.css`：hostkey-* 指纹框样式 + form-ok/form-err-detail/form-err-hint/form-err.security + terminal-error-detail
  - ✅ `cargo test --lib` 37/37 通过、`cargo check --all-targets` 零警告、`tsc --noEmit` + `vite build` 通过；tauri dev watcher 自动重建运行最新代码（pid 78649）

- ✅ **1.5 term_bridge（PTY/读循环/UTF-8 carry/聚合）**（12:10–12:38，代码完成+35/35 单测通过零警告；运行时待 P1.6 前端联调）
  - `sources/src-tauri/src/ssh/term_bridge.rs`（整体重写，旧版有致命 bug）：旧版 `buf.extend_from_within(0..n)` 对空 buf 不追加任何数据（BytesMut 该方法是从自身内部复制）→ 读循环丢光全部输出，且双 DrainSignal、无意义断言 `|| true`——已删除重写
    - 新版：`Utf8Carry` 跨 chunk UTF-8 安全拼接（`from_utf8` 全量校验；Err 时 `valid_up_to` 前缀先出；`seq_len` 按首字节判序列长——**0xC2..=0xDF/0xF0..=0xF4 才合法**，0xC0/0xC1 过度编码与 0xF5–0xF7 越界均非法→FFFD 兜底；截断序列留待下一 chunk；carry≥8B 兜底防内存膨胀）；`read_loop` 10ms/4KB 双阈值聚合（窗口到期或满 4KB 即 flush），有界队列 64 + `try_send` Full 时 2ms 轮询背压（取消安全：`ChannelRx::poll_read` 先拷贝剩余存 buffer）；`ControlMessage{Stdin/Resize/Close}` 控制循环按序应用
  - `sources/src-tauri/src/ssh/manager.rs`（接线）：`open_shell` = channel_open_session → request_pty("xterm-256color",80,24) → request_shell → split → 三任务（读任务/事件转发任务 ev→emit `rustshell://session/<id>`/控制任务）；stdin 主路径 = Tauri 事件 `rustshell://stdin/<id>`（`register_stdin_listener`，先 unlisten 旧的）；`emit_status` 推 connecting/ready/error/closed；`disconnect` 优雅断开（ByApplication）
  - `sources/src-tauri/src/ipc/terminal.rs`：`term_open`（幂等：未连接则 connect + 订阅 stdin 事件）/`term_write`（兜底）/`term_resize`（PTY window-change）/`term_close`（停任务+断开+退订，幂等）；lib.rs 注册
  - ✅ **`cargo test --lib` 35/35 通过、零警告**（term_bridge 6：carry 分割/非法字节/聚合 flush/跨 chunk 多字节/取消/控制序；manager 7：状态机/Error 记录/pending/confirm/disconnect 幂等/push 无 controls 返回 false/stop 幂等）
  - 🔧 修复记录（rustc 精确报错）：① `AsyncRead::read` 需 `use tokio::io::AsyncReadExt`；② `listen/unlisten` 在 **`tauri::Listener`** trait、`try_state` 在 **`Manager`** trait（都要导入）；③ trait 返回 `Pin<Box<dyn Future>>` 必须 `Box::pin`（Box::new 报 E0308）；④ **MutexGuard 不能跨 await**（`if let Some(x) = map.lock()...` 临时 guard 跨 await → future 非 Send，E0599；先绑定再 await）；⑤ `push_str(&[u8])` 须先 `from_utf8`；⑥ 测试抓出真 bug：`seq_len` 误把 0xF5–0xF7/0xC0–0xC1 当合法首字节 → carry 死等 → 修正为 0xC2..=0xDF/0xF0..=0xF4
  - ⚠️ 沙箱注意：`cargo` 须带 `CARGO_HOME=/Users/dream/ai/shell/.cargo`；测试在沙箱内跑（钥匙串写入用例自动跳过）

- 🚧 **1.6 前端 TerminalView（xterm + FitAddon + 主题）**（12:39–，代码完成，运行时验证中）
  - `sources/web/src/lib/bridge.ts`：事件名/载荷类型与后端 `ssh/events.rs` 一一对应（`rustshell://session/<id>` 带 type 标签 Output/Status/Exit；`rustshell://stdin/<id>` 载荷 `{data: number[]}`；STATUS_TEXT 中文文案）
  - `sources/web/src/stores/terminals.ts`：标签 zustand store（openTab 幂等激活/closeTab 先切焦点再 term_close/setStatus/setCwd）
  - `sources/web/src/components/terminal/TerminalView.tsx`：xterm.js 实例（scrollback 20000、Catppuccin Mocha 主题与 CSS 变量联动）+ FitAddon（ResizeObserver → fit → onResize → term_resize IPC）；onData → TextEncoder → stdin 事件；OSC 7 → 标签 cwd（P2 FileBrowser 联动）；卸载只解绑/销毁实例**不断开**（保活语义 P1.7 完善），关标签才 term_close
  - `App.tsx`：TabBar 渲染标签（状态点 connecting/ready/error/closed + × 关闭）；工作区有激活标签时渲染 TerminalView，否则欢迎页；状态栏显示当前会话连接状态 + cwd
  - `SessionTree.tsx`：双击会话 = 打开终端标签（原双击编辑改为右键「编辑…」；右键新增「打开终端」）
  - `styles.css`：terminal-wrap/terminal-host/错误条/标签状态点/状态栏连接色；`.workspace-term` 去内边距让 xterm 占满
  - ✅ `tsc --noEmit` + `npm run build` 通过（498 KB js / gzip 138 KB，xterm+monaco+echarts 全量打包——P5 做 Monaco 懒加载）
  - ⏳ 待办：tauri dev 运行时验证（窗口/标签/终端渲染）；真实 SSH 会话端到端（阻塞 B1 等测试服务器）

- ✅ **1.7 多标签（保活不重连）**（12:51–12:52，代码完成；端到端验证待 B1）
  - `sources/web/src/App.tsx`：工作区改为**全标签挂载**——所有已打开终端的 TerminalView 保持挂载（xterm 实例/scrollback/SSH 连接不丢），非激活面板 `.term-pane` display:none 隐藏；重新激活时 ResizeObserver → fit → term_resize（PTY window-change）自动补尺寸；关标签才卸载（term_close 断开）。原实现只渲染激活标签，切标签即销毁 xterm 实例（scrollback 丢失）
  - `sources/web/src/styles.css`：`.term-pane`/`.term-pane.active`（flex 列布局，与 .workspace-term 联动）
  - ✅ `tsc --noEmit` + `vite build` 通过；⏳ 多标签切换保活的目视验证 + 真实 SSH 端到端待 B1

- ✅ **1.8 错误体验（错误码 → 中文文案表）**（12:45–12:50）
  - 契约：后端 `SshError::frontend_message()` 产出 `[机器码] 中文消息`（如 `[AUTH] 认证失败，服务器允许的方法：…`）；前端 `parseError()` 解析前缀分类，无前缀按键词兜底
  - `src-tauri/src/ssh/client.rs`：`SshError` 新增 `Auth(String)` 变体（原三处认证失败 Other → Auth：私钥加载失败/服务器拒绝全部方法/KI 失败）；新增 `ErrorKind{Transport,Auth,HostKeyUnknown,HostKeyPending,HostKeyChanged,Other}` + `kind()`/`code()`（CONNECT/AUTH/HOSTKEY_UNKNOWN/HOSTKEY_PENDING/HOSTKEY_CHANGED/OTHER，机器码稳定、文案可改）/`zh_title()`（#[allow(dead_code)]：单测文案同步锚点）/`frontend_message()`
  - 错误转换点统一走 `frontend_message()`：manager.rs 3 处（test 失败/open_shell 失败/connect 失败）+ ipc/sessions.rs（connect/reconnect_session）+ ipc/terminal.rs（term_open）
  - `sources/web/src/lib/errors.ts`（新增）：文案表 TABLE（6 码：标题/严重级/用户建议）；ErrorSeverity=info/warning/error/security（HOSTKEY_CHANGED=security 红框警示疑似中间人）；KEYWORD_FALLBACK 4 正则兜底（老消息/非 SSH 错误）；`parseError`/`errorSummary`
  - 前端展示接入：ConnectDialog 测试结果（成功绿色+延迟 / 失败分类标题+详情+建议 / security 红框）、TerminalView 错误条、HostKeyConfirmDialog 警示文案
  - ✅ 验收（PLAN §1.8「手工构造四类错误逐一验证」）：`cargo test` 37/37（新增 `error_classification_table` 六类断言 + `frontend_message_carries_code_prefix` 格式锁定）；`cargo check --all-targets` 零警告；`tsc --noEmit` + `vite build` 通过
  - ⏳ 待办：真实服务器四类错误端到端目视验证（阻塞 B1）

#### P2–P6

- ✅ **2.1 数据连接（第二连接 + SFTP 子系统）**（12:52–12:57，代码完成；端到端待 B1）
  - 依赖：`russh-sftp 4.0.0`（后端无关设计，russh 仅 dev-dep，与 russh 0.66.2 编译兼容验证通过；性能参考：AES-128-GCM 16 并发 257 MiB/s 上传 / 203 MiB/s 下载）
  - `src-tauri/src/sftp/mod.rs`：`DataConn{ sftp: SftpSession, handle: client::Handle<SshHandler> }`（handle 必须随 sftp 持有，drop 即断连）+ `close()`（先关 SFTP 通道再优雅断开）
  - `src-tauri/src/ssh/manager.rs`：`data_conns`/`data_states` 双表；`open_sftp`（懒建立：Ready+句柄在→复用，否则新建连接 → `channel_open_session` → `request_subsystem(true,"sftp")` → `SftpSession::new(channel.into_stream())`；失败→`Error{message}` 可重试）/`sftp_state`/`has_data_session`/`close_sftp`（幂等）；数据连接事件名 `rustshell://data/<id>`（复用 `SessionEvent::Status` 载荷）
  - 主机密钥策略：数据连接 AcceptNew + 无 pending sink（首连确认由终端连接负责；未知密钥报 HOSTKEY_UNKNOWN）
  - `src-tauri/src/ipc/sftp.rs`（新增）：`sftp_open`（DB 加载会话→建连→返回状态）/`sftp_state`/`sftp_close`；lib.rs 注册 3 命令
  - ✅ `cargo test` 39/39（新增 `data_connection_state_lifecycle` 独立状态机断言 + `close_sftp_is_idempotent`；events 命名测试补 data 事件名）；零警告
  - 教训：MutexGuard 跨 await 再次踩坑（`close_sftp` future 非 Send）——与 P1.5 disconnect 同款，先绑定再 await
  - ⏳ 待办：真实服务器端到端（数据连接与终端并存、独立关闭）待 B1；P2.2 文件列表操作命令未开始

- ✅ **2.2 文件操作（列目录/增删改/重命名）**（13:00–13:02，代码完成；端到端待 B1）
  - `src-tauri/src/sftp/ops.rs`（新增）：`FileEntry{name,path,is_dir,is_symlink,size,permissions,modified}`（serde camelCase，单测锁定 JSON 契约）；`sftp_err`（russh_sftp Error→SshError::Other「SFTP 错误：…」）；`list`（read_dir 一次性收集；目录缓存/分页留 P2.4）/`cwd`（canonicalize "." 主目录）/`stat`（symlink_metadata 不解析链接）/`mkdir`/`remove`（is_dir→remove_dir 否则 remove_file）/`rename`
  - `src-tauri/src/ssh/manager.rs`：`DataConn.sftp` 改 `Arc<SftpSession>` + `sftp_session()` 访问器（ops 全部 &self，Arc 供多命令共享）
  - `src-tauri/src/ipc/sftp.rs`：新增 6 命令 `sftp_list`/`sftp_cwd`/`sftp_stat`/`sftp_mkdir`/`sftp_remove(id,path,isDir)`/`sftp_rename(id,from,to)`；私有 `require_sftp`（未建连→`[OTHER] 数据连接未建立，请先打开文件面板`）；lib.rs 注册
  - 教训：russh-sftp 默认 feature 下 `SftpString=String` 别名（to_string_lossy 不存在）——启用 `raw-string` feature 得 Vec<u8> 包装（保留非 UTF-8 文件名，比改代码正确）
  - 前端：`stores/files.ts`（zustand：sessionId/open/cwd/history 目录栈/entries/loading/error/sortKey/sortAsc/dataConn；bind 懒建连+载主目录；loadDir 同栈顶不压栈=刷新；up 截栈后载入；纯函数 joinPath/parentPath/sortEntries 目录优先+numeric localeCompare+null 排尾）；`components/files/FileBrowser.tsx`（面包屑/上级/新建文件夹/刷新/数据连接状态 chip；表格 名称/大小/权限/修改时间，表头点击排序；双击进目录；右键菜单 重命名/删除（confirm）；内联重命名 Enter/Esc）；`ipc/client.ts` P2 段（sftp 7 命令包装 + FileEntry + connStateText）；`App.tsx` 底部 `.file-pane` 集成 + tabbar「文件」切换按钮 + activeId 变化自动 bind；styles.css P2.2 段
  - ✅ `cargo check` 通过；`tsc --noEmit` + `vite build` 通过（511 KB js / gzip 143 KB）；`cargo test` 40/40
  - ⏳ 待办：真实服务器端到端（列目录/增删改/重命名/非 UTF-8 文件名）待 B1；上传/下载 P2.3；目录缓存 P2.4；OSC 7 cwd 联动 P2.5

- ✅ **2.3 传输队列（上传/下载 + 进度事件 + 取消/重试）**（13:05–13:10，代码完成；端到端待 B1）
  - 架构决策：PLAN §2.5 原定进度走 `Channel`，但项目数据流已统一为 Tauri 事件（`rustshell://session/<id>`）——传输进度改用事件 `rustshell://transfer`（常量 `sftp/transfer.rs::TRANSFER_EVENT`），前端 `listen()` 订阅。偏差已记录
  - `src-tauri/src/sftp/transfer.rs`（重写占位）：`TransferManager{tasks,cancels,sem(3),seq}`（Mutex<HashMap> + Semaphore，全 tokio 锁避免跨 await 踩坑）；`TransferTask{id,seq,session_id,kind,src,dst,total_bytes,done_bytes,status,error}`（serde camelCase）+ `ProgressEvent{task_id,kind,done,total,speed_bps,error}`；`enqueue_download`（远端目录 `walk_remote` 递归展开每文件一任务，symlink 跳过防环，Box::pin 递归）/`enqueue_upload`（本地目录 std::fs 展开，非常规文件跳过）；worker：`sem.acquire` 等许可→取消检查→`set_running`→async 块 `?` 链（下载：父目录 create_dir_all + `sftp.open` + `File::create` + read/write_all；上传：`remote_parent`+`ensure_remote_dir` 逐级 try_exists/create_dir + `sftp.create` + 本地读远端写）；32KiB chunk、100ms 节流 emit、chunk 边界查 cancel；失败/取消保留半截文件（P5 断点续传基础，覆盖写语义注释）；`settle` 收尾（终态+事件+清标记）
  - `src-tauri/src/ipc/transfer.rs`（原占位被替换；ipc/mod.rs 已声明）：`ensure_sftp`（复用/建立数据连接，与 sftp_open 同路径）；5 命令 `sftp_download`/`sftp_upload`（入队返 `Vec<taskId>`，空目录/空参数校验）/`transfer_list`/`transfer_cancel`（false→`[OTHER] 任务不存在或已结束`）/`transfer_retry`（仅 Failed|Cancelled；下载 local_dir=dst.parent()、上传 remote_dir=remote_parent(dst) 反推原参数；重新入队返新 id）；lib.rs：`app.manage(Arc<TransferManager>)` + 注册 5 命令
  - russh-sftp 4.0 文件 API（本地源码核实）：`SftpSession::open/create/create_dir/try_exists`；`File` impl `AsyncRead`（poll_read 走 ReadState 管道自动管 offset）+ `AsyncWrite`（poll_write 内部按 max_packet_len/服务端 limits 自动分片、write_acks 限流）+ `AsyncSeek` + `close(self)` + Drop 等 ack——worker 只需 read/write_all/flush
  - 前端：`stores/transfers.ts`（任务镜像 + `applyEvent` 增量更新 + speeds 表 + `formatSpeed`/`baseName`；download/upload 成功即展开面板）；`components/transfers/TransferPanel.tsx`（模态：↑/↓ 方向徽标 + 文件名 + 进度条（Done 绿/Failed/Cancelled 红）+ 百分比/速度/状态 + 取消（进行中）/重试（失败/已取消）+ 清空已结束 + Esc 关闭）；`FileBrowser.tsx`：工具栏「上传」按钮（plugin-dialog `open({multiple:true})`→入队当前目录）+ 右键「下载」（`open({directory:true})`→入队；目录递归展开在后端）+ **拖拽上传**（`getCurrentWebview().onDragDropEvent` enter/leave/drop + `.drag-overlay` 遮罩；webview 内 HTML5 dataTransfer 不可用，必须走 Tauri 事件）；`App.tsx`：`listen(TRANSFER_EVENT)` 全局订阅 + tabbar「传输」按钮 + `<TransferPanel/>`；styles.css P2.3 段（transfer-*/drag-overlay）
  - 依赖：`@tauri-apps/plugin-dialog ^2.9.0`（JS 侧补装；rust 侧 P0 已有 + capabilities `dialog:default`）
  - ✅ `cargo check --all-targets` 零警告；`cargo test` 45/45（新增 5：join_remote/join_local/remote_rel/remote_parent/manager 生命周期）；`tsc --noEmit` + `vite build` 通过（527 KB js / gzip 147 KB）
  - 教训：npm 沙箱下 `~/.npm/_logs` 不可写 → `HOME=<workspace>/.npmhome npm install` 绕过；`mv transfers.rs transfer.rs` 覆盖占位文件（ipc/mod.rs 声明名以占位为准）
  - ⏳ 待办：真实服务器端到端（上传/下载/目录递归/取消/重试/进度条）待 B1；tauri dev 已重启加载新前端（窗口目视验证）

- ✅ **2.4 目录缓存 + 预取 + 手动刷新**（13:12–13:15，代码完成；万级文件秒开待 B1 实测）
  - 后端：`src-tauri/src/sftp/cache.rs`（新增）：`DirCache`——LRU（容量 64，order Vec 尾=MRU）+ TTL 60s（§3.6）；key=(会话 id, 路径)；`get` 命中提升 MRU/过期顺手逐出；`put` 超容量头部逐出；`invalidate`（单条）/`invalidate_session`（会话级）；std::sync::Mutex（临界区无 await）；4 单测（roundtrip/TTL 过期/LRU 逐出+MRU 保护/失效隔离）
  - `ipc/sftp.rs`：`sftp_list` 加 `force: bool` + `State<DirCache>`——非 force 先查缓存（命中直返），未命中取远端后 `put`；force（手动刷新）先 `invalidate` 再取；`sftp_close` 加 `invalidate_session`（重连后目录可能已变）
  - `lib.rs`：setup `app.manage(DirCache::new())`；`sftp/mod.rs` 加 `pub mod cache`
  - 前端：`client.ts` `sftpList(id, path, force=false)`；`stores/files.ts`——`loadDir(path, force?)` 成功后 `prefetchDirs`（§3.6 预取：后台拉当前目录前 8 个子目录非 force 入缓存，失败静默）；`refresh()` 走 force=true；FileBrowser 工具栏「刷新」按钮即手动刷新（已有 UI，语义升级为强制失效）
  - 验证：`cargo check --all-targets` 零警告；`cargo test` **49/49**（+4 缓存单测）；`tsc --noEmit` + `vite build` 通过；tauri dev 自动重编译重启（pid 87332，DirCache 注册）——webview 需 Cmd+R 加载新 dist
  - 偏差记录：PLAN 写「预取兄弟目录 stat」，实现为预取子目录完整列表（进入子目录=完整秒开，stat 信息更全）；「右键刷新」用工具栏刷新按钮承载（右键菜单仅条目级）
- ✅ **2.5 OSC 7 解析 + cwd 状态 + FileBrowser 跟随**（13:15–13:16，代码完成；跳转验证待 B1）
  - OSC 7 解析（P1.6 已落）：`TerminalView.tsx` `term.parser.registerOscHandler(7, …)` → `file://host/path` 取 pathname → `terminals.setCwd(sessionId, cwd)`（标签级 cwd 状态）
  - 本次新增跟随链路：`stores/files.ts` 加 `follow`（默认开）+ `setFollow` + `followCwd(sessionId, cwd)`——守卫：跟随开 + 面板绑定同会话 + `dataConn==="Ready"`（不强制建数据连接）+ cwd 变化（避免重复压栈）→ `loadDir(cwd)`
  - `App.tsx`：激活标签 cwd 变化 useEffect → `useFiles.getState().followCwd(activeId, activeCwd)`（仅跟随激活标签，后台标签不劫持面板）
  - `FileBrowser.tsx`：工具栏「跟随」切换按钮（`.tool-btn.active` 高亮；「刷新」title 更新为强制失效语义）
  - 验证：`tsc --noEmit` + `vite build` 通过 ✅；⏳ 运行时「手工发 OSC 7 序列验证跳转」（§5 2.5 验收）待 B1：连上服务器后终端执行 `printf '\033]7;file://localhost/tmp\007'` 即触发跳转（无需 P2.6 集成）
- ✅ **2.6 目录跟随集成（shell 钩子）**（13:18–13:20，代码完成；运行时验收待 B1）
  - 后端：`src-tauri/src/integration.rs`（新增）——`ShellKind`（探测优先级 zsh→bash→fish，默认 bash；`rc_path` 归一 "/" 情形）；幂等标记块 `# >>> rustshell >>>` … `# <<< rustshell <<<`（`apply_block` 有标记整块替换/无则追加，块尾确保换行；`remove_block` 删块并收敛多余空行）；三 shell 钩子：bash=`PROMPT_COMMAND` 去重追加、zsh=`autoload -Uz add-zsh-hook` + `precmd`、fish=`--on-variable PWD` 触发器（独立 `conf.d/rustshell.fish`）；OSC 7 载荷 `printf '\033]7;file://%s%s\033\\' "$(hostname …)" "$PWD"`；async：install（fish 整文件覆盖+ensure_parent；bash/zsh 读-改-写）/uninstall（fish 删文件；bash/zsh 删块）/status（探测+标记检查）；8 单测（块追加/幂等替换/移除往返/rc 路径/三钩子/探测解析）
  - `src-tauri/src/ipc/integration.rs`（新增）：`integration_install/uninstall/status` 三命令（shell 参数 None/""/"auto"→探测；`[OTHER]` 未知 shell 报错）；`ipc/mod.rs`/`lib.rs` 注册；`ops::require_sftp` 改 pub(crate) 复用
  - 前端：`client.ts` `IntegrationInfo` + 三 API；`components/files/IntegrationDialog.tsx`（新增模态：安装状态行/shell 选择/安装·卸载·关闭/Esc+遮罩关闭）；`FileBrowser.tsx` 工具栏「集成」按钮；styles.css P2.6 段
  - 验证：`cargo check --all-targets` 零警告；`cargo test` **54/54**（+8 集成单测，修 E0382 元组 move 顺序/块尾换行/rc_path 双斜杠/标记计数 3 处）；`tsc --noEmit` + `vite build` 通过
  - 偏差记录：PLAN §2.5 只列 `install_integration`，`uninstall`/`status` 为实用扩展；集成入口放文件面板工具栏（设置页统一入口后续阶段补）；⏳ 运行时验收（远端 `cd` → 文件面板跳转，§5 2.6）待 B1
- ✅ **2.7 分屏布局（终端上/文件下，拖拽比例+持久化）**（13:21–13:22，代码完成）
  - `components/layout/SplitPane.tsx`（新增）：垂直分屏容器——上 pane flex:1 填充（终端区），下 pane 固定高度（文件面板）；分隔条 pointer capture 拖拽（拖出元素外仍跟随），高度按 storageKey 持久化 localStorage（键 `rustshell.layout.split`，pointerup 落盘），min 100px / 上 pane 至少 40px
  - `App.tsx`：workspace JSX 提取为变量复用——文件面板打开且有激活标签时用 `<SplitPane top={workspace} bottom={<FileBrowser/>}/>`，否则工作区独占；状态栏版本标记更新 P2.7
  - `styles.css`：新增 `.split-pane/.split-top/.split-divider（hover/active 高亮 accent）/.split-bottom` 段；`.file-pane` 由固定 240px 改 flex:1 填充（高度交给 SplitPane）
  - 验证：`tsc --noEmit` + `vite build` 通过 ✅；⏳ 运行时拖拽手感/比例持久化待用户目视（dev 已热更 dist，webview Cmd+R 生效）
- ✅ **2.8 SFTP 吞吐基准**（16:54–16:56，测试服务器 192.168.10.196，1GB 单通道，LAN）：

  | 方式 | 耗时 | 速率 |
  | --- | --- | --- |
  | russh-sftp 32KiB 分块（原 transfer.rs） | 16.30s | 65.88 MB/s |
  | russh-sftp 256KiB 分块（**新 CHUNK**） | 9.42s | **114.03 MB/s** |
  | 系统 scp（OpenSSH_10.5p1，底层 SFTP） | 10.42s | 98.27 MB/s |
  | 终端 cat 基线（对照） | 1.00s/100MB | 104.88 MB/s |

  - 判据：32KiB vs scp 差距 1.49× **< 2×** → 无需并行多通道分片（PLAN §344）
  - 免费优化已实施：`transfer.rs` CHUNK 32→256KiB（114.03 MB/s 反超 scp；内存代价 256KB×并发≤10 可忽略；取消粒度仍由 EMIT_INTERVAL 100ms + cancel 轮询保证）——commit 537de0d，cargo test 142/142
  - e2e 新增 `RUSTSHELL_E2E_BENCH=1` 门控 `bench_sftp_1g_download`（256KiB 与产品同步）；基准后服务器 /tmp（tmpfs 61G）与本地 1GB 测试文件均已清理
  - ⚠️ scp 基线说明：OpenSSH 9+ 的 scp 默认走 SFTP 协议（`-O` 才是遗留 SCP 协议），故本对比为「russh-sftp vs 系统 SFTP 客户端」。P5 已完成（5.1–5.4）、P6 代码完成（6.1/6.2/6.3/6.5/6.8/6.9/6.10 + 兼容模式开关；6.4/6.7 PLAN 延后、6.6 需证书）。步骤清单见 PLAN.md §5；每步开工时在此追加记录。

## P3 监控与网络诊断

- ✅ **3.2 监控解析器全套**（13:30–13:40，commit 8f8888a）
  - `src-tauri/src/monitor/parser.rs`（新增）：`==TAG==` 分节解析——CPU（/proc/stat 多行取首行 + 短行无 steal 回退；`cpu_rate` 双字段差分）、内存（/proc/meminfo：MemTotal/MemAvailable/SwapTotal/SwapFree，杂行跳过）、网络（/proc/net/dev 计数 + `nic_rates` 差分 B/s）、磁盘（`df -P -l`，Mounted on 可含空格）、负载（/proc/loadavg）、uptime（"up 2:34"=2h34m 解析，避开 "load average:" 干扰）、进程（ps 回退链 → `ProcRow`）、端口（ss → netstat TCP 7 列/UDP 6 列回退 → `PortRow`）
  - `SampleMetrics` 汇总结构（tsMs/cpuPercent/mem/memUsedPercent/netRates/disks/load/uptimeSecs/procs/ports，全 camelCase serde）+ `diff_metrics` 差分入口
  - 测试：19 组 fixture 单测（含 busybox/netstat/老内核回退链、CPU 短行、meminfo 杂行、uptime H:MM、UDP 无状态列）；`cargo test` 75/75
  - 修复记录：serde derive 逐类型补（嵌套结构需各自 Serialize）、`fnum/fnu64` 闭包返回类型、rss_kb 类型 Option<u64>、netstat UDP 列数、ss 表头可选
- ✅ **3.1 采样调度 + 3.3 环形缓冲/推送（后端）**（13:40–13:43，commit 945e033）
  - `src-tauri/src/monitor/sampler.rs`（新增）：`Sampler`{tasks,rings}——每会话一个采样任务（tokio::spawn 周期循环）；数据连接 handle（`manager.monitor_handle()`，复用 open_sftp 懒建立）定时 `exec` §3.4 八节合并命令包（sh -c，body 禁单引号）；首样本=基线（cpu/net 无值）+后续差分；单轮 10s 超时丢弃、连续 3 轮失败熔断（Status error）、>10 活跃会话间隔翻倍；`Channel<MonitorEvent>` 推送（Sample{point}/Status{sampling|stopped|error}）；start 幂等（同会话重启取消旧任务）、finish 自清理
  - `src-tauri/src/monitor/ring.rs`（新增）：`Ring<T>` 内部可变环形缓冲（Mutex<VecDeque>，cap 1200≈1h@3s，满覆最旧）+ snapshot/tail/clear；6 单测
  - `src-tauri/src/ssh/manager.rs`：`monitor_handle()`（DataConn.handle 改 `Arc<Handle>`——russh Handle 不可 Clone）；`src-tauri/src/ipc/monitor.rs`（新增）：monitor_start（返回历史快照）/stop/history/clear 四命令；lib.rs 注册 + `Arc<Sampler>` manage
  - 验证：`cargo test` **86/86**（+ring 6 +sampler 5：两轮固定输出→期望指标/命令包分节完整/降频策略/lifecycle）
- ✅ **3.3 前端：monitor store + MonitorPanel 基础版 + 可见性自动暂停**（13:44–13:47，代码完成）
  - `src/ipc/client.ts`：P3 段——SampleMetrics 及嵌套类型 TS 镜像（camelCase）+ `MonitorEvent` 联合 + monitorStart（`Channel<MonitorEvent>` 第三参）/stop/history/clear
  - `src/stores/monitor.ts`（新增）：zustand——Channel 接线（onmessage 守卫仅消费当前活跃 Channel）+ 1200 点环形镜像（满覆最旧，与后端一致）+ 状态机（idle/sampling/stopped/error）+ 间隔切换（3/5/10s，采样中变更自动重启）+ **visibilitychange 自动暂停/恢复**（隐藏→monitor_stop；恢复可见→自动 start，autoPaused 标记防误触发）
  - `src/components/monitor/MonitorPanel.tsx`（新增）：工具栏（状态点/采样间隔/暂停/继续/清空）+ 六指标卡（CPU/内存/网络 Σrx·Σtx/负载/运行时间/磁盘最高，85 红 60 黄告警色级）+ 进程 Top8（按 CPU）+ 端口表（前 30）；挂载→start(activeId)、卸载→stop（后端 ring 保留历史，重开回放）
  - `App.tsx`：tabbar「监控」按钮 + 底部 SplitPane 互斥（文件/监控不同时展开）；状态栏 P3.3
  - `styles.css`：P3.3 段（.monitor-pane/.mon-cards/.mon-card/.mon-tables 等，采样点呼吸动画）
  - 验证：`tsc && vite build` 通过 ✅；tauri dev 运行中（pid 4551，13:42 构建含全部 P3 后端；前端经 vite HMR 生效）
  - ⏳ 待办：运行时验证（连服务器后打开监控面板看实时数据/与 top 交叉核对）待 B1；30 分钟采样内存稳定性（<50MB/会话）同待 B1；ECharts 四联曲线归 3.4
- ✅ **3.4 MonitorPanel ECharts 四联曲线**（13:48–13:49，commit e811b3d，代码完成）
  - `components/monitor/MonitorCharts.tsx`（新增）：模块化 echarts/core 引入（LineChart+Grid+Tooltip+CanvasRenderer）；四宫格折线——CPU%/内存%/网络（rx·tx KB/s 双线）/磁盘最高%；暗色主题适配（轴/文字/tooltip 与 styles.css 变量一致）
  - 性能（PLAN §3.4「前端自行插值」）：600 点窗口切片（3s=30 分钟）+ animation 关 + symbol none + 增量 setOption（仅 xAxis.data/series.data）+ ResizeObserver resize + 卸载 dispose
  - MonitorPanel：曲线区置顶 + `.mon-scroll` 内容可滚动；样式 P3.4 段（窄屏 <900px 回退 2×2）
  - 验证：`tsc && vite build` 通过（bundle 1049 KB/gzip 325 KB——echarts 占大头，本地应用可接受，P6 可 code-split）
  - ⏳ 验收「与服务器 top/free 交叉核对数值一致」待 B1
- ✅ **3.5 ping 持续监控**（13:52–14:00，代码完成；本机验证解析格式 + 96/96 测试）
  - 后端 `netdiag/ping.rs`：系统 `ping` 子进程持续模式（macOS/Linux `ping <host>`、Windows `ping -t`，kill_on_drop 兜底）；逐行解析——回包行 `icmp_seq=N`（Unix）+ `time[=<] <x> ms`（按数字+ms 匹配，兼容中文 Windows「时间=xxms」与 `time<1ms` 上界语义）；超时行（`Request timed out`/`请求超时`/`无法访问目标主机`/`host unreachable`）丢包 +1；Unix 系 seq 间隙检测丢包（lost_between），Windows 系回包计数；丢包率 = lost/(received+lost)
  - `PingManager`（镜像 Sampler 模式）：每目标一个 tokio task + Arc 自清理（ptr_eq 防误删重启后的新任务）；start 幂等重启语义；stop 杀子进程 → EOF 退出
  - IPC `ipc/netdiag.rs`：`ping_start(sessionId?|host?, intervalSec?, Channel<PingEvent>)`（sessionId 自动解析 host）+ `ping_stop`（幂等）；lib.rs 注册 Arc<PingManager> + 两命令
  - 前端：`client.ts` PingEvent/pingStart/pingStop；`stores/ping.ts`（每会话一 Channel + 2s 心跳驱动断线判定）；SessionTree 节点 RTT 徽标（<100ms 绿/＜300ms 黄/≥300ms 红；超时/断线红；丢包率附注）；App.tsx 标签页生命周期 sync（开→start/关→stop）
  - 测试：10 个解析器单测（Linux/macOS/Windows EN·ZH/亚毫秒/非回包行/超时检测/seq 间隙/丢包率/空态幂等）——全量 96/96 绿；本机真实 ping 输出格式核对一致（含 macOS 持续 ping「Request timeout for icmp_seq N」行）
  - 构建：cargo check 通过（tauri dev 已自动重建重启，13:57:35 pid 33848）；tsc+vite build 通过（1050 KB/gzip 326 KB）
  - ⏳ 运行时徽标验收（开标签→徽标出现；拔线/弱网→超时/丢包告警，M3「断线 10 秒内告警」）待 GUI 操作或 B1
- ✅ **3.6 traceroute_once**（14:00–14:11，代码完成并提交 6690520；96/96+9=105 测试全绿）
  - 后端 `netdiag/trace.rs`：`TraceHop{hop,host,ip,rtts}`/`TraceResult{host,hops,unavailable,error}`（camelCase serde）；`parse_trace_line` 兼容 Unix traceroute（`host (ip)`+`ms` RTT+`*` 超时+`!X` 标志）、Windows tracert EN（`<1 ms`，IP 行尾）与 ZH（「毫秒」「请求超时。」）；`looks_like_ip` 4 段纯数字并容忍包裹括号（区分 `3.571` 类 RTT 数字）
  - `traceroute_once` 子进程：Unix `traceroute -m <hops> -w 2` / Windows `tracert -h <hops> -w 2000 -d`；整体预算 hops×6+15s，到点 kill 并解析已收集输出（部分结果）；spawn 失败 → `unavailable:true`（PLAN §3.5「两者都失败则标记不可用」）
  - IPC `ipc/netdiag.rs`：`traceroute_once(sessionId?|host?, maxHops?)`（sessionId 优先解析 host，否则 host 必填）；lib.rs 注册
  - 前端：`client.ts` TraceHop/TraceResult/tracerouteOnce；`TraceDialog.tsx`（host 可改+stale guard+重新追踪+不可用警示+全超时行置灰+RTT 格式化）；SessionTree 右键「路由追踪」；styles.css `.trace-*`
  - 测试：9 个解析单测（Unix 回包/无主机名+标志/`* * *`、Windows EN/ZH、超时行 EN/ZH、表头摘要过滤、亚毫秒+大 RTT）——全量 105/105 绿
  - 构建：cargo test netdiag 18/18；tsc+vite build 通过；commit 6690520（7 files +584）
  - ⏳ 运行时验收（会话树右键→表格渲染）待 GUI 操作；Windows tracert 分支待 Windows 实机或 B1

## P4 命令系统

- ✅ **4.1a 数据层 + 占位符引擎**（14:05–14:20，commit 75e4f53 系列；122/122 测试绿）
  - `store/db.rs` v2 迁移：templates/quick_cmds/history 三表（user_version=2，幂等）；history 表 (id, session_id NULL, cmd, ts) + 90 天/500 条上限清理（`history_cap_prunes_oldest` 覆盖）
  - `store/dao.rs` 9 函数：list/save/delete templates（save 按 id None 新建/Some 更新）、list/save/delete/reorder quick_cmds（新建排末尾、更新保留 sort_order）、add_history（同会话最近相同命令去重）/list_history（session 范围 + NULL 全局、ts DESC、limit）
  - `templates.rs` 占位符引擎：`{name}` 字符串替换；`$`/`{{`/`}}` 转义保护；`parse_params`（params_json → TemplateParam{name, default, required}）；`prepare` 一步式（值解析：用户值>default；必填缺失→Err；选填无默认→空串）；13 单测（转义/缺失/特殊字符/重复占位符/JSON 非法）
- ✅ **4.1b 命令系统 IPC**（14:20–14:41，commit 1d1dac7；cargo check 0 警告、122/122 测试绿）
  - `ipc/commands.rs` 9 命令：list/save/delete templates、list/save/delete quick、list_history(sessionId?, limit clamp 1..500 默认 100)、batch_exec、run_template
  - 执行核心 `exec_streaming`：数据连接上另开 **exec 通道**（不复用 shell 通道），手动 `channel.wait()` 循环——Data→Stdout 块、ExtendedData{ext:1}→Stderr 块（RFC 4254）、ExitStatus→退出码、Eof 后继续等、None 结束。**不用 make_reader()**（russh ChannelRx 丢弃非 Data 消息且 Eof 后关 receiver，无法分离 stdout/stderr，channels/io/rx.rs）
  - `resolve_handles` 阶段一并发解析句柄（monitor_handle 懒建立数据连接；known_hosts 未确认→HOSTKEY 错误按会话隔离）；阶段二 `run_one` join_all 并发 exec + 历史必入库（成功失败都入，dao 去重兜底）
  - `batch_exec`：Channel<BatchChunk> 流式推送 {sessionId, kind: stdout|stderr|exit, text}；Exit.text=退出码字符串/错误消息/空串（前端 parse i32 判定着色）；解析失败会话立即推 Exit 错误块
  - `run_template`：list_templates 过滤 id → `templates::prepare` 渲染（必填缺失→Err）→ 同路径并发 → Vec<SessionOutcome{sessionId, sessionName, exitCode, stdout, stderr, error}> 聚合直接返回（解析失败会话也产出 outcome）
  - 已知局限（PROGRESS 记录）：无单会话超时/取消（服务端挂起阻塞该任务，P4 范围外）
  - lib.rs 注册 9 命令；Cargo.toml +futures 0.3（join_all；russh 本身依赖，增量极小）
- ✅ **4.1c 命令系统前端**（14:41–14:46，commit eef0166；tsc + vite build 通过，650 modules）
  - `stores/commands.ts`：模板/快捷/历史镜像 + `batchExec`（每调用新建 `Channel<BatchChunk>`，onmessage 不可变更新按 sessionId 分组进 `batchOutputs`/`batchOrder`；`parseExitText` 区分纯退出码 vs 错误消息；单批互斥 `batchRunning`）+ `runTemplate`（聚合直接返回，写同一视图）+ `broadcast`（`rustshell://stdin/<id>` 事件路径，命令+\n 写 shell 通道，与终端输入同路径）
  - `CommandPanel.tsx`：底部区分栏；批量执行|广播模式切换、命令输入（Enter 执行）、会话多选 chips（全选/反选/清空，已开终端 ● 标记）、模板 select+运行（参数弹窗+必填校验）+新建/编辑/删除（paramsJson JSON 校验）、聚合结果卡片（exit 着色 ok/warn/danger、stdout/stderr pre、流式自动滚动到底）
  - `QuickBar.tsx`：右侧抽屉（Esc/遮罩关闭）；快捷命令 CRUD 内联表单；点击→emit stdin 填入活动终端输入行（不自动回车）；无活动终端禁用并提示
  - `App.tsx`：tabbar 加 命令/快捷 按钮；命令面板进底部 SplitPane（与文件/监控互斥）；QuickBar 浮层；状态栏 P3.3→P4
  - `client.ts` P4 段：9 个 IPC 包装 + 类型（Template/TemplateParam/TemplateInput/QuickCmd/QuickCmdInput/HistoryItem/BatchKind/BatchChunk/SessionOutcome）
  - ⏳ 运行时验收（M4「选 5 台→模板下发→聚合查看」）待 GUI/B1；4.6 PathPicker 未开始
- ✅ **4.5 命令补全输入框**（14:47–14:51，commit 5f6d9a0；cargo test 122/122 绿、tsc + vite build 通过）
  - `CommandInput.tsx`：tabbar 下方常驻细条（终端外本地输入）；数据源 = 活动会话 history（`list_history` 近 50 条）+ 快捷命令 + 模板名；模糊匹配（前缀 3 > 子串 2 > 顺序子序列 1）下拉前 8，按写入文本去重（history > quick > template）；↑↓ 导航、Enter/点击提交、Esc/外部点击收起、输入法合成（isComposing）不误触
  - 提交行为：写入活动终端输入行（`emit rustshell://stdin/<id>`，与 QuickBar 同路径，**不自动回车**，用户可改）+ `api.addHistory` 显式发送入库
  - 后端：`ipc/commands.rs` 新增 `add_history` 命令（薄包装 `db.add_history`，空命令 dao 兜底、同会话最近相同去重）；`lib.rs` 注册；`client.ts` 加 `addHistory` 包装
  - 说明：批量/模板执行的历史入库已由后端 `run_one` 必入库覆盖（4.1b）；本步补齐「终端输入经命令框显式发送」的入库路径。OSC 133 shell 集成标记采集仍留后续（PLAN §3.8 MVP 取舍）
- ✅ **4.6 PathPicker 远程路径浏览**（14:51–14:53，commit 69edeaf；tsc + vite build 通过）
  - `PathPicker.tsx`：模态（复用 `.modal-mask`/`.modal-sm`）；复用 FileBrowser 数据层（`sftp_list` IPC + `FileEntry`），独立本地状态不干扰主面板 `useFiles` store；面包屑跳转/返回栈/上级目录；目录优先排序；单击选文件、双击进入目录或直选文件；「选择当前目录/选择此文件」确认
  - `CommandInput` 集成：输入框右侧 📁 按钮调出；`onSelect` 回填=追加到当前输入（`cat <选择>` 流程，无内容直接填入）
  - `styles.css` `pathpicker-*` 段 + `cmdinput-path-btn`
  - **P4 命令系统 6/6 完成**（运行时验收 M4 待 GUI/B1）
- ✅ **5.1 远程文件编辑器（Monaco 懒加载）**（15:01–15:05，代码完成；cargo test 125/125、tsc + vite build 通过）
  - 后端：`sftp/ops.rs` 追加 `FileContent{content,size,mtime}` + `SaveError`（`Conflict{server/expect mtime,size}` vs `Transport(SshError)`；冲突 → 前端串 `[CONFLICT] …` 前缀，不进错误分类表）+ `read_file`（默认 10 MiB 限流、二进制/非 UTF-8 拒开）+ `write_file`（mtime+size 快照比对 → 不一致报 Conflict；临时文件 `.<name>.rustshell-tmp` 同目录 + `posix_rename` 原子替换）；`ipc/sftp.rs` 新增 `sftp_read_file`/`sftp_write_file`（写成功失效父目录 DirCache）；`lib.rs` 注册；`client.ts` 加 `FileContent` + `sftpReadFile`/`sftpWriteFile` 包装
  - 前端：`stores/editor.ts`（EditorTarget{sessionId,path,name,mtime,size}；内容不进 store，Monaco 自持 model）；`components/editor/MonacoBox.tsx`（本地 monaco-editor 0.58.0 离线 + `loader.config({monaco})` + 5 类 worker 经 `?worker` 导入；**坑**：monaco 0.58 exports 映射 `./* → esm/vs/*.js`，worker 路径须写 `monaco-editor/editor/editor.worker?worker`（去掉 `esm/vs/` 前缀），否则 Rollup 双重路径解析失败）；`RemoteEditor.tsx`（懒加载 Monaco + 受控 value/nonce 重载 + 扩展名/文件名→语言映射 + Cmd/Ctrl+S capture 拦截 + 脏数据关闭确认 + 冲突对话框「覆盖写入/重新加载/另存为（默认 name.bak）/取消」+ 状态栏 size/mtime/已保存时间）
  - 集成：`FileBrowser.tsx` 文件双击 → 编辑器打开（目录仍进目录）+ 右键菜单顶部「✏️ 编辑」；`App.tsx` 渲染 `<RemoteEditor/>`（TransferPanel/QuickBar 后）+ 状态栏 P5；`styles.css` `editor-*` 段（`.editor-mask` z-index 1200、`.editor-modal` 92vw×86vh flex 列）
  - 构建产物：MonacoBox 独立懒加载 chunk 4.25 MB（gzip 1.1 MB）——仅首次打开编辑器加载，不影响启动（P0.2 依赖表「Monaco 懒加载」要求达成）
  - ⏳ 运行时验收（打开 nginx.conf 编辑保存、冲突弹框、Cmd+S）待 B1/GUI
- ✅ **5.2 打包传输（tar.gz 目录打包/解包）**（15:22–15:30，后端 commit 40560c9 + 前端 3ce3744；cargo test 135/135、tsc + vite build 通过）
  - 后端 `sftp/pack.rs`：`build_tar_gz`/`extract_tar_gz` 流式管道（BridgeRead/SendWrite/PipeRead 桥接 std↔tokio↔mpsc，spawn_blocking 执行 + AtomicBool 协作取消在条目边界检查）；远端走 `tar czf -`/`tar xzf -` 经统一 wait() 循环收流（Data 入管道、ext:1 收 stderr、ExitStatus 判退出码），10s 无消息宽限超时防静默时取消无响应；路径安全双层防护——tar-rs 0.4.47 构造侧 `append_data` 对 `../` 直接 Err + 解包侧 `unpack_in` 的 ParentDir 跳过（entry.rs:415，Ok(false)=拒绝），各有测试锁定（append_dir/append_path_with_name 参数序相反，已按 doctest 核对）
  - `transfer.rs`：TransferKind += PackUpload/PackDownload；sem/cancel_flag 开放 pub(crate)；register/set_running/set_done/finish/emit_progress 同步开放；`ipc/pack.rs`：pack_download/pack_upload 命令（复用 transfer_cancel 取消）；transfer_retry 重构支持 Pack 分支（按 kind 重建 src 列表）
  - 前端：`client.ts` kind 扩展 + packDownload/packUpload 封装；`TransferPanel.tsx` kindBadge 四类型徽标（📦↑/📦↓）；`FileBrowser.tsx` 目录条目右键菜单 += 📦 打包下载 / 📦 打包上传到此处（目录对话框选目标）
  - 测试：pack 10 个（shell_quote/命令构造/roundtrip/字节精确/两种取消/空目录/穿越拒绝/手写最小 tar 验证解包侧防护/local_dir_stats）
  - ⏳ 实测（真实服务器打包/解包/取消）归 P6.4 端到端实测（B1）
- ✅ **5.3 下载断点续传**（15:33–15:35，commit c05bea2；cargo test 135/135 绿）
  - 下载 worker 写本地临时文件 `<dst>.part`；`TransferTask` += `partial_path`（serde camelCase `partialPath`，前端镜像忽略该字段不受影响）；`set_partial`/`clear_partial` 维护
  - 续读逻辑（run_download）：`.part` 已存在 → 取其大小作 offset，`sftp.open` 后 russh-sftp 4.0 File `seek(Start(offset))` 续读（`AsyncSeekExt`；read 自带 offset 语义）；远端 `metadata().len()` 与 `.part` 大小比对——一致且非空 → 续传；不一致/空 → 删除临时文件从头下载（安全优先，远端文件已变化时旧分片无效）
  - 完成时 `.part` 原子改名 `posix_rename` 到最终 dst；失败/取消保留 `.part`（下次重试可续）；`finish()` 非 Done 终态不清理（供重试复用）——与 P2.3「失败保留半截文件」语义衔接
  - 坑：russh-sftp 4.0 `FileAttributes` 无 `.size()` 方法 → 用 `.len()`（file_attrs.rs:257，字段 `pub size: Option<u64>` :194）
  - 测试：`history_add_dedup_and_scope` 断言修正 4→3（dao.rs:816，s1 重复去重+空命令忽略后实剩 3 条）
  - ⏳ 实测（中断→续传字节校验）归 P6.4 端到端实测（B1）
- ✅ **5.4 传输队列完善：暂停/恢复 + 失败筛选 + 系统通知**（15:36–15:55，commit d7d4230 + c9d947a；cargo test 135/135、tsc + vite build 通过）
  - 后端 `sftp/transfer.rs`：`TransferStatus` += `Paused`；`PauseCtl{paused: AtomicBool}` + `TransferManager.pauses: Mutex<HashMap<String, Arc<PauseCtl>>>`（register/finish 同步维护）；`pause(id)`（Queued|Running→Paused）/`resume(id)`（Paused→Running+清标记）/`pause_flag(id)`；worker 暂停守护 `wait_if_paused`：chunk 边界 150ms 轮询（暂停期间无 IO、无唤醒风暴），取消标记优先退出；`set_running` 尊重暂停标记（排队中暂停竞态：pause() 先置 Paused、worker 后 set_running 时保持 Paused 不覆盖）+ `ensure_paused` 双保险；锁序 tasks→pauses 无逆向
  - 打包传输暂停：下载在 `download_stream` 消息循环边界 `wait_if_paused`（远端 tar 因管道背压自然停顿）；上传在打包线程（spawn_blocking）进度回调处轮询 sleep（专属阻塞线程可接受；PipeRead 无数据自然停流，远端 tar 阻塞在 stdin，恢复后继续）
  - 系统通知：`tauri-plugin-notification = "2"`（v2.8.1）；`finish()` Done/Failed 发通知（`NotificationExt::notification().builder().title("rustshell · …").body(文件名+结果+error).show()`，尽力而为，权限未授予静默忽略；Cancelled 不发）；lib.rs `.plugin(tauri_plugin_notification::init())`；**坑**：capabilities 权限 id 必须冒号格式 `notification:default`（写 `notification-default` 时 tauri dev 构建失败 "Permission notification-default not found"）；gen/schemas 自动更新随 c9d947a 提交
  - IPC：`ipc/transfer.rs` += `transfer_pause`/`transfer_resume`（返回更新后 TransferTask 快照——暂停不发事件，前端用快照增量更新镜像）；lib.rs 注册
  - 前端：`client.ts` status 联合 += "Paused" + `transferPause`/`transferResume`；`stores/transfers.ts` += pause/resume actions（快照更新镜像；`clearFinished` 保留暂停中任务——非终态）；`TransferPanel.tsx` STATUS_TEXT += 已暂停、暂停/恢复按钮（Queued|Running 显暂停，Paused 显恢复，取消按钮含 Paused）、筛选 chips（全部/进行中/已结束，`inFilter` 三态）；`styles.css` += `--warn: #f9e2af`（catppuccin 黄）+ `.fill-paused`/`.ts-paused`（琥珀）+ `.transfer-filters`/`.filter-chip.on`
  - **P5 编辑器与传输完善 4/4 完成**（运行时验收 M5「暂停→恢复→断点续传」待 B1/GUI；.app 重建中）

### P6 打磨与发布

- ✅ **6.1 代理支持**（16:10–16:20，commit 57bce7d；cargo check 全绿、cargo test 140/140、tsc + vite build 通过）
  - `ssh/proxy.rs`：`ProxyConfig{kind,host,port,username?}`（camelCase + deny_unknown_fields；parse 校验 host 非空/port 非 0，中文错误）；SOCKS5 走 `tokio-socks` `Socks5Stream::connect[_with_password]`；HTTP CONNECT 手写握手（`CONNECT host:port HTTP/1.1` + Host + 可选 `Proxy-Authorization: Basic`，逐字节读响应头至 `\r\n\r\n`、8KiB 上限、非 200 报错且 407 提示「代理需要认证」）；5 个测试（parse 合法×2/非法×3 合一、mock 代理成功路径含认证头校验+隧道回声、407 拒绝路径）
  - **坑**：`tokio-socks 0.4` 依赖 tokio 0.3.7（TcpStream 类型与项目 tokio 1.54 冲突，E0308/E0521）→ 升级 `0.5` 解决；`spawn_blocking` 闭包需 move 所有权（E0521）
  - `client.rs`：`ConnectParams += proxy/proxy_password`；`connect()` 有代理 → `establish_stream` 建 TCP 流 → `russh::client::connect_stream`（无代理原 `connect` 路径）
  - `creds.rs`：代理凭据三函数（钥匙串条目 username=`{session_id}:proxy`，与 SSH 密码同 service；空密码拒绝/NoEntry→Ok(None)/幂等删除）
  - `manager.rs`：`TestTarget += proxy/proxy_password`；`assemble_proxy` 助手（空 JSON→None 直连；草稿密码一次性传入优先；有 username 才查钥匙串 spawn_blocking）；`connect`/`do_connect`/`do_open_sftp`/`test` 四路传参（终端连接、SFTP 数据连接、探测连接、重连同路径）
  - `ipc/sessions.rs`：`TestDraft += proxyJson/proxyPassword`；`test_connection` 已保存会话读 DB proxy_json/草稿用入参；`set_proxy_credential`/`clear_proxy_credential` 命令；`delete_session` 级联清理代理密码；lib.rs 注册
  - 前端：`client.ts` TestDraft 类型 + `setProxyCredential`/`clearProxyCredential`；`ConnectDialog` 代理 UI（「使用代理」开关 + 类型 SOCKS5/HTTP + 主机/端口/用户名/密码；`parseProxyJson` 编辑回填（损坏 JSON 静默忽略）、`buildProxyJson` 落库 proxy_json、persist 写钥匙串（填了新密码才覆盖；关闭代理时清理旧条目）；校验 host 必填/端口 1-65535）；`styles.css` `.proxy-toggle`
  - ⏳ 运行时验收（真实代理建链成功/失败路径）待 B1/GUI 实测
- ✅ **6.2 主题系统**（16:00–16:10，commit 3a8e97b；cargo test 135/135、tsc + vite build 通过）
  - 12 套内置主题 JSON（`sources/web/themes/`，静态导入无运行时 fetch）：catppuccin-mocha（默认，值同原 XTERM_THEME）/catppuccin-latte/tokyo-night/dracula/gruvbox-dark/one-dark/nord/solarized-dark/solarized-light/monokai/github-dark/ayu-mirage；schema `{name,bg,panel,fg,fgDim,border,accent,ok,err,warn,cursor,ansi[16]}`（PLAN §3.10 最小集超集，导入导出兼容最小集）
  - `lib/themes.ts`：`normalizeTheme`（bg/fg 必需 #rrggbb 校验；派生兜底 accent=ansi[4]/ok=ansi[2]/err=ansi[1]/warn=ansi[3]，panel/fgDim/border 兜底 bg 系）+ `toXtermTheme`（ITheme 映射，selection=accent+"55"）+ `applyThemeCss`（9 个 CSS 变量 documentElement.setProperty + colorScheme 按 YIQ 亮度切换）
  - 后端：`ipc/settings.rs` 三命令 `settings_get/settings_set/settings_all`（State<Db>；键值表 ON CONFLICT 覆写）+ `dao::list_settings` + Db 方法；lib.rs generate_handler 注册
  - 前端：`stores/settings.ts`（zustand；持久化键 theme/customThemes/terminal.fontSize/terminal.lineHeight/terminal.fontFamily/monitor.intervalSec/transfer.concurrency；load 幂等+clamp+损坏 JSON 跳过）；`SettingsPanel.tsx`（modal：主题 swatch 3 列网格+当前主题高亮+导入 JSON 文件/导出下载+自定义主题删除回退默认）；`TerminalView` termRef/fitRef + 设置变更 effect 联动（**坑：@xterm/xterm 5.x 无 setOptions（TS2551），直接改 `term.options.*` 对象**，字号/行距变更自动 fit）；App.tsx 设置按钮+mount `settingsLoad()`；styles.css 设置面板样式段
  - ✅ GUI 目视验收完成：主题切换 Tokyo Night 全局生效（UI 变色+swatch 高亮），切回 Mocha 像素级还原（截图哈希一致）；见下「GUI 目视验证」节
- ✅ **6.3 设置中心**（同上 commit 3a8e97b）
  - 终端：字号 8-28 / 行距 1.0-2.0（step 0.1）/ 字体族（默认 ui-monospace 栈）——实时生效（term.options 联动）
  - 监控：采样间隔 1-60 秒——持久化 `monitor.intervalSec` + 立即同步 monitor store `setIntervalMs`（采样中自动以新间隔重启；load 时同样同步）
  - 传输：并发 1-10——lib.rs setup 启动读 `transfer.concurrency` → `TransferManager::with_concurrency(clamp(1,10))`（**重启生效**，UI 已注记）；删 `TransferManager::new()`（dead_code）只留带参构造
  - **偏差**：语言 zh/en（PLAN 6.3 清单）本轮延后——全量 i18n 工作量大且 MVP 用户为中文运维，记入待办
- ✅ **6.8 日志导出与崩溃兜底**（16:20–16:22；cargo test 142/142、tsc + vite build 通过）
  - `ipc/logs.rs`：`log_dir`（日志目录展示）+ `export_logs`（`latest_log_file` 按 mtime 取最新一份复制到保存框路径；无日志文件明确报错——stderr 回退模式）；2 测试（mtime 最新选择/空目录与缺失目录不 panic）
  - lib.rs：注册两命令 + **panic hook 崩溃兜底**（payload+location 写 stderr 与 `tracing::error!`，不改变默认 panic 行为）
  - 前端：`client.ts` `logDir`/`exportLogs`；`SettingsPanel` 日志区（目录展示 + 导出按钮，`@tauri-apps/plugin-dialog` `save` 选路径，取消静默）；`styles.css` `.log-dir`/`.log-msg`
  - 日志本体沿用 P0 步 0.3：`tracing_appender::rolling::daily`（`app_log_dir`，探针验证可写性，失败回退 stderr）；`dialog:default` 权限已含 save，无需改 capabilities
- ✅ **6.9 文档**（16:23–16:27，commit cb297a2 + b4346d1；cargo test 142/142、tsc + vite build 通过）
  - `README.md` 重写：状态表（P0–P5 完成、P6 进行中）、功能清单、快速开始（`npm install` + `cargo tauri dev` / `build_app.sh`）、项目结构、文档链接
  - `docs/USER_GUIDE.md`：8 章——连接管理（向导/认证三式/代理/会话树操作）、SSH 终端（多标签/分屏/目录跟随/补全三源/模板 `{占位符}` 规则含 `$` 保护与字面替换）、SFTP（双面板/打包传输/断点续传/搜索替换/目录缓存）、传输队列、远程编辑器、监控诊断（agentless/首样本基线/ping/traceroute）、外观与设置、数据与日志位置
  - `docs/FAQ.md`：10 条——老服务器兼容模式、代理配置、指纹确认、Gatekeeper、钥匙串安全、日志导出、监控原理、大文件传输、跨平台说明、数据备份与迁移
- ✅ **兼容模式会话级开关**（PLAN §299 风险缓解；commit b4346d1；cargo test 142/142、tsc + vite build 通过）
  - 背景：`client.rs build_config(insecure_compat)` 早已实现遗留算法追加（DH_G14_SHA1/DH_G1_SHA1/DH_GEX_SHA1 前置 + ssh-rsa/CBC/SHA1 MAC/DSA），但 `ConnectParams.insecure_compat` 三处硬编码 false（UI/DB 未接线）
  - v3 迁移：`ALTER TABLE sessions ADD COLUMN insecure_compat INTEGER NOT NULL DEFAULT 0`（老会话自动 false）
  - 全链路：`dao::Session/SessionInput += insecure_compat`（COLS/INSERT ?10/UPDATE ?10）→ `ipc::SessionDraft/TestDraft` → `manager.rs` `do_connect` 签名加参 + `connect`/`do_open_sftp`/`test` 三路传参（终端/SFTP 数据连接/探测同一开关）→ 前端 `Session/SessionDraft/TestDraft` 类型 + `ConnectDialog` FormState/emptyForm/fromSession/testDraft/persist + 「兼容模式」复选框
  - ⏳ 真实老服务器协商实测待 B1（CentOS 7 时代）
- ✅ **6.5 打包（.app 产物）**（16:34 重建含全部 P6 代码；**16:58 再重建含 2.8 CHUNK 优化**，11.04 MiB；build_app.sh 改 `--bundles app`）
  - `RustShell.app` 已重建至 rustshell 根目录（11.0 MiB，16:34）——含 6.1 代理/6.2 主题/6.3 设置中心/6.8 日志/兼容模式开关全部代码；v0.1.0、图标齐全
  - **build_app.sh 改 `--bundles app`**：DMG 需 hdiutil（沙箱内 `hdiutil create failed - 操作不被允许`），CI/沙箱外可改回 `--bundles dmg,app`
  - ✅ **DMG 已生成**（17:34，提权 hdiutil 一次成功）：`RustShell-0.1.0.dmg`（7.6 MiB，UDZO，含 RustShell.app + Applications 软链的拖安装布局；`hdiutil verify` 校验和 VALID；*.dmg 入 .gitignore 作根目录产物）
- ✅ **GUI 目视验证**（17:10–17:15；用户授权 cua 后对 RustShell.app 实测；截图存 `gui-verification/`）
  - 01 主布局：四区（会话树侧栏/顶部 tabbar/命令栏/主区+状态栏）、欢迎页、IPC 往返徽章、footer「P6 · PLAN v1.1」——正常
  - 02 连接向导：全控件渲染（名称/分组/主机/端口/用户名/认证方式/密码安全框「只存系统钥匙串，不落库、不回显」/代理/兼容模式复选框/四按钮）；键入主机+用户名成功；密码留空点「测试连接」→ 红字「连接错误：未保存密码凭据…」——证明 GUI→IPC→russh→服务器 链路到认证边界全通
  - 03/04 设置面板：12 主题 swatch+导入导出+终端三滑块+采样间隔+传输并发+日志目录/导出；Tokyo Night 切换全局生效、切回 Mocha 还原
  - tabbar 传输/文件/监控/命令/快捷/设置 切换按钮状态正常（文件/监控无会话时 disabled 符合设计）
  - 05 会话树节点：`RUSTSHELL_DATA_DIR` 指向工作区 DB 副本（含 WAL 三文件复制+注入一行会话）启动单实例，树渲染「验证-196」节点、footer「会话 1」——**保存后会话→树节点链路验证通过**（沙箱禁写 ~/Library 真实 DB，副本法零提权完成）；验证后已清理副本实例、恢复真实 DB 实例
  - ⏳ 留待用户：输入密码后的真实连接+终端/SFTP/监控面板目视（密码字段按规则不代输）
- 待办（P6 剩余）：6.4 端口转发 GUI（PLAN §590 标注 v0.1 延后）、6.6 签名（需 Developer ID 证书 + notarytool 凭据）、6.7 自动更新（PLAN §587 标注延后 v0.1 后）、端到端实测（B1 测试服务器）

### 问题排障：用户实测「SSH 传输错误：No route to host (os error 65)」（17:42，commit 65423f8）

- 现象：17:36:46–54 用户建 3 个 E5 会话（192.168.10.196:22，proxy_json 全空）连接失败，UI 报 `os error 65`；footer「E5：连接错误」。
- 定性：os 65 = **Darwin EHOSTUNREACH（无路由/主机不可达）**，TCP 层网络错误——非应用/协议/认证缺陷。17:40–17:42 复测：ping 3ms、nc 22 通、`ssh BatchMode` 到「Permission denied (publickey,password)」（sshd 在跑、KEX 正常）→ **当时为瞬时不可达**（目标 VM 挂起/关机或网络抖动）。
- 排障痛点暴露：`~/Library/Logs/com.rustshell.desktop/rustshell.log.*` **只有启动行**——connect() 全程无日志，失败无证据可查。
- 修复（65423f8）：
  - `client.rs` 新增 `net_errno_kind()`：`russh::Error::IO` 的 `raw_os_error` 细分 → `NetUnreachable`(65/64/51/113/112/101)/`ConnRefused`(61/111)/`ConnTimeout`(60/110)；机器码 `CONNECT_NO_ROUTE`/`CONNECT_REFUSED`/`CONNECT_TIMEOUT`，zh_title「主机不可达/连接被拒绝/连接超时」；无 errno 仍归 CONNECT
  - `errors.ts` TABLE 增三码可操作 hint（VM 开机/网段互通、sshd 端口防火墙、网络质量）
  - `manager.rs connect()`：开始/成功/失败全量 tracing（host/port/code/error）
  - 单测 ⑦ 锁定新码；cargo test 142/142；vite build 通过；.app 后台重建中（bash-88167de09c55484b）

### 排障续：error 65 复现定性为 macOS「本地网络」权限（TCC），ad-hoc 签名后放行即通（17:53）

- 用户重试仍 65（17:50:13/17:51:09 日志两条 `CONNECT_NO_ROUTE`），而同分钟 shell 侧 ping/nc 通、防火墙 disabled、无 LuLu/LittleSnitch → **per-app 网络限制**：未签名二进制无身份，拿不到「本地网络」授权弹窗，系统直接 EHOSTUNREACH；终端继承宿主（Terminal）权限所以 shell 侧全通。
- 处置：`codesign --force --deep --sign - RustShell.app`（ad-hoc，Identifier=com.rustshell.desktop）+ 重启 → 17:53:05 日志「SSH 认证成功 / 连接建立 / SFTP 数据连接」三连，**连通确认**。
- 注意：ad-hoc 权限按二进制 cdhash 记录——**每次重建 .app 可能需重新授权**；正式签名+公证（6.6，待 Developer ID 证书）才一劳永逸。
- 踩坑：bundle 二进制名小写 `rustshell`，`pkill -f …/MacOS/RustShell` 杀不掉旧实例，须 `pkill -x rustshell`。

### 问题排障：「文件功能跟随没有作用」→ 远端 OSC 7 钩子默认未安装（17:56，commit 078542b）

- 链路核查：跟随依赖远端 shell 发 OSC 7（`PROMPT_COMMAND`/precmd 钩子）→ 前端 `registerOscHandler(7)` → `followCwd` → 面板跳转；**钩子默认不安装**，集成对话框状态「未安装（探测到 bash · /home/dream2/.bashrc）」→ 远端从不发 OSC 7，跟随必然无效（非跟随逻辑缺陷）。
- 即时处置：对话框点「安装钩子」→「已安装：bash · /home/dream2/.bashrc」；**已打开的 shell 仍需 `source ~/.bashrc`（或新标签/重连）才生效**（旧二进制无自动 source）。
- 代码修复（078542b）：`ipc/integration.rs` 安装成功后自动 `mgr.push_stdin(source <rc>\n)`——当前终端立即生效，终端未开则下次启动 shell 生效；对话框提示文案同步更新。cargo test 142/142、vite build 通过、.app 重建中。
- 附带修复（8002b16）：状态栏/页脚永停「连接中…」——`ready` 状态事件在 term_open 期间发射、前端 listener 注册晚错过它；新增 `session_state` IPC（ConnState→connecting/ready/error/closed 映射），TerminalView 注册 listener 后补拉一次。FileBrowser 空目录文案区分「连接中…」与「（空目录 · 终端未上报路径）」。
- 附带观察：`FileBrowser.tsx:377` 面板路径头在 `cwd === null` 时显示「连接中…」——已连接但钩子未装/未 source 时文案误导（待后续优化为显示 SFTP 当前目录）。

### P6.10 侧栏服务器状态卡（仿 FinalShell 左栏顶部监控区，18:34，commit f66385c）

- 用户要求（附 FinalShell 截图）：「监控状态放到左侧栏上部，类似图上这样」。
- 新增 `sources/web/src/components/monitor/ServerStatusCard.tsx`，置于侧栏「会话」标题上方：
  - 头部：主机（点击复制，clipboard 失败回退 execCommand）+ 端口 + 用户名；次行 Up 时长（天/小时/分）+ ping RTT（超时/— 区分）
  - 指标行：CPU% + 迷你曲线；MEM% + 已用/总量 + 阈值着色进度条（<60 ok/<85 warn/其余 err）+ 曲线；Swap%（有交换分区才显示）；NET ↓/↑ 速率 + 首网卡名 + rx 曲线；盘 可用/总量 + 百分比 + 曲线；load 1/5/15 + 进程数
  - 迷你曲线 = 内联 SVG polyline（60 点尾窗、null 跳过、峰值归一），**零第三方依赖**（不引 echarts 进侧栏）
  - 数据源 = monitor store 镜像最新采样点（与 MonitorPanel 同源）+ ping store RTT；`monitor.sessionId !== activeId` 时显示「监控在其他标签运行」；无数据时「监控未启动」+「启动监控」按钮
- App.tsx 自动采样 effect：活动标签终端 `ready` 后**每会话自动启动一次**监控（`autoMonitored` ref 集合记忆，用户手动停止不强制重启）；切换活动标签时若采样器仍在运行则跟随切换（单采样器语义）
- `styles.css` 状态卡样式段（.status-card/.sc-*，侧栏 240px 内紧凑排版）
- 验证：`tsc && vite build` 通过（index 1107 KB）；.app 后台重建中

### P6.11–6.14 单实例 / 关窗确认+托盘 / 快捷键自定义 / 终端内搜索（19:44）

- 用户从 FinalShell 功能对照清单勾选「3,4,5,6」四项：快捷键自定义、托盘+关窗确认、单实例、终端内搜索。
- **6.11 单实例**：`tauri-plugin-single-instance = "2"`；`init` 回调里 `get_webview_window("main")` → `show()` + `set_focus()`。实测：运行中二次 `open RustShell.app` 仍仅 1 进程、原窗口被拉起。
- **6.12 关窗确认 + 托盘**：
  - `lib.rs`：`FORCE_CLOSE: AtomicBool` + `#[tauri::command] confirm_close`（置位 → 关主窗 → `app.exit(0)`）；`.on_window_event` 拦截 `CloseRequested`——`states_snapshot()` 中 Connecting/Authenticated/Ready/Reconnecting 计数 >0 → `prevent_close()` + emit `rustshell://close-request`（payload=连接数）；无活动连接 → `prevent_close()` + `hide()`（最小化到托盘，不销毁窗口）
  - 托盘：`TrayIconBuilder`（menu：显示主窗口/退出；`on_tray_icon_event` Click 切换显隐；macOS 走 `icon_templated`（2.13 起 `icon_as_template` deprecated），fallback `Image::from_bytes` 需 `image-png` feature）；`RunEvent::Reopen` 恢复隐藏窗口（Dock 点击）
  - 前端：`client.ts` += `CLOSE_REQUEST_EVENT`/`confirmClose()`；`App.tsx` listen → `dialogConfirm("有 N 个活动连接…")` → 确认走 `confirmClose()`
  - 实测全链路：连测试服务器 → File→Close Window 触发 → 确认框「有 1 个活动连接…」弹出 → Cancel 窗口与连接保留 → 再触发点 OK → 应用退出；托盘图标经 app 级 AX `AXMenuExtra help="RustShell"` 确认存在
- **6.13 快捷键自定义**：新文件 `sources/web/src/lib/shortcuts.ts`——动作集（terminalSearch/closeTab/nextTab/prevTab）+ 规范组合键串（token 序 ctrl/alt/shift/mod，mod=mac Meta 其余 Ctrl）+ `REQUIRED_COMBOS`（mod+c/mod+v/ctrl+c/ctrl+v/ctrl+r/mod+r 拒绝绑定并说明）+ `comboFromEvent/matchCombo/requiredReason/displayCombo(defaultShortcuts)` + 模块级处理器注册表 `registerShortcutHandler/useShortcut` + App 级 `dispatchShortcut`（编辑类目标上无修饰键组合跳过）
  - `stores/settings.ts` += `shortcuts` 状态（持久化键 `shortcuts`，缺失项填默认）+ `setShortcut`；`SettingsPanel.tsx` += 快捷键区（录制按钮 capture keydown、Esc 取消、必需键报错、逐行重置）
  - `App.tsx` window keydown dispatcher + 标签动作处理器（closeTab/nextTab/prevTab）
  - 实测：设置面板渲染 ⌘F/⌘W/⌘]（mac 符号）+ 重置；**默认菜单 File→Close Window 不抢 ⌘W**（webview 收到键事件，closeTab 生效——曾疑冲突，实测否定）
- **6.14 终端内搜索**：`TerminalView.tsx` 接 `@xterm/addon-search`（依赖已在）——`.term-search` 浮条（输入即搜、Enter/Shift+Enter 上下个、计数 n/N、Esc 关闭并 `clearDecorations()`）；仅活动标签生效；`onDidChangeResults` 回调字段为 `resultIndex/resultCount`（映射到内部 index/resultCount）
  - 实测：Cmd+F 搜索条弹出（右上浮条 + ↑↓×）
- 验证：cargo check 0 警告；cargo test **142/142**；vite build 通过；.app 重建 + ad-hoc 签名后 GUI 实测四项全过
- 踩坑：沙箱 bash `nohup` 直启二进制拿不到钥匙串（`UNIQ(Operation not permitted)`），须 `open RustShell.app` 走 LaunchServices；`build_app.sh` 必须带 `CARGO_HOME=/Users/dream/ai/shell/.cargo`

### P6.15 侧栏状态区分隔线化 + 文件面板默认打开 + 未/已连接布局一致（19:52）

- 用户要求：「打开默认未连接界面和连接后的界面布局调整一致，文件窗口默认打开，左侧栏监控背景框去掉，和会话窗口用分隔线」。
- `ServerStatusCard.tsx`：无活动会话时不再 `return null`，改渲染 `.sc-idle` 提示条（「未连接 · 双击左侧会话打开终端」）——侧栏结构未/已连接一致，不再跳变。
- `styles.css` `.status-card`：去 `background/border/border-radius`，改 `margin: -12px -12px 10px; padding: 10px 12px 8px; border-bottom: 1px solid var(--border)` 通栏分隔线（负margin 抵消侧栏 padding 使线通到边）。
- `stores/files.ts` `open` 默认 `false → true`：文件面板默认打开（互斥逻辑不变：与监控/命令面板不同屏展开）。
- 验证：vite build 通过；.app 重建重签重启；GUI 实测未连接态（提示条+分隔线）与连接态（指标区+分隔线+终端+默认打开的文件面板已列目录）均符合。

### P6.16 侧栏监控容量单位修复（19:59）

- 用户报「左侧栏监控容量单位错误」。根因：`ServerStatusCard.tsx` 的 `fmtKb`（输入 KB）阈值与除数错位一档——≥1024²KB（即 1GB）就除 1024² 标「T」、≥1024KB（1MB）除 1024 标「G」、≥1KB 标「M」，导致 128G 内存显示成「121.4T」级、磁盘同错。
- 修复为对齐阶梯：≥1024³KB→T、≥1024²KB→G、≥1024KB→M、否则 K。（`MonitorPanel.tsx` 的同名函数阶梯本就正确，未动。）
- 验证：.app 重建重签重启，连 192.168.10.196（128G 内存/936.8G 盘）实测侧栏 MEM 40% 48.6G/121.4G、Swap 0% 0K/8.0G、盘 172.7G/936.8G 86%，百分比与容量自洽。

### P6.17 菜单栏中文化（2026-12-21 08:24）

- 用户要求「菜单栏改成中文」。根因：Tauri 2 在 macOS 默认装英文主菜单（`Menu::default`，File/Edit/View/Window 硬编码英文；预定义项 text=None 也用默认标签）。
- `lib.rs` setup 新增主菜单块：`MenuBuilder` 组 RustShell/文件/编辑/视图/窗口 五个 `SubmenuBuilder`，预定义项全部带中文 text（关于 RustShell/服务/隐藏/隐藏其他/退出、关闭窗口、撤销/重做/剪切/复制/粘贴/全选、全屏、最小化/缩放），动作保持原生；文件菜单加自定义项「新建会话」（id=menu-new-session）。`app.set_menu(menu)` 替换默认菜单；`app.on_menu_event` 把 menu-new-session 转 `rustshell://menu-new-session` 事件发主窗口。
- 前端打通：App.tsx 监听 tauri 事件转 DOM 事件 `rustshell-menu-new-session`；SessionTree.tsx 监听后 `setDialog({mode:"create", groupId:null})` 打开新建连接对话框（对话框状态在 SessionTree 内部，经 DOM 事件桥接）。
- 验证：cargo check 0 警告、vite build 通过；.app 重建重签重启；AX 读菜单栏确认 RustShell/文件(新建会话、关闭窗口)/编辑/视图/窗口 全中文；invoke「新建会话」→ 新建连接对话框弹出 ✔；取消关闭 ✔。⌘W 仍归 closeTab（预定义关闭窗口项与默认菜单同机制，实测无抢占回归）。

### P6.6 签名+公证流水线就绪（等证书）（2026-12-21 08:42）

- 用户问「打包签名要怎么弄」。交付 `sources/scripts/sign_notarize.sh`（一次性前置写在脚本头注释：Developer ID Application 证书 + `notarytool store-credentials`）：构建 → `codesign --force --options runtime --timestamp --entitlements sources/scripts/entitlements.plist --sign <ID>` → `codesign --verify --deep --strict` → hdiutil 打 DMG → `notarytool submit --wait` → `stapler staple/validate`。身份自动取钥匙串首个 Developer ID Application（可 `RUSTSHELL_SIGN_ID` 覆盖），profile 默认 `rustshell-notary`（可 `RUSTSHELL_NOTARY_PROFILE` 覆盖）。
- 新增 `sources/scripts/entitlements.plist`：hardened runtime 公证所需最小集（allow-jit / allow-unsigned-executable-memory / disable-library-validation，WKWebView 通行配置）。
- FAQ §4 增补正式签名三步与脚本用法；当前无证书期间仍用 ad-hoc + quarantine 绕过（§4 原有内容）。
- 状态：脚本就绪；p6-6 仍 blocked 仅差用户证书/凭据。

### P7 候选：ssh-agent / gpg-agent 转发方案（2026-12-21 08:49）

- 用户要求「添加 ssh-agent和pgp-agent转发 方案」。交付设计文档 `docs/agent-forwarding-plan.md`（未实施，待排期）。
- 上游核实（russh 0.66.2 registry 源码）：客户端 Handler 已原生提供 `server_channel_open_agent_forward` / `server_channel_open_forwarded_streamlocal` 钩子（`reply.accept()/reject()` 应答）；`Session::agent_forward(want_reply)` 发 `auth-agent-req@openssh.com`；`Session::streamlocal_forward(reply_channel, socket_path)` 发 `streamlocal-forward@openssh.com`（socket_path=远端监听路径）+ `cancel_streamlocal_forward`；`parsing.rs` 已解析 `ChannelType::AgentForward` / `ForwardedStreamLocal`。**结论：无需 fork russh，只写字节桥接与会话生命周期管理。**
- 设计要点：迁移 v5（sessions += forward_agent/forward_gpg，默认 0）；ConnectDialog 两勾选框（默认关 + 安全警告 tooltip）；认证 Ready 后协商；新增 `ssh/agent_bridge.rs` 双向桥接（channel ↔ UnixStream，gpg 侧白名单校验只桥本地 extra socket，每会话上限 8 通道）；`ForwardRegistry` 随会话关闭 cancel + 撤销远端监听；macOS GUI 无 SSH_AUTH_SOCK env → 设置项覆盖 > env > `launchctl getenv`；gpg 远端路径 exec `gpgconf --list-dir agent-socket` 解析（fallback 约定路径），陈旧 socket 失败提示 StreamLocalBindUnlink（不自动 rm 防误杀远端 agent）。
- 里程碑：M1 ssh-agent 转发（中）→ M2 gpg-agent 转发（中）→ M3 实测+文档（小）；验证含 192.168.10.196 实测（远端 ssh-add -L / gpg --clearsign 触发本地 pinentry）与负例提示。
- PLAN.md 同步：§9 决策记录增行、§10.3 延后项 10 更新指向本文档。

### 移除内置编辑器（P5.1，用户决策）（2026-12-21 09:16）

- 用户决策「内置编辑器功能删除」。端到端移除：
  - 前端：删 `components/editor/`（RemoteEditor.tsx + MonacoBox.tsx）与 `stores/editor.ts`；App.tsx 去 `<RemoteEditor/>`；FileBrowser 去 useEditor/双击编辑/右键「✏️ 编辑」（双击仅目录导航保留）；client.ts 去 `sftpReadFile`/`sftpWriteFile`/`FileContent`；styles.css 去 `.editor-*` 段；shortcuts.ts 必需键提示去「编辑器」字样；`npm uninstall @monaco-editor/react monaco-editor`（构建产物不再含 4.25 MB Monaco 懒加载 chunk）。
  - 后端：ipc/sftp.rs 去 `sftp_read_file`/`sftp_write_file` 命令；lib.rs 去注册；sftp/ops.rs 去 `FileContent`/`SaveError`/`validate_text`/`tmp_path_for`/`read_file`/`write_file` 及 3 个专属测试（142→139）。
  - 文档：README/USER_GUIDE（删第 5 章并重编号）/PLAN §3.7 标注已删 + §9 决策记录增行。
- 理由：编辑器是纯 Rust 路线最大受阻点（无 Monaco 级等价物），且与「下载→本地编辑→上传」工作流重叠；顺带收窄 IPC 面。
- 验证：cargo test 139/139；tsc --noEmit 通过；vite build 通过（index 1141 KB，无 monaco chunk）。

### 侧栏监控区改造：新增 GPU、行集改为 CPU/内存/交换/网络（m06703，2026-12-21 17:35）

- 用户要求「左侧栏监控区，添加显卡参数，除 cpu 外，其他改为内存，交换，网络」。
- 后端：
  - `monitor/parser.rs` 新增 `GpuInfo { busy_percent, vram_used_kb, vram_total_kb }`（camelCase 序列化）；`RawSample`/`SampleMetrics` 增 `gpu` 字段；`parse_sample` 增 `==GPU==` 分节 dispatch；新增 `parse_gpu`：sysfs（`gpu_busy_percent`、`mem_info_vram_used/total`，KB）优先，nvidia-smi csv 行（`util%,used MiB,total MiB`，MiB→KB ×1024）仅补缺失项；`diff_metrics` 透传 gpu。
  - `monitor/sampler.rs` `SAMPLE_CMD` 增 `==GPU==` 采集块：遍历 `/sys/class/drm/card*/device/` sysfs + `nvidia-smi` 回退（`--query-gpu=utilization.gpu,memory.used,memory.total --format=csv,noheader,nounits` 首行）。
- 前端（`web/`）：
  - `src/ipc/client.ts` 增 `GpuInfo` 接口与 `SampleMetrics.gpu` 字段。
  - `src/components/monitor/ServerStatusCard.tsx` 行集改为 **CPU / GPU / 内存 / 交换 / 网络**：GPU 行显示利用率% + 显存 已用/总量（无数据显示「无显卡信息」），迷你曲线色 #bf5af2；交换行常显（无交换分区显示「—/无交换分区」）；**移除磁盘行与 load 行**。
- 验证：cargo test 140/140（新增 `parses_gpu_section`：sysfs/nvidia/缺节 None/diff 透传）；`tsc && vite build` 通过。本机（VM 软件 GL、无 GPU sysfs/nvidia-smi）gpu=None → UI 优雅降级显示「—/无显卡信息」；Linux GPU 主机（amdgpu/intel/nvidia）将显示数值。

### 文件窗口：显示隐藏文件开关（m06775，2026-12-21 17:39）

- `web/src/components/files/FileBrowser.tsx`：「新建」输入框前新增切换按钮（未开启时文案「显示隐藏文件」、开启时「隐藏隐藏文件」），过滤 `.` 开头条目；状态持久化 `localStorage["rustshell.filepanel.showHidden"]`；过滤在 `visibleEntries` memo 中、排序前生效。
- 验证：`tsc && vite build` 通过。应用内生效需重打 tauri 包。

### 侧栏删除「会话」标题行（m06805，2026-12-21 17:40）

- 用户截图指认侧栏「会话」一行要求删除。`web/src/App.tsx` 侧栏 `<div className="panel-title">会话</div>` 已移除（ServerStatusCard 与 SessionTree 直连）；`.panel-title` CSS 保留（监控/命令面板仍用）。
- 验证：`tsc && vite build` 通过。

### 侧栏监控区改造重打包验证（2026-12-21 17:46）

- 背景：m06703 的 GPU/行集改造只改了源码，根目录 RustShell.app 仍是 09:18 旧包，用户应用内看不到效果。
- 本轮：核对源码完整性（parser.rs GpuInfo/parse_gpu/==GPU== 分节、sampler.rs 采集块、client.ts GpuInfo、ServerStatusCard 行集 CPU/GPU/MEM/交换/NET、styles.css 类齐全）→ `bash sources/scripts/build_app.sh` 重打（release 2m05s，tauri bundle 8.37 MiB，ad-hoc 签名）→ 旧实例已退、新实例启动。
- GUI 实测：连 192.168.10.196（Ubuntu 26.04，无独显）侧栏显示 CPU 50% / GPU —（优雅降级）/ MEM 39% 45.5G/121.4G / 交换 0% 0K/8.0G / NET ↓152.2K ↑106.1K；磁盘与 load 行已移除；文件面板「显示隐藏文件」开关与无「会话」标题行同屏生效。
- 状态：三笔改动（GPU 监控、隐藏文件开关、删标题行）仍为工作区未提交状态。

### 侧栏监控区：加回硬盘行（2026-12-21 17:52）

- 用户要求「监控区添加硬盘参数」——m06703 改行集时磁盘行被移除，现加回。
- `web/src/components/monitor/ServerStatusCard.tsx`：NET 行后新增「硬盘」行：取使用率最高挂载点 `topDisk`（与 MonitorPanel「磁盘（最高）」同口径）；value=使用率%、extra=已用/总量+挂载点、迷你曲线取每点各盘 percent 最大值（max=100）；无磁盘数据时不渲染该行。后端无需改（==DF== 分节与 disks 字段原有）。
- 验证：`tsc && vite build` 通过；重打包重启改为「先构建到 target → 退旧实例 → 替换根 .app → open」，避免重演打包中途 rm 掉运行中实例。GUI 实测侧栏：CPU 90% / GPU — / MEM 39% 45.5G/121.4G / 交换 0% 0K/8.0G / NET ↓65.4K ↑124.3K / 硬盘 86% 763.2G/916.8G /。

### 修复显卡显存单位错误（sysfs 字节→KB，2026-12-21 17:54）

- 用户反馈「监控区 显卡参数 单位错误」。根因：`monitor/parser.rs` `parse_gpu` 把 sysfs `mem_info_vram_used/total`（amdgpu 等驱动暴露，单位**字节**）直接当 KB 入库，显存显示偏大 1024 倍（8G 卡显示 8.0T）。nvidia-smi 分支（MiB×1024→KB）本就正确。
- 修复：sysfs 两值 `/1024` 换算为 KB；结构体与测试注释同步；`parses_gpu_section` 用例改为字节输入（1073741824/8589934592 B → 1048576/8388608 KB）。
- 验证：`cargo test parses_gpu` 通过（1 passed, 139 filtered out）；tauri bundle 重打（8.37 MiB）、替换根 .app 并重启。测试 VM 无独显（GPU 行「—」），显存数值需在有 GPU 的主机上目验。

### 侧栏监控区 MEM/NET 标签改中文（2026-12-21 17:56）

- 用户要求「监控区 MEM ,NET 改为 内存， 网络」。`web/src/components/monitor/ServerStatusCard.tsx` 两处 `label` 改文案：MEM→内存、NET→网络（仅展示文案，无逻辑/数据改动）。
- 验证：`tsc && vite build` 通过、重打包重启；GUI 实测侧栏行集为 CPU / GPU / 内存 / 交换 / 网络 / 硬盘。

### clippy 风格警告清理（2026-12-21 18:03）

- 用户要求「都做」（清 clippy 警告 + 分笔提交）。`cargo clippy --all-targets` 原 15 处风格警告清零：
  - `ipc/commands.rs` 冗余 guard → 模式 `ext: 1`；`monitor/parser.rs` 去 `trim()`（`split_whitespace` 已含）；`monitor/sampler.rs` `MonitorEvent::Sample.point` 装箱 `Box<SampleMetrics>`（large_enum_variant）；`sftp/cache.rs` let-else → `?`；`ssh/client.rs` `HostKeyPolicy` 改 `#[derive(Default)] + #[default]`；`ssh/manager.rs` `do_connect` 参数 7→3（改收 `&DbSession`，唯一调用点同步）；`store/db.rs` 迁移循环改 `enumerate().skip()`；`store/mod.rs` 冗余闭包改函数项；`lib.rs` 菜单 match 改 if；`sftp/pack.rs` `== false` 取反、`&mut Vec`→`&mut [u8]`、`vec![0; 512]`；`store/dao.rs` 去同类型 cast；`templates.rs` `== false` 取反。
- 验证：`cargo clippy --all-targets` 0 warning 0 error；`cargo test` 140/140。

### 双击启动连不上复发：bundle 签名缺失 →「本地网络」TCC 拦截（2026-12-22 12:37）

- 现象：用户双击根目录 RustShell.app（12-21 18:05 重建版）连 e5（192.168.10.196:22，password 认证）→ 日志 11:27:44 `CONNECT_NO_ROUTE / No route to host (os error 65)`，从发起到失败 <1ms（TCP connect 层被拦，非真实网络超时）；同机 shell 侧 ping 3ms / TCP 22 通——**per-app 系统级拦截**，与 12-20 事故（§排障续：error 65 → TCC）同签名。
- 定性：根 .app 与 target 产物均**无 bundle 级签名**，仅二进制 linker ad-hoc 签名（`codesign -dv`：`Identifier=rustshell` + `flags=0x20002(adhoc,linker-signed)` + `Info.plist=not bound`；`codesign --verify --deep --strict` 报 "code has no resources but signature indicates they must be present"）。无稳定签名身份 → 拿不到「本地网络」(TCC) 授权 → 系统对局域网地址直接 EHOSTUNREACH。
- 根因：12-20 的修复是**手动** `codesign --force --deep --sign -`，该步骤从未进 build_app.sh（脚本 mtime 停在 12-20 16:32）；`tauri build` 无签名身份不打 bundle 签名 → 12-21 两次重建（17:46/18:05）产物重新失签 → 问题复发。§17:53 注记「每次重建可能需重新授权」在本次实际是「重建后压根没签」。
- 处置：① `codesign --force --deep --sign - RustShell.app` 重签（Identifier=com.rustshell.desktop，`--verify --deep --strict` 通过）；② build_app.sh 末尾补签名步骤 + verify（set -e 下失签即 fail-fast，防再复发）；③ `open` 拉起验证启动正常（12:37:40 日志「RustShell v0.1.0 启动 / SQLite 就绪」）。
- 待办：重签后首次连局域网需在系统「本地网络」弹窗点「允许」（TCC 按 cdhash 记录，重建改内容后需重放行一次）；e5 为 password 认证，钥匙串条目由 12-20 签名版创建，若弹钥匙串授权框选「始终允许」或重输密码；一劳永逸 = Developer ID + 公证（sign_notarize.sh 就绪，等证书）。（errors.ts CONNECT_NO_ROUTE hint 与 FAQ §5 已含本地网络指引——7efb061，勿重复补。）

### CI 激活与首次推送（2026-12-22 13:00–13:20）

- 执行改进方案 A2（§5 决策②，用户拍板「证书先不弄，2、3、4 依次解决」；①证书缓办）。`sources/ci/ci.yml` → `.github/workflows/ci.yml`（git mv，头注释同步更新），Actions 首次将随 push/PR main 触发：三平台 check 矩阵（cargo check/test + web build）+ docker sshd 集成（russh 全链路 e2e，此前从未实跑）。
- 提交：build_app.sh 签名修复（42529ee）、三份分析文档（172c30a）、CI 移位与本次记录（9a64ff0）；连同此前 10 个未推送提交，共 13 个提交就绪，**推送受阻（见下）**。
- 代码基线：408cd98 clippy 清理后 `cargo test` 140/140，其后无源码改动（本轮仅文档/脚本/CI）；CI 首跑复核，红则 fix forward。
- ✅ 远端仓库与推送（13:05–13:19 解决）：原 remote `mshell-rust` 持续 `Repository not found`（git 与匿名 HTTP 双端 404；钥匙串凭据账号 mengfei523060 本身有效）→ 旧仓库已被删除。用户 13:05 重建公开空仓库 `mengfei523060/rustshell`（与本地目录同名），`git remote set-url` 后全量推送 13 提交被拒：`refusing to allow a Personal Access Token to create or update workflow .github/workflows/ci.yml without workflow scope`（PAT 缺 `workflow` scope）。改拆分推送：前 12 提交（不含 workflow 路径改动）`git push -u origin 172c30a:refs/heads/main` 成功，远端 main=172c30a；余 1639268（CI 移位）与本记录提交待 PAT 补 scope 后推送。
- 待办/待确认：① PAT 补 `workflow` scope 后推送剩余提交 → Actions 首跑触发；新仓库公开，`https://api.github.com/repos/mengfei523060/rustshell/actions/runs` 可匿名查询运行状态（本机无 gh CLI）。② 若改发新 token 需同步更新钥匙串条目（`git credential-osxkeychain` erase/store），否则 401。
- §5 决策状态（2026-12-22 用户拍板）：①证书缓办；②执行中——12 提交已推送，余 1 提交（CI 移位）阻于 PAT `workflow` scope，补后推送并验证 CI 首跑；③**Tauri 现状继续 + 先抽 rustshell-core**（1–2 天，两条 UI 路线都受益的无悔动作；swiftterm 原生重写留档 docs/swiftterm-ui-route-analysis.md，原生体验成为优先项时先跑 Phase S spike）；④**v0.1.0 macOS-first**（证书缓办无法公证、Win/Linux 从未实机验证；CI 三平台构建保留为代码健康信号，A3 转发布后项）。③④已同步 PLAN §9 与改进方案 §5。
