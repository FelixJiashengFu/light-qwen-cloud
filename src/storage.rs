use crate::model::{Conversation, Preferences, Summary, now};
use anyhow::{Context, Result, bail, ensure};
use directories::ProjectDirs;
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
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
    pending.persist(file)?;
    Ok(())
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

pub struct Store {
    pub root: PathBuf,
    sessions: PathBuf,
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
            _exclusive: lock,
        })
    }
    pub fn preferences(&self) -> Result<Preferences> {
        let path = self.root.join("settings.json");
        if !path.try_exists()? {
            return Ok(Preferences::default());
        }
        let mut p: Preferences =
            serde_json::from_slice(&bounded_read(&path, 256 * 1024)?).context("本地设置损坏。")?;
        p.normalize_loaded();
        p.validate()?;
        Ok(p)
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
        }
        let data = serde_json::to_vec(&clean)?;
        ensure!(
            data.len() <= MAX_TRANSCRIPT,
            "记录达到 12 MiB，请先导出并新建对话。"
        );
        atomic_write(&self.path(c.id), &data).context("无法保存本地记录，请检查可用磁盘空间。")
    }
    pub fn get(&self, id: Uuid, project: Option<&Path>) -> Result<Conversation> {
        let c: Conversation =
            serde_json::from_slice(&bounded_read(&self.path(id), MAX_TRANSCRIPT)?)?;
        ensure!(
            c.id == id && c.project.as_deref() == project,
            "会话与当前项目不匹配。"
        );
        Ok(c)
    }
    pub fn list(&self, project: Option<&Path>) -> Result<Vec<Summary>> {
        let mut items = Vec::new();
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
            if let Ok(c) = self.get(id, project) {
                items.push(c.summary())
            }
        }
        items.sort_by_key(|s| std::cmp::Reverse((s.pinned, s.updated)));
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
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
}
