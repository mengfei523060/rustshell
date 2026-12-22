# rustshell

用 Rust 复刻 [FinalShell](https://www.final-shell.cn/) 核心体验的一体化服务器管理客户端：**SSH 终端 + SFTP 文件管理 + 无插件监控 + 网络诊断**，同屏完成。

- **技术栈**：Tauri 2（Rust 后端：russh / russh-sftp / tokio）+ Web 前端（React / xterm.js / ECharts）
- **状态**：P0–P5 完成、P6 打磨中；`cargo test` 140/140 通过

## 功能

- **会话管理**：会话树 + 分组、拖拽排序、连接向导（密码 / 公钥 / Keyboard-Interactive）、指纹确认、SOCKS5 / HTTP 代理
- **SSH 终端**：多标签、分屏、目录跟随、命令补全（历史 / 快捷 / 模板三源）、模板批量下发
- **SFTP**：双面板、上传 / 下载断点续传、tar.gz 整目录打包传输、远程搜索替换、目录缓存
- **传输队列**：并发控制、暂停 / 恢复 / 取消 / 重试、完成通知
- **无插件监控**：CPU / 内存 / 磁盘 / 网络 / 进程 / 端口（SSH 采样 `/proc`）+ 实时图表
- **网络诊断**：持续 ping（RTT 徽标 + 丢包率）、traceroute
- **外观与安全**：12 套主题 + JSON 导入导出；密码只进系统钥匙串，绝不落库

明确不做：Zmodem、RDP、云端同步、海外加速。详见 [PLAN.md §0](./docs/PLAN.md)。

## 快速开始

环境：Rust（1.100+）、Node（18+）、npm。

```sh
cd sources/web && npm install         # 前端依赖
cd ../src-tauri && cargo tauri dev    # 开发模式
```

打包（三平台）：
- macOS：`bash sources/scripts/build_app.sh` → `RustShell.app` 复制到仓库根目录。
- Windows / Linux：先 `cd sources/web && npm run build`，再 `cd ../src-tauri && cargo tauri build`（Windows → MSI/NSIS，需 VS Build Tools 与 NASM；Linux → deb/rpm/AppImage）。

## 项目结构

```
rustshell/
├── README.md               # 本文件
├── docs/                   # 全部文档（见下）
└── sources/
    ├── web/                # React + TypeScript + xterm.js + ECharts
    ├── src-tauri/          # Rust 后端（ssh/sftp/monitor/netdiag/store/ipc）
    ├── spike/              # russh 兼容性验证（P0）
    └── scripts/build_app.sh
```

## 文档

- **[docs/PLAN.md](./docs/PLAN.md)** —— 分步实施方案 v1.1（架构 / IPC 契约 / 验收门 / 风险）
- **[docs/PROGRESS.md](./docs/PROGRESS.md)** —— 实施进度与决策记录（含踩坑与偏差）
- **[docs/USER_GUIDE.md](./docs/USER_GUIDE.md)** —— 用户手册
- **[docs/FAQ.md](./docs/FAQ.md)** —— 常见问题
- 设计分析：[improvement-plan-analysis](./docs/improvement-plan-analysis.md) · [pure-rust 路线](./docs/pure-rust-route-analysis.md) · [swiftterm UI 路线](./docs/swiftterm-ui-route-analysis.md) · [实现审查](./docs/implementation-review.md)
