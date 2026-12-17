use super::*;
use rune::{Cx, Key, KeyEvent, TextEdit, TextStyle, Tx, text_input};
use std::collections::VecDeque;

// Only visible projects request images. The network client is independent
// of the gateway client; never forward a gateway header to an icon host.
#[derive(Default)]
pub(super) struct Icons {
    pixels: HashMap<usize, rune::Pixels>,
    revision: HashMap<usize, u64>,
    requested: HashSet<usize>,
    queue: VecDeque<usize>,
    running: usize,
}
impl Icons {
    pub(super) fn get(&self, i: usize) -> Option<&rune::Pixels> {
        self.pixels.get(&i)
    }
    pub(super) fn revision(&self, i: usize) -> u64 {
        self.revision.get(&i).copied().unwrap_or_default()
    }
    pub(super) fn invalidate(&mut self, i: usize) {
        *self.revision.entry(i).or_default() += 1;
        self.requested.remove(&i);
        self.queue.retain(|&n| n != i);
        self.pixels.remove(&i);
    }
}
pub(crate) fn bitmap(src: &str) -> Option<rune::Pixels> {
    use base64::prelude::*;
    let bytes = if let Some(data) = src.strip_prefix("data:image/") {
        let (_, raw) = data.split_once(";base64,")?;
        if raw.len() > 4 * 1024 * 1024 {
            return None;
        }
        BASE64_STANDARD.decode(raw).ok()?
    } else {
        let url = url::Url::parse(src).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(std::time::Duration::from_secs(5)))
            .max_redirects(3)
            .build()
            .into();
        agent
            .get(url.as_str())
            .header("Accept", "image/*")
            .call()
            .ok()?
            .body_mut()
            .with_config()
            .limit(3 * 1024 * 1024)
            .read_to_vec()
            .ok()?
    };
    let (w, h, rgba) = rune::raster_rgba_contain(&bytes, 72, 72, Default::default()).ok()?;
    Some(rune::Pixels::from_rgba(w, h, rgba))
}
impl State {
    pub(super) fn fetch_icon(&mut self, i: usize) {
        let icons = &mut self.sidebar.icons;
        if icons.requested.insert(i) {
            icons.queue.push_back(i);
            self.start_icons()
        }
    }
    fn start_icons(&mut self) {
        while self.sidebar.icons.running < 3 {
            let icons = &mut self.sidebar.icons;
            let Some(i) = icons.queue.pop_front() else {
                return;
            };
            let Some(src) = self
                .sidebar
                .projects
                .get(i)
                .and_then(Project::image)
                .map(str::to_owned)
            else {
                continue;
            };
            let version = icons.revision(i);
            icons.running += 1;
            self.work(
                move || Ok(bitmap(&src)),
                move |s, res| {
                    let icons = &mut s.sidebar.icons;
                    icons.running -= 1;
                    if version == icons.revision(i)
                        && let Ok(Some(pixels)) = res
                    {
                        icons.pixels.insert(i, pixels);
                        s.sidebar.version += 1
                    }
                    if !s.headless {
                        s.start_icons()
                    }
                },
            )
        }
    }
}

#[derive(Default)]
pub struct Picker {
    pub read: rune::Latest<crate::Update>,
    input: TextEdit,
    menu: bool,
    dialog: bool,
    choices: Vec<Option<usize>>,
    parent: String,
    folders: Vec<String>,
    visible: usize,
    matches: Vec<usize>,
    active: Option<usize>,
    notice: Option<String>,
    error: Option<String>,
    pending: bool,
    epoch: u64,
}
impl Picker {
    pub fn reset(&mut self) {
        self.read.cancel();
        *self = Self {
            epoch: self.epoch + 1,
            ..Default::default()
        };
    }
    fn hide_matches(&mut self) {
        self.read.cancel();
        self.parent.clear();
        self.folders.clear();
        self.visible = 0;
        self.matches.clear();
        self.active = None;
        self.notice = None;
    }
    fn filter(&mut self) {
        let Some(name) = self.input.text.strip_prefix(&self.parent) else {
            return;
        };
        let q = name.to_lowercase();
        let mut ranked = Vec::new();
        self.visible = 0;
        for (i, folder) in self.folders.iter().enumerate() {
            if !q.starts_with('.') && folder.starts_with('.') {
                continue;
            }
            self.visible += 1;
            if q.is_empty() {
                ranked.push((0, i));
                if ranked.len() == 50 {
                    break;
                }
            } else {
                let name = folder.to_lowercase();
                let mut rest = name.as_str();
                let mut score = 0;
                let mut found = true;
                for ch in q.chars() {
                    let Some(pos) = rest.find(ch) else {
                        found = false;
                        break;
                    };
                    score += pos;
                    rest = &rest[pos + ch.len_utf8()..];
                }
                if found {
                    ranked.push((score, i))
                }
            }
        }
        if ranked.len() > 50 {
            ranked.select_nth_unstable(50);
            ranked.truncate(50)
        }
        ranked.sort_unstable();
        self.matches = ranked.into_iter().map(|(_, i)| i).collect();
        self.active = (!q.is_empty() && !self.matches.is_empty()).then_some(0);
        self.notice = self.matches.is_empty().then(|| {
            if self.visible == 0 {
                "No folders here".into()
            } else {
                "No matching folders".into()
            }
        });
    }
    fn path(&self, n: usize) -> Option<String> {
        Some(format!(
            "{}{}",
            self.parent,
            self.folders[*self.matches.get(n)?]
        ))
    }
}
impl Sidebar {
    pub fn is_open(&self, i: usize) -> bool {
        self.opened.contains(&i)
    }
    fn filter_projects(&mut self) {
        let p = &mut self.picker;
        let path = p.input.text.trim();
        let q = path.to_lowercase();
        let mut choices: Vec<_> = self
            .projects
            .iter()
            .enumerate()
            .filter(|(i, v)| !v.id.is_empty() || self.opened.contains(i))
            .filter(|(_, v)| {
                q.is_empty()
                    || v.title().to_lowercase().contains(&q)
                    || v.canonical.to_lowercase().contains(&q)
            })
            .map(|(i, _)| Some(i))
            .collect();
        choices.sort_by_key(|v| {
            let t = &self.projects[v.unwrap()].time;
            std::cmp::Reverse(t.active.or(t.updated).unwrap_or_default())
        });
        if (path.contains(['/', '\\']) || path.starts_with(['.', '~']))
            && !self.projects.iter().any(|v| v.canonical == path)
        {
            choices.push(None)
        }
        p.active = (!choices.is_empty()).then_some(0);
        p.choices = choices;
    }
}
impl State {
    pub fn add_folder(&mut self, tx: &mut Tx) {
        self.sidebar.picker.reset();
        self.sidebar.picker.dialog = true;
        tx.focus_when_shown("directory", false)
    }
    pub fn switch_folder(&mut self, tx: &mut Tx) {
        if self.drafts.sending() {
            return;
        }
        self.sidebar.picker.reset();
        self.sidebar.picker.menu = true;
        self.sidebar.filter_projects();
        let p = &mut self.sidebar.picker;
        p.active = p
            .choices
            .iter()
            .position(|i| *i == Some(self.project))
            .or(p.active);
        tx.focus_when_shown("project-filter", false)
    }
    fn close_picker(&mut self, tx: &mut Tx) {
        self.sidebar.picker.reset();
        tx.focus("project-picker", false)
    }
    fn change_path(&mut self, tx: &mut Tx) {
        let p = &mut self.sidebar.picker;
        if p.pending {
            return;
        }
        p.epoch += 1;
        p.error = None;
        if p.menu {
            self.sidebar.filter_projects();
            tx.instant();
            tx.scroll_to_y("project-options", 0.);
            return;
        }
        let value = p.input.text.as_str();
        if !value.starts_with('/') && !value.starts_with("~/") {
            return p.hide_matches();
        }
        let parent = value[..=value.rfind('/').unwrap()].to_owned();
        if p.parent == parent {
            p.filter();
            tx.instant();
            tx.scroll_to_y("folder-options", 0.);
            return;
        }
        p.hide_matches();
        p.parent = parent.clone();
        let query = parent.clone();
        #[derive(Deserialize)]
        struct Listing {
            folders: Vec<String>,
        }
        self.latest(
            |s| &s.sidebar.picker.read,
            move |api| api.get::<Listing>("/folders", &[("path", &query)]),
            move |s, res| {
                let p = &mut s.sidebar.picker;
                if p.parent != parent {
                    return;
                }
                match res {
                    Ok(data) => {
                        p.folders = data.folders;
                        p.filter()
                    }
                    Err(e) => {
                        p.notice = Some(e);
                        p.parent.clear()
                    }
                }
            },
        )
    }
    fn complete_path(&mut self, n: usize, tx: &mut Tx) {
        let Some(path) = self.sidebar.picker.path(n) else {
            return;
        };
        self.sidebar.picker.input = TextEdit::new(format!("{path}/"));
        tx.focus("directory", false);
        self.change_path(tx)
    }
    fn choose_folder(&mut self, tx: &mut Tx) {
        let p = &mut self.sidebar.picker;
        if p.pending {
            return;
        }
        if p.menu {
            let Some(&choice) = p.active.and_then(|n| p.choices.get(n)) else {
                return;
            };
            if let Some(i) = choice {
                self.close_picker(tx);
                if self.project != i {
                    self.new_thread(i)
                }
                return;
            }
        }
        let path = p
            .active
            .and_then(|n| p.path(n))
            .unwrap_or_else(|| p.input.text.trim().to_owned());
        if path.is_empty() {
            return;
        }
        p.hide_matches();
        p.input = TextEdit::new(path.clone());
        p.error = None;
        p.pending = true;
        let epoch = p.epoch;
        let register = self.settings.active();
        #[derive(Deserialize)]
        struct Folder {
            directory: String,
        }
        self.request(
            move |api| {
                let body = serde_json::json!({"directory":path});
                if register {
                    let value = api.post("/projects", body)?;
                    let project =
                        serde_json::from_value::<Project>(value).map_err(|e| e.to_string())?;
                    Ok((project.canonical.clone(), Some(project)))
                } else {
                    let value = api.post("/projects/resolve", body)?;
                    let folder =
                        serde_json::from_value::<Folder>(value).map_err(|e| e.to_string())?;
                    Ok((folder.directory, None))
                }
            },
            move |s, res| {
                let p = &mut s.sidebar.picker;
                if p.epoch != epoch {
                    return;
                }
                p.pending = false;
                match res {
                    Ok((directory, project)) => {
                        let i = match project {
                            Some(p) => s.register_project(p),
                            None => s.sidebar.folder(&directory),
                        };
                        s.new_thread(i);
                        if register {
                            s.settings("projects")
                        }
                    }
                    Err(e) => p.error = Some(e),
                }
            },
        )
    }
    fn browse_folder(&mut self, tx: &mut Tx) {
        let epoch = self.sidebar.picker.epoch;
        tx.open_folder(
            rune::FileDialogOptions {
                title: "Open project".into(),
                ..Default::default()
            },
            move |s: &mut State, res, tx| {
                let p = &mut s.sidebar.picker;
                if p.epoch != epoch {
                    return;
                }
                match res {
                    Ok(Some(path)) => {
                        p.hide_matches();
                        p.input = TextEdit::new(path.to_string_lossy());
                        s.choose_folder(tx)
                    }
                    Ok(None) => {}
                    Err(_) => {
                        p.error = Some(
                            "The folder picker could not be opened. Enter the path instead.".into(),
                        )
                    }
                }
            },
        )
    }
    pub fn project_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if tx.focused() == Some("project-picker") && matches!(e.key, Key::Down | Key::Up) {
            self.switch_folder(tx);
            return true;
        }
        let p = &mut self.sidebar.picker;
        if !p.menu && !p.dialog && tx.focused() != Some("directory") {
            return false;
        }
        let count = if p.menu {
            p.choices.len()
        } else {
            p.matches.len()
        };
        match e.key {
            Key::Escape if !p.matches.is_empty() || p.notice.is_some() => p.hide_matches(),
            Key::Escape if p.menu || p.dialog => self.close_picker(tx),
            Key::Enter => self.choose_folder(tx),
            Key::Up | Key::Down if count > 0 => {
                let n = match (p.active, e.key == Key::Down, p.menu) {
                    (Some(n), true, true) => (n + 1).min(count - 1),
                    (Some(n), false, true) => n.saturating_sub(1),
                    (Some(n), true, false) => (n + 1) % count,
                    (Some(n), false, false) => (n + count - 1) % count,
                    (None, true, _) => 0,
                    _ => count - 1,
                };
                p.active = Some(n);
                tx.scroll_into_view(format!("folder-{n}"))
            }
            Key::Tab if !p.menu && !e.mods.shift && count > 0 => {
                let n = p.active.unwrap_or_default();
                self.complete_path(n, tx)
            }
            _ => return false,
        }
        true
    }
}
fn form(s: &State, t: Theme) -> El {
    let p = &s.sidebar.picker;
    let mut input = row()
        .h(36.)
        .grow(1.)
        .w(0.)
        .center_y()
        .px(10.)
        .radius(8.)
        .fill(t.user)
        .border(1., t.border)
        .child(
            text_input(&p.input, TextStyle::new(13., 400.).mono())
                .key("directory")
                .label("Project directory")
                .placeholder("~/projects/my-app", t.muted)
                .color(t.ink)
                .w(0.)
                .grow(1.)
                .disabled(p.pending)
                .on_edit(|s: &mut State| &mut s.sidebar.picker.input)
                .on_input_change(State::change_path)
                .on_key_preview(State::project_key)
                .on_submit(State::choose_folder),
        );
    if !s.headless {
        input = input.child(
            t.icon(
                "browse-folder",
                "Browse for a project folder",
                &glyph::FolderOpen,
            )
            .disabled(p.pending)
            .on_press(State::browse_folder),
        )
    }
    let enabled = !p.pending && !p.input.text.trim().is_empty();
    let mut body = col().w_full().max_w(472.).gap(8.).child(
        row().w_full().gap(8.).child(input).child(
            t.button("lookup", "Open")
                .h(36.)
                .px(14.)
                .fill(t.ink)
                .disabled(!enabled)
                .opacity(if enabled { 1. } else { 0.45 })
                .child(label(
                    if p.pending { "Opening…" } else { "Open" },
                    13.,
                    550.,
                    t.surface,
                ))
                .on_press(State::choose_folder),
        ),
    );
    if let Some(e) = &p.error {
        body = body.child(label(e, 12., 400., t.error).wrap_anywhere())
    }
    body
}
pub fn welcome(s: &State, t: Theme) -> El {
    col()
        .w_full()
        .h(0.)
        .grow(1.)
        .center()
        .px(24.)
        .pb(80.)
        .child(el().size(176., 176.).pixels(&s.hero))
        .child(label("Open a project", 28., 600., t.ink).pt(6.).pb(12.))
        .child(
            label(
                "Choose a folder on the machine running OpenCodex.",
                14.,
                400.,
                t.secondary,
            )
            .pb(26.),
        )
        .child(form(s, t))
}
fn option(s: &State, t: Theme, n: usize) -> El {
    let p = &s.sidebar.picker;
    let mut b = t
        .button(&format!("folder-{n}"), "")
        .w_full()
        .px(8.)
        .h(if p.menu { 54. } else { 32. })
        .role("option");
    if p.active == Some(n) {
        b = b.fill(t.hover)
    }
    if !p.menu {
        let name = &p.folders[p.matches[n]];
        return b
            .label(name.clone())
            .child(symbol(&glyph::Folder01, 14., t.secondary))
            .child(label(name, 13., 400., t.ink))
            .on_press(move |s: &mut State, tx: &mut Tx| s.complete_path(n, tx));
    }
    let i = p.choices[n];
    let (name, path, icon) = match i {
        Some(i) => {
            let project = &s.sidebar.projects[i];
            (
                project.title(),
                project.canonical.as_str(),
                s.sidebar.icon(i, t, 24.),
            )
        }
        None => (
            "Open folder",
            p.input.text.trim(),
            symbol(&glyph::FolderOpen, 16., t.secondary),
        ),
    };
    b = b
        .label(name.to_owned())
        .help(path.to_owned())
        .child(icon)
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(3.)
                .child(label(name, 13., 400., t.ink))
                .child(label(path, 11., 400., t.muted)),
        );
    if i == Some(s.project) {
        b = b.child(symbol(&glyph::Tick02, 14., t.ink))
    }
    b.on_press(move |s: &mut State, tx: &mut Tx| {
        s.sidebar.picker.active = Some(n);
        s.choose_folder(tx)
    })
}
pub fn overlay(s: &State, t: Theme, cx: &Cx<State>, mut root: El) -> El {
    let p = &s.sidebar.picker;
    if p.dialog {
        let settings = s.settings.active();
        return root.child(
            col()
                .key("project-shade")
                .modal(true, |s: &mut State| s.sidebar.picker.reset())
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .center()
                .fill(rune::Color::srgb(0).alpha(0.6))
                .px(18.)
                .child(
                    col()
                        .key("project-dialog")
                        .w_full()
                        .max_w(440.)
                        .padding(20.)
                        .gap(18.)
                        .radius(14.)
                        .fill(t.elevated)
                        .border(1., t.border)
                        .child(
                            row()
                                .w_full()
                                .center_y()
                                .child(label(
                                    if settings {
                                        "Add project"
                                    } else {
                                        "Open project"
                                    },
                                    17.,
                                    600.,
                                    t.ink,
                                ))
                                .child(spacer())
                                .child(
                                    t.icon("close-picker", "Close", &glyph::Cancel01)
                                        .on_press(State::close_picker),
                                ),
                        )
                        .child(if settings {
                            col()
                                .w_full()
                                .gap(16.)
                                .child(
                                    label(
                                        "Choose a folder on the machine running OpenCodex.",
                                        13.,
                                        400.,
                                        t.secondary,
                                    )
                                    .wrap(),
                                )
                                .child(form(s, t))
                        } else {
                            form(s, t)
                        }),
                )
                .child(popup(s, t, cx)),
        );
    }
    if p.menu {
        root = root.child(
            el().key("project-dismiss")
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .on_press(State::close_picker),
        );
    }
    if !p.menu && p.matches.is_empty() && p.notice.is_none() {
        return root;
    }
    root.child(popup(s, t, cx))
}
fn popup(s: &State, t: Theme, cx: &Cx<State>) -> El {
    let p = &s.sidebar.picker;
    let (w, h) = cx.window_size();
    let count = if p.menu {
        p.choices.len()
    } else {
        p.matches.len()
    };
    if !p.menu && count == 0 && p.notice.is_none() {
        return el().absolute(0., 0.);
    }
    let Some([x, y, width, height]) = cx.window_layout(if p.menu {
        "project-picker"
    } else {
        "directory"
    }) else {
        return el().absolute(0., 0.);
    };
    let below = h - y - height;
    let above = y > below && (p.menu || below < 96.);
    let size = if p.menu { 360. } else { width + 20. }.min(w - 24.);
    let step = if p.menu { 54. } else { 32. };
    let extra = if p.menu {
        96. + if p.error.is_some() { 32. } else { 0. }
    } else {
        0.
    };
    let rows = if p.menu { count } else { p.visible };
    let list = (step * rows.max(1) as f32)
        .min(if p.menu { 332. } else { 256. })
        .min(((if above { y } else { below }) - extra - 24.).max(step));
    let total = list + extra + 12.;
    let left = (x + (width - size) / 2.).clamp(8., (w - size - 8.).max(8.));
    let top = if above {
        y - total - 4.
    } else {
        y + height + 4.
    };
    let mut pop = col()
        .key("project-popup")
        .absolute(left, top)
        .w(size)
        .padding(5.)
        .radius(10.)
        .fill(t.elevated)
        .shadow(5., 18., t.shadow)
        .border(1., t.border);
    if p.menu {
        pop = pop
            .child(
                row()
                    .w_full()
                    .h(43.)
                    .px(8.)
                    .gap(8.)
                    .center_y()
                    .child(symbol(&glyph::Search01, 16., t.muted))
                    .child(
                        text_input(&p.input, TextStyle::new(13., 400.))
                            .key("project-filter")
                            .label("Search projects or enter a folder path")
                            .placeholder("Search projects or enter a folder path…", t.muted)
                            .w(0.)
                            .grow(1.)
                            .color(t.ink)
                            .disabled(p.pending)
                            .on_edit(|s: &mut State| &mut s.sidebar.picker.input)
                            .on_input_change(State::change_path)
                            .on_key_preview(State::project_key)
                            .on_submit(State::choose_folder),
                    ),
            )
            .child(el().w_full().h(1.).fill(t.accent))
            .child(el().h(4.))
    }
    pop = pop.child(if count == 0 {
        row().h(list).center_y().px(8.).child(label(
            p.notice.as_deref().unwrap_or("No matching projects"),
            13.,
            400.,
            t.secondary,
        ))
    } else {
        col()
            .key(if p.menu {
                "project-options"
            } else {
                "folder-options"
            })
            .role("listbox")
            .w_full()
            .h(list)
            .scroll(Default::default())
            .child(
                col()
                    .w_full()
                    .key("folder-rows")
                    .growth(Default::default())
                    .virtual_rows(
                        count,
                        step,
                        |_: &State, n| format!("folder-{n}").into(),
                        move |s: &State, n| option(s, t, n),
                    ),
            )
    });
    if p.menu {
        if let Some(e) = &p.error {
            pop = pop.child(label(e, 12., 400., t.error).h(32.).help(e.clone()))
        }
        pop = pop
            .child(el().h(4.))
            .child(el().w_full().h(1.).fill(t.border))
            .child(
                t.button("project-other", "Open project…")
                    .w_full()
                    .h(43.)
                    .child(symbol(&glyph::FolderOpen, 16., t.secondary))
                    .child(label("Open project…", 13., 500., t.ink))
                    .disabled(p.pending)
                    .on_press(State::add_folder),
            )
    }
    pop
}
