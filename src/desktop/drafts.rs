//! Unsent text. Kept per conversation and, until the first message is sent,
//! per project, because an empty conversation has no record to return to.
use light_qwen_cloud::{
    access::{has_plan_key, redact},
    model::now,
    storage::atomic_write,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};
use uuid::Uuid;

const MAX_DRAFTS: usize = 50;
const MAX_BYTES: usize = 2 * 1024 * 1024;
/// Write after a pause in typing, not on every key.
const PAUSE: Duration = Duration::from_millis(1200);

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Place {
    Chat(Uuid),
    New(Option<PathBuf>),
}

#[derive(Clone, Serialize, Deserialize)]
struct Draft {
    place: Place,
    text: String,
    at: i64,
}

#[derive(Default)]
pub(super) struct Drafts {
    /// None keeps everything in memory only.
    file: Option<PathBuf>,
    /// The most recently edited draft comes last.
    items: Vec<Draft>,
    changed: Option<Instant>,
    /// The last write failed. The next edit or the exit tries again.
    unsaved: bool,
}

impl Drafts {
    pub fn load(root: &Path) -> Self {
        let file = root.join("drafts.json");
        Self {
            items: read(&file).unwrap_or_default(),
            file: Some(file),
            ..Self::default()
        }
    }
    pub fn get(&self, place: &Place) -> String {
        self.items
            .iter()
            .find(|d| d.place == *place)
            .map(|d| d.text.clone())
            .unwrap_or_default()
    }
    /// Called for the open conversation on every frame.
    pub fn put(&mut self, place: &Place, text: &str) {
        let blank = text.trim().is_empty();
        match self.items.iter().position(|d| d.place == *place) {
            Some(i) if !blank && self.items[i].text == text => return,
            Some(i) => {
                self.items.remove(i);
            }
            None if blank => return,
            None => {}
        }
        if !blank {
            self.items.push(Draft {
                place: place.clone(),
                text: text.to_owned(),
                at: now(),
            });
        }
        let extra = self.items.len().saturating_sub(MAX_DRAFTS);
        self.items.drain(..extra);
        self.changed = Some(Instant::now());
    }
    pub fn forget(&mut self, place: &Place) {
        self.put(place, "");
    }
    /// Time left until the next write is due.
    pub fn due(&self) -> Option<Duration> {
        self.changed.map(|at| PAUSE.saturating_sub(at.elapsed()))
    }
    pub fn save(&mut self) -> anyhow::Result<()> {
        if self.changed.take().is_none() && !self.unsaved {
            return Ok(());
        }
        let Some(file) = &self.file else {
            return Ok(());
        };
        let mut room = MAX_BYTES;
        let mut kept = Vec::new();
        for d in self.items.iter().rev().filter(|d| storable(d)) {
            // One very long text must not push out all the others.
            let Some(left) = room.checked_sub(d.text.len()) else {
                continue;
            };
            room = left;
            kept.push(d);
        }
        kept.reverse();
        let result = atomic_write(file, &serde_json::to_vec(&kept)?);
        self.unsaved = result.is_err();
        result
    }
}

/// A draft that may hold a key stays in memory and never reaches the disk.
fn storable(d: &Draft) -> bool {
    let path_ok = match &d.place {
        Place::New(Some(path)) => path.to_str().is_some(),
        _ => true,
    };
    path_ok && !has_plan_key(&d.text) && redact(&d.text) == d.text
}

fn read(file: &Path) -> Option<Vec<Draft>> {
    // JSON escapes can make the file longer than the text in it.
    let limit = MAX_BYTES as u64 * 6 + 64 * 1024;
    let meta = std::fs::symlink_metadata(file).ok()?;
    if !meta.is_file() || meta.len() > limit {
        return None;
    }
    let mut data = Vec::new();
    File::open(file)
        .ok()?
        .take(limit)
        .read_to_end(&mut data)
        .ok()?;
    let mut items: Vec<Draft> = serde_json::from_slice(&data).ok()?;
    items.retain(|d| !d.text.trim().is_empty() && storable(d));
    let extra = items.len().saturating_sub(MAX_DRAFTS);
    items.drain(..extra);
    Some(items)
}

/// Keep both texts when one has to move to a place that already has a draft.
pub(super) fn join(first: String, second: &str) -> String {
    if first.trim().is_empty() {
        second.to_owned()
    } else if second.trim().is_empty() || first.trim() == second.trim() {
        first
    } else {
        format!("{}\n\n{second}", first.trim_end())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_survive_a_restart_but_keys_never_reach_the_disk() {
        let temp = tempfile::tempdir().unwrap();
        let chat = Place::Chat(Uuid::new_v4());
        let fresh = Place::New(Some(temp.path().join("项目")));
        let secret = Place::New(None);
        let mut a = Drafts::load(temp.path());
        a.put(&chat, "第一段\n第二段");
        a.put(&fresh, "还没发送");
        a.put(&secret, "sk-sp-SYNTHETIC-draft-value");
        assert!(a.due().is_some());
        a.save().unwrap();
        assert!(a.due().is_none());
        assert!(a.get(&secret).contains("SYNTHETIC"));
        let disk = std::fs::read_to_string(temp.path().join("drafts.json")).unwrap();
        assert!(!disk.contains("SYNTHETIC"));
        let mut b = Drafts::load(temp.path());
        assert_eq!(b.get(&chat), "第一段\n第二段");
        assert_eq!(b.get(&fresh), "还没发送");
        assert_eq!(b.get(&secret), "");
        b.forget(&chat);
        b.save().unwrap();
        assert_eq!(Drafts::load(temp.path()).get(&chat), "");
    }

    #[test]
    fn damaged_or_crowded_files_do_not_stop_the_app() {
        let temp = tempfile::tempdir().unwrap();
        std::fs::write(temp.path().join("drafts.json"), "{broken").unwrap();
        let mut d = Drafts::load(temp.path());
        let places: Vec<_> = (0..MAX_DRAFTS + 5)
            .map(|_| Place::Chat(Uuid::new_v4()))
            .collect();
        for (i, p) in places.iter().enumerate() {
            d.put(p, &format!("草稿 {i}"));
        }
        d.save().unwrap();
        let d = Drafts::load(temp.path());
        assert_eq!(d.get(&places[0]), "");
        assert_eq!(d.get(&places[5]), "草稿 5");
        assert_eq!(d.get(&places[MAX_DRAFTS + 4]), "草稿 54");
    }

    #[test]
    fn a_very_long_text_does_not_push_out_the_others() {
        let temp = tempfile::tempdir().unwrap();
        let (old, new) = (Place::Chat(Uuid::new_v4()), Place::Chat(Uuid::new_v4()));
        let mut d = Drafts::load(temp.path());
        d.put(&old, "较早的草稿");
        d.put(&Place::New(None), &"x".repeat(MAX_BYTES + 1));
        d.put(&new, "较新的草稿");
        d.save().unwrap();
        let back = Drafts::load(temp.path());
        assert_eq!(back.get(&old), "较早的草稿");
        assert_eq!(back.get(&new), "较新的草稿");
    }

    #[test]
    fn a_failed_write_is_repeated_later() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("drafts.json");
        // A folder with this name stands for a file that cannot be replaced.
        std::fs::create_dir(&file).unwrap();
        std::fs::write(file.join("占用"), "").unwrap();
        let place = Place::New(None);
        let mut d = Drafts::load(temp.path());
        d.put(&place, "还没发送");
        assert!(d.save().is_err());
        // Not on a timer, which would bring back an error that was closed.
        assert!(d.due().is_none());
        assert!(d.save().is_err());
        std::fs::remove_dir_all(&file).unwrap();
        d.save().unwrap();
        assert_eq!(Drafts::load(temp.path()).get(&place), "还没发送");
    }

    #[test]
    fn joining_keeps_both_texts() {
        assert_eq!(join(String::new(), "新"), "新");
        assert_eq!(join("旧".into(), ""), "旧");
        assert_eq!(join("相同".into(), "相同"), "相同");
        assert_eq!(join("旧\n".into(), "新"), "旧\n\n新");
    }
}
