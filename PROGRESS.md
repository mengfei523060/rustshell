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

## 总进度

| 阶段 | 状态 | 进度 |
|---|---|---|
| P0 环境与骨架 | 🚧 进行中 | 2/6 |
| P1 会话+SSH+终端 MVP | ⬜ 未开始 | 0/8 |
| P2 SFTP 文件管理 | ⬜ 未开始 | 0/8 |
| P3 监控与网络诊断 | ⬜ 未开始 | 0/6 |
| P4 命令系统 | ⬜ 未开始 | 0/6 |
| P5 编辑器与传输完善 | ⬜ 未开始 | 0/4 |
| P6 打磨与发布 | ⬜ 未开始 | 0/9 |

## 阻塞与风险

| # | 项 | 影响 | 状态 |
|---|---|---|---|
| B1 | 无真实 SSH 测试服务器：本机 sshd 未开（22 端口关闭）、无 docker | 0.6 spike 无法实跑；P1/P2 集成测试同样受影响 | ⛔ 待用户提供：① 开启本机「远程登录」 ② 测试机 host/账号 ③ 其他方案 |

## 分步记录

### 2026-12-20 · 执行日 1

#### P0 环境与骨架

- ✅ **0.1 工具链与环境检查**（10:47）
  - cargo 1.100.1 / rustc 1.100.1 / node v26.14.0 / npm 11.21.3 / git 2.54.0 / Xcode CLT ✓
  - macOS 27.2.1（arm64）；crates.io sparse index（index.crates.io）与 registry.npmjs.org 均 200 可达
  - 缺：pnpm（改用 npm）、docker（触发阻塞 B1）
- ✅ **目录骨架 + git 仓库**（10:49）：`sources/{src-tauri,web,spike,scripts,ci,tests}` 分类目录建立；`git init -b main`（首次 commit 待做，git 身份未配置）
- 🚧 **0.2 项目脚手架**（10:53 起）
  - 后端已写：Cargo.toml（tauri 2 / tokio / serde / tracing 等，russh 系 P1 再加）、build.rs、tauri.conf.json（窗口/前端路径/打包配置）、capabilities/default.json（core:default + dialog:default）、main.rs、lib.rs（app_info 命令 + tracing 初始化）
  - 前端已写：package.json、vite.config.ts（端口 1420）、tsconfig×2、index.html、main.tsx、App.tsx、styles.css、ipc/client.ts
  - 待办：npm install（xterm/echarts/zustand/monaco 依赖）、cargo check 验证、图标生成（P6 打包前，用 `tauri icon`）
- 🚧 **0.3 后端模块骨架 + tracing**（10:53）：按 PLAN §2.3 建 21 个模块占位（ipc×8、ssh×3、sftp×3、monitor×3、netdiag×2、store×2）+ state/error/creds/templates/integration，各带实现阶段注释；tracing 写应用日志目录（lib.rs setup）。待 cargo check 验证
- 🚧 **0.4 四区布局 + IPC 往返**（10:53）：App.tsx 四区骨架（Sidebar│TabBar│工作区│StatusBar）暗色样式；`app_info` command 验证 invoke+serde 往返。待运行时验证
- 🚧 **0.5 CI 工作流**（10:53）：`sources/ci/ci.yml` 三平台矩阵（cargo check + npm build + cargo test）已写；待 git 推送后移至 `.github/workflows/` 生效
- 🚧 **0.6 russh spike**（10:53）：`sources/spike/` CLI 骨架已写（check/bench/sftp-bench 三子命令、密码/公钥认证、兼容模式开关占位）；⛔ 实跑受 B1 阻塞；keyboard-interactive 分支与 russh-sftp 会话构造 API 待编译迭代

#### P1–P6

⬜ 全部未开始。步骤清单见 PLAN.md §5（P1 1.1–1.8、P2 2.1–2.8、P3 3.1–3.6、P4 4.1–4.6、P5 5.1–5.4、P6 6.1–6.9）；每步开工时在此追加记录。
