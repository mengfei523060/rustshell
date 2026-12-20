//! SQLite 存储（P1.1，PLAN §2.6）。
//!
//! 分层：db.rs（连接/迁移/spawn_blocking 封装）→ dao.rs（同步 CRUD 函数）→
//! 本文件的 `Db` 薄异步方法（IPC command 直接调用）。
//!
//! 密码绝不入库：keyring（service="rustshell"，username=<session_id>）负责，P1.2/P1.3 接入。

pub mod dao;
pub mod db;

pub use dao::{AuthType, Group, Session, SessionInput};
pub use db::Db;

impl Db {
    // ---- sessions ----

    pub async fn list_sessions(&self) -> anyhow::Result<Vec<dao::Session>> {
        self.with(dao::list_sessions).await
    }

    pub async fn get_session(&self, id: &str) -> anyhow::Result<Option<dao::Session>> {
        let id = id.to_string();
        self.with(move |c| dao::get_session(c, &id)).await
    }

    pub async fn create_session(&self, input: &dao::SessionInput) -> anyhow::Result<dao::Session> {
        let input = input.clone();
        self.with(move |c| dao::create_session(c, &input)).await
    }

    pub async fn update_session(&self, id: &str, input: &dao::SessionInput) -> anyhow::Result<()> {
        let id = id.to_string();
        let input = input.clone();
        self.with(move |c| dao::update_session(c, &id, &input)).await
    }

    pub async fn delete_session(&self, id: &str) -> anyhow::Result<()> {
        let id = id.to_string();
        self.with(move |c| dao::delete_session(c, &id)).await
    }

    pub async fn reorder_sessions(&self, ids: &[String]) -> anyhow::Result<()> {
        let ids = ids.to_vec();
        self.with(move |c| dao::reorder_sessions(c, &ids)).await
    }

    // ---- groups ----

    pub async fn list_groups(&self) -> anyhow::Result<Vec<dao::Group>> {
        self.with(dao::list_groups).await
    }

    pub async fn create_group(&self, name: &str) -> anyhow::Result<dao::Group> {
        let name = name.to_string();
        self.with(move |c| dao::create_group(c, &name)).await
    }

    pub async fn get_group(&self, id: &str) -> anyhow::Result<Option<dao::Group>> {
        let id = id.to_string();
        self.with(move |c| dao::get_group(c, &id)).await
    }

    pub async fn rename_group(&self, id: &str, name: &str) -> anyhow::Result<()> {
        let id = id.to_string();
        let name = name.to_string();
        self.with(move |c| dao::rename_group(c, &id, &name)).await
    }

    pub async fn delete_group(&self, id: &str) -> anyhow::Result<()> {
        let id = id.to_string();
        self.with(move |c| dao::delete_group(c, &id)).await
    }

    pub async fn reorder_groups(&self, ids: &[String]) -> anyhow::Result<()> {
        let ids = ids.to_vec();
        self.with(move |c| dao::reorder_groups(c, &ids)).await
    }

    // ---- settings ----

    // P1.6 设置面板接入前暂无调用方。
    #[allow(dead_code)]
    pub async fn get_setting(&self, k: &str) -> anyhow::Result<Option<String>> {
        let k = k.to_string();
        self.with(move |c| dao::get_setting(c, &k)).await
    }

    #[allow(dead_code)]
    pub async fn set_setting(&self, k: &str, v: &str) -> anyhow::Result<()> {
        let k = k.to_string();
        let v = v.to_string();
        self.with(move |c| dao::set_setting(c, &k, &v)).await
    }

    /// P6.3 全量设置键值（设置中心启动加载）。
    pub async fn list_settings(&self) -> anyhow::Result<Vec<(String, String)>> {
        self.with(dao::list_settings).await
    }

    /// P6.3 同步读单键（仅启动 setup 用：transfer.concurrency 需在
    /// TransferManager 构造前读取；短锁、绝不跨 await，与 with 同语义）。
    pub fn get_setting_sync(&self, k: &str) -> Option<String> {
        let k = k.to_string();
        self.with_sync(move |c| dao::get_setting(c, &k).ok().flatten())
            .flatten()
    }

    // ---- P4 命令系统（templates / quick_cmds / history）----

    pub async fn list_templates(&self) -> anyhow::Result<Vec<dao::Template>> {
        self.with(|c| dao::list_templates(c)).await
    }

    pub async fn save_template(&self, input: &dao::TemplateInput) -> anyhow::Result<dao::Template> {
        let input = input.clone();
        self.with(move |c| dao::save_template(c, &input)).await
    }

    pub async fn delete_template(&self, id: &str) -> anyhow::Result<()> {
        let id = id.to_string();
        self.with(move |c| dao::delete_template(c, &id)).await
    }

    pub async fn list_quick(&self) -> anyhow::Result<Vec<dao::QuickCmd>> {
        self.with(|c| dao::list_quick(c)).await
    }

    pub async fn save_quick(&self, input: &dao::QuickCmdInput) -> anyhow::Result<dao::QuickCmd> {
        let input = input.clone();
        self.with(move |c| dao::save_quick(c, &input)).await
    }

    pub async fn delete_quick(&self, id: &str) -> anyhow::Result<()> {
        let id = id.to_string();
        self.with(move |c| dao::delete_quick(c, &id)).await
    }

    #[allow(dead_code)] // P4.5 快捷命令拖拽排序将用
    pub async fn reorder_quick(&self, ids: &[String]) -> anyhow::Result<()> {
        let ids = ids.to_vec();
        self.with(move |c| dao::reorder_quick(c, &ids)).await
    }

    pub async fn add_history(&self, session_id: Option<&str>, cmd: &str) -> anyhow::Result<()> {
        let session_id = session_id.map(|s| s.to_string());
        let cmd = cmd.to_string();
        self.with(move |c| dao::add_history(c, session_id.as_deref(), &cmd))
            .await
    }

    pub async fn list_history(
        &self,
        session_id: Option<&str>,
        limit: i64,
    ) -> anyhow::Result<Vec<dao::HistoryItem>> {
        let session_id = session_id.map(|s| s.to_string());
        self.with(move |c| dao::list_history(c, session_id.as_deref(), limit))
            .await
    }
}
