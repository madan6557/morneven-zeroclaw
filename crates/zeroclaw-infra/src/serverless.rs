//! Coordination with the host-owned wake controller. A shared file lock spans
//! work that must finish before the enclosing runtime container can sleep.
use std::fs::{File, OpenOptions};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::collections::HashMap;
use std::time::Duration;
use zeroclaw_api::channel::ChannelMessage;

pub struct Activity {
    _lock: Option<File>,
}

fn directory() -> Option<PathBuf> {
    std::env::var_os("MORNEVEN_WAKE_DIR").map(PathBuf::from)
}
pub fn enabled() -> bool { directory().is_some() }
// The readiness marker is written only after the Telegram listener has claimed
// its polling slot. The host clears it before each cold start.
pub fn note_activity() {
    if let Some(path) = directory() {
        let _ = std::fs::write(path.join("last-activity"), b"active\n");
    }
}
pub fn mark_ready() {
    if let Some(path) = directory() {
        let _ = std::fs::write(path.join("ready"), b"ready\n");
    }
}
pub fn paused() -> bool {
    directory().and_then(|path| std::fs::metadata(path.join("pause")).ok())
        .and_then(|info| info.modified().ok()).and_then(|modified| modified.elapsed().ok())
        .is_some_and(|age| age < Duration::from_secs(90))
}
pub fn begin() -> Option<Arc<Activity>> {
    let Some(path) = directory() else { return Some(Arc::new(Activity { _lock: None })); };
    if paused() { return None; }
    #[cfg(unix)] {
        use std::os::fd::AsRawFd;
        let file = OpenOptions::new().read(true).write(true).open(path.join("activity.lock")).ok()?;
        // SAFETY: the descriptor is live until Activity is dropped.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } != 0 || paused() { return None; }
        Some(Arc::new(Activity { _lock: Some(file) }))
    }
    #[cfg(not(unix))] { let _ = path; None }
}
pub async fn wait_activity() -> Arc<Activity> {
    loop {
        if let Some(activity) = begin() { return activity; }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

type Key = (String, Option<String>, String);
fn key(msg: &ChannelMessage) -> Key { (msg.channel.clone(), msg.channel_alias.clone(), msg.id.clone()) }
fn pending() -> &'static Mutex<HashMap<Key, Arc<Activity>>> {
    static PENDING: OnceLock<Mutex<HashMap<Key, Arc<Activity>>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(HashMap::new()))
}
pub fn enqueue(msg: &ChannelMessage, activity: Arc<Activity>) {
    if enabled() { pending().lock().unwrap_or_else(|e| e.into_inner()).insert(key(msg), activity); }
}
pub fn take(msg: &ChannelMessage) -> Option<Arc<Activity>> {
    pending().lock().unwrap_or_else(|e| e.into_inner()).remove(&key(msg))
}
