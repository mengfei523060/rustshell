//! 连接与迁移框架（P1.1，PLAN §2.6）。
//!
//! 约定：
//! - 版本号用 PRAGMA user_version，MIGRATIONS 数组只增不改；每条迁移在独立事务内执行，
//!   user_version 与 schema 变更同事务提交（SQLite 中 user_version 属于 schema，可事务化），
//!   崩溃不会产生"表已建但版本号没动"的不一致。
//! - 打开时设置 WAL + foreign_keys + busy_timeout=5000。
//! - rusqlite::Connection 是 Send 但非 Sync：用 Arc<Mutex<Connection>> 承载，
//!   所有访问经 `Db::with`（spawn_blocking + 短锁），锁绝不跨 await 点持有。

use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use rusqlite::Connection;

/// 迁移脚本：数组下标即目标版本（user_version = 下标 + 1）。
/// 只允许在末尾追加，禁止修改历史条目。
const MIGRATIONS: &[&str] = &[
    // v1（P1.1，PLAN §2.6）：sessions / groups / settings 三表。
    // templates / quick_cmds / history 留待 P4/P5 以 v2+ 迁移追加。
    r#"
CREATE TABLE sessions (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  group_id    TEXT,
  host        TEXT NOT NULL,
  port        INTEGER NOT NULL DEFAULT 22,
  user_name   TEXT NOT NULL,
  auth_type   TEXT NOT NULL,
  key_path    TEXT,
  proxy_json  TEXT,
  sort_order  INTEGER DEFAULT 0,
  created_at  INTEGER NOT NULL,
  updated_at  INTEGER NOT NULL
);

CREATE TABLE groups (
  id         TEXT PRIMARY KEY,
  name       TEXT NOT NULL,
  sort_order INTEGER DEFAULT 0
);

CREATE TABLE settings (
  k TEXT PRIMARY KEY,
  v TEXT NOT NULL
);
"#,
    // v2（P4，PLAN §2.6）：命令系统三表——模板 / 快捷命令 / 历史。
    r#"
CREATE TABLE templates (
  id          TEXT PRIMARY KEY,
  name        TEXT NOT NULL,
  body        TEXT NOT NULL,
  params_json TEXT
);

CREATE TABLE quick_cmds (
  id         TEXT PRIMARY KEY,
  title      TEXT NOT NULL,
  body       TEXT NOT NULL,
  sort_order INTEGER DEFAULT 0
);

CREATE TABLE history (
  id         INTEGER PRIMARY KEY AUTOINCREMENT,
  session_id TEXT,
  cmd        TEXT NOT NULL,
  ts         INTEGER NOT NULL
);

CREATE INDEX idx_history_session ON history(session_id, ts DESC);
"#,
    // v3：会话级「兼容模式」开关（PLAN §299 老服务器算法兼容；0=现代算法集，1=追加 SHA1 kex/CBC/DSA 等遗留算法）
    "ALTER TABLE sessions ADD COLUMN insecure_compat INTEGER NOT NULL DEFAULT 0;",
    // v4：SSH agent 认证（ssh-agent / gpg-agent）：agent socket 路径 + 选定密钥 SHA256 指纹
    "ALTER TABLE sessions ADD COLUMN agent_socket TEXT;",
    "ALTER TABLE sessions ADD COLUMN agent_fingerprint TEXT;",
];

/// 当前程序支持的迁移版本数（测试与诊断用）。
#[allow(dead_code)] // P6 诊断/测试接入前暂无调用方。
pub fn migration_count() -> i64 {
    MIGRATIONS.len() as i64
}

/// 执行待应用的迁移（幂等：user_version 已达标时什么都不做）。
pub fn migrate(conn: &Connection) -> Result<()> {
    let version: i64 = conn
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .context("读取 PRAGMA user_version 失败")?;
    let target = MIGRATIONS.len() as i64;
    if version > target {
        anyhow::bail!(
            "数据库版本 v{version} 高于程序支持的 v{target}，请升级 RustShell"
        );
    }
    for (idx, sql) in MIGRATIONS.iter().enumerate().skip(version.max(0) as usize) {
        // unchecked_transaction：DAO/迁移统一持 &Connection，事务由调用方保证不嵌套
        let tx = conn.unchecked_transaction().context("开启迁移事务失败")?;
        tx.execute_batch(sql)
            .with_context(|| format!("执行迁移 v{} 失败", idx + 1))?;
        tx.execute(&format!("PRAGMA user_version = {}", idx + 1), [])?;
        tx.commit()?;
        tracing::info!("数据库迁移完成：v{}", idx + 1);
    }
    Ok(())
}

/// 打开后的统一初始化：PRAGMA + 迁移。
pub(crate) fn init(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;",
    )?;
    migrate(conn)
}

/// 数据库句柄：可 clone（Arc），作为 Tauri state 注入。
#[derive(Clone)]
pub struct Db {
    conn: Arc<Mutex<Connection>>,
}

impl Db {
    /// 打开（或创建）数据库文件；父目录不存在时自动创建。
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建数据目录失败：{}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .with_context(|| format!("打开数据库失败：{}", path.display()))?;
        init(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// 内存库（单元测试用）。
    /// 内存库：单元测试专用（无文件副作用）。
    #[allow(dead_code)] // 仅 cfg(test) 场景使用；lib 构建下无调用方。
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        init(&conn)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// 所有数据库访问的唯一入口：spawn_blocking + 短锁。
    pub async fn with<F, T>(&self, f: F) -> Result<T>
    where
        F: FnOnce(&Connection) -> Result<T> + Send + 'static,
        T: Send + 'static,
    {
        let conn = self.conn.clone();
        tokio::task::spawn_blocking(move || {
            let guard = conn
                .lock()
                .map_err(|e| anyhow::anyhow!("数据库锁中毒：{e}"))?;
            f(&guard)
        })
        .await
        .map_err(|e| anyhow::anyhow!("数据库任务失败：{e}"))?
    }

    /// P6.3 同步短锁访问（仅启动 setup 等无 await 上下文用；锁不跨 await）。
    pub(crate) fn with_sync<F, T>(&self, f: F) -> Option<T>
    where
        F: FnOnce(&Connection) -> T,
    {
        let guard = self.conn.lock().ok()?;
        Some(f(&guard))
    }
}
