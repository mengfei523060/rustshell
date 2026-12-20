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
}

impl AuthType {
    pub fn as_str(&self) -> &'static str {
        match self {
            AuthType::Password => "password",
            AuthType::Key => "key",
            AuthType::KeyboardInteractive => "keyboard_interactive",
        }
    }

    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "password" => Ok(AuthType::Password),
            "key" => Ok(AuthType::Key),
            "keyboard_interactive" => Ok(AuthType::KeyboardInteractive),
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
    "id, name, group_id, host, port, user_name, auth_type, key_path, proxy_json, sort_order, created_at, updated_at";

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
        "INSERT INTO sessions (id, name, group_id, host, port, user_name, auth_type, key_path, proxy_json, sort_order, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?11)",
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
        sort_order: max_order + 1,
        created_at: now,
        updated_at: now,
    })
}

pub fn update_session(conn: &Connection, id: &str, input: &SessionInput) -> Result<()> {
    let changed = conn.execute(
        "UPDATE sessions SET name=?2, group_id=?3, host=?4, port=COALESCE(?5, port), user_name=?6,
                auth_type=?7, key_path=?8, proxy_json=?9, updated_at=?10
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
}
