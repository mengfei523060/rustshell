//! SFTP 目录 LRU 缓存（P2.4，PLAN §3.6「目录缓存与预取」）。
//!
//! key = (会话 id, 目录路径)；TTL 60s 内命中直接返回（大目录二次进入秒开）；
//! 容量上限 64 条，超出按 LRU 逐出最久未用。手动刷新（force）强制失效后重取。
//!
//! 用 std::sync::Mutex（临界区仅 HashMap/Vec 操作，无 await）；FileEntry
//! 为 Clone 纯数据，克隆代价远小于一次网络往返。
//!
//! 失效时机：sftp_close（会话级全失效）；TTL 兜底重连后的陈旧数据
//! （数据连接重建同会话 id 时 60s 内可能命中旧缓存——MVP 可接受，
//! P2.5 OSC 7 联动/监控刷新可带主动失效）。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::ops::FileEntry;

/// 默认 TTL（§3.6：60s）。
pub const TTL: Duration = Duration::from_secs(60);
/// 默认容量（LRU 逐出阈值）。
pub const CAP: usize = 64;

struct Entry {
    at: Instant,
    data: Vec<FileEntry>,
}

#[derive(Default)]
pub struct DirCache {
    inner: Mutex<Inner>,
    ttl: Duration,
    cap: usize,
}

#[derive(Default)]
struct Inner {
    /// (session_id, path) → 条目
    map: HashMap<(String, String), Entry>,
    /// LRU 序（尾部 = 最近使用；逐出从头）
    order: Vec<(String, String)>,
}

impl DirCache {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ttl: TTL,
            cap: CAP,
        }
    }

    #[cfg(test)]
    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner::default()),
            ttl,
            cap: CAP,
        }
    }

    /// 命中（未过期）→ 克隆条目并提升为最近使用；过期/未命中 → None。
    pub fn get(&self, session_id: &str, path: &str) -> Option<Vec<FileEntry>> {
        let key = (session_id.to_string(), path.to_string());
        let mut inner = self.inner.lock().ok()?;
        let Some(entry) = inner.map.get(&key) else {
            return None;
        };
        if entry.at.elapsed() > self.ttl {
            // 过期：顺手逐出（entry 此后不再使用，借用已结束）
            inner.map.remove(&key);
            inner.order.retain(|k| k != &key);
            return None;
        }
        let data = entry.data.clone();
        // 提升 MRU
        inner.order.retain(|k| k != &key);
        inner.order.push(key);
        Some(data)
    }

    /// 写入并提升 MRU；超出容量从头部逐出。
    pub fn put(&self, session_id: &str, path: &str, data: Vec<FileEntry>) {
        let key = (session_id.to_string(), path.to_string());
        let Ok(mut inner) = self.inner.lock() else {
            return;
        };
        inner.map.insert(key.clone(), Entry { at: Instant::now(), data });
        inner.order.retain(|k| k != &key);
        inner.order.push(key);
        while inner.order.len() > self.cap {
            if let Some(evict) = inner.order.first().cloned() {
                inner.order.remove(0);
                inner.map.remove(&evict);
            }
        }
    }

    /// 失效单条（手动刷新用）。
    pub fn invalidate(&self, session_id: &str, path: &str) {
        let key = (session_id.to_string(), path.to_string());
        if let Ok(mut inner) = self.inner.lock() {
            inner.map.remove(&key);
            inner.order.retain(|k| k != &key);
        }
    }

    /// 会话级全失效（sftp_close / 断连时用）。
    pub fn invalidate_session(&self, session_id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            inner.map.retain(|k, _| k.0 != session_id);
            inner.order.retain(|k| k.0 != session_id);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.inner.lock().map(|i| i.map.len()).unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str) -> Vec<FileEntry> {
        vec![FileEntry {
            name: name.into(),
            path: format!("/x/{name}"),
            is_dir: false,
            is_symlink: false,
            size: Some(1),
            permissions: Some(0o644),
            modified: Some(1),
        }]
    }

    #[test]
    fn get_put_roundtrip() {
        let c = DirCache::new();
        assert!(c.get("s1", "/a").is_none());
        c.put("s1", "/a", entry("f1"));
        let hit = c.get("s1", "/a").unwrap();
        assert_eq!(hit.len(), 1);
        assert_eq!(hit[0].name, "f1");
        // 会话隔离
        assert!(c.get("s2", "/a").is_none());
    }

    #[test]
    fn ttl_expiry() {
        let c = DirCache::with_ttl(Duration::from_millis(30));
        c.put("s1", "/a", entry("f1"));
        assert!(c.get("s1", "/a").is_some());
        std::thread::sleep(Duration::from_millis(50));
        assert!(c.get("s1", "/a").is_none());
        assert_eq!(c.len(), 0); // 过期顺手逐出
    }

    #[test]
    fn lru_eviction() {
        let c = DirCache::new();
        // 直接构造超容量场景：cap=64，塞 65 条后头部被逐出
        for i in 0..65 {
            c.put("s1", &format!("/d{i}"), entry("f"));
        }
        assert_eq!(c.len(), 64);
        assert!(c.get("s1", "/d0").is_none()); // 最久未用被逐出
        assert!(c.get("s1", "/d64").is_some());
        // get 提升 MRU：再塞一条不应逐出刚访问的 /d64
        assert!(c.get("s1", "/d64").is_some());
        c.put("s1", "/new", entry("f"));
        assert_eq!(c.len(), 64);
        assert!(c.get("s1", "/d64").is_some());
        assert!(c.get("s1", "/d1").is_none());
    }

    #[test]
    fn invalidate_and_session() {
        let c = DirCache::new();
        c.put("s1", "/a", entry("f"));
        c.put("s1", "/b", entry("f"));
        c.put("s2", "/a", entry("f"));
        c.invalidate("s1", "/a");
        assert!(c.get("s1", "/a").is_none());
        assert!(c.get("s1", "/b").is_some());
        c.invalidate_session("s1");
        assert!(c.get("s1", "/b").is_none());
        assert!(c.get("s2", "/a").is_some()); // 其他会话不受影响
    }
}