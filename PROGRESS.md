# rustshell 执行记录（PROGRESS）

> 依据：[PLAN.md](./PLAN.md) v1.1 · 开始执行：2026-12-20
> 记录纪律：每步一条记录——状态（✅ 完成 / 🚧 进行中 / ⛔ 阻塞 / ⬜ 未开始）、时间、产出、偏离与遗留。

## 目录与产物约定（用户决策，2026-12-20）

- 所有代码置于 `sources/` 下分类存放：
  - `sources/src-tauri/` Rust 后端（Tauri 2）
  - `sources/web/` 前端（React + Vite + TS）
  - `sources/spike/` russh 兼容性验证 CLI（P0.6）
  - `sources/scripts/` 构建脚本（`build_app.sh`：构建并把 .app 复制到根目录）
  - `sources/ci/` CI 工作流（入库时移至 `.github/workflows/`）
  - `sources/tests/` 集成测试
- 最终 `.app` 产物放 **rustshell 根目录**（`bash sources/scripts/build_app.sh` 产出）。
- 偏离 1：P0.2 不用 `create-tauri-app`（交互模板与固定布局），改为手工等价骨架以适配 sources/ 分类。
- 偏离 2（预案）：集成测试原计划 docker sshd；本机无 docker，改用用户提供的测试服务器或开启本机 Remote Login（见阻塞 B1）。
- 偏离 3（2026-12-20，环境）：会话沙箱禁止写 `~/.cargo`（registry EPERM）且 `~/.npm` 权限异常 → cargo 用 `CARGO_HOME=/Users/dream/ai/shell/.cargo`、npm 用 `--cache=/Users/dream/ai/shell/.npm-cache`（均在工作区内，已验证可行）。后续所有 cargo/npm 命令沿用此约定；`.cargo/`、`.npm-cache/` 在 rustshell 仓库外，不入库。
- 偏离 4（2026-12-20，环境）：tauri CLI 项目发现要求 `tauri.conf.json` 在 cwd 或其子目录——sources/ 布局（web/ 与 src-tauri/ 兄弟）下从 web/ 运行报 "Couldn't recognize the current folder as a Tauri project"；且 beforeDev/BuildCommand 钩子在 sources/（tauri 目录父目录）执行、无 package.json（ENOENT）→ 已从 tauri.conf.json 移除两钩子；开发态 vite 手动起 + `tauri dev --no-dev-server`（CLI 从 src-tauri/ 运行）；build_app.sh 改为先 `npm run build` 再从 src-tauri/ 调 CLI。

## 总进度

| 阶段 | 状态 | 进度 |
|---|---|---|
| P0 环境与骨架 | 🚧 进行中 | 3/6 |
| P1 会话+SSH+终端 MVP | 🚧 进行中 | 2/8 |
| P2 SFTP 文件管理 | ⬜ 未开始 | 0/8 |
| P3 监控与网络诊断 | ⬜ 未开始 | 0/6 |
| P4 命令系统 | ⬜ 未开始 | 0/6 |
| P5 编辑器与传输完善 | ⬜ 未开始 | 0/4 |
| P6 打磨与发布 | ⬜ 未开始 | 0/9 |

## 阻塞与风险

| # | 项 | 影响 | 状态 |
|---|---|---|---|
| B1 | 无真实 SSH 测试服务器：本机 sshd 未开（22 端口关闭）、无 docker | 0.6 spike 无法实跑；P1/P2 集成测试同样受影响 | ✅ 已解除（2026-12-20 用户开启本机「远程登录」，127.0.0.1:22 可达；spike 用本机账号 dream 实测） |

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
- 🚧 **0.5 CI 工作流**（10:53）：`sources/ci/ci.yml` 三平台矩阵（cargo check + npm build + cargo test）已写；本地 git 已就绪，激活待远端仓库（尚未配置 GitHub remote）
- 🚧 **0.6 russh spike**（10:53–11:06）
  - 按 russh 0.66.2 真实 API 重写；`cargo check` / `cargo build --release` 通过（二进制 `sources/spike/target/release/russh-spike`；遗留 2 个 `mut` 冗余警告）
  - ✅ **失败路径实测**（11:06，本机 127.0.0.1:22 账号 dream）：连接→算法协商（kex=mlkem768x25519-sha256、key=Ed25519、cipher=chacha20-poly1305@openssh.com、mac=hmac-sha2-512-etm@openssh.com）→握手 57ms→空密码被 sshd 拒绝（`AuthResult::Failure` partial_success=false）→错误输出正确
  - ✅ 代码清理（11:09）：cargo fix 修 2 处 `mut` 冗余；stty 调用加 `stderr(null)` 消除非 tty 噪音；release 重建无警告
  - 🚧 成功路径待用户在终端 pty-2 输入密码实测 check/bench/sftp-bench；`--compat` 老式算法追加 TODO；keyboard-interactive prompt echo=false 隐藏输入未做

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
  - ⏳ 待办：用户目视确认窗口（侧栏会话树 + 新建会话 + 右键菜单 + 拖拽）；cua 截图验证因授权超时未做

- ✅ **1.3 keyring 封装（密码只进钥匙串）**（11:23–11:50，代码完成+测试通过，运行时目视验收待用户）
  - `sources/src-tauri/src/creds.rs`：service="rustshell"、username=session_id 的钥匙串封装——`set_credential`（空密码本地拒绝）/`get_credential`（NoEntry→None）/`has_credential`（只回存在性）/`clear_credential`（幂等）；全同步阻塞，IPC 层 spawn_blocking
  - ⚠️ **关键教训：keyring 3.6 默认回退内存 mock 后端**——不启用平台 feature 时 macOS/Windows/Linux 全部走 `mock`（密码不落盘、进程退出即失，且"先查不存在→写→读"序列会假失败）。Cargo.toml 必须写 `keyring = { version = "3.6", features = ["apple-native", "windows-native", "linux-native-sync-persistent"] }`；Linux 的 sync-persistent 需 CI 装 libdbus-1-dev（P6 记入）
  - `sources/src-tauri/src/ipc/credentials.rs`：3 个 IPC 命令 `set_credential`/`clear_credential`/`has_credential`（lib.rs 注册）；`ipc/sessions.rs` delete_session 级联清理钥匙串（失败仅 warn 不阻塞删除）
  - 前端：`ipc/client.ts` +3 封装；`stores/sessions.ts` saveSession 改返回 `Session|null`（拿后端生成的 id 再写密码）；`ConnectDialog.tsx` 密码字段启用（公钥认证隐藏）、编辑时查存在性提示「已存密码（留空保持不变）」、提交后仅密码非空才 set_credential、写钥匙串失败单独报错（会话已保存）
  - ✅ 验证：`cargo test --lib` 10/10 通过（含 creds 往返/覆盖/幂等删除/空密码拒绝）；测试带钥匙串可用性预检——沙箱内 securityd 写被拒（EPERM）时自动跳过写入类用例并告警，非沙箱环境跑完整往返（已实测通过：写→读→覆盖→删→重复删）；`tsc` + `vite build` 通过
  - ⚠️ 沙箱限制：agent 会话沙箱拒绝钥匙串**写**操作（查询可用），故沙箱内启动的 App 实例保存密码会报「钥匙串写入失败」；验收需非沙箱实例（已用提权后台任务启动 `tauri dev --no-dev-server`）
  - ⏳ 待办：用户验收——新建连接填密码保存 → 「钥匙串访问」搜 rustshell 可见条目 → 重启 App 密码仍在

#### P2–P6

⬜ 全部未开始。步骤清单见 PLAN.md §5（P2 2.1–2.8、P3 3.1–3.6、P4 4.1–4.6、P5 5.1–5.4、P6 6.1–6.9）；每步开工时在此追加记录。
