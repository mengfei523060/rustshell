# rustshell

用 Rust 复刻 [FinalShell](https://www.final-shell.cn/) 核心体验的一体化服务器管理客户端：
**SSH 终端 + SFTP 文件管理 + 无插件监控 + 网络诊断**，同屏完成。

- **技术路线**：Tauri 2（Rust 后端：russh / russh-sftp / tokio）+ Web 前端（xterm.js / Monaco / ECharts）
- **当前状态**：P0–P5 全部完成、P6 打磨进行中（主题/设置/代理/日志已落地；打包签名待证书）。`cargo test` 142/142 通过。

## 功能

- **会话管理**：会话树 + 分组、拖拽排序、连接向导（密码 / 公钥 / Keyboard-Interactive）、known_hosts 指纹确认、连接状态机、代理（SOCKS5 / HTTP CONNECT）
- **SSH 终端**：多标签、分屏、目录跟随（cd 即跳转文件面板）、命令补全输入框（历史 / 快捷 / 模板三源）、命令模板（`{占位符}` 参数 + 批量下发）、快捷命令栏、执行历史
- **SFTP 文件管理**：双面板、多选、上传 / 下载、断点续传（`.part`）、打包传输（tar.gz 整目录）、远程搜索替换、目录缓存
- **传输队列**：并发 1–10、暂停 / 恢复 / 取消 / 重试、失败筛选、完成系统通知
- **远程编辑器**：Monaco 只读浏览 → 下载到本地编辑 → 保存回传（脏标记 + 另存为）
- **无插件监控**：CPU / 内存 / 磁盘 / 网络 / 负载 / 进程 / 端口（agentless，SSH 采样 `/proc`），ECharts 实时图表
- **网络诊断**：持续 ping（会话树 RTT 徽标 + 丢包率）、traceroute
- **外观**：12 套内置主题 + JSON 导入导出、字号 / 行距 / 字体族、终端与界面联动
- **安全**：密码只进系统钥匙串（macOS Keychain），绝不落库、不回显；日志一键导出

明确不做：Zmodem（rz/sz）、RDP、云端同步、海外加速（依赖官方私有服务器）。详见 [PLAN.md §0](./PLAN.md)。

## 快速开始

环境：Rust（1.100+）、Node（18+）、npm。

```sh
cd sources/web && npm install        # 前端依赖
cd ../src-tauri && cargo tauri dev   # 开发模式（或 bash ../scripts/build_app.sh 打包 .app）
```

打包产物：`bash sources/scripts/build_app.sh` → `RustShell.app` 复制到仓库根目录。

开发模式备选：`cargo tauri dev --no-dev-server`（前端已 `npm run build` 到 `dist/`）。

## 项目结构

```
rustshell/
├── PLAN.md                 # 实施方案 v1.1（架构/IPC 契约/分步任务/验收门/风险）
├── PROGRESS.md             # 逐步骤完成记录（含踩坑与偏差）
├── docs/
│   ├── USER_GUIDE.md       # 用户手册（连接/传输/监控/命令/编辑器/设置）
│   └── FAQ.md              # 常见问题（老服务器兼容/代理/Gatekeeper/钥匙串）
└── sources/
    ├── web/                # React + TypeScript + xterm.js + Monaco + ECharts
    ├── src-tauri/          # Rust 后端（ssh/sftp/monitor/netdiag/store/ipc）
    ├── spike/              # russh 兼容性验证（P0）
    ├── scripts/build_app.sh
    └── ci/ci.yml
```

## 文档

- **[PLAN.md](./PLAN.md)** —— 详细分步骤实施方案（v1.1）
- **[PROGRESS.md](./PROGRESS.md)** —— 实施进度与决策记录
- **[docs/USER_GUIDE.md](./docs/USER_GUIDE.md)** —— 用户手册
- **[docs/FAQ.md](./docs/FAQ.md)** —— 常见问题
- 背景调研：[../research/finalshell-rust-implementation.md](../research/finalshell-rust-implementation.md)