# rustshell

用 Rust 复刻 [FinalShell](https://www.final-shell.cn/) 核心体验的一体化服务器管理客户端：
**SSH 终端 + SFTP 文件管理 + 无插件监控 + 网络诊断**，同屏完成。

- **技术路线**：路线 1 —— Tauri 2（Rust 后端：russh / russh-sftp / tokio）+ Web 前端（xterm.js / Monaco / ECharts）
- **当前状态**：规划阶段，尚未开始编码

## 范围

纳入：会话管理、SSH 终端（多标签/批量/命令模板/补全）、SFTP（拖拽/队列/打包传输/断点续传）、目录同步跟随（cd 即跳转）、agentless 监控（CPU/内存/磁盘/网络/进程/端口）、ping/traceroute、内置编辑器、代理（SOCKS5/HTTP）、钥匙串凭据存储。

剔除（明确不做）：Zmodem（rz/sz）、Windows 远程桌面（RDP）、云端同步、海外加速——后两者依赖 FinalShell 官方私有服务器，前两者 Rust 生态无成熟实现。详见 [PLAN.md §0](./PLAN.md)。

## 文档

- **[PLAN.md](./PLAN.md)** —— 详细分步骤实施方案（v1.1）：架构设计、IPC 契约、模块划分、7 个阶段（P0–P6，约 12–13 周）的分步任务与验收门、测试策略、风险清单、决策记录、评审优化清单（§10，含裁剪线与远期候选）。
- 背景调研：[../research/finalshell-rust-implementation.md](../research/finalshell-rust-implementation.md)

## 快速开始（规划中，P0 阶段执行）

```sh
npm create tauri-app@latest rustshell -- --template react-ts --manager npm --yes
```

完整初始化步骤见 [PLAN.md §4](./PLAN.md)。