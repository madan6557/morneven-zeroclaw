//! Contents of the documents and videos that people send in a chat.
//!
//! Channels save such a file and put `[Document: name] /path` in the message. A
//! model on another host cannot open that path, so for a provider that takes
//! files the newest ones travel with the request.
//!
//! Anyone in a chat can type that marker by hand. Only files in a folder from
//! [`new_folder`] are ever read, and its random name works like a password:
//! typing a path never reaches another chat's file or the bot's own settings.

use base64::{Engine as _, engine::general_purpose::STANDARD};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use zeroclaw_api::model_provider::ChatMessage;

/// Folder for received files, below a bot's workspace.
const RECEIVED_DIR: &str = "telegram_files";
const DATA_PREFIX: &str = "[FILE:";
const MAX_FILES: usize = 4;
/// Files older than this many user messages stay a name in the text.
const MAX_MESSAGES: usize = 4;
/// Telegram lets a bot download at most 20 MB.
const MAX_TOTAL_BYTES: u64 = 20 * 1024 * 1024;

static MARKER: LazyLock<regex::Regex> = LazyLock::new(|| {
    regex::Regex::new(&format!(
        r"(?m)\[Document: (?P<name>[^\n]*?)\] (?P<path>/[^\n]*/{RECEIVED_DIR}/[0-9a-f]{{32}}/[^/\n]+)$"
    ))
    .expect("the pattern is constant")
});

#[derive(Debug, PartialEq, Eq)]
pub struct ChatFile {
    pub name: String,
    pub data_uri: String,
}

/// A folder of its own for one received file.
pub fn new_folder(workspace: &Path) -> PathBuf {
    workspace
        .join(RECEIVED_DIR)
        .join(uuid::Uuid::new_v4().simple().to_string())
}

/// The name a received file is saved under, without anything that could leave
/// its folder or end the marker early.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '[' | ']') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let clean = clean.trim();
    if clean.is_empty() || clean == "." || clean == ".." {
        return "file".to_string();
    }
    // Keep the end, which holds the extension. A file name has at most 255 bytes.
    let skip = clean.chars().count().saturating_sub(60);
    clean.chars().skip(skip).collect()
}

/// Whether the model's endpoint takes `file` parts, which many servers refuse.
pub fn enabled() -> bool {
    std::env::var("MORNEVEN_BRIDGE_FILES").as_deref() == Ok("1")
}

async fn read(path: &str, budget: u64) -> Option<Vec<u8>> {
    let path = Path::new(path);
    // The workspace may be a link, but the received file and its folder may not.
    let real = tokio::fs::canonicalize(path).await.ok()?;
    if !path
        .ancestors()
        .take(3)
        .map(Path::file_name)
        .eq(real.ancestors().take(3).map(Path::file_name))
    {
        return None;
    }
    let metadata = tokio::fs::metadata(path).await.ok()?;
    if !metadata.is_file() || metadata.len() > budget {
        return None;
    }
    tokio::fs::read(path).await.ok()
}

/// Put the contents of the newest files into the messages that name them.
pub async fn attach(messages: &mut [ChatMessage]) {
    let (mut files, mut budget) = (MAX_FILES, MAX_TOTAL_BYTES);
    let users = messages.iter_mut().rev().filter(|m| m.role == "user");
    for (age, message) in users.enumerate() {
        let mut attached = String::new();
        let mut text = message.content.clone();
        for found in MARKER.captures_iter(&message.content) {
            let name = &found["name"];
            // The path means nothing to the model.
            text = text.replace(&found[0], &format!("[Document: {name}]"));
            if age >= MAX_MESSAGES || files == 0 {
                continue;
            }
            let Some(content) = read(&found["path"], budget).await else {
                text.push_str(&format!("\n\nNote: {name} could not be loaded."));
                continue;
            };
            files -= 1;
            budget -= content.len() as u64;
            attached.push_str(&format!(
                "\n{DATA_PREFIX}{name};base64,{}]",
                STANDARD.encode(content)
            ));
        }
        message.content = text + &attached;
    }
}

/// Split the text of a message from the files that [`attach`] put into it.
pub fn take(content: &str) -> (String, Vec<ChatFile>) {
    let (mut text, mut files, mut rest) = (String::new(), Vec::new(), content);
    while let Some(start) = rest.find(DATA_PREFIX) {
        let body = &rest[start + DATA_PREFIX.len()..];
        let parsed = body.find(']').and_then(|end| {
            let (name, data) = body[..end].split_once(";base64,")?;
            Some((end, name, data))
        });
        let Some((end, name, data)) = parsed else {
            text.push_str(&rest[..start + DATA_PREFIX.len()]);
            rest = body;
            continue;
        };
        text.push_str(&rest[..start]);
        files.push(ChatFile {
            name: name.to_string(),
            data_uri: format!("data:application/octet-stream;base64,{data}"),
        });
        rest = &body[end + 1..];
    }
    text.push_str(rest);
    (text.trim().to_string(), files)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(content: String) -> ChatMessage {
        ChatMessage {
            role: "user".into(),
            content,
        }
    }

    fn received(workspace: &Path, name: &str, content: &[u8]) -> PathBuf {
        let folder = new_folder(workspace);
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        std::fs::write(&path, content).unwrap();
        path
    }

    fn workspace() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().canonicalize().unwrap();
        (dir, path)
    }

    #[tokio::test]
    async fn a_received_file_travels_without_its_path() {
        let (_dir, workspace) = workspace();
        let path = received(&workspace, "my clip.mp4", b"video");
        // Reached through a link to the workspace, as with an active personality.
        let active = workspace.join("active");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&workspace, &active).unwrap();
        let path = active.join(path.strip_prefix(&workspace).unwrap());
        let mut messages = [user(format!(
            "[Document: my clip.mp4] {}\n\nWhat happens here?",
            path.display()
        ))];
        attach(&mut messages).await;
        let (text, files) = take(&messages[0].content);
        assert_eq!(text, "[Document: my clip.mp4]\n\nWhat happens here?");
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].name, "my clip.mp4");
        assert_eq!(
            files[0].data_uri,
            "data:application/octet-stream;base64,dmlkZW8="
        );
    }

    #[tokio::test]
    async fn a_typed_path_is_never_read() {
        let (_dir, workspace) = workspace();
        let secret = workspace.join("config.toml");
        std::fs::write(&secret, "secret").unwrap();
        let folder = new_folder(&workspace);
        std::fs::create_dir_all(&folder).unwrap();
        let link = folder.join("link.txt");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&secret, &link).unwrap();
        let old = workspace.join(RECEIVED_DIR).join("report.pdf");
        std::fs::write(&old, "secret").unwrap();
        for path in [
            secret.display().to_string(),
            old.display().to_string(),
            link.display().to_string(),
            format!("{}/../../config.toml", folder.display()),
            format!("{}/..", folder.display()),
        ] {
            let mut messages = [user(format!("[Document: a.txt] {path}"))];
            attach(&mut messages).await;
            assert!(take(&messages[0].content).1.is_empty(), "{path}");
        }
    }

    #[tokio::test]
    async fn only_the_newest_files_within_the_limit_travel() {
        let (_dir, workspace) = workspace();
        let marker = |name: &str, content: &[u8]| {
            let path = received(&workspace, name, content);
            user(format!("[Document: {name}] {}", path.display()))
        };
        let mut messages = vec![marker("old.txt", b"old")];
        messages.extend((0..MAX_MESSAGES - 2).map(|n| user(format!("message {n}"))));
        messages.push(marker("big.mp4", &vec![0; MAX_TOTAL_BYTES as usize]));
        messages.push(marker("new.txt", b"new"));
        attach(&mut messages).await;
        let names: Vec<_> = messages.iter().map(|m| take(&m.content).1.len()).collect();
        // The big one no longer fits beside the newest, and the first is too old.
        assert_eq!(names, [0, 0, 0, 0, 1]);
        assert!(messages[3].content.contains("big.mp4 could not be loaded"));
        assert_eq!(messages[0].content, "[Document: old.txt]");
    }

    #[test]
    fn names_stay_inside_their_folder() {
        assert_eq!(safe_name("../../config.toml"), "config.toml");
        assert_eq!(safe_name(r"C:\a\b].pdf"), "b_.pdf");
        assert_eq!(safe_name("a\nb.txt"), "a_b.txt");
        for name in ["", "..", "/", "a/.."] {
            assert_eq!(safe_name(name), "file");
        }
        assert!(safe_name(&format!("{}.pdf", "é".repeat(300))).ends_with(".pdf"));
    }

    #[test]
    fn text_that_only_looks_like_a_file_is_kept() {
        for text in ["[FILE:/tmp/a.pdf] hello", "see [FILE:", "[FILE:a;base64,"] {
            assert_eq!(take(text), (text.to_string(), vec![]));
        }
    }
}
