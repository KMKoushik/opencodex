use super::*;
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::mpsc::{SyncSender, sync_channel},
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub dark: Option<bool>,
    pub themes: [usize; 2],
    pub colors: [[Option<u32>; 3]; 2],
    pub contrast: [Option<u8>; 2],
    pub font: u8,
    pub terminal_right: bool,
    pub open_in_app: Option<String>,
    pub notifications: [bool; 3],
    pub sidebar_hidden: bool,
    pub focus: bool,
    pub excluded: Vec<String>,
    pub pinned_ids: Vec<String>,
    pub opened: Vec<String>,
    pub selected: Option<String>,
    pub tray_open: bool,
    pub panel_width: u16,
    pub tree_width: u16,
    pub tree_hidden: bool,
    pub diff_split: bool,
    pub terminal_height: u16,
    pub task_assignee: u8,
}
#[derive(Serialize, Deserialize)]
struct SavedDraft {
    agent: Option<String>,
    #[serde(default)]
    checkout: Option<super::checkout::Choice>,
    #[serde(default)]
    comments: Vec<super::review::Comment>,
    key: String,
    text: String,
    model: Option<Model>,
    files: Vec<Attachment>,
    mentions: Vec<suggest::Mention>,
}
#[derive(Default, Serialize, Deserialize)]
pub struct Snapshot {
    #[serde(default)]
    layouts: Vec<crate::workbench::Layout>,
    #[serde(default)]
    browser: Vec<crate::browser::Layout>,
    prefs: Preferences,
    drafts: Vec<SavedDraft>,
    models: Vec<(String, Model)>,
    variants: Vec<Model>,
    #[serde(default)]
    usage: models::Usage,
}
#[derive(Default)]
pub struct Persistence {
    writer: Option<(SyncSender<Snapshot>, JoinHandle<()>)>,
    stamp: (u64, u64, u64),
    expanded: bool,
    prefs: Preferences,
    due: Option<Instant>,
    pub(super) dirty: bool,
}
const MAX: u64 = 128 * 1024 * 1024;
fn save(path: &Path, snapshot: Snapshot) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
    let mut f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        let mut buf = io::BufWriter::new(&mut f);
        serde_json::to_writer(&mut buf, &snapshot)?;
        buf.flush()?;
        drop(buf);
        if f.metadata()?.len() > MAX {
            return Err(io::Error::other("Draft storage exceeds 128 MiB"));
        }
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
impl Persistence {
    pub fn home(headless: bool) -> Option<PathBuf> {
        if let Some(home) = std::env::var_os("OPENCODEX_RUNE_HOME") {
            return Some(home.into());
        }
        if headless {
            return None;
        }
        Some(
            PathBuf::from(std::env::var_os("HOME")?)
                .join("Library/Application Support/dev.opencodex.rune"),
        )
    }
    pub fn load(home: Option<PathBuf>) -> crate::Result<Option<(PathBuf, Snapshot)>> {
        let Some(dir) = home else { return Ok(None) };
        let path = dir.join("workspace.json");
        let data = match fs::File::open(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Snapshot::default(),
            Err(e) => return Err(e.to_string()),
            Ok(file) => {
                if file.metadata().map_err(|e| e.to_string())?.len() > MAX {
                    return Err("Workspace preferences exceed 128 MiB".into());
                }
                serde_json::from_reader(io::BufReader::new(file)).map_err(|e| e.to_string())?
            }
        };
        Ok(Some((path, data)))
    }
}
impl State {
    pub fn restore(&mut self, loaded: crate::Result<Option<(PathBuf, Snapshot)>>) {
        let (path, saved) = match loaded {
            Ok(Some(v)) => v,
            Ok(None) => return,
            Err(e) => {
                eprintln!("Cannot restore preferences: {e}");
                return;
            }
        };
        self.prefs = saved.prefs;
        self.pages.restore(saved.browser);
        self.panel.restore_layouts(saved.layouts);
        self.hidden = self.prefs.sidebar_hidden;
        self.drafts.variants = saved.variants;
        self.drafts.usage = saved.usage;
        self.drafts.project_models = saved.models;
        for item in saved.drafts {
            let mut draft = Draft {
                agent: item.agent,
                checkout: item.checkout,
                editor: TextEdit::new(item.text),
                model: item.model,
                files: item.files,
                comments: item.comments,
                mentions: item.mentions,
                ..Default::default()
            };
            draft.refresh_mentions();
            self.drafts.others.insert(item.key, draft);
        }
        let (tx, rx) = sync_channel(1);
        let (sender, wake) = (self.tx.clone(), self.wake.clone());
        let worker = std::thread::spawn(move || {
            while let Ok(snapshot) = rx.recv() {
                if let Err(e) = save(&path, snapshot) {
                    let msg = format!("Could not save drafts: {e}");
                    eprintln!("{msg}");
                    let _ = sender.try_send(Box::new(move |s| s.drafts.current.error = Some(msg)));
                    wake()
                }
            }
        });
        self.store.writer = Some((tx, worker));
        self.store.prefs = self.prefs.clone();
    }
    pub fn font_size(&self) -> f32 {
        if (12..=20).contains(&self.prefs.font) {
            self.prefs.font as f32
        } else {
            14.
        }
    }
    fn snapshot_drafts(&self) -> Snapshot {
        let drafts = &self.drafts;
        let mut prefs = self.prefs.clone();
        prefs.sidebar_hidden = self.hidden;
        Snapshot {
            layouts: self.saved_layouts(),
            browser: self.pages.saved(self.browser.as_ref()),
            prefs,
            models: drafts.project_models.clone(),
            variants: drafts.variants.clone(),
            usage: drafts.usage.clone(),
            drafts: std::iter::once((&drafts.key, &drafts.current))
                .chain(&drafts.others)
                .filter(|(_, d)| {
                    !d.editor.text.is_empty()
                        || !d.files.is_empty()
                        || d.model.is_some()
                        || d.agent.is_some()
                        || !d.comments.is_empty()
                })
                .map(|(key, d)| SavedDraft {
                    agent: d.agent.clone(),
                    checkout: d.checkout.clone(),
                    key: key.clone(),
                    text: d.editor.text.to_string(),
                    model: d.model.clone(),
                    files: d.files.clone(),
                    comments: d.comments.clone(),
                    mentions: d.mentions.clone(),
                })
                .collect(),
        }
    }
    pub fn persist(&mut self, tx: &mut Tx) {
        self.store.dirty |= self.panel.take_layout_dirty()
            || self.store.expanded != self.panel.files.expanded_panel;
        self.store.expanded = self.panel.files.expanded_panel;
        self.store.dirty |= std::mem::take(&mut self.pages.dirty);
        if self.store.writer.is_none() {
            return;
        }
        self.prefs.sidebar_hidden = self.hidden;
        let side = self
            .children
            .id()
            .and_then(|id| self.drafts.others.get(id))
            .map_or(0, |d| d.revision);
        let stamp = (self.generation, self.drafts.current.revision, side);
        if self.store.stamp.0 == 0 {
            self.store.stamp = (self.generation, 0, 0)
        }
        if stamp != self.store.stamp || self.store.prefs != self.prefs || self.store.dirty {
            self.store.dirty = false;
            self.store.stamp = stamp;
            self.store.prefs = self.prefs.clone();
            self.store.due = Some(Instant::now() + Duration::from_millis(400));
        }
        if let Some(at) = self.store.due {
            let wait = at.saturating_duration_since(Instant::now());
            if !wait.is_zero() {
                tx.wake_after(wait);
                return;
            }
            let pending = self
                .store
                .writer
                .as_ref()
                .unwrap()
                .0
                .try_send(self.snapshot_drafts())
                .is_err();
            self.store.due = None;
            if pending {
                self.store.dirty = true;
                tx.wake_after(Duration::from_millis(400))
            }
        }
    }
}
impl Drop for State {
    fn drop(&mut self) {
        if let Some((tx, worker)) = self.store.writer.take() {
            if self.store.due.is_some()
                || self.store.dirty
                || self.pages.dirty
                || self.panel.take_layout_dirty()
                || self.store.expanded != self.panel.files.expanded_panel
                || self.generation != self.store.stamp.0
                || self.prefs != self.store.prefs
                || self.drafts.current.revision != self.store.stamp.1
            {
                let _ = tx.send(self.snapshot_drafts());
            }
            drop(tx);
            let _ = worker.join();
        }
    }
}
