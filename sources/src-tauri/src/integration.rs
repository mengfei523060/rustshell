//! OSC 7 目录跟随集成钩子（P2.6，PLAN §3.3 集成层 / §5 2.6）。
//!
//! 多数发行版默认 shell 不发 OSC 7。本模块生成 bash/zsh/fish 提示符钩子，
//! 通过 SFTP 数据连接安装到远端 rc 文件：
//! - bash：`~/.bashrc` 追加 `PROMPT_COMMAND` 钩子（标记块 `# >>> rustshell >>>` …
//!   `# <<< rustshell <<<`，幂等：已存在则整块替换，不重复追加）
//! - zsh：`~/.zshrc` 经 `add-zsh-hook precmd` 挂钩子（同标记块）
//! - fish：专用文件 `~/.config/fish/conf.d/rustshell.fish`（`--on-variable PWD`；
//!   整文件覆盖安装，卸载即删除文件）
//!
//! 纯函数（hook_block/apply_block/remove_block/detect）可单测；IO 层走
//! `SftpSession`（数据连接，与文件面板共享）。
//!
//! 解析层（P1.6 已落）：xterm `registerOscHandler(7)` → terminals.setCwd；
//! 跟随层（P2.5 已落）：files.followCwd。本模块补齐「远端发」的一环。

use russh_sftp::client::SftpSession;
use serde::Serialize;

use crate::ssh::client::SshError;
use crate::sftp::ops::sftp_err;

/// 标记块起始行（幂等安装/卸载的锚点；PLAN §3.3）。
pub const MARK_BEGIN: &str = "# >>> rustshell >>>";
/// 标记块结束行。
pub const MARK_END: &str = "# <<< rustshell <<<";

/// 远端 shell 种类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
}

impl ShellKind {
    /// 解析前端传入的 shell 参数（大小写不敏感；"auto"/None → 探测）。
    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "bash" => Some(Self::Bash),
            "zsh" => Some(Self::Zsh),
            "fish" => Some(Self::Fish),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
        }
    }

    /// 探测优先级：zshrc → bashrc → fish 目录 → 默认 bash。
    pub fn detect(zshrc: bool, bashrc: bool, fish_dir: bool) -> Self {
        if zshrc {
            Self::Zsh
        } else if bashrc {
            Self::Bash
        } else if fish_dir {
            Self::Fish
        } else {
            Self::Bash
        }
    }
}

/// 安装状态（前端展示：已装 shell/路径，或未装 + 探测结果）。
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntegrationInfo {
    /// 当前 rc 文件里是否已有标记块
    pub installed: bool,
    /// 实际（探测或指定）shell
    pub shell: String,
    /// rc 文件路径
    pub path: String,
}

/// rc/集成文件路径（home 为 ops::cwd 结果；"/" 归一为 "/.bashrc" 而非 "//"）。
pub fn rc_path(shell: ShellKind, home: &str) -> String {
    let base = home.trim_end_matches('/');
    match shell {
        ShellKind::Bash => format!("{base}/.bashrc"),
        ShellKind::Zsh => format!("{base}/.zshrc"),
        ShellKind::Fish => format!("{base}/.config/fish/conf.d/rustshell.fish"),
    }
}

/// OSC 7 printf 片段（ESC ] 7 ; file://host/path ESC \；ST 结尾，xterm 可解析）。
const OSC7_PRINTF: &str = r#"printf '\033]7;file://%s%s\033\\' "$(hostname 2>/dev/null || echo localhost)" "$PWD""#;

/// 生成标记块（含首尾标记行；末尾无换行，由 apply_block 补）。
pub fn hook_block(shell: ShellKind) -> String {
    let body = match shell {
        ShellKind::Bash => format!(
            r##"{MARK_BEGIN}
# rustshell 目录跟随（OSC 7）：cd → 文件面板跳转。幂等块，可经 rustshell 卸载。
__rustshell_osc7() {{
  {OSC7_PRINTF}
}}
case ";${{PROMPT_COMMAND-}};" in
  *__rustshell_osc7*) ;;
  *) PROMPT_COMMAND="__rustshell_osc7${{PROMPT_COMMAND:+;$PROMPT_COMMAND}}" ;;
esac
{MARK_END}"##
        ),
        ShellKind::Zsh => format!(
            r##"{MARK_BEGIN}
# rustshell 目录跟随（OSC 7）：cd → 文件面板跳转。幂等块，可经 rustshell 卸载。
__rustshell_osc7() {{
  {OSC7_PRINTF}
}}
autoload -Uz add-zsh-hook
add-zsh-hook precmd __rustshell_osc7
{MARK_END}"##
        ),
        ShellKind::Fish => format!(
            r##"{MARK_BEGIN}
# rustshell 目录跟随（OSC 7）：cd → 文件面板跳转。幂等块，可经 rustshell 卸载。
function __rustshell_osc7 --on-variable PWD
  printf '\033]7;file://%s%s\033\\' (hostname 2>/dev/null; or echo localhost) $PWD
end
{MARK_END}"##
        ),
    };
    body
}

/// 幂等安装：已有标记块 → 整块替换；无 → 末尾追加。返回 (新内容, 是否变化)。
pub fn apply_block(content: &str, block: &str) -> (String, bool) {
    if let (Some(start), Some(end)) = (content.find(MARK_BEGIN), content.find(MARK_END)) {
        if end > start {
            // 整块替换：保留块前内容 + 新块 + 块后内容（跳过结束标记行）
            let after = content[end + MARK_END.len()..]
                .find('\n')
                .map(|i| end + MARK_END.len() + i + 1)
                .unwrap_or(content.len());
            let mut out = String::with_capacity(content.len() + block.len());
            out.push_str(&content[..start]);
            out.push_str(block);
            out.push('\n');
            out.push_str(&content[after..]);
            let changed = out != content;
            return (out, changed);
        }
    }
    // 追加：块前确保有换行；块后确保文件以换行结尾（块自带换行则不重复）
    let mut out = content.to_string();
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(block);
    if !out.ends_with('\n') {
        out.push('\n');
    }
    (out, true)
}

/// 卸载：移除标记块（含首尾行）并收敛多余空行。返回 (新内容, 是否变化)。
pub fn remove_block(content: &str) -> (String, bool) {
    if let (Some(start), Some(end)) = (content.find(MARK_BEGIN), content.find(MARK_END)) {
        if end > start {
            let after = content[end + MARK_END.len()..]
                .find('\n')
                .map(|i| end + MARK_END.len() + i + 1)
                .unwrap_or(content.len());
            let mut out = String::with_capacity(content.len());
            out.push_str(&content[..start]);
            out.push_str(&content[after..]);
            // 块移除后可能留下连续空行：收敛到最多一个
            while out.contains("\n\n\n") {
                out = out.replace("\n\n\n", "\n\n");
            }
            return (out, true);
        }
    }
    (content.to_string(), false)
}

/// 远端文件是否存在（stat 失败即视为不存在——启发式足够，不区分错误种类）。
async fn exists(sftp: &SftpSession, path: &str) -> bool {
    crate::sftp::ops::stat(sftp, path).await.is_ok()
}

/// 读远端小文件全文（rc 文件级别；不存在 → None）。
pub async fn read_remote(sftp: &SftpSession, path: &str) -> Result<Option<String>, SshError> {
    if !exists(sftp, path).await {
        return Ok(None);
    }
    use tokio::io::AsyncReadExt;
    let mut f = sftp.open(path).await.map_err(sftp_err)?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).await.map_err(sftp_err)?;
    Ok(Some(String::from_utf8_lossy(&buf).into_owned()))
}

/// 写远端小文件全文（create 覆盖；父目录须已存在——fish 需先建 conf.d）。
pub async fn write_remote(sftp: &SftpSession, path: &str, content: &str) -> Result<(), SshError> {
    use tokio::io::AsyncWriteExt;
    let mut f = sftp.create(path).await.map_err(sftp_err)?;
    f.write_all(content.as_bytes()).await.map_err(sftp_err)?;
    f.flush().await.map_err(sftp_err)?;
    Ok(())
}

/// 探测 shell 种类 + home 路径。
pub async fn detect(sftp: &SftpSession) -> Result<(ShellKind, String), SshError> {
    let home = crate::sftp::ops::cwd(sftp).await?;
    let shell = ShellKind::detect(
        exists(sftp, &rc_path(ShellKind::Zsh, &home)).await,
        exists(sftp, &rc_path(ShellKind::Bash, &home)).await,
        exists(sftp, &format!("{}/.config/fish", home.trim_end_matches('/'))).await,
    );
    Ok((shell, home))
}

/// 安装（幂等）。`shell=None` → 自动探测。返回安装后状态。
pub async fn install(
    sftp: &SftpSession,
    shell: Option<ShellKind>,
) -> Result<IntegrationInfo, SshError> {
    let (detected, home) = detect(sftp).await?;
    let shell = shell.unwrap_or(detected);
    let path = rc_path(shell, &home);
    let block = hook_block(shell);
    if shell == ShellKind::Fish {
        // 专用文件：整文件覆盖（父目录可能不存在，逐级创建）
        ensure_parent(sftp, &path).await?;
        write_remote(sftp, &path, &format!("{block}\n")).await?;
    } else {
        let current = read_remote(sftp, &path).await?.unwrap_or_default();
        let (new, _changed) = apply_block(&current, &block);
        write_remote(sftp, &path, &new).await?;
    }
    Ok(IntegrationInfo {
        installed: true,
        shell: shell.as_str().to_string(),
        path,
    })
}

/// 卸载。bash/zsh：移除标记块；fish：删除专用文件。返回卸载后状态。
pub async fn uninstall(
    sftp: &SftpSession,
    shell: Option<ShellKind>,
) -> Result<IntegrationInfo, SshError> {
    let (detected, home) = detect(sftp).await?;
    let shell = shell.unwrap_or(detected);
    let path = rc_path(shell, &home);
    if shell == ShellKind::Fish {
        if exists(sftp, &path).await {
            crate::sftp::ops::remove(sftp, &path, false).await?;
        }
    } else {
        let current = read_remote(sftp, &path).await?.unwrap_or_default();
        let (new, changed) = remove_block(&current);
        if changed {
            write_remote(sftp, &path, &new).await?;
        }
    }
    Ok(IntegrationInfo {
        installed: false,
        shell: shell.as_str().to_string(),
        path,
    })
}

/// 查询状态：探测 shell + 检查标记块是否存在（不改动远端）。
pub async fn status(sftp: &SftpSession) -> Result<IntegrationInfo, SshError> {
    let (shell, home) = detect(sftp).await?;
    let path = rc_path(shell, &home);
    let installed = if shell == ShellKind::Fish {
        exists(sftp, &path).await
    } else {
        read_remote(sftp, &path)
            .await?
            .map(|c| c.contains(MARK_BEGIN))
            .unwrap_or(false)
    };
    Ok(IntegrationInfo {
        installed,
        shell: shell.as_str().to_string(),
        path,
    })
}

/// 确保远端父目录存在（逐级 mkdir；已存在跳过）。fish conf.d 用。
async fn ensure_parent(sftp: &SftpSession, path: &str) -> Result<(), SshError> {
    let parent = match path.rfind('/') {
        Some(0) | None => return Ok(()),
        Some(i) => &path[..i],
    };
    if parent.is_empty() || parent == "/" {
        return Ok(());
    }
    // 逐级创建（"/a/b/c" → /a → /a/b → /a/b/c 的父）
    let mut acc = String::new();
    for seg in parent.split('/').filter(|s| !s.is_empty()) {
        acc.push('/');
        acc.push_str(seg);
        if !exists(sftp, &acc).await {
            crate::sftp::ops::mkdir(sftp, &acc).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_blocks_contain_markers_and_osc7() {
        for shell in [ShellKind::Bash, ShellKind::Zsh, ShellKind::Fish] {
            let b = hook_block(shell);
            assert!(b.starts_with(MARK_BEGIN), "{shell:?} 块缺起始标记");
            assert!(b.ends_with(MARK_END), "{shell:?} 块缺结束标记");
            assert!(b.contains(r#"\033]7;file://%s%s\033\\"#), "{shell:?} 缺 OSC 7 printf");
        }
        // shell 特异性
        assert!(hook_block(ShellKind::Bash).contains("PROMPT_COMMAND"));
        assert!(hook_block(ShellKind::Zsh).contains("add-zsh-hook precmd"));
        assert!(hook_block(ShellKind::Fish).contains("--on-variable PWD"));
    }

    #[test]
    fn apply_block_appends_when_absent() {
        let (out, changed) = apply_block("export A=1\n", "BLOCK\n");
        assert!(changed);
        assert_eq!(out, "export A=1\nBLOCK\n");
        // 无换行结尾补齐
        let (out2, _) = apply_block("export A=1", "BLOCK\n");
        assert_eq!(out2, "export A=1\nBLOCK\n");
        // 空文件
        let (out3, changed3) = apply_block("", "BLOCK\n");
        assert!(changed3);
        assert_eq!(out3, "BLOCK\n");
    }

    #[test]
    fn apply_block_replaces_idempotently() {
        let block = hook_block(ShellKind::Bash);
        let first = "export A=1\n";
        let (once, _) = apply_block(first, &block);
        assert!(once.contains(MARK_BEGIN) && once.contains("__rustshell_osc7"));
        // 二次安装：整块替换，不重复追加
        let (twice, changed) = apply_block(&once, &block);
        assert!(!changed, "幂等：二次安装内容不应变化");
        assert_eq!(twice.matches(MARK_BEGIN).count(), 1);
        // 函数定义 + case 模式 + PROMPT_COMMAND 赋值 = 3 处
        assert_eq!(twice.matches("__rustshell_osc7").count(), 3);
        // 块前后内容保留
        assert!(twice.starts_with("export A=1\n"));
    }

    #[test]
    fn remove_block_roundtrip() {
        let block = hook_block(ShellKind::Zsh);
        let (installed, _) = apply_block("export A=1\n", &block);
        let (removed, changed) = remove_block(&installed);
        assert!(changed);
        assert!(!removed.contains(MARK_BEGIN) && !removed.contains(MARK_END));
        assert!(!removed.contains("__rustshell_osc7"));
        assert_eq!(removed, "export A=1\n");
        // 再卸一次：无变化
        let (again, changed2) = remove_block(&removed);
        assert!(!changed2);
        assert_eq!(again, removed);
    }

    #[test]
    fn remove_block_keeps_surroundings() {
        let block = hook_block(ShellKind::Bash);
        let content = format!("head line\n{block}\ntail line\n");
        let (out, changed) = remove_block(&content);
        assert!(changed);
        assert_eq!(out, "head line\ntail line\n");
    }

    #[test]
    fn shell_parse_and_detect() {
        assert_eq!(ShellKind::parse("Bash"), Some(ShellKind::Bash));
        assert_eq!(ShellKind::parse("zsh"), Some(ShellKind::Zsh));
        assert_eq!(ShellKind::parse("fish"), Some(ShellKind::Fish));
        assert_eq!(ShellKind::parse("csh"), None);
        assert_eq!(ShellKind::detect(true, true, false), ShellKind::Zsh);
        assert_eq!(ShellKind::detect(false, true, true), ShellKind::Bash);
        assert_eq!(ShellKind::detect(false, false, true), ShellKind::Fish);
        assert_eq!(ShellKind::detect(false, false, false), ShellKind::Bash);
    }

    #[test]
    fn rc_paths() {
        assert_eq!(rc_path(ShellKind::Bash, "/home/u"), "/home/u/.bashrc");
        assert_eq!(rc_path(ShellKind::Zsh, "/home/u"), "/home/u/.zshrc");
        assert_eq!(
            rc_path(ShellKind::Fish, "/home/u"),
            "/home/u/.config/fish/conf.d/rustshell.fish"
        );
        // 根 home（canonicalize "/" 带尾斜杠的防御）
        assert_eq!(rc_path(ShellKind::Bash, "/"), "/.bashrc");
    }
}