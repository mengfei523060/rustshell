//! DAO 层（P1.1）：sessions / groups / settings 的同步 CRUD。
//!
//! 分层约定：本模块只写 `fn xxx(conn: &Connection) -> Result<T>` 形式的同步函数，
//! 便于直接对内存库做单元测试；异步入口由 db.rs 的 `Db::with`（spawn_blocking）
//! 在 mod.rs 中包一层薄方法提供。
//!
//! 约定：
//! - id 用 UUID v4 字符串；时间戳用 chrono UTC 毫秒（与 PLAN §2.6 一致）。
//! - auth_type 在库中存 snake_case 字符串，与 IPC JSON 值一致。
//! - 密码绝不入库（keyring 负责，P1.2/P1.3 接入）。

use anyhow::Result;
use rusqlite::{params, Connection};

/// 认证方式（PLAN §2.6；值与前端 IPC JSON 完全一致）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthType {
    Password,
    Key,
    KeyboardInteractive,
    /// SSH agent 认证（ssh-agent / gpg-agent）：私钥在 agent 内，客户端只做签名
    Agent,
}

impl AuthType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthType::Password => "password",
            AuthType::Key => "key",
            AuthType::KeyboardInteractive => "keyboard_interactive",
            AuthType::Agent => "agent",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "password" => Ok(AuthType::Password),
            "key" => Ok(AuthType::Key),
            "keyboard_interactive" => Ok(AuthType::KeyboardInteractive),
            "agent" => Ok(AuthType::Agent),
            other => anyhow::bail!("未知 auth_type：{other}"),
        }
    }
}

/// 会话行（面向 IPC 的完整视图，camelCase）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    pub id: String,
    pub name: String,
    pub group_id: Option<String>,
    pub host: String,
    pub port: i64,
    pub user_name: String,
    pub auth_type: AuthType,
    pub key_path: Option<String>,
    pub proxy_json: Option<String>,
    /// 兼容模式（PLAN §299）：true = KEX 追加 SHA1/CBC/DSA 等遗留算法（老服务器）
    pub insecure_compat: bool,
    /// v4：agent 认证 socket 路径（ssh-agent / gpg-agent）
    pub agent_socket: Option<String>,
    /// v4：选定密钥 SHA256 指纹（None = agent 首把）
    pub agent_fingerprint: Option<String>,
    pub sort_order: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

/// 会话创建/更新输入（port 缺省 22；sort_order 由服务端决定）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInput {
    pub name: String,
    pub group_id: Option<String>,
    pub host: String,
    pub port: Option<i64>,
    pub user_name: String,
    pub auth_type: AuthType,
    pub key_path: Option<String>,
    pub proxy_json: Option<String>,
    /// 兼容模式开关（v3 迁移列；老会话默认 false）
    pub insecure_compat: bool,
    /// v4：agent socket 路径（auth_type=agent 时必填）
    pub agent_socket: Option<String>,
    /// v4：选定密钥 SHA256 指纹（None = agent 首把）
    pub agent_fingerprint: Option<String>,
}

/// 分组行。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Group {
    pub id: String,
    pub name: String,
    pub sort_order: i64,
}

const SESSION_COLS: &str =
    "id, name, group_id, host, port, user_name, auth_type, key_path, proxy_json, insecure_compat, agent_socket, agent_fingerprint, sort_order, created_at, updated_at";

fn now_millis() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn row_to_session(row: &rusqlite::Row) -> Result<Session> {
    Ok(Session {
        id: row.get("id")?,
        name: row.get("name")?,
        group_id: row.get("group_id")?,
        host: row.get("host")?,
        port: row.get("port")?,
        user_name: row.get("user_name")?,
        auth_type: AuthType::parse(&row.get::<_, String>("auth_type")?)?,
        key_path: row.get("key_path")?,
        proxy_json: row.get("proxy_json")?,
        insecure_compat: row.get("insecure_compat")?,
        agent_socket: row.get("agent_socket")?,
        agent_fingerprint: row.get("agent_fingerprint")?,
        sort_order: row.get("sort_order")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

// ---- sessions ----

pub fn list_sessions(conn: &Connection) -> Result<Vec<Session>> {
    let sql = format!(
        "SELECT {SESSION_COLS} FROM sessions ORDER BY sort_order ASC, created_at ASC"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query([])?;
    let mut out = Vec::new();
    while let Some(row) = rows.next()? {
        out.push(row_to_session(row)?);
    }
    Ok(out)
}

pub fn get_session(conn: &Connection, id: &str) -> Result<Option<Session>> {
    let sql = format!("SELECT {SESSION_COLS} FROM sessions WHERE id = ?1");
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(row) => Ok(Some(row_to_session(row)?)),
        None => Ok(None),
    }
}

pub fn create_session(conn: &Connection, input: &SessionInput) -> Result<Session> {
    let id = uuid::Uuid::new_v4().to_string();
    let now = now_millis();
    let port = input.port.unwrap_or(22);
    let max_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) FROM sessions",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO sessions (id, name, group_id, host, port, user_name, auth_type, key_path, proxy_json, insecure_compat, agent_socket, agent_fingerprint, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?14)",
        params![
            id,
            input.name,
            input.group_id,
            input.host,
            port,
            input.user_name,
            input.auth_type.as_str(),
            input.key_path,
            input.proxy_json,
            input.insecure_compat,
            input.agent_socket,
            input.agent_fingerprint,
            max_order + 1,
            now
        ],
    )?;
    Ok(Session {
        id,
        name: input.name.clone(),
        group_id: input.group_id.clone(),
        host: input.host.clone(),
        port,
        user_name: input.user_name.clone(),
        auth_type: input.auth_type,
        key_path: input.key_path.clone(),
        proxy_json: input.proxy_json.clone(),
        insecure_compat: input.insecure_compat,
        agent_socket: input.agent_socket.clone(),
        agent_fingerprint: input.agent_fingerprint.clone(),
        sort_order: max_order + 1,
        created_at: now,
        updated_at: now,
    })
}

pub fn update_session(conn: &Connection, id: &str, input: &SessionInput) -> Result<()> {
    let changed = conn.execute(
        "UPDATE sessions SET name=?2, group_id=?3, host=?4, port=COALESCE(?5, port), user_name=?6,
                auth_type=?7, key_path=?8, proxy_json=?9, insecure_compat=?10,
                agent_socket=?11, agent_fingerprint=?12, updated_at=?13
         WHERE id=?1",
        params![
            id,
            input.name,
            input.group_id,
            input.host,
            input.port,
            input.user_name,
            input.auth_type.as_str(),
            input.key_path,
            input.proxy_json,
            input.insecure_compat,
            input.agent_socket,
            input.agent_fingerprint,
            now_millis()
        ],
    )?;
    if changed == 0 {
        anyhow::bail!("会话不存在：{id}");
    }
    Ok(())
}

pub fn delete_session(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM sessions WHERE id = ?1", params![id])?;
    Ok(())
}

/// 拖拽排序：按给定 id 顺序重写 sort_order（0..n）。
pub fn reorder_sessions(conn: &Connection, ids: &[String]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE sessions SET sort_order = ?1 WHERE id = ?2",
            params![i as i64, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

// ---- groups ----

pub fn list_groups(conn: &Connection) -> Result<Vec<Group>> {
    let mut stmt = conn.prepare("SELECT id, name, sort_order FROM groups ORDER BY sort_order ASC, name ASC")?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Group {
                id: r.get("id")?,
                name: r.get("name")?,
                sort_order: r.get("sort_order")?,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

pub fn create_group(conn: &Connection, name: &str) -> Result<Group> {
    let id = uuid::Uuid::new_v4().to_string();
    let max_order: i64 = conn.query_row(
        "SELECT COALESCE(MAX(sort_order), -1) FROM groups",
        [],
        |r| r.get(0),
    )?;
    conn.execute(
        "INSERT INTO groups (id, name, sort_order) VALUES (?1, ?2, ?3)",
        params![id, name, max_order + 1],
    )?;
    Ok(Group {
        id,
        name: name.to_string(),
        sort_order: max_order + 1,
    })
}

pub fn get_group(conn: &Connection, id: &str) -> Result<Option<Group>> {
    let mut stmt = conn.prepare("SELECT id, name, sort_order FROM groups WHERE id = ?1")?;
    let mut rows = stmt.query(params![id])?;
    match rows.next()? {
        Some(row) => Ok(Some(Group {
            id: row.get("id")?,
            name: row.get("name")?,
            sort_order: row.get("sort_order")?,
        })),
        None => Ok(None),
    }
}

pub fn rename_group(conn: &Connection, id: &str, name: &str) -> Result<()> {
    let changed = conn.execute("UPDATE groups SET name = ?2 WHERE id = ?1", params![id, name])?;
    if changed == 0 {
        anyhow::bail!("分组不存在：{id}");
    }
    Ok(())
}

/// 删除分组：其下会话的 group_id 置 NULL（会话保留）。
pub fn delete_group(conn: &Connection, id: &str) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("UPDATE sessions SET group_id = NULL WHERE group_id = ?1", params![id])?;
    tx.execute("DELETE FROM groups WHERE id = ?1", params![id])?;
    tx.commit()?;
    Ok(())
}

pub fn reorder_groups(conn: &Connection, ids: &[String]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE groups SET sort_order = ?1 WHERE id = ?2",
            params![i as i64, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

// ---- settings ----

// P1.6 设置面板接入前暂无调用方（Db::get_setting/set_setting 转发）。
#[allow(dead_code)]
pub fn get_setting(conn: &Connection, k: &str) -> Result<Option<String>> {
    let v: Option<String> =
        conn.query_row("SELECT v FROM settings WHERE k = ?1", params![k], |r| r.get(0))
            .ok();
    Ok(v)
}

#[allow(dead_code)]
pub fn set_setting(conn: &Connection, k: &str, v: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO settings (k, v) VALUES (?1, ?2) ON CONFLICT(k) DO UPDATE SET v = excluded.v",
        params![k, v],
    )?;
    Ok(())
}

/// P6.3 设置中心：全量键值（启动加载设置用）。
pub fn list_settings(conn: &Connection) -> Result<Vec<(String, String)>> {
    let mut stmt = conn.prepare("SELECT k, v FROM settings ORDER BY k")?;
    let rows = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(rows)
}

// ---- P4 命令系统（v2 迁移：templates / quick_cmds / history，PLAN §2.6/§3.8）----

/// 命令模板行：body 含 `{占位符}`，params_json 定义占位符列表（名称/默认值/是否必填）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Template {
    pub id: String,
    pub name: String,
    pub body: String,
    pub params_json: Option<String>,
}

/// 模板创建/更新输入（id 为 None 时新建）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateInput {
    pub id: Option<String>,
    pub name: String,
    pub body: String,
    pub params_json: Option<String>,
}

/// 快捷命令行。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCmd {
    pub id: String,
    pub title: String,
    pub body: String,
    pub sort_order: i64,
}

/// 快捷命令创建/更新输入（id 为 None 时新建；新建排末尾）。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickCmdInput {
    pub id: Option<String>,
    pub title: String,
    pub body: String,
}

/// 历史命令行。
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: i64,
    pub session_id: Option<String>,
    pub cmd: String,
    pub ts: i64,
}

fn row_to_history(row: &rusqlite::Row) -> rusqlite::Result<HistoryItem> {
    Ok(HistoryItem {
        id: row.get("id")?,
        session_id: row.get("session_id")?,
        cmd: row.get("cmd")?,
        ts: row.get("ts")?,
    })
}

// ---- templates ----

pub fn list_templates(conn: &Connection) -> Result<Vec<Template>> {
    let mut stmt =
        conn.prepare("SELECT id, name, body, params_json FROM templates ORDER BY name")?;
    let rows = stmt
        .query_map([], |r| {
            Ok(Template {
                id: r.get("id")?,
                name: r.get("name")?,
                body: r.get("body")?,
                params_json: r.get("params_json")?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// upsert：id 存在则更新，否则新建。返回落库后的行。
pub fn save_template(conn: &Connection, input: &TemplateInput) -> Result<Template> {
    let name = input.name.trim();
    anyhow::ensure!(!name.is_empty(), "模板名称不能为空");
    let id = input
        .id
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    conn.execute(
        "INSERT INTO templates (id, name, body, params_json) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(id) DO UPDATE SET name = excluded.name, body = excluded.body, params_json = excluded.params_json",
        params![id, name, input.body, input.params_json],
    )?;
    Ok(Template {
        id,
        name: name.to_string(),
        body: input.body.clone(),
        params_json: input.params_json.clone(),
    })
}

pub fn delete_template(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM templates WHERE id = ?1", params![id])?;
    Ok(())
}

// ---- quick_cmds ----

pub fn list_quick(conn: &Connection) -> Result<Vec<QuickCmd>> {
    let mut stmt = conn.prepare(
        "SELECT id, title, body, sort_order FROM quick_cmds ORDER BY sort_order, title",
    )?;
    let rows = stmt
        .query_map([], |r| {
            Ok(QuickCmd {
                id: r.get("id")?,
                title: r.get("title")?,
                body: r.get("body")?,
                sort_order: r.get("sort_order")?,
            })
        })?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(rows)
}

/// upsert：id 存在则更新（保留 sort_order），否则新建（排末尾）。
pub fn save_quick(conn: &Connection, input: &QuickCmdInput) -> Result<QuickCmd> {
    let title = input.title.trim();
    anyhow::ensure!(!title.is_empty(), "快捷命令标题不能为空");
    match &input.id {
        Some(id) if !id.trim().is_empty() => {
            conn.execute(
                "UPDATE quick_cmds SET title = ?1, body = ?2 WHERE id = ?3",
                params![title, input.body, id],
            )?;
            let order: i64 = conn.query_row(
                "SELECT sort_order FROM quick_cmds WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )?;
            Ok(QuickCmd {
                id: id.clone(),
                title: title.to_string(),
                body: input.body.clone(),
                sort_order: order,
            })
        }
        _ => {
            let id = uuid::Uuid::new_v4().to_string();
            let max_order: i64 = conn.query_row(
                "SELECT COALESCE(MAX(sort_order), -1) FROM quick_cmds",
                [],
                |r| r.get(0),
            )?;
            conn.execute(
                "INSERT INTO quick_cmds (id, title, body, sort_order) VALUES (?1, ?2, ?3, ?4)",
                params![id, title, input.body, max_order + 1],
            )?;
            Ok(QuickCmd {
                id,
                title: title.to_string(),
                body: input.body.clone(),
                sort_order: max_order + 1,
            })
        }
    }
}

pub fn delete_quick(conn: &Connection, id: &str) -> Result<()> {
    conn.execute("DELETE FROM quick_cmds WHERE id = ?1", params![id])?;
    Ok(())
}

#[allow(dead_code)] // P4.5 快捷命令拖拽排序将用
pub fn reorder_quick(conn: &Connection, ids: &[String]) -> Result<()> {
    let tx = conn.unchecked_transaction()?;
    for (i, id) in ids.iter().enumerate() {
        tx.execute(
            "UPDATE quick_cmds SET sort_order = ?1 WHERE id = ?2",
            params![i as i64, id],
        )?;
    }
    tx.commit()?;
    Ok(())
}

// ---- history ----

/// 全局容量上限：超出后删除最旧条目（防无限增长）。
const HISTORY_CAP: i64 = 10_000;

/// 入库一条历史命令。空命令忽略；与该会话（或全局）最近一条相同则去重不插。
pub fn add_history(conn: &Connection, session_id: Option<&str>, cmd: &str) -> Result<()> {
    let cmd = cmd.trim();
    if cmd.is_empty() {
        return Ok(());
    }
    // 去重：同作用域最近一条完全相同 → 跳过（`IS ?1` 兼容 NULL）
    let last: Option<String> = conn
        .query_row(
            "SELECT cmd FROM history WHERE session_id IS ?1 ORDER BY ts DESC, id DESC LIMIT 1",
            params![session_id],
            |r| r.get(0),
        )
        .ok();
    if last.as_deref() == Some(cmd) {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO history (session_id, cmd, ts) VALUES (?1, ?2, ?3)",
        params![session_id, cmd, now_millis()],
    )?;
    // 容量 safeguard
    let count: i64 = conn.query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))?;
    if count > HISTORY_CAP {
        conn.execute(
            "DELETE FROM history WHERE id NOT IN (SELECT id FROM history ORDER BY id DESC LIMIT ?1)",
            params![HISTORY_CAP],
        )?;
    }
    Ok(())
}

/// 查询历史。session_id 为 Some 时返回「该会话 + 全局（session_id IS NULL）」，
/// 否则全部；按时间倒序，limit clamp 1..=500。
pub fn list_history(conn: &Connection, session_id: Option<&str>, limit: i64) -> Result<Vec<HistoryItem>> {
    let limit = limit.clamp(1, 500);
    let mut out = Vec::new();
    match session_id {
        Some(sid) => {
            let mut stmt = conn.prepare(
                "SELECT id, session_id, cmd, ts FROM history
                 WHERE session_id = ?1 OR session_id IS NULL
                 ORDER BY ts DESC, id DESC LIMIT ?2",
            )?;
            let mut rows = stmt.query(params![sid, limit])?;
            while let Some(row) = rows.next()? {
                out.push(row_to_history(row)?);
            }
        }
        None => {
            let mut stmt = conn.prepare(
                "SELECT id, session_id, cmd, ts FROM history ORDER BY ts DESC, id DESC LIMIT ?1",
            )?;
            let mut rows = stmt.query(params![limit])?;
            while let Some(row) = rows.next()? {
                out.push(row_to_history(row)?);
            }
        }
    }
    Ok(out)
}

// ---- 单元测试（PLAN P1.1 验收：DAO CRUD/排序/分组）----

#[cfg(test)]
mod tests {
    use super::*;

    fn mem() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        crate::store::db::init(&conn).unwrap();
        conn
    }

    fn input(name: &str) -> SessionInput {
        SessionInput {
            name: name.to_string(),
            group_id: None,
            host: "192.168.1.10".to_string(),
            port: None,
            user_name: "root".to_string(),
            auth_type: AuthType::Password,
            key_path: None,
            proxy_json: None,
            insecure_compat: false,
            agent_socket: None,
            agent_fingerprint: None,
        }
    }

    #[test]
    fn migration_sets_user_version() {
        let conn = mem();
        let v: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, crate::store::db::migration_count());
        // 幂等：重复迁移不报错
        crate::store::db::migrate(&conn).unwrap();
    }

    #[test]
    fn session_crud() {
        let conn = mem();
        let s = create_session(&conn, &input("生产机")).unwrap();
        assert_eq!(s.port, 22, "port 缺省应为 22");
        assert!(!s.id.is_empty());

        let got = get_session(&conn, &s.id).unwrap().unwrap();
        assert_eq!(got.name, "生产机");
        assert_eq!(got.auth_type, AuthType::Password);

        let mut upd = input("改名后");
        upd.host = "10.0.0.1".to_string();
        upd.port = Some(2222);
        upd.auth_type = AuthType::KeyboardInteractive;
        update_session(&conn, &s.id, &upd).unwrap();
        let got = get_session(&conn, &s.id).unwrap().unwrap();
        assert_eq!(got.name, "改名后");
        assert_eq!(got.host, "10.0.0.1");
        assert_eq!(got.port, 2222);
        assert_eq!(got.auth_type, AuthType::KeyboardInteractive);

        delete_session(&conn, &s.id).unwrap();
        assert!(get_session(&conn, &s.id).unwrap().is_none());
    }

    #[test]
    fn session_update_missing_id_errors() {
        let conn = mem();
        let err = update_session(&conn, "不存在", &input("x")).unwrap_err();
        assert!(err.to_string().contains("会话不存在"));
    }

    #[test]
    fn session_ordering_and_reorder() {
        let conn = mem();
        let a = create_session(&conn, &input("a")).unwrap();
        let b = create_session(&conn, &input("b")).unwrap();
        let c = create_session(&conn, &input("c")).unwrap();
        let order: Vec<String> = list_sessions(&conn).unwrap().iter().map(|s| s.id.clone()).collect();
        assert_eq!(order, vec![a.id.clone(), b.id.clone(), c.id.clone()]);

        reorder_sessions(&conn, &[c.id.clone(), a.id.clone(), b.id.clone()]).unwrap();
        let order: Vec<String> = list_sessions(&conn).unwrap().iter().map(|s| s.id.clone()).collect();
        assert_eq!(order, vec![c.id, a.id, b.id]);
    }

    #[test]
    fn groups_crud_and_delete_nulls_session_group() {
        let conn = mem();
        let g1 = create_group(&conn, "生产").unwrap();
        let g2 = create_group(&conn, "测试").unwrap();
        assert_eq!(list_groups(&conn).unwrap().len(), 2);

        let mut s = input("带分组的会话");
        s.group_id = Some(g1.id.clone());
        let s = create_session(&conn, &s).unwrap();
        assert_eq!(get_session(&conn, &s.id).unwrap().unwrap().group_id.as_deref(), Some(g1.id.as_str()));

        rename_group(&conn, &g2.id, "测试环境").unwrap();
        assert!(list_groups(&conn).unwrap().iter().any(|g| g.name == "测试环境"));

        delete_group(&conn, &g1.id).unwrap();
        assert!(!list_groups(&conn).unwrap().iter().any(|g| g.id == g1.id));
        // 会话保留，group_id 置 NULL
        let s2 = get_session(&conn, &s.id).unwrap().unwrap();
        assert!(s2.group_id.is_none());
    }

    #[test]
    fn settings_roundtrip_and_overwrite() {
        let conn = mem();
        assert!(get_setting(&conn, "theme").unwrap().is_none());
        set_setting(&conn, "theme", "dark").unwrap();
        assert_eq!(get_setting(&conn, "theme").unwrap().as_deref(), Some("dark"));
        set_setting(&conn, "theme", "light").unwrap();
        assert_eq!(get_setting(&conn, "theme").unwrap().as_deref(), Some("light"));
    }

    #[test]
    fn auth_type_serialization_matches_ipc() {
        assert_eq!(serde_json::to_string(&AuthType::KeyboardInteractive).unwrap(), "\"keyboard_interactive\"");
        assert_eq!(AuthType::parse("key").unwrap(), AuthType::Key);
        assert!(AuthType::parse("nope").is_err());
    }

    #[tokio::test]
    async fn db_with_wrapper_works_end_to_end() {
        // 验证 spawn_blocking + 锁 + 迁移 + DAO 的完整异步链路
        let db = crate::store::db::Db::open_in_memory().unwrap();
        let created = db
            .with(|c| create_session(c, &input("异步链路")))
            .await
            .unwrap();
        let list = db.with(list_sessions).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, created.id);
        // Db 可 clone（Tauri state 需要）
        let db2 = db.clone();
        db2.with(|c| set_setting(c, "k", "v")).await.unwrap();
        assert_eq!(
            db.with(|c| get_setting(c, "k")).await.unwrap().as_deref(),
            Some("v")
        );
    }

    // ---- P4 命令系统 DAO ----

    #[test]
    fn template_crud_and_upsert() {
        let conn = mem();
        let t = save_template(
            &conn,
            &TemplateInput {
                id: None,
                name: "查看磁盘".into(),
                body: "df -h {mount}".into(),
                params_json: Some(r#"[{"name":"mount","default":"/"}]"#.into()),
            },
        )
        .unwrap();
        assert!(!t.id.is_empty());
        assert_eq!(list_templates(&conn).unwrap().len(), 1);

        // upsert：同 id 更新
        let t2 = save_template(
            &conn,
            &TemplateInput {
                id: Some(t.id.clone()),
                name: "查看磁盘(改)".into(),
                body: "df -h {mount} -i".into(),
                params_json: None,
            },
        )
        .unwrap();
        assert_eq!(t2.id, t.id, "同 id 应更新而非新建");
        assert_eq!(list_templates(&conn).unwrap().len(), 1);
        let got = list_templates(&conn).unwrap().remove(0);
        assert_eq!(got.name, "查看磁盘(改)");
        assert_eq!(got.body, "df -h {mount} -i");

        delete_template(&conn, &t.id).unwrap();
        assert!(list_templates(&conn).unwrap().is_empty());
    }

    #[test]
    fn template_empty_name_rejected() {
        let conn = mem();
        let e = save_template(
            &conn,
            &TemplateInput {
                id: None,
                name: "   ".into(),
                body: "x".into(),
                params_json: None,
            },
        )
        .unwrap_err();
        assert!(format!("{e:#}").contains("名称"));
    }

    #[test]
    fn quick_cmd_crud_and_order() {
        let conn = mem();
        let a = save_quick(
            &conn,
            &QuickCmdInput {
                id: None,
                title: "top".into(),
                body: "top -b -n1".into(),
            },
        )
        .unwrap();
        let b = save_quick(
            &conn,
            &QuickCmdInput {
                id: None,
                title: "free".into(),
                body: "free -m".into(),
            },
        )
        .unwrap();
        assert!(b.sort_order > a.sort_order, "新建应排末尾");

        // 更新保留 sort_order
        let a2 = save_quick(
            &conn,
            &QuickCmdInput {
                id: Some(a.id.clone()),
                title: "top(改)".into(),
                body: "top".into(),
            },
        )
        .unwrap();
        assert_eq!(a2.sort_order, a.sort_order);

        // 重排
        reorder_quick(&conn, &[b.id.clone(), a.id.clone()]).unwrap();
        let list = list_quick(&conn).unwrap();
        assert_eq!(list[0].id, b.id);
        assert_eq!(list[1].id, a.id);

        delete_quick(&conn, &a.id).unwrap();
        assert_eq!(list_quick(&conn).unwrap().len(), 1);
    }

    #[test]
    fn history_add_dedup_and_scope() {
        let conn = mem();
        add_history(&conn, Some("s1"), "df -h").unwrap();
        add_history(&conn, Some("s1"), "df -h").unwrap(); // 同会话最近相同 → 去重
        add_history(&conn, Some("s2"), "df -h").unwrap(); // 不同作用域 → 保留
        add_history(&conn, None, "uptime").unwrap(); // 全局
        add_history(&conn, Some("s1"), "   ").unwrap(); // 空命令忽略

        let h = list_history(&conn, None, 100).unwrap();
        assert_eq!(h.len(), 3, "s1 重复去重、空命令忽略后应剩 3 条");

        // s1 视角：自己的 + 全局（NULL）；ts 为秒级，同秒内按 id 倒序
        let h1 = list_history(&conn, Some("s1"), 100).unwrap();
        assert_eq!(h1.len(), 2);
        assert_eq!(h1[0].cmd, "uptime"); // 后插入（id 更大）者在前
        assert_eq!(h1[1].cmd, "df -h");

        // limit 生效
        assert_eq!(list_history(&conn, None, 2).unwrap().len(), 2);
    }

    #[test]
    fn history_cap_prunes_oldest() {
        let conn = mem();
        for i in 0..(HISTORY_CAP + 50) {
            add_history(&conn, None, &format!("cmd{i}")).unwrap();
        }
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM history", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, HISTORY_CAP);
        // 最旧的 cmd0 已被逐出，最新的保留
        let h = list_history(&conn, None, HISTORY_CAP).unwrap();
        assert_eq!(h[0].cmd, format!("cmd{}", HISTORY_CAP + 49));
        assert!(h.iter().all(|x| x.cmd != "cmd0"));
    }
}
