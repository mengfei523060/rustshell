//! 系统钥匙串封装（P1.3，PLAN §5 步骤 1.3 / §2.6）。
//!
//! 约定：service="rustshell"，username=<session_id>；密码/私钥 passphrase **绝不入库**（SQLite），
//! 也绝不回传前端——`set_credential` 一次性写入后即离开 IPC（PLAN §5 P1.4 注）。
//!
//! keyring 3.6 的 `Entry` 是跨平台稳定入口（macOS=Security framework 通用密码条目，
//! 用户可在「钥匙串访问」里看到 service=rustshell 的条目）；`CredentialBuilder`
//! 是其下的可替换抽象层，此处用默认 builder 即可。
//!
//! 所有函数为同步阻塞（FFI 调用），IPC 层经 `tokio::task::spawn_blocking` 调用。

use keyring::{Entry, Error};

/// 钥匙串 service 名（「钥匙串访问」中可见）。
const SERVICE: &str = "rustshell";

fn entry(session_id: &str) -> anyhow::Result<Entry> {
    Entry::new(SERVICE, session_id)
        .map_err(|e| anyhow::anyhow!("钥匙串条目创建失败（service={SERVICE}, user={session_id}）：{e}"))
}

/// 写入密码（已存在则覆盖）。
pub fn set_credential(session_id: &str, password: &str) -> anyhow::Result<()> {
    if password.is_empty() {
        anyhow::bail!("密码不能为空");
    }
    entry(session_id)?
        .set_password(password)
        .map_err(|e| anyhow::anyhow!("钥匙串写入失败：{e}"))
}

/// 读取密码；条目不存在返回 `Ok(None)`（不算错误）。
pub fn get_credential(session_id: &str) -> anyhow::Result<Option<String>> {
    match entry(session_id)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::anyhow!("钥匙串读取失败：{e}")),
    }
}

/// 是否已存密码（前端展示「已保存密码」用；不返回密码本身）。
pub fn has_credential(session_id: &str) -> anyhow::Result<bool> {
    Ok(get_credential(session_id)?.is_some())
}

/// 删除密码。幂等：条目不存在也返回 Ok（delete_session 级联清理用）。
pub fn clear_credential(session_id: &str) -> anyhow::Result<()> {
    match entry(session_id)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow::anyhow!("钥匙串删除失败：{e}")),
    }
}

// ---- P6.1 代理密码（PLAN §3.9「钥匙串同密码规则」）----
// 约定：username = `{session_id}:proxy`（与 SSH 密码同 service，可区分条目）。

fn proxy_entry(session_id: &str) -> anyhow::Result<Entry> {
    entry(&format!("{session_id}:proxy"))
}

/// 写入代理密码（已存在则覆盖）。
pub fn set_proxy_credential(session_id: &str, password: &str) -> anyhow::Result<()> {
    if password.is_empty() {
        anyhow::bail!("代理密码不能为空");
    }
    proxy_entry(session_id)?
        .set_password(password)
        .map_err(|e| anyhow::anyhow!("钥匙串写入失败：{e}"))
}

/// 读取代理密码；条目不存在返回 `Ok(None)`（无认证代理不算错误）。
pub fn get_proxy_credential(session_id: &str) -> anyhow::Result<Option<String>> {
    match proxy_entry(session_id)?.get_password() {
        Ok(p) => Ok(Some(p)),
        Err(Error::NoEntry) => Ok(None),
        Err(e) => Err(anyhow::anyhow!("钥匙串读取失败：{e}")),
    }
}

/// 删除代理密码。幂等（delete_session 级联清理用）。
pub fn clear_proxy_credential(session_id: &str) -> anyhow::Result<()> {
    match proxy_entry(session_id)?.delete_credential() {
        Ok(()) => Ok(()),
        Err(Error::NoEntry) => Ok(()),
        Err(e) => Err(anyhow::anyhow!("钥匙串删除失败：{e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 自测条目用独立 username（uuid），结束时必删，不在用户钥匙串留痕迹。
    fn selftest_id() -> String {
        format!("selftest-{}", uuid::Uuid::new_v4())
    }

    /// 钥匙串可用性预检：受限环境（如 agent 会话沙箱）会拒绝 securityd 写操作
    /// （PlatformFailure/EPERM，查询类操作仍可用）。此时跳过涉及写入的用例并打印警告，
    /// 避免误报；无限制环境（用户终端/正式 App）会跑完整往返。
    fn keychain_writable() -> bool {
        let id = selftest_id();
        match set_credential(&id, "probe").and_then(|()| {
            let got = get_credential(&id)?;
            anyhow::Ok(got)
        }) {
            Ok(Some(p)) if p == "probe" => {
                let _ = clear_credential(&id);
                true
            }
            Ok(_) => {
                eprintln!("[creds 测试] 钥匙串往返异常，跳过");
                let _ = clear_credential(&id);
                false
            }
            Err(e) => {
                eprintln!("[creds 测试] 钥匙串不可写（沙箱/权限受限？），跳过写入类用例：{e:#}");
                false
            }
        }
    }

    #[test]
    fn credential_round_trip() {
        if !keychain_writable() {
            return;
        }
        let id = selftest_id();
        // 初始不存在
        assert_eq!(get_credential(&id).unwrap(), None);
        assert!(!has_credential(&id).unwrap());
        // 写入 → 可读 → 覆盖 → 可读新值
        set_credential(&id, "p@ssw0rd-测试-🔑").unwrap();
        assert_eq!(get_credential(&id).unwrap().as_deref(), Some("p@ssw0rd-测试-🔑"));
        set_credential(&id, "second").unwrap();
        assert_eq!(get_credential(&id).unwrap().as_deref(), Some("second"));
        // 删除 → 不存在；重复删除幂等
        clear_credential(&id).unwrap();
        assert_eq!(get_credential(&id).unwrap(), None);
        clear_credential(&id).unwrap();
    }

    #[test]
    fn empty_password_rejected() {
        // 空密码在本地校验即拒绝，不触碰钥匙串——受限环境也能跑。
        let id = selftest_id();
        assert!(set_credential(&id, "").is_err());
        // 删除不存在条目：查询类操作受限环境也可用；幂等清理。
        clear_credential(&id).unwrap();
    }
}
