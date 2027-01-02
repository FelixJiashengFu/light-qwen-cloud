use crate::model::{Conversation, Preferences, Role, Summary, now};
use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use std::{
    cell::RefCell,
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::SystemTime,
};
use uuid::Uuid;

pub const MAX_TRANSCRIPT: usize = 12 * 1024 * 1024;

fn private_dir(p: &Path) -> Result<()> {
    fs::create_dir_all(p)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(p, fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

pub fn atomic_write(file: &Path, bytes: &[u8]) -> Result<()> {
    let mut pending = tempfile::NamedTempFile::new_in(file.parent().context("本地目录无效")?)?;
    pending.write_all(bytes)?;
    pending.as_file().sync_all()?;
    let pending = pending.into_temp_path();
    // On Windows a backup or virus scanner that has the old file open blocks
    // the replacement for a moment.
    let mut tries = if cfg!(windows) { 8 } else { 0 };
    loop {
        match fs::rename(&pending, file) {
            Ok(()) => return Ok(()),
            Err(e) if tries > 0 && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                tries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(60));
            }
            Err(e) => return Err(e.into()),
        }
    }
}

pub fn export_new(path: &Path, text: &str) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("md")),
        "导出文件应以 .md 结尾。"
    );
    let mut opts = OpenOptions::new();
    opts.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = opts
        .open(path)
        .context("不能创建文件，请换用未占用的文件名。")?;
    out.write_all(text.as_bytes())?;
    out.sync_all()?;
    Ok(())
}

pub fn workspace(path: &Path) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "请选择本机项目的绝对路径。");
    let path = dunce::canonicalize(path).context("找不到项目文件夹。")?;
    ensure!(
        path.is_dir() && path.parent().is_some(),
        "请选择具体的项目文件夹。"
    );
    Ok(path)
}
fn bounded_read(path: &Path, limit: usize) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    let metadata = fs::symlink_metadata(path)?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit as u64,
        "记录文件不受支持或过大。"
    );
    File::open(path)?
        .take(limit as u64 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= limit, "记录文件过大。");
    Ok(data)
}

pub(crate) fn data_path(flavor: &str) -> Result<PathBuf> {
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        return Ok(root.join("JiashengFu/LightQwenCloud/data").join(flavor));
    }
    let dirs =
        ProjectDirs::from("com", "JiashengFu", "LightQwenCloud").context("本地应用目录不可用。")?;
    Ok(dirs.data_local_dir().join(flavor))
}

// Process-local only. Avoid parsing every transcript on each project switch.
// Never use a cached title or project path to authorize opening a transcript.
#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    #[cfg(unix)]
    identity: (u64, i64, i64),
}

impl Stamp {
    fn read(meta: &fs::Metadata) -> Option<Self> {
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
            created: meta.created().ok(),
            #[cfg(unix)]
            identity: {
                use std::os::unix::fs::MetadataExt;
                (meta.ino(), meta.ctime(), meta.ctime_nsec())
            },
        })
    }
}

struct CachedSummary {
    stamp: Option<Stamp>,
    project: Option<PathBuf>,
    summary: Summary,
}

pub struct Store {
    pub root: PathBuf,
    sessions: PathBuf,
    summaries: RefCell<HashMap<Uuid, CachedSummary>>,
    _exclusive: File,
}
impl Store {
    pub fn open(flavor: &str) -> Result<Self> {
        Self::at(data_path(flavor)?)
    }
    pub fn at(root: PathBuf) -> Result<Self> {
        private_dir(&root)?;
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .read(true)
            .open(root.join("app.lock"))?;
        lock.try_lock()
            .context("此版本已在运行，请切换到原窗口，或先关闭另一个实例。")?;
        let sessions = root.join("sessions");
        private_dir(&sessions)?;
        Ok(Self {
            root,
            sessions,
            summaries: RefCell::default(),
            _exclusive: lock,
        })
    }
    /// Always returns usable settings. If some could not be read, the original
    /// file is kept next to the new one and the message says so.
    pub fn preferences(&self) -> (Preferences, Option<String>) {
        let path = self.root.join("settings.json");
        if matches!(path.try_exists(), Ok(false)) {
            return Default::default();
        }
        let (prefs, lost) = match bounded_read(&path, 1024 * 1024) {
            Ok(bytes) => Preferences::recover(&bytes),
            Err(_) => (Preferences::default(), true),
        };
        if !lost {
            return (prefs, None);
        }
        const BACKUP: &str = "settings.backup.json";
        let note = if fs::copy(&path, self.root.join(BACKUP)).is_ok() {
            format!("部分本地设置无法识别，已改用默认值。原文件保留为 {BACKUP}。")
        } else {
            "部分本地设置无法识别，已改用默认值。".into()
        };
        (prefs, Some(note))
    }
    pub fn save_preferences(&self, p: &Preferences) -> Result<()> {
        p.validate()?;
        let mut p = p.clone();
        p.mode.reset_yolo();
        atomic_write(
            &self.root.join("settings.json"),
            &serde_json::to_vec_pretty(&p)?,
        )
    }
    fn path(&self, id: Uuid) -> PathBuf {
        self.sessions.join(format!("{id}.json"))
    }
    pub fn save(&self, c: &Conversation) -> Result<()> {
        let mut clean = c.clone();
        for m in &mut clean.messages {
            m.detail.clear();
            m.reasoning.clear();
        }
        // Rounds with only reasoning and operations leave an empty reply.
        clean
            .messages
            .retain(|m| m.role != Role::Assistant || !m.text.trim().is_empty());
        let data = serde_json::to_vec(&clean)?;
        ensure!(
            data.len() <= MAX_TRANSCRIPT,
            "记录达到 12 MiB，请先导出并新建对话。"
        );
        atomic_write(&self.path(c.id), &data).map_err(|e| {
            anyhow::anyhow!(
                "无法保存本地记录。请检查磁盘空间，以及是否有其他程序占用记录文件。（{e}）"
            )
        })?;
        self.summaries.borrow_mut().remove(&c.id);
        Ok(())
    }
    fn read_session(&self, id: Uuid) -> Result<Conversation> {
        let c: Conversation =
            serde_json::from_slice(&bounded_read(&self.path(id), MAX_TRANSCRIPT)?)?;
        ensure!(c.id == id, "记录文件编号不匹配。");
        Ok(c)
    }
    pub fn get(&self, id: Uuid, project: Option<&Path>) -> Result<Conversation> {
        let c = self.read_session(id)?;
        ensure!(c.project.as_deref() == project, "会话与当前项目不匹配。");
        Ok(c)
    }
    pub fn list(&self, project: Option<&Path>) -> Result<Vec<Summary>> {
        let mut items = Vec::new();
        let mut old = self.summaries.take();
        let mut next = HashMap::with_capacity(old.len());
        for e in fs::read_dir(&self.sessions)? {
            let path = e?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let Some(id) = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| Uuid::parse_str(s).ok())
            else {
                continue;
            };
            if path != self.path(id) {
                continue;
            }
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if !meta.is_file() || meta.len() > MAX_TRANSCRIPT as u64 {
                continue;
            }
            let stamp = Stamp::read(&meta);
            let entry = if let Some(hit) = old.remove(&id)
                && stamp.is_some()
                && hit.stamp == stamp
            {
                hit
            } else {
                let Ok(chat) = self.read_session(id) else {
                    continue;
                };
                CachedSummary {
                    stamp,
                    summary: chat.summary(),
                    project: chat.project,
                }
            };
            if entry.project.as_deref() == project {
                items.push(entry.summary.clone());
            }
            next.insert(id, entry);
        }
        self.summaries.replace(next);
        items.sort_by_key(|s| std::cmp::Reverse((s.pinned, s.updated, s.id)));
        Ok(items)
    }
    pub fn rename(&self, id: Uuid, project: Option<&Path>, title: &str) -> Result<()> {
        ensure!(
            !title.trim().is_empty()
                && title.chars().count() <= 80
                && !title.chars().any(char::is_control),
            "名称应为 1 到 80 个字符。"
        );
        let mut c = self.get(id, project)?;
        c.title = crate::access::redact(title.trim());
        c.updated = now();
        self.save(&c)
    }
    pub fn pin(&self, id: Uuid, project: Option<&Path>) -> Result<()> {
        let mut c = self.get(id, project)?;
        c.pinned = !c.pinned;
        self.save(&c)
    }
    pub fn delete(&self, id: Uuid, project: Option<&Path>) -> Result<()> {
        self.get(id, project)?;
        if !self.path(id).try_exists()? {
            bail!("会话已删除。")
        }
        fs::remove_file(self.path(id))?;
        self.summaries.borrow_mut().remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn summary_cache_tracks_disk_changes_without_granting_access() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::at(tmp.path().into())?;
        let a = tmp.path().join("alpha");
        let b = tmp.path().join("beta");
        let mut c = Conversation::new(Some(a.clone()), "auto");
        store.save(&c)?;
        assert_eq!(store.list(Some(&a))?.len(), 1);
        assert!(store.list(Some(&b))?.is_empty());
        assert_eq!(store.summaries.borrow().len(), 1);
        store.rename(c.id, Some(&a), "renamed")?;
        assert_eq!(store.list(Some(&a))?[0].title, "renamed");
        c.project = Some(b.clone());
        c.title = "moved".into();
        atomic_write(&store.path(c.id), &serde_json::to_vec(&c)?)?;
        assert!(store.get(c.id, Some(&a)).is_err());
        assert!(store.list(Some(&a))?.is_empty());
        assert_eq!(store.list(Some(&b))?[0].title, "moved");
        atomic_write(&store.path(c.id), b"broken")?;
        assert!(store.list(Some(&b))?.is_empty());
        assert!(store.summaries.borrow().is_empty());
        store.save(&c)?;
        assert_eq!(store.list(Some(&b))?.len(), 1);
        fs::remove_file(store.path(c.id))?;
        assert!(store.list(Some(&b))?.is_empty());
        assert!(store.summaries.borrow().is_empty());
        Ok(())
    }
    #[test]
    fn isolated_records_and_atomic_replace() -> Result<()> {
        let d = tempfile::tempdir()?;
        let store = Store::at(d.path().into())?;
        assert!(Store::at(d.path().into()).is_err());
        let mut a = Conversation::new(Some(d.path().to_owned()), "auto");
        a.title = "模型".into();
        store.save(&a)?;
        store.rename(a.id, a.project.as_deref(), "记录一")?;
        store.pin(a.id, a.project.as_deref())?;
        assert!(store.get(a.id, None).is_err());
        assert!(store.delete(a.id, None).is_err());
        assert_eq!(store.list(None)?.len(), 0);
        let items = store.list(a.project.as_deref())?;
        assert!(items[0].pinned);
        assert_eq!(items[0].title, "记录一");
        let path = d.path().join("demo.md");
        export_new(&path, "old")?;
        assert!(export_new(&path, "new").is_err());
        assert_eq!(fs::read_to_string(path)?, "old");
        store.delete(a.id, a.project.as_deref())?;
        assert!(store.list(a.project.as_deref())?.is_empty());
        Ok(())
    }

    #[test]
    fn one_bad_setting_does_not_reset_the_others() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::at(tmp.path().into())?;
        let file = tmp.path().join("settings.json");
        let good = r#"{"id":"t1","name":"单位","text":"检查单位"}"#;
        let saved = format!(
            r#"{{"model":"qwen9-future","mode":"Sometimes","dark":true,"max_output":900000,
            "max_rounds":0,"custom_instructions":"用中文","templates":[{good},{{"id":"","name":"","text":""}}]}}"#
        );
        fs::write(&file, &saved)?;
        let (p, note) = store.preferences();
        p.validate()?;
        assert_eq!((p.model.as_str(), p.max_rounds), ("auto", 1));
        assert!(p.dark && p.custom_instructions == "用中文" && p.templates.len() == 1);
        assert!(note.unwrap().contains("settings.backup.json"));
        assert_eq!(
            fs::read_to_string(tmp.path().join("settings.backup.json"))?,
            saved
        );
        store.save_preferences(&p)?;
        assert!(store.preferences().1.is_none());
        for broken in ["", "{", "[]"] {
            fs::write(&file, broken)?;
            let (p, note) = store.preferences();
            assert!(p == Preferences::default() && note.is_some());
        }
        Ok(())
    }

    #[test]
    fn unknown_statistics_do_not_hide_a_conversation() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let store = Store::at(tmp.path().into())?;
        let mut c = Conversation::new(None, "auto");
        c.messages
            .push(crate::model::Message::new(Role::User, "问题"));
        c.messages
            .push(crate::model::Message::new(Role::Assistant, " "));
        store.save(&c)?;
        let mut v: serde_json::Value = serde_json::from_slice(&fs::read(store.path(c.id))?)?;
        assert_eq!(v["messages"].as_array().unwrap().len(), 1);
        v["last_turn"] = serde_json::json!({"thinking":"Galactic"});
        v["scope"] = serde_json::json!("LastCentury");
        fs::write(store.path(c.id), v.to_string())?;
        assert_eq!(store.list(None)?.len(), 1);
        assert!(store.get(c.id, None)?.last_turn.is_none());
        Ok(())
    }
}
