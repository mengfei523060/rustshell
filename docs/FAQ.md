# RustShell 常见问题（FAQ）

## 1. 老服务器连接失败 / 算法协商错误

**现象**：连接 CentOS 7 时代的老服务器时报 `no matching...`、算法协商失败，或 `SSH-2.0-OpenSSH_6.x` 握手错误。

**原因**：rustshell 默认只启用现代算法集（curve25519、ed25519、chacha20、sha2 等），老服务器只支持 SHA1/CBC/DSA 等遗留算法。

**解决**：编辑会话 → 勾选 **「兼容模式（老服务器：追加 SHA1/CBC/DSA 等遗留算法）」** → 重新连接。开启后 KEX 会追加 `diffie-hellman-group14-sha1`、`diffie-hellman-group1-sha1`、`diffie-hellman-group-exchange-sha1`，并允许 `ssh-rsa` 主机密钥、CBC 加密与 SHA1 MAC。

**注意**：兼容模式会降低密码学强度（SHA1/CBC 已被视为不安全），仅对确实无法升级的老服务器开启；新服务器请保持关闭。若兼容模式仍失败，用系统 `ssh -vvv user@host` 排查服务端支持的算法，或升级服务端 OpenSSH。

## 2. 代理连接（公司内网 / 跳板）

**场景**：目标服务器只能从内网到达，需要先经 SOCKS5 或 HTTP CONNECT 代理。

**配置**：连接向导 → 勾选「使用代理」：

- **SOCKS5**：本地代理常见 `127.0.0.1:1080`（ssh -D、shadowsocks 等）。
- **HTTP CONNECT**：常见 `127.0.0.1:3128`（squid 等）。
- 代理需要认证时填用户名/密码——**代理密码只存系统钥匙串**（条目 `{会话id}:proxy`），不落库、不回显。
- 终端连接、SFTP 数据连接、「测试连接」都经代理。

**排查**：代理本身不通时，终端、文件面板、监控会同时报连接错误——先确认代理可用（`curl -x socks5h://127.0.0.1:1080 https://目标` 或 `nc -vz 127.0.0.1 1080`）。

## 3. 首次连接提示「请确认服务器指纹」

首次连接某服务器时，rustshell 会显示服务器指纹（SHA256）并要求确认——这是防中间人攻击的标准流程（与 OpenSSH 的 yes/no 提示对应）。确认后指纹写入 `~/.ssh/known_hosts`，与系统 ssh 共用；之后该服务器指纹变化会明确报安全错误（红色提示）。

## 4. macOS 提示「应用已损坏」/ 无法打开（Gatekeeper）

非签名分发的 .app 首次打开会被 Gatekeeper 拦截。解决：

```bash
xattr -dr com.apple.quarantine /path/to/rustshell.app
```

或右键 → 打开 → 仍要打开。正式版会做 Developer ID 签名 + 公证（PLAN P6.6），届时不再需要。

**正式签名 + 公证怎么做**（需 Apple Developer Program 会员）：

1. 安装「Developer ID Application」证书到钥匙串（developer.apple.com 创建 CSR 签发）；
2. 存公证凭据：`xcrun notarytool store-credentials rustshell-notary --apple-id <邮箱> --team-id <TEAMID> --password <App 专用密码>`（或 `--key-id/--issuer/--key` 的 API 密钥方式）；
3. 跑 `bash sources/scripts/sign_notarize.sh` —— 自动完成 构建 → hardened runtime 签名（`sources/scripts/entitlements.plist`）→ 打 DMG → `notarytool submit --wait` → `stapler staple`，产物 `RustShell-<版本>.dmg` 可直接分发，用户无需任何绕过操作。

脚本头部注释有完整前置与可选环境变量（`RUSTSHELL_SIGN_ID`、`RUSTSHELL_NOTARY_PROFILE`）。

## 5. macOS 报「No route to host (os error 65)」/ 仅本应用连不上内网主机

shell 里 ping/ssh 都通、只有 RustShell 报 65 时，通常是 macOS「本地网络」隐私权限：

1. 系统设置 → 隐私与安全 → 本地网络：确认 RustShell.app 开关为开。
2. 重新构建 .app 后二进制哈希变化，可能产生新的授权条目或旧条目失效：把列表里的 RustShell 条目用 − 删除，重启应用重连，在系统弹窗点「允许」。
3. ad-hoc/未签名分发的应用每次重建都可能需重新授权；Developer ID 签名 + 公证（PLAN P6.6）后一劳永逸。
4. 若列表无 RustShell 且重连不弹窗：重启 Mac 或注销重登后再试。

## 6. 密码存在哪里？安全吗？

- 会话密码**只存系统钥匙串**（macOS Keychain，service = bundle id），数据库只存会话元数据。
- 代理密码同样只进钥匙串（条目 `{会话id}:proxy`）。
- 删除会话会级联清理钥匙串条目。
- 已知问题：钥匙串条目按会话 id 存储，导出/迁移数据库后需重新录入密码。

## 7. 日志在哪？如何反馈问题？

- 日志目录：`~/Library/Logs/<bundle-id>/rustshell.log.YYYY-MM-DD`（按天滚动）。
- 设置中心 → 日志区 → **导出日志**：一键把最新日志复制到指定路径，随问题一起反馈。
- 若日志目录不可写（权限问题），运行日志走 stderr（`cargo tauri dev` 终端可见），此时导出功能会提示无日志文件。
- 崩溃兜底：panic 时会打印位置与 backtrace 到 stderr 并写入日志（`target: rustshell::panic`）。

## 8. 监控面板没数据 / 服务器很旧

- 监控为 **agentless** 设计：纯 SSH 采样 `/proc/stat`、`/proc/meminfo`、`/proc/net/dev`、`df`、`ps`、`ss`/`netstat`，服务器无需安装任何插件。
- 采样间隔默认 3 秒（设置中心 1–60 秒可调）；首样本只建基线，CPU/网络速率从第二样本起才有数值。
- 极老系统若无 `ss` 会回退 `netstat`；若 `/proc` 缺失（如某些容器），对应指标显示为空属正常。

## 9. 大文件传输慢 / 中断了怎么办？

- 下载支持**断点续传**：中断后重新下载会从 `.part` 临时文件的偏移续读，不会从头再来。
- 目录传输请用**打包传输**（远端 `tar czf -` 流式打包），比逐文件 SFTP 快得多。
- 传输并发默认 3（设置中心 1–10，重启生效）；带宽有限时调低并发反而更稳。

## 10. Windows / Linux 能用吗？

当前构建目标为 macOS（.app/.dmg）。Tauri 2 本身跨平台，Windows/Linux 构建在 PLAN 后续阶段补充（CI 已预留矩阵）。

## 11. 数据丢失了怎么恢复？

- 会话/分组/模板/历史都在本地 SQLite（`~/Library/Application Support/<bundle-id>/`，可用环境变量 `RUSTSHELL_DATA_DIR` 覆盖），**备份该目录即可备份全部配置**（密码在钥匙串，不随目录迁移）。
- 数据库按 `PRAGMA user_version` 自动迁移（当前 v3）；降级程序版本会拒绝打开高版本数据库并提示升级。