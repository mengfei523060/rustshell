//! russh 兼容性 spike（PLAN P0.6）——全方案最大风险的前置验证。
//!
//! 目的：前端投入之前，用纯 Rust CLI 对真实服务器验证：
//!   1. 三种认证：密码 / ed25519+RSA 公钥（含 OpenSSH 新格式）/ keyboard-interactive
//!   2. 算法协商：kex_done 打印协商结果，记录《算法支持矩阵》；--compat 追加老式算法
//!   3. 终端吞吐：cat 100MB 基线（MB/s）
//!   4. SFTP 大文件下载速率（对照 scp）
//!
//! 用法示例：
//!   cargo run --release -- --host 127.0.0.1 --user dream --auth password check
//!   cargo run --release -- --host H --user U --auth key --key ~/.ssh/id_ed25519 bench
//!   cargo run --release -- --host H --user U sftp-bench /tmp/big.bin
//!
//! 注意：spike 信任所有主机密钥（真实产品必须 known_hosts 校验，见 PLAN §3.2）。
//! API 基线：russh 0.66.2 / russh-sftp 4.0.0（2026-12-20 按 crates.io 源码核对）。

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use russh::client::{self, AuthResult, Handler, KeyboardInteractiveAuthResponse};
use russh::keys::{load_secret_key, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use std::sync::Arc;
use std::time::Instant;
use tokio::io::AsyncReadExt;

#[derive(Parser)]
#[command(about = "russh 兼容性 spike（PLAN P0.6）")]
struct Cli {
    #[arg(long)]
    host: String,
    #[arg(long, default_value_t = 22)]
    port: u16,
    #[arg(long)]
    user: String,
    /// password | key | keyboard-interactive
    #[arg(long, default_value = "password")]
    auth: String,
    /// 私钥路径（auth=key；支持 ed25519/RSA，含 OpenSSH 新格式）
    #[arg(long)]
    key: Option<String>,
    /// 兼容模式：追加老式算法（diffie-hellman-group14-sha1、ssh-rsa 等）
    #[arg(long)]
    compat: bool,
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// 连接 + 认证 + 执行 echo，验证 shell/exec 通道
    Check,
    /// 终端吞吐基线：远端 cat 指定大小文件，统计字节/秒
    Bench {
        /// 远端测试文件大小 MB（不存在则先 dd 生成）
        #[arg(long, default_value_t = 100)]
        size_mb: u64,
    },
    /// SFTP 大文件下载速率
    SftpBench {
        /// 远端文件路径（预先用 dd 准备好）
        remote: String,
    },
}

struct SpikeHandler;

impl Handler for SpikeHandler {
    type Error = anyhow::Error;

    /// spike：信任所有主机密钥。真实产品替换为 known_hosts 校验 + 指纹确认框（PLAN §3.2）。
    async fn check_server_key(
        &mut self,
        _server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    /// 打印协商算法（P0.6 验证点：记入《算法支持矩阵》）。
    async fn kex_done(
        &mut self,
        _shared_secret: Option<&[u8]>,
        names: &russh::Names,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        println!(
            "[spike] 协商算法: kex={:?} key={:?} cipher={:?}/{:?} mac={:?}/{:?}",
            names.kex,
            names.key,
            names.client_cipher,
            names.server_cipher,
            names.client_mac,
            names.server_mac
        );
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();

    let config = client::Config::default();
    if cli.compat {
        // TODO(P0.6): 通过 config.algorithms 追加老式算法（以 russh 0.66 Algorithms API 为准）；
        // 验证点：CentOS 7 时代服务器能否协商成功，记入《算法支持矩阵》。
        println!("[spike] 兼容模式：TODO 追加老式算法（diffie-hellman-group14-sha1 / ssh-rsa）");
    }

    println!("[spike] 连接 {}:{} ...", cli.host, cli.port);
    let t0 = Instant::now();
    let mut session = client::connect(
        Arc::new(config),
        (cli.host.as_str(), cli.port),
        SpikeHandler,
    )
    .await
    .context("SSH 握手失败（检查主机/端口/算法协商）")?;
    println!("[spike] 握手完成，耗时 {:?}", t0.elapsed());

    // ---- 认证 ----
    match cli.auth.as_str() {
        "password" => {
            let password = read_password()?;
            let result = session
                .authenticate_password(cli.user.as_str(), password)
                .await
                .context("密码认证请求失败")?;
            report_auth(result)?;
        }
        "key" => {
            let path = cli.key.clone().unwrap_or_else(|| {
                format!(
                    "{}/.ssh/id_ed25519",
                    std::env::var("HOME").unwrap_or_default()
                )
            });
            // TODO(P1.4): 加密私钥需要 passphrase 提示输入（PLAN 验证点：OpenSSH 新格式）。
            let key = load_secret_key(&path, None)
                .with_context(|| format!("加载私钥失败：{path}（验证 OpenSSH 新格式解析）"))?;
            let pk = PrivateKeyWithHashAlg::new(Arc::new(key), None);
            let result = session
                .authenticate_publickey(cli.user.as_str(), pk)
                .await
                .context("公钥认证请求失败")?;
            report_auth(result)?;
        }
        "keyboard-interactive" => {
            keyboard_interactive_auth(&mut session, cli.user.as_str()).await?;
        }
        other => bail!("未知认证方式：{other}（password | key | keyboard-interactive）"),
    }
    println!("[spike] 认证成功，累计耗时 {:?}", t0.elapsed());

    // ---- 子命令 ----
    match cli.cmd {
        Cmd::Check => {
            let mut channel = session.channel_open_session().await?;
            channel
                .request_pty(true, "xterm-256color", 80, 24, 0, 0, &[])
                .await?;
            channel.exec(true, "echo SPIKE_OK && uname -a").await?;
            let mut reader = channel.make_reader();
            let mut out = Vec::new();
            reader.read_to_end(&mut out).await?;
            let text = String::from_utf8_lossy(&out);
            println!("[spike] exec 输出：\n{text}");
            if text.contains("SPIKE_OK") {
                println!("[spike] ✅ Check 通过");
            } else {
                bail!("❌ Check 失败：未见 SPIKE_OK");
            }
        }
        Cmd::Bench { size_mb } => {
            let path = format!("/tmp/rustshell-spike-{}.bin", size_mb);
            {
                // 准备测试文件（已存在则跳过生成）
                let mut channel = session.channel_open_session().await?;
                channel
                    .exec(
                        true,
                        format!(
                            "[ -f {path} ] || dd if=/dev/zero of={path} bs=1m count={size_mb}; cat {path} | wc -c"
                        ),
                    )
                    .await?;
                let mut reader = channel.make_reader();
                let mut out = Vec::new();
                reader.read_to_end(&mut out).await?;
                println!(
                    "[spike] 测试文件就绪：{} 字节",
                    String::from_utf8_lossy(&out).trim()
                );
            }

            // 吞吐测量：cat 全文件，统计读取速率
            let mut channel = session.channel_open_session().await?;
            channel.exec(true, format!("cat {path}")).await?;
            let mut reader = channel.make_reader();
            let mut buf = vec![0u8; 64 * 1024];
            let mut total: u64 = 0;
            let start = Instant::now();
            loop {
                let n = reader.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                total += n as u64;
                if start.elapsed().as_secs_f64() > 120.0 {
                    println!("[spike] 达到 120s 上限，提前统计");
                    break;
                }
            }
            let secs = start.elapsed().as_secs_f64();
            println!(
                "[spike] 终端吞吐基线：{:.1} MB（{secs:.2}s）= {:.2} MB/s",
                total as f64 / 1e6,
                total as f64 / 1e6 / secs
            );

            // 清理
            let channel = session.channel_open_session().await?;
            channel.exec(true, format!("rm -f {path}")).await?;
        }
        Cmd::SftpBench { remote } => {
            // 准备测试文件（不存在则 dd 生成 100MB；read_to_end 等命令结束，避免与下载竞争）
            {
                let mut channel = session.channel_open_session().await?;
                channel
                    .exec(
                        true,
                        format!("[ -f {remote} ] || dd if=/dev/zero of={remote} bs=1m count=100"),
                    )
                    .await?;
                let mut reader = channel.make_reader();
                let mut out = Vec::new();
                reader.read_to_end(&mut out).await?;
                println!("[spike] SFTP 测试文件就绪：{remote}");
            }
            let channel = session.channel_open_session().await?;
            channel.request_subsystem(true, "sftp").await?;
            let sftp = russh_sftp::client::SftpSession::new(channel.into_stream())
                .await
                .context("SFTP 会话建立失败")?;
            let mut file = sftp
                .open(remote.as_str())
                .await
                .context("打开远端文件失败")?;
            let mut buf = vec![0u8; 256 * 1024];
            let mut total: u64 = 0;
            let start = Instant::now();
            loop {
                let n = file.read(&mut buf).await?;
                if n == 0 {
                    break;
                }
                total += n as u64;
            }
            let secs = start.elapsed().as_secs_f64();
            println!(
                "[spike] SFTP 下载速率：{:.1} MB（{secs:.2}s）= {:.2} MB/s（对照 scp 基线）",
                total as f64 / 1e6,
                total as f64 / 1e6 / secs
            );
        }
    }

    Ok(())
}

fn report_auth(result: AuthResult) -> Result<()> {
    match result {
        AuthResult::Success => Ok(()),
        AuthResult::Failure { partial_success, .. } => {
            bail!("认证未通过（partial_success={partial_success}）")
        }
    }
}

/// keyboard-interactive 认证循环：start → InfoRequest 逐 prompt 读输入 → respond，直到 Success/Failure。
async fn keyboard_interactive_auth(
    session: &mut client::Handle<SpikeHandler>,
    user: &str,
) -> Result<()> {
    let mut resp = session
        .authenticate_keyboard_interactive_start(user, Option::<String>::None)
        .await
        .context("keyboard-interactive 启动失败")?;
    loop {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::Failure { partial_success, .. } => {
                bail!("keyboard-interactive 认证失败（partial_success={partial_success}）")
            }
            KeyboardInteractiveAuthResponse::InfoRequest { instructions, prompts, .. } => {
                if !instructions.is_empty() {
                    eprintln!("[服务器] {instructions}");
                }
                let mut responses = Vec::with_capacity(prompts.len());
                for p in &prompts {
                    eprint!("{} ", p.prompt);
                    let mut s = String::new();
                    std::io::stdin().read_line(&mut s)?;
                    responses.push(s.trim_end_matches(['\n', '\r']).to_string());
                }
                resp = session
                    .authenticate_keyboard_interactive_respond(responses)
                    .await
                    .context("keyboard-interactive 应答失败")?;
            }
        }
    }
}

/// 从终端读取密码（stty 关闭回显，读完恢复；产品实现走系统钥匙串，PLAN §2.6）。
fn read_password() -> Result<String> {
    let _ = std::process::Command::new("stty")
        .arg("-echo")
        .stderr(std::process::Stdio::null())
        .status();
    eprint!("密码（直接回车用空密码测试失败路径）: ");
    let mut s = String::new();
    std::io::stdin().read_line(&mut s)?;
    let _ = std::process::Command::new("stty")
        .arg("echo")
        .stderr(std::process::Stdio::null())
        .status();
    eprintln!();
    Ok(s.trim_end_matches(['\n', '\r']).to_string())
}