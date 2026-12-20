# rustshell-e2e：russh 全链路集成测试（PLAN P0.5）

对 docker sshd 容器跑 **连接 → 认证（密码/公钥）→ shell/exec → SFTP 往返** 的端到端验证。
容器预置一次性测试凭据（`testuser`/`testpass` + 烘焙 ed25519 测试密钥）——**绝不可用于任何真实环境**。

## 运行

```bash
# 1. 起容器（首次会构建镜像）
docker compose -f sources/tests/docker-compose.yml up -d --build

# 2. 跑测试（默认连 127.0.0.1:2222）
cargo test --manifest-path sources/tests/Cargo.toml

# 3. 清理
docker compose -f sources/tests/docker-compose.yml down -v
```

CI 中由 `.github/workflows/ci.yml` 的 `integration` job 自动起容器并执行（入库时把 `sources/ci/ci.yml` 移到仓库 `.github/workflows/ci.yml`）。

## 测试清单

| 测试 | 验证点 |
| --- | --- |
| `password_auth_and_exec` | 密码认证 + exec 往返（echo 标记 + 用户名） |
| `key_auth_and_exec` | ed25519 公钥认证（烘焙测试密钥）+ exec |
| `sftp_roundtrip` | SFTP 写入 → 读回字节比对 → 元数据大小 → 删除 |
| `wrong_password_rejected` | 错误密码被拒绝（失败路径不崩溃） |

## 环境变量覆盖

| 变量 | 默认 | 说明 |
| --- | --- | --- |
| `RUSTSHELL_E2E_HOST` | `127.0.0.1` | 服务器地址 |
| `RUSTSHELL_E2E_PORT` | `2222` | SSH 端口 |
| `RUSTSHELL_E2E_USER` | `testuser` | 用户名 |
| `RUSTSHELL_E2E_PASSWORD` | `testpass` | 密码认证用 |
| `RUSTSHELL_E2E_KEY` | `<manifest>/sshd/test_keys/id_ed25519` | 公钥认证私钥路径 |

也可以指向任意真实测试服务器（需预置对应用户/密钥）——但注意测试会写入/删除 `/tmp/rustshell-e2e-*.bin`。

## 备注

- 测试 handler 信任所有主机密钥（测试环境专用）；真实产品的 known_hosts 校验在 `src-tauri/src/ssh/client.rs`。
- russh/russh-sftp 版本与 `src-tauri` 对齐（0.66 / 4.0，aws-lc-rs 默认后端）。
- 本机无 docker 时无法运行本目录测试（CI 覆盖）；单元测试（`cargo test --manifest-path sources/src-tauri/Cargo.toml --lib`）不依赖容器。