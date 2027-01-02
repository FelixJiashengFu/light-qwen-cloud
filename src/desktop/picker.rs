//! System file dialogs belong to this window but run beside it, so that
//! replies, the status and approvals stay visible while one is open.
use super::*;
use anyhow::Context as _;
use light_qwen_cloud::storage::atomic_write;
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, TryRecvError},
};

pub(super) enum Ask {
    Project {
        then_yolo: bool,
    },
    File,
    /// The text as it was when the export was requested.
    Export {
        chat: Uuid,
        text: String,
    },
}

pub(super) struct Request {
    ask: Ask,
    chat: Uuid,
    project: Option<PathBuf>,
}

#[derive(Default)]
pub(super) struct Picker {
    /// Waits for the next frame, which knows the native window.
    wanted: Option<Request>,
    open: Option<(Request, Receiver<Option<PathBuf>>)>,
}

/// The system dialog has already asked about replacing an existing file.
/// It did not when the name had no extension and `.md` is added here.
fn export_to(path: &Path, text: &str) -> anyhow::Result<()> {
    if path.extension().is_some() {
        return atomic_write(path, text.as_bytes())
            .context("无法写入所选文件，请检查权限或换一个位置。");
    }
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(".md");
    export_new(&path.with_file_name(name), text)
}

impl Desktop {
    pub(super) fn ask_path(&mut self, ask: Ask) {
        if self.picker.wanted.is_some() || self.picker.open.is_some() {
            self.hint("请先完成已打开的文件选择窗口。");
            return;
        }
        self.picker.wanted = Some(Request {
            ask,
            chat: self.app.chat.id,
            project: self.app.chat.project.clone(),
        });
    }

    pub(super) fn show_picker(&mut self, ctx: &Context, frame: &eframe::Frame) {
        let Some(request) = self.picker.wanted.take() else {
            return;
        };
        let mut dialog = rfd::AsyncFileDialog::new().set_parent(frame);
        if let Some(project) = &request.project {
            dialog = dialog.set_directory(project);
        }
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        let done = move |path| {
            let _ = tx.send(path);
            ctx.request_repaint();
        };
        // macOS needs the dialog to be created here and not on the thread.
        match &request.ask {
            Ask::Project { .. } => {
                wait(dialog.set_title("选择信任的项目文件夹").pick_folder(), done)
            }
            Ask::File => wait(dialog.set_title("引用项目内的文本文件").pick_file(), done),
            Ask::Export { chat, .. } => {
                let name = format!(
                    "QwenCloud-{}-{}.md",
                    chrono::Local::now().format("%Y%m%d-%H%M"),
                    &chat.to_string()[..8]
                );
                wait(
                    dialog
                        .set_title("导出对话正文")
                        .add_filter("Markdown", &["md"])
                        .set_file_name(name)
                        .save_file(),
                    done,
                )
            }
        }
        self.picker.open = Some((request, rx));
    }

    pub(super) fn poll_picker(&mut self) {
        let Some((_, answer)) = &self.picker.open else {
            return;
        };
        let path = match answer.try_recv() {
            Ok(path) => path,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        if let Some((request, _)) = self.picker.open.take()
            && let Some(path) = path
        {
            self.picked(request, &path);
        }
    }

    fn picked(&mut self, request: Request, path: &Path) {
        match request.ask {
            Ask::Project { .. } if self.busy() => self.hint("请等待本轮结束。"),
            Ask::Project { then_yolo } => {
                self.select_project(path);
                if then_yolo && self.app.chat.project.is_some() && self.overlay.is_none() {
                    self.open(Overlay::Yolo(self.app.chat.id));
                }
            }
            Ask::File => {
                if self.app.chat.id == request.chat && self.app.chat.project == request.project {
                    self.preview_file(path);
                } else {
                    self.hint("对话已切换，请重新选择要引用的文件。");
                }
            }
            Ask::Export { text, .. } => {
                if self.done(export_to(path, &text)).is_some() {
                    if matches!(self.overlay, Some(Overlay::Manage(_))) {
                        self.close();
                    }
                    self.success("已导出 Markdown。");
                }
            }
        }
    }

    /// Answer the dialog that would have opened.
    #[cfg(test)]
    pub(super) fn answer_picker(&mut self, path: &Path) {
        let request = self.picker.wanted.take().expect("no dialog was requested");
        self.picked(request, path);
    }
    #[cfg(test)]
    pub(super) fn picker_wanted(&self) -> bool {
        self.picker.wanted.is_some()
    }
}

fn wait(
    dialog: impl Future<Output = Option<rfd::FileHandle>> + Send + 'static,
    done: impl FnOnce(Option<PathBuf>) + Send + 'static,
) {
    std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let file = runtime.ok().and_then(|r| r.block_on(dialog));
        done(file.map(|f| f.path().to_owned()));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exporting_replaces_only_a_file_the_system_asked_about() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("记录.md");
        std::fs::write(&file, "旧").unwrap();
        export_to(&file, "新").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "新");
        // `记录` becomes `记录.md`, which nobody agreed to replace.
        assert!(export_to(&temp.path().join("记录"), "更新").is_err());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "新");
        export_to(&temp.path().join("v0.5 说明"), "文").unwrap();
        export_to(&temp.path().join("另存"), "文").unwrap();
        assert!(temp.path().join("另存.md").is_file());
        let missing = export_to(&temp.path().join("没有/记录.md"), "文");
        assert!(missing.unwrap_err().to_string().contains("无法写入"));
    }
}
