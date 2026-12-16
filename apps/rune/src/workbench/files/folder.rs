use super::*;
use objc2_foundation::NSString;

fn name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}
fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) => "/",
        Some((dir, _)) => dir,
        None => "",
    }
}
fn image(path: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str(),
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "svg" | "heic" | "bmp" | "ico"
    )
}
fn media(path: &str) -> bool {
    image(path)
        || matches!(
            path.rsplit('.')
                .next()
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "mp4" | "m4v" | "mov" | "webm" | "pdf"
        )
}

// Prepare native collation keys once on the listing worker. The stepper uses
// the unfiltered directory, even when only a search result is in the tree.
fn sorted(items: impl Iterator<Item = (String, bool)>) -> Vec<(String, bool)> {
    let mut keys: Vec<_> = items
        .map(|(path, dir)| (NSString::from_str(name(&path)), path, dir))
        .collect();
    keys.sort_by(|a, b| {
        b.2.cmp(&a.2)
            .then_with(|| a.0.localizedStandardCompare(&b.0).into())
    });
    keys.into_iter().map(|(_, path, dir)| (path, dir)).collect()
}
pub struct Listing {
    entries: Vec<(String, bool)>,
    subtitle: String,
}
impl Listing {
    pub fn qualify(&mut self, base: &str) {
        for (path, _) in &mut self.entries {
            *path = format!("{}/{path}", base.trim_end_matches('/'))
        }
    }
    pub fn read(value: &Value) -> Result<Self> {
        let mut entries = Vec::new();
        for item in value["entries"]
            .as_array()
            .ok_or("Missing directory listing")?
        {
            entries.push((
                listed_path(item, "path")?.trim_end_matches('/').to_owned(),
                item["type"] == "directory",
            ));
        }
        let folders = entries.iter().filter(|e| e.1).count();
        let mut subtitle = [(folders, "folder"), (entries.len() - folders, "file")]
            .into_iter()
            .filter(|(n, _)| *n != 0)
            .map(|(n, s)| format!("{n} {s}{}", if n == 1 { "" } else { "s" }))
            .collect::<Vec<_>>()
            .join(", ");
        if entries.is_empty() {
            subtitle = "Empty folder".into()
        }
        if value["truncated"] == true {
            subtitle.push_str(" (first 1,000 shown)")
        }
        Ok(Self {
            entries: sorted(entries.into_iter()),
            subtitle,
        })
    }
    pub fn view(&self, s: &State, t: Theme, path: &str) -> El {
        let title = name(path);
        let header = row()
            .w_full()
            .h(20.)
            .px(8.)
            .center_y()
            .gap(8.)
            .child(symbol(&glyph::Folder01, 16., t.muted))
            .child(label(title, 14., 600., t.ink).shrink())
            .child(label(&self.subtitle, 12., 400., t.secondary));
        let rows = preview::list_view(s, self.entries.len(), move |s, i| {
            let Some(Document::Directory(list)) = s.document() else {
                return el();
            };
            let Some((path, dir)) = list.entries.get(i) else {
                return el();
            };
            let icon = if *dir {
                &glyph::Folder01
            } else if image(path) {
                &glyph::Image01
            } else {
                &glyph::File01
            };
            let path = path.clone();
            t.button(&format!("entry-{i}"), name(&path))
                .help(path.clone())
                .px(8.)
                .w_full()
                .child(symbol(icon, 15., t.muted))
                .child(label(name(&path), 13., 400., t.ink).shrink())
                .on_press(move |s: &mut State| s.browse_entry(path.clone()))
        });
        col()
            .role("region")
            .label(format!("Folder {title}"))
            .w_full()
            .h(0.)
            .grow(1.)
            .padding(16.)
            .gap(10.)
            .child(header)
            .child(rows)
    }
}

pub(super) struct Navigation {
    parent: String,
    paths: Vec<String>,
    index: BTreeMap<String, usize>,
}
impl State {
    fn browse_entry(&mut self, path: String) {
        let f = &mut self.panel.files;
        f.preview = None;
        f.browsed.insert(path.clone());
        let page = Page::Document(path, false);
        self.show(page.clone());
        self.panel.files.pin(&page);
    }
    fn step_path(&self) -> Option<&str> {
        let Page::Document(path, false) = self.panel.page.as_ref()? else {
            return None;
        };
        (self.panel.files.browsed.contains(path) || media(path)).then_some(path)
    }
    pub(super) fn load_steps(&mut self) {
        let Some(path) = self.step_path() else { return };
        let folder = parent(path).to_owned();
        let f = &self.panel.files;
        if f.refreshing
            || f.read.is_busy()
            || f.steps.is_busy()
            || f.folder.as_ref().is_some_and(|n| n.parent == folder)
        {
            return;
        }
        let cached = f.tree.cache.get(&folder).cloned();
        let dir = f.directory.clone();
        self.latest(
            |s| &s.panel.files.steps,
            move |api| {
                let entries = if let Some(items) = cached {
                    items
                        .iter()
                        .filter(|e| !e.folder)
                        .map(|e| (e.path.clone(), false))
                        .collect()
                } else {
                    let external = folder.starts_with('/');
                    let mut params = vec![(
                        "directory",
                        if external {
                            folder.as_str()
                        } else {
                            dir.as_str()
                        },
                    )];
                    if !external && !folder.is_empty() {
                        params.push(("path", &folder))
                    }
                    let mut files = Vec::new();
                    for entry in list(api, "/workspace/files", &params)? {
                        if entry["type"] == "file" {
                            let path = listed_path(&entry, "path")?;
                            files.push((
                                if external {
                                    format!("{}/{path}", folder.trim_end_matches('/'))
                                } else {
                                    path
                                },
                                false,
                            ))
                        }
                    }
                    files
                };
                let paths: Vec<_> = sorted(entries.into_iter())
                    .into_iter()
                    .map(|v| v.0)
                    .collect();
                let index = paths
                    .iter()
                    .enumerate()
                    .map(|(i, path)| (path.clone(), i))
                    .collect();
                Ok(Navigation {
                    parent: folder,
                    paths,
                    index,
                })
            },
            |s, reply| match reply {
                Ok(nav) => s.panel.files.folder = Some(nav),
                Err(e) => s.panel.files.error = Some(e),
            },
        );
    }
    fn position(&self) -> Option<(&Navigation, usize)> {
        let path = self.step_path()?;
        let nav = self.panel.files.folder.as_ref()?;
        Some((nav, *nav.index.get(path)?))
    }
    fn step_file(&mut self, delta: isize) -> bool {
        let Some((nav, i)) = self.position() else {
            return false;
        };
        let Some(next) = i
            .checked_add_signed(delta)
            .and_then(|j| nav.paths.get(j))
            .cloned()
        else {
            return false;
        };
        let path = nav.paths[i].clone();
        let page = Page::Document(next.clone(), false);
        let f = &mut self.panel.files;
        let Some(index) = f
            .tabs
            .iter()
            .position(|p| Some(p) == self.panel.page.as_ref())
        else {
            return false;
        };
        let (base, relative) = target(&f.directory, &path);
        if self.edits.dirty(base, relative) {
            self.browse_entry(next);
            return true;
        }
        f.browsed.remove(&path);
        f.browsed.insert(next);
        let preview = f.preview.as_ref() == Some(&f.tabs[index]);
        if f.tabs.contains(&page) {
            f.tabs.remove(index);
            if preview {
                f.preview = None
            }
        } else {
            f.tabs[index] = page.clone();
            if preview {
                f.preview = Some(page.clone())
            }
        }
        self.show(page);
        true
    }
    pub fn folder_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if !matches!(e.key, rune::Key::Left | rune::Key::Right)
            || e.mods.cmd
            || e.mods.alt
            || e.mods.ctrl
            || e.mods.shift
            || tx.text_focused()
            || (tx.focused().is_some() && !tx.focus_within("file-content"))
        {
            return false;
        }
        self.step_file(if e.key == rune::Key::Left { -1 } else { 1 })
    }
}
pub(super) fn stepper(s: &State, t: Theme, w: f32) -> Option<El> {
    let (nav, i) = s.position()?;
    let total = nav.paths.len();
    if total < 2 {
        return None;
    }
    let button = |key, title, icon, delta, disabled| {
        t.icon(key, title, icon)
            .disabled(disabled)
            .opacity(if disabled { 0.4 } else { 1. })
            .on_press(move |s: &mut State| {
                s.step_file(delta);
            })
    };
    let mut bar = row()
        .role("group")
        .label("Files in this folder")
        .center_y()
        .gap(2.)
        .child(button(
            "previous-file",
            "Previous file (←)",
            &glyph::ArrowLeft01,
            -1,
            i == 0,
        ));
    if w > 385. {
        bar = bar.child(row().min_w(52.).center().child(label(
            &format!("{} of {total}", i + 1),
            12.,
            400.,
            t.secondary,
        )))
    }
    Some(bar.child(button(
        "next-file",
        "Next file (→)",
        &glyph::ArrowRight01,
        1,
        i + 1 == total,
    )))
}
