//! russh 全链路集成测试（PLAN P0.5）：对 docker sshd 容器跑
//! 连接 → 认证（密码/公钥）→ shell/exec → SFTP 往返。
//!
//! 前置：`docker compose -f sources/tests/docker-compose.yml up -d --build`
//! 运行：`cargo test --manifest-path sources/tests/Cargo.toml`
//!
//! 环境变量（默认值对应 compose 预置）：
//!   RUSTSHELL_E2E_HOST=127.0.0.1  RUSTSHELL_E2E_PORT=2222
//!   RUSTSHELL_E2E_USER=testuser   RUSTSHELL_E2E_PASSWORD=testpass
//!   RUSTSHELL_E2E_KEY=<manifest>/sshd/test_keys/id_ed25519
use anyhow::{bail, Context, Result};
use russh::client::{self, AuthResult, Handler};
use russh::keys::{load_secret_key, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// 测试环境：信任所有主机密钥（真实产品走 known_hosts，见 src-tauri/src/ssh/client.rs）。
struct TrustAll;

impl Handler for TrustAll {
    type Error = anyhow::Error;
    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

fn env_or(key: &str, default: &str) -> String {
    std::env::var(key).unwrap_or_else(|_| default.to_string())
}

async fn connect_authed(password: Option<&str>, key_path: Option<&str>) -> Result<client::Handle<TrustAll>> {
    let host = env_or("RUSTSHELL_E2E_HOST", "127.0.0.1");
    let port: u16 = env_or("RUSTSHELL_E2E_PORT", "2222").parse().context("端口必须是数字")?;
    let user = env_or("RUSTSHELL_E2E_USER", "testuser");

    // 容器冷启动可能还没就绪：最多重试 15 次 × 2s（与 compose healthcheck 对齐）
    let mut session = None;
    for i in 0..15 {
        match client::connect(
            Arc::new(client::Config::default()),
            (host.as_str(), port),
            TrustAll,
        )
        .await
        {
            Ok(s) => {
                session = Some(s);
                break;
            }
            Err(e) if i < 14 => {
                let _ = e; // 重试期间不刷屏；最终失败由调用方报错
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e).context("SSH 握手失败（sshd 容器未就绪？）"),
        }
    }
    let mut session = session.context("连接循环异常退出")?;

    if let Some(pw) = password {
        match session
            .authenticate_password(&user, pw)
            .await
            .context("密码认证请求失败")?
        {
            AuthResult::Success => {}
            AuthResult::Failure { .. } => bail!("密码认证被拒绝"),
        }
    }
    if let Some(kp) = key_path {
        let key = load_secret_key(kp, None).with_context(|| format!("加载私钥失败：{kp}"))?;
        match session
            .authenticate_publickey(&user, PrivateKeyWithHashAlg::new(Arc::new(key), None))
            .await
            .context("公钥认证请求失败")?
        {
            AuthResult::Success => {}
            AuthResult::Failure { .. } => bail!("公钥认证被拒绝"),
        }
    }
    Ok(session)
}

/// 密码认证 + exec 往返（PLAN P0.5 验证点：连接→认证→shell）。
#[tokio::test]
async fn password_auth_and_exec() -> Result<()> {
    let mut session = connect_authed(Some(&env_or("RUSTSHELL_E2E_PASSWORD", "testpass")), None).await?;
    let mut channel = session.channel_open_session().await?;
    channel.exec(true, "echo rustshell-e2e-ok && id -un").await?;
    let mut reader = channel.make_reader();
    let mut out = Vec::new();
    reader.read_to_end(&mut out).await?;
    let text = String::from_utf8_lossy(&out);
    assert!(text.contains("rustshell-e2e-ok"), "exec 输出缺标记：{text}");
    let user = env_or("RUSTSHELL_E2E_USER", "testuser");
    assert!(text.contains(&user), "exec 输出缺用户名 {user}：{text}");
    Ok(())
}

/// 公钥认证 + exec 往返（烘焙测试密钥）。
#[tokio::test]
async fn key_auth_and_exec() -> Result<()> {
    let key_path = std::env::var("RUSTSHELL_E2E_KEY").unwrap_or_else(|_| {
        format!(
            "{}/sshd/test_keys/id_ed25519",
            env!("CARGO_MANIFEST_DIR")
        )
    });
    let mut session = connect_authed(None, Some(&key_path)).await?;
    let mut channel = session.channel_open_session().await?;
    channel.exec(true, "echo key-auth-ok").await?;
    let mut reader = channel.make_reader();
    let mut out = Vec::new();
    reader.read_to_end(&mut out).await?;
    assert!(
        String::from_utf8_lossy(&out).contains("key-auth-ok"),
        "公钥认证 exec 输出异常"
    );
    Ok(())
}

/// SFTP 往返：写入 → 读回比对 → 元数据大小 → 删除（PLAN P0.5 验证点：SFTP 往返）。
#[tokio::test]
async fn sftp_roundtrip() -> Result<()> {
    let mut session = connect_authed(Some(&env_or("RUSTSHELL_E2E_PASSWORD", "testpass")), None).await?;
    let channel = session.channel_open_session().await?;
    channel.request_subsystem(true, "sftp").await?;
    let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
        .await
        .context("SFTP 会话建立失败")?;

    // 唯一路径避免测试间串扰
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let path = format!("/tmp/rustshell-e2e-{nonce}.bin");
    let payload: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();

    // 写
    let mut f = sftp.create(&path).await.context("SFTP 创建文件失败")?;
    f.write_all(&payload).await.context("SFTP 写入失败")?;
    f.flush().await.ok();
    drop(f);

    // 读回比对
    let mut f = sftp.open(&path).await.context("SFTP 打开文件失败")?;
    let mut back = Vec::new();
    f.read_to_end(&mut back).await.context("SFTP 读取失败")?;
    assert_eq!(back, payload, "SFTP 读回字节不一致");

    // 元数据大小
    let attrs = sftp
        .symlink_metadata(&path)
        .await
        .context("SFTP 元数据读取失败")?;
    assert_eq!(attrs.len() as usize, payload.len(), "SFTP 元数据大小不符");

    // 清理
    sftp.remove_file(&path).await.context("SFTP 删除失败")?;
    Ok(())
}

/// 错误路径：错误密码必须被拒绝（认证失败 ≠ 崩溃）。
#[tokio::test]
async fn wrong_password_rejected() -> Result<()> {
    let host = env_or("RUSTSHELL_E2E_HOST", "127.0.0.1");
    let port: u16 = env_or("RUSTSHELL_E2E_PORT", "2222").parse().context("端口必须是数字")?;
    let user = env_or("RUSTSHELL_E2E_USER", "testuser");
    let mut session = client::connect(
        Arc::new(client::Config::default()),
        (host.as_str(), port),
        TrustAll,
    )
    .await
    .context("SSH 握手失败")?;
    let res = session
        .authenticate_password(&user, "definitely-wrong-password")
        .await?;
    // 失败路径：拒绝（Failure）不应 panic；断言未直接成功
    assert!(
        !res.success(),
        "意外结果：{res:?}（错误密码应被拒绝或要求重试）"
    );
    Ok(())
}

/// P2.8 吞吐基准：1GB 单通道 SFTP 下载（32KiB 分块，与 src-tauri transfer.rs CHUNK 一致）。
/// 需 `RUSTSHELL_E2E_BENCH=1` 显式启用（默认跳过；服务器需 ≥1GB /tmp 空间）。
/// 产物打印 MB/s，与 scp 基线对比（差距 >2× 时实施并行多通道分片）。
#[tokio::test]
async fn bench_sftp_1g_download() -> Result<()> {
    if std::env::var("RUSTSHELL_E2E_BENCH").ok().as_deref() != Some("1") {
        eprintln!("[bench] 跳过（设 RUSTSHELL_E2E_BENCH=1 启用）");
        return Ok(());
    }
    let mut session = connect_authed(
        Some(&env_or("RUSTSHELL_E2E_PASSWORD", "testpass")),
        None,
    )
    .await?;
    let remote = "/tmp/rustshell-1g.bin";

    // 准备 1GB 测试文件（已存在则跳过；read_to_end 等 dd 结束，避免与下载竞争）
    {
        let mut ch = session.channel_open_session().await?;
        ch.exec(
            true,
            format!("[ -f {remote} ] || dd if=/dev/zero of={remote} bs=1m count=1024 conv=fsync"),
        )
        .await?;
        let mut out = Vec::new();
        ch.make_reader().read_to_end(&mut out).await?;
        let msg = String::from_utf8_lossy(&out);
        if !msg.contains("no space") && msg.contains("No space") {
            bail!("服务器空间不足：{msg}");
        }
        eprintln!("[bench] 测试文件就绪：{remote}");
    }

    // 单通道 SFTP 下载计时
    let ch = session.channel_open_session().await?;
    ch.request_subsystem(true, "sftp").await?;
    let sftp = russh_sftp::client::SftpSession::new(ch.into_stream())
        .await
        .context("SFTP 会话建立失败")?;
    let mut file = sftp.open(remote).await.context("打开远端文件失败")?;
    let mut buf = vec![0u8; 256 * 1024]; // 与 transfer.rs CHUNK 一致（P2.8 基准值）
    let mut total: u64 = 0;
    let start = std::time::Instant::now();
    loop {
        let n = file.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        total += n as u64;
    }
    let secs = start.elapsed().as_secs_f64();
    println!(
        "[bench] 1GB 单通道 SFTP 下载：{:.2}s = {:.2} MB/s（{} 字节）",
        secs,
        total as f64 / 1e6 / secs,
        total
    );
    assert_eq!(total, 1024 * 1024 * 1024, "下载字节数不符（文件可能被截断）");
    Ok(())
}
