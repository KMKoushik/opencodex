use crate::{Result, State, Update, theme::*};
use rune::{
    El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text, text_input,
};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
mod projects;
mod remote;
mod usage;
pub use projects::COLORS;

#[derive(Default)]
pub struct Settings {
    pub read: rune::Latest<Update>,
    section: &'static str,
    general: Vec<Result<Value>>,
    alert_error: Option<(usize, &'static str)>,
    asking: bool,
    pub error: Option<String>,
    busy: bool,
    version: u64,
    picker: Option<usize>,
    color_inputs: [[TextEdit; 3]; 2],
    instructions: Option<Instructions>,
    usage: usage::Usage,
    remote: remote::Remote,
    projects: projects::Projects,
}
struct Instructions {
    project: Option<usize>,
    path: String,
    title: String,
    editor: TextEdit,
    original: Option<String>,
    error: Option<String>,
}
impl Settings {
    pub fn active(&self) -> bool {
        !self.section.is_empty()
    }
}
const SECTIONS: [(&str, &str, &rune::Icon); 6] = [
    ("general", "General", &glyph::Settings02),
    ("appearance", "Appearance", &glyph::PaintBoard),
    ("shortcuts", "Shortcuts", &glyph::Keyboard),
    ("projects", "Projects", &glyph::Folder01),
    ("usage", "Usage", &glyph::DashboardSpeed01),
    ("remote", "Remote access", &glyph::Globe02),
];
impl State {
    pub fn settings(&mut self, section: &'static str) {
        if self.api.is_none() || self.settings.busy {
            return;
        }
        self.sidebar.picker.reset();
        if self.apps.detail.is_none() {
            self.suspend_workspace()
        }
        self.hide_terminal();
        self.settings = Settings {
            section,
            version: self.settings.version + 1,
            ..Default::default()
        };
        match section {
            "general" => self.load_general(),
            "appearance" => {
                self.refresh_colors(0);
                self.refresh_colors(1)
            }
            "usage" => self.load_usage(),
            "remote" => self.load_remote(),
            _ => {}
        }
    }
    pub fn leave_settings(&mut self) {
        if self.settings.active() {
            self.sidebar.picker.reset();
            self.settings = Settings {
                version: self.settings.version + 1,
                ..Default::default()
            };
            self.resume_workspace()
        }
    }
    fn load_general(&mut self) {
        let dir = self.directory().unwrap_or_default().to_owned();
        self.latest(
            |s| &s.settings.read,
            move |api| {
                let q = [("directory", dir.as_str())];
                let query = if dir.is_empty() { &[][..] } else { &q };
                Ok(vec![
                    api.get("/connection", &[]),
                    api.get("/instructions", &[]),
                    api.get("/side-chat-plugin", query),
                    api.get("/canvas-plugin", query),
                ])
            },
            |s, r| match r {
                Ok(v) => s.settings.general = v,
                Err(e) => s.settings.error = Some(e),
            },
        )
    }
    fn change_service(&mut self, path: &'static str, install: bool) {
        if self.settings.busy {
            return;
        }
        self.settings.busy = true;
        self.settings.error = None;
        let version = self.settings.version;
        self.request(
            move |api| {
                if path == "/connection" {
                    api.post(path, json!({}))
                } else if install {
                    api.put(path, json!({}))
                } else {
                    api.delete(path)
                }
            },
            move |s, r| {
                if version != s.settings.version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok(_) => s.load_general(),
                    Err(e) => s.settings.error = Some(e),
                }
            },
        )
    }
    fn instructions(&mut self, project: Option<usize>) {
        let (title, path) = match project {
            None => (
                "Instructions for all chats".to_string(),
                "/instructions".to_string(),
            ),
            Some(i) => {
                let p = &self.sidebar.projects[i];
                (
                    format!("{} instructions", p.title()),
                    format!("/projects/{}/instructions", p.id),
                )
            }
        };
        self.settings.instructions = Some(Instructions {
            project,
            title,
            path: path.clone(),
            editor: Default::default(),
            original: None,
            error: None,
        });
        self.latest(
            |s| &s.settings.read,
            move |api| {
                let v: Value = api.get(&path, &[])?;
                Ok(v["text"].as_str().ok_or("Missing instructions")?.to_owned())
            },
            |s, r| {
                if let Some(edit) = &mut s.settings.instructions {
                    match r {
                        Ok(v) => {
                            edit.editor = TextEdit::new(v.clone());
                            edit.original = Some(v)
                        }
                        Err(e) => edit.error = Some(e),
                    }
                }
            },
        )
    }
    fn save_instructions(&mut self) {
        let Some(d) = &mut self.settings.instructions else {
            return;
        };
        if self.settings.busy || d.original.is_none() {
            return;
        }
        if d.editor.text.encode_utf16().count() > 50000 {
            d.error = Some("Keep instructions under 50,000 characters.".into());
            return;
        }
        self.settings.busy = true;
        let version = self.settings.version;
        let path = d.path.clone();
        let input = json!({"text":d.editor.text});
        self.request(
            move |api| api.put(&path, input),
            move |s, r| {
                if version != s.settings.version {
                    return;
                }
                s.settings.busy = false;
                match r {
                    Ok(_) => {
                        s.settings.instructions = None;
                        if s.settings.section == "general" {
                            s.load_general()
                        }
                    }
                    Err(e) => {
                        if let Some(d) = &mut s.settings.instructions {
                            d.error = Some(e)
                        }
                    }
                }
            },
        )
    }
    pub fn settings_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        match e.key {
            Key::Escape if !self.settings.busy => {
                if self.settings.instructions.take().is_none()
                    && self.settings.picker.take().is_none()
                    && !self.settings.projects.dismiss()
                    && !self.settings.remote.dismiss()
                {
                    self.leave_settings()
                }
            }
            Key::Command('s') if self.settings.instructions.is_some() => self.save_instructions(),
            Key::Command(',') => self.leave_settings(),
            Key::Command('/') => self.settings("shortcuts"),
            Key::Command('k') => {
                self.leave_settings();
                self.lookup(false, tx)
            }
            _ => return false,
        }
        true
    }
    pub fn shortcut(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        let ch = match &e.key {
            Key::Command(ch) => *ch,
            Key::Text(v) if e.mods.ctrl && v.len() == 1 => v.as_bytes()[0] as char,
            Key::Escape
                if e.mods == rune::Mods::NONE
                    && self.chat.active
                    && !self.finding()
                    && !self.panel.active()
                    && self.board.title.is_none() =>
            {
                let now = Instant::now();
                if self
                    .last_escape
                    .take()
                    .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(500))
                {
                    self.stop()
                } else {
                    self.last_escape = Some(now)
                }
                return true;
            }
            _ => return false,
        };
        let m = e.mods;
        let mods =
            m.cmd as u8 | ((m.ctrl as u8) << 1) | ((m.shift as u8) << 2) | ((m.alt as u8) << 3);
        let Some(&(id, _, group, _, _)) =
            glyph::SHORTCUTS.iter().find(|v| v.4.contains(&(ch, mods)))
        else {
            return false;
        };
        if group == "Chat"
            && (self.answering()
                || self.child_reader
                || self.board.title.is_some()
                || self.confirming_access())
        {
            return false;
        }
        match id {
            "settings.open" => self.settings("general"),
            "shortcuts.open" => self.settings("shortcuts"),
            "project.open" => self.lookup(true, tx),
            "tasks.open" => self.board("Tasks"),
            "chat.new" if self.directory().is_some() => self.new_thread(self.project),
            "workspace.toggle" if self.thread.is_some() => {
                if self.panel.active() {
                    self.close_panel()
                } else {
                    self.reopen_workspace()
                }
            }
            "sidebar.toggle" => self.hidden = !self.hidden,
            "sidebar.focus" => self.focus_thread(tx),
            "tab.close"
                if self.terminal.visible
                    && (tx.focused() == Some("terminal") || !self.panel.active()) =>
            {
                self.close_terminal()
            }
            "tab.close" if self.panel.active() => self.close_selected_tab(),
            "terminal.toggle" if self.directory().is_some() => self.toggle_terminal(),
            "find.open"
                if self.thread.is_some()
                    && (!self.panel.active() || self.panel.side_active())
                    && self.board.title.is_none() =>
            {
                self.open_find(tx)
            }
            "chat.background" => self.background_work(),
            "composer.focus" | "model.choose" | "thinking.choose" | "thinking.cycle" => {
                self.choose_prompt(id, tx)
            }
            key if key.starts_with("thread.open.") => {
                return self.quick_thread(ch as usize - '1' as usize, tx);
            }
            _ => return false,
        }
        true
    }
    fn notify_pref(&mut self, n: usize, enabled: bool) {
        if self.settings.asking {
            return;
        }
        self.settings.alert_error = None;
        if !enabled {
            self.prefs.notifications[n] = false;
            return;
        }
        if self.headless || !rune_notify::available() {
            self.settings.alert_error =
                Some((n, "Use the macOS app bundle to enable notifications."));
            return;
        }
        self.settings.asking = true;
        let version = self.settings.version;
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        rune_notify::request_permission(move |permission| {
            let _ = tx.try_send(Box::new(move |s| {
                s.prefs.notifications[n] = permission.is_allowed();
                if s.settings.version == version {
                    s.settings.asking = false;
                    if !permission.is_allowed() {
                        s.settings.alert_error = Some((
                            n,
                            "Allow OpenCodex Rune in System Settings → Notifications.",
                        ))
                    }
                }
            }));
            wake()
        })
    }
}
pub fn nav(s: &State, t: Theme) -> El {
    let mut out = col()
        .w_full()
        .gap(2.)
        .child(
            t.button("leave-settings", "Back to app")
                .w_full()
                .h(32.)
                .child(symbol(&glyph::ArrowLeft02, 16., t.ink))
                .child(label("Back to app", 13.5, 400., t.ink))
                .on_press(State::leave_settings),
        )
        .child(el().h(8.));
    for (key, name, icon) in SECTIONS {
        let b = t
            .button(key, name)
            .w_full()
            .h(32.)
            .child(symbol(icon, 16., t.ink))
            .child(label(name, 13.5, 400., t.ink))
            .on_press(move |s: &mut State| s.settings(key));
        out = out.child(if s.settings.section == key {
            b.fill(t.selected)
        } else {
            b
        })
    }
    out
}
fn note(t: Theme, v: &str) -> El {
    text(v.to_owned())
        .w_full()
        .wrap_anywhere()
        .font(TextStyle::new(12., 400.).lh(18.))
        .color(t.secondary)
}
fn button(t: Theme, key: &str, name: &str) -> El {
    t.ceramic(t.button(key, name).px(12.))
        .child(label(name, 13., 500., t.ink))
}
fn group(t: Theme) -> El {
    col()
        .w_full()
        .fill(t.elevated)
        .radius(12.)
        .border(1., t.hover)
}
fn heading(t: Theme, name: &str) -> El {
    row()
        .w_full()
        .h(52.)
        .px(16.)
        .center_y()
        .child(label(name, 13., 600., t.ink))
        .child(spacer())
}
pub(crate) fn section(t: Theme, name: &str) -> El {
    group(t).child(heading(t, name))
}
fn field(t: Theme, name: &str, hint: &str) -> El {
    setting(t, name, hint, el())
}
pub(crate) fn setting(t: Theme, name: &str, hint: &str, control: El) -> El {
    tinted_setting(t, name, hint, t.secondary, control)
}
fn tinted_setting(t: Theme, name: &str, hint: &str, color: rune::Color, control: El) -> El {
    let mut copy = col()
        .w(0.)
        .grow(1.)
        .gap(2.)
        .child(label(name, 13., 400., t.ink));
    if !hint.is_empty() {
        copy = copy.child(note(t, hint).color(color))
    }
    col()
        .w_full()
        .child(el().w_full().h(1.).fill(t.hover))
        .child(
            row()
                .w_full()
                .px(16.)
                .py(10.)
                .min_h(if hint.is_empty() { 51. } else { 60. })
                .gap(16.)
                .center_y()
                .child(copy)
                .child(control),
        )
}
fn segment(
    t: Theme,
    key: &str,
    labels: &[&str],
    index: usize,
    set: impl Fn(&mut State, usize) + Copy + 'static,
) -> El {
    let mut out = row()
        .gap(2.)
        .padding(3.)
        .fill(t.under)
        .radius(9.)
        .border(1., t.hover);
    for (n, name) in labels.iter().enumerate() {
        let b = t
            .button(&format!("{key}-{n}"), name)
            .h(26.)
            .px(11.)
            .child(label(
                name,
                12.5,
                500.,
                if index == n { t.ink } else { t.secondary },
            ))
            .on_press(move |s: &mut State| set(s, n));
        out = out.child(if index == n { t.ceramic(b) } else { b })
    }
    out
}
fn general(s: &State, t: Theme, out: El) -> El {
    let get = |i: usize| s.settings.general.get(i).and_then(|v| v.as_ref().ok());
    let desc = |i: usize| match s.settings.general.get(i) {
        None => "Loading…",
        Some(Err(e)) => e,
        Some(Ok(v)) => v["message"]
            .as_str()
            .or(v["state"].as_str())
            .unwrap_or_default(),
    };
    let summary = get(1).map_or_else(
        || desc(1),
        |v| {
            v["text"]
                .as_str()
                .and_then(|v| v.lines().find(|l| !l.trim().is_empty()))
                .unwrap_or("None yet.")
        },
    );
    let out = if !s.headless || s.show_chrome {
        out.child(
            section(t, "OpenCodex Rune").child(setting(
                t,
                "Updates",
                concat!(
                    "Development build v",
                    env!("CARGO_PKG_VERSION"),
                    ". In-app updates are disabled."
                ),
                row()
                    .center_y()
                    .gap(12.)
                    .child(
                        button(t, "check-updates", "Check for updates")
                            .disabled(true)
                            .opacity(0.5),
                    )
                    .child(
                        t.button("release-notes", "Release notes")
                            .px(0.)
                            .child(label("Release notes", 13., 400., t.ink))
                            .on_press(|s: &mut State, tx: &mut Tx| {
                                if let Err(e) =
                                    tx.open_url("https://github.com/KMKoushik/opencodex/releases")
                                {
                                    s.settings.error = Some(e.to_string())
                                }
                            }),
                    ),
            )),
        )
    } else {
        out
    };
    let out = out.child(section(t, "Instructions").child(tinted_setting(
        t,
        "All chats",
        summary,
        if s.settings.general.get(1).is_some_and(Result::is_err) {
            t.error
        } else {
            t.secondary
        },
        button(t, "instructions", "Edit").on_press(|s: &mut State| s.instructions(None)),
    )));
    let version = get(0).and_then(|v| v["version"].as_str());
    let mut service = section(t, "OpenCode")
        .child(setting(
            t,
            "Service",
            &version.map_or_else(|| desc(0).to_string(), |v| format!("Connected · v{v}")),
            button(
                t,
                "service",
                if version.is_some() {
                    "Check"
                } else {
                    "Connect"
                },
            )
            .on_press(move |s: &mut State| {
                if s.settings
                    .general
                    .first()
                    .is_some_and(|r| r.as_ref().is_ok_and(|v| v["version"].is_string()))
                {
                    s.load_general()
                } else {
                    s.change_service("/connection", true)
                }
            }),
        ))
        .child(field(
            t,
            "Live updates",
            if version.is_none() {
                "Unavailable"
            } else if s.stream.offline {
                "Reconnecting…"
            } else {
                "Connected"
            },
        ));
    for (i, name, path) in [
        (2, "Side chat live context", "/side-chat-plugin"),
        (3, "Canvases", "/canvas-plugin"),
    ] {
        if version.is_none() {
            break;
        }
        let mut actions = row().gap(6.);
        let state = get(i).and_then(|v| v["state"].as_str());
        if matches!(state, Some("missing" | "outdated")) {
            actions = actions.child(
                button(
                    t,
                    &format!("install-{i}"),
                    if state == Some("missing") {
                        "Install"
                    } else {
                        "Update"
                    },
                )
                .on_press(move |s: &mut State| s.change_service(path, true)),
            )
        }
        if matches!(state, Some("active" | "outdated" | "failed" | "loading")) {
            actions = actions.child(
                button(t, &format!("remove-{i}"), "Remove")
                    .on_press(move |s: &mut State| s.change_service(path, false)),
            )
        }
        service = service.child(setting(t, name, desc(i), actions))
    }
    let mut alerts = section(t, "Notifications");
    for (i, (name, hint)) in [
        ("Finished replies", "When a chat finishes or fails."),
        ("Questions", "When a chat asks you a question."),
        (
            "Permission requests",
            "When a chat is blocked on your approval.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let error = s.settings.alert_error.filter(|(index, _)| *index == i);
        alerts = alerts.child(tinted_setting(
            t,
            name,
            error.map_or(hint, |(_, e)| e),
            if error.is_some() {
                t.error
            } else {
                t.secondary
            },
            segment(
                t,
                &format!("notification-{i}"),
                &["Off", "On"],
                s.prefs.notifications[i] as usize,
                move |s, n| s.notify_pref(i, n == 1),
            ),
        ))
    }
    let mut out = out.child(service).child(alerts);
    if let Some(p) = s.sidebar.projects.get(s.project) {
        out = out.child(
            section(t, "Project").child(setting(
                t,
                p.title(),
                &p.canonical,
                button(t, "close-project", "Close project")
                    .on_press(|s: &mut State| s.close_project(s.project)),
            )),
        )
    } else {
        out = out.child(section(t, "Project").child(field(t, "No project open", "")))
    }
    out
}
impl State {
    fn refresh_colors(&mut self, i: usize) {
        let presets = Theme::presets(i == 1);
        let (_, colors) = presets.get(self.prefs.themes[i]).unwrap_or(&presets[0]);
        self.settings.color_inputs[i] = std::array::from_fn(|j| {
            let c = self.prefs.colors[i][j].unwrap_or(colors[[8, 0, 1][j]]);
            TextEdit::new(format!("#{c:06x}"))
        })
    }
}
fn slider(
    t: Theme,
    key: &str,
    value: u8,
    min: u8,
    max: u8,
    set: impl Fn(&mut State, u8) + Copy + 'static,
) -> El {
    let ratio = (value - min) as f32 / (max - min) as f32;
    let update = move |s: &mut State, x: f32| {
        set(
            s,
            min + ((max - min) as f32 * ((x - 7.) / 166.).clamp(0., 1.)).round() as u8,
        )
    };
    row()
        .w(180.)
        .h(30.)
        .center_y()
        .key(key.to_owned())
        .label(key.to_owned())
        .focusable(true)
        .child(
            el().w_full()
                .h(6.)
                .radius(3.)
                .fill(t.border)
                .child(el().w(7. + ratio * 166.).h(6.).radius(3.).fill(t.ink)),
        )
        .child(
            el().absolute(ratio * 166., 8.)
                .size(14., 14.)
                .radius(7.)
                .fill(t.ink)
                .shadow(1., 3., t.shadow),
        )
        .on_drag(move |s: &mut State, d, _| update(s, d.x))
        .on_press(move |s: &mut State, tx: &mut Tx| {
            if let Some(p) = tx.press_point() {
                update(s, p.x)
            }
        })
        .on_key(move |s: &mut State, e, _| {
            match e.key {
                Key::Left | Key::Down => set(s, value.saturating_sub(1).max(min)),
                Key::Right | Key::Up => set(s, (value + 1).min(max)),
                _ => return false,
            }
            true
        })
}
fn appearance(s: &State, t: Theme, out: El) -> El {
    let size = s.font_size() as u8;
    let scale = row()
        .center_y()
        .child(slider(t, "chat-font", size, 12, 20, |s, n| {
            s.prefs.font = n
        }));
    let mut out = out
        .child(group(t).child(setting(
            t,
            "Mode",
            "Follow your system or keep one appearance.",
            segment(
                t,
                "mode",
                &["Light", "Dark", "System"],
                s.prefs.dark.map_or(2, usize::from),
                |s, n| s.prefs.dark = [Some(false), Some(true), None][n],
            ),
        )))
        .child(
            group(t)
                .child(heading(t, "Typography").child(
                    button(t, "reset-font", "Reset").on_press(|s: &mut State| s.prefs.font = 14),
                ))
                .child(setting(
                    t,
                    "Chat font size",
                    "Messages and the prompt input. Code and sidebar text are unchanged.",
                    scale.child(label(&format!("  {size}px"), 12., 400., t.secondary)),
                ))
                .child(el().h(1.).w_full().fill(t.hover))
                .child(
                    label(
                        "Good code should be easy to read.",
                        size as f32,
                        400.,
                        t.ink,
                    )
                    .padding(16.),
                ),
        )
        .child(section(t, "Terminal").child(setting(
            t,
            "Placement",
            "Open the terminal below the workspace or in the right-side panel.",
            segment(
                t,
                "placement",
                &["Bottom", "Right"],
                s.prefs.terminal_right as usize,
                |s, n| s.prefs.terminal_right = n == 1,
            ),
        )));
    for (i, title) in ["Light theme", "Dark theme"].into_iter().enumerate() {
        let presets = Theme::presets(i == 1);
        let n = s.prefs.themes[i].min(presets.len() - 1);
        let (name, colors) = presets[n];
        let mut head = heading(t, title);
        if s.prefs.colors[i] != [None; 3] || s.prefs.contrast[i].is_some() {
            head = head.child(
                t.button(&format!("reset-{i}"), "Reset")
                    .child(label("Reset", 12., 400., t.secondary))
                    .on_press(move |s: &mut State| {
                        s.prefs.colors[i] = [None; 3];
                        s.prefs.contrast[i] = None;
                        s.refresh_colors(i)
                    }),
            )
        }
        let mut g = group(t).child(
            head.child(
                button(t, &format!("theme-{i}"), name)
                    .child(symbol(&glyph::ArrowDown01, 12., t.secondary))
                    .on_press(move |s: &mut State| {
                        s.settings.picker = if s.settings.picker == Some(i) {
                            None
                        } else {
                            Some(i)
                        }
                    }),
            ),
        );
        for (j, (key, base)) in [
            ("Accent", colors[8]),
            ("Background", colors[0]),
            ("Foreground", colors[1]),
        ]
        .into_iter()
        .enumerate()
        {
            let c = s.prefs.colors[i][j].unwrap_or(base);
            g = g.child(setting(
                t,
                key,
                "",
                row()
                    .w(104.)
                    .h(30.)
                    .px(6.)
                    .radius(6.)
                    .border(1., t.border)
                    .center_y()
                    .gap(8.)
                    .child(
                        el().size(22., 22.)
                            .radius(11.)
                            .fill(rune::Color::srgb(c))
                            .border(1., t.border),
                    )
                    .child(
                        text_input(&s.settings.color_inputs[i][j], TextStyle::new(13., 400.))
                            .key(format!("color-{i}-{j}"))
                            .label(format!("{title} {key}"))
                            .w(62.)
                            .color(t.ink)
                            .on_edit(move |s: &mut State| &mut s.settings.color_inputs[i][j])
                            .on_input_change(move |s: &mut State, _| {
                                let value = s.settings.color_inputs[i][j]
                                    .text
                                    .trim()
                                    .trim_start_matches('#');
                                if value.len() == 6
                                    && let Ok(color) = u32::from_str_radix(value, 16)
                                {
                                    s.prefs.colors[i][j] = Some(color)
                                }
                            }),
                    ),
            ))
        }
        let contrast = s.prefs.contrast[i].unwrap_or([45, 60][i]).min(100);
        out = out.child(
            g.child(setting(
                t,
                "Contrast",
                "",
                row()
                    .center_y()
                    .gap(10.)
                    .child(slider(
                        t,
                        &format!("contrast-{i}"),
                        contrast,
                        0,
                        100,
                        move |s, n| s.prefs.contrast[i] = Some(n),
                    ))
                    .child(label(&contrast.to_string(), 12., 400., t.secondary)),
            )),
        )
    }
    out
}
fn shortcuts(t: Theme, mut out: El) -> El {
    let description = "Shortcuts work while OpenCodex is focused. Chat actions are available in an open conversation. Close a menu before using app shortcuts. Hold ⌘ to show thread numbers: pinned chats first, then chats in Focus.";
    out = out.child(
        note(t, description)
            .font(TextStyle::new(14., 400.).lh(21.))
            .pb(24.),
    );
    let keycap = |keys: &str| {
        row()
            .h(29.)
            .center_y()
            .px(7.)
            .radius(5.)
            .border(1., t.hover)
            .child(label(keys, 14., 400., t.secondary))
    };
    for group in ["App", "Chat"] {
        let mut g = section(t, group);
        for (_, name, _, keys, _) in glyph::SHORTCUTS.iter().filter(|v| v.2 == group) {
            g = g.child(setting(t, name, "", keycap(keys)))
        }
        out = out.child(g)
    }
    out.child(
        section(t, "Message input")
            .child(setting(t, "Send message", "", keycap("Enter")))
            .child(setting(t, "Insert a new line", "", keycap("Shift+Enter"))),
    )
}
fn dialog(t: Theme, title: &str, height: f32) -> El {
    col()
        .w_full()
        .max_w(600.)
        .max_h((height - 54.).max(200.))
        .padding(22.)
        .gap(14.)
        .radius(15.)
        .fill(t.elevated)
        .border(1., t.border)
        .shadow(8., 30., t.shadow)
        .child(label(title, 17., 600., t.ink))
}
fn instructions(s: &State, t: Theme, d: &Instructions, height: f32) -> El {
    let mut out=dialog(t,&d.title,height).child(note(t,if d.path=="/instructions"{"Sent with every chat in every project, including subagents and apps, on desktop and iPhone. They're saved in OpenCode's global AGENTS.md; project instructions and a repo's AGENTS.md add to them."}else{"Sent with every chat in this project. Global instructions and the repository’s AGENTS.md still apply."}));
    if let Some(e) = &d.error {
        let project = d.project;
        out = out.child(
            row()
                .w_full()
                .h(100.)
                .center_y()
                .gap(10.)
                .child(note(t, e).w(0.).grow(1.).color(t.error))
                .child(
                    button(t, "instructions-retry", "Retry")
                        .on_press(move |s: &mut State| s.instructions(project)),
                ),
        )
    }
    if d.original.is_some() {
        out = out.child(
            col()
                .key("instructions-scroll")
                .w_full()
                .h((height * 0.325).max(100.))
                .padding(10.)
                .fill(t.hover)
                .border(1.,t.border)
                .radius(8.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    text_input(&d.editor, TextStyle::new(13., 400.).lh(21.))
                        .key("instructions-text")
                        .placeholder("For example: Use pnpm, not npm. Run pnpm test before saying a change works. Ask before touching the database schema.",t.muted)
                        .w_full()
                        .min_h(90.)
                        .wrap()
                        .color(t.ink)
                        .on_edit(|s: &mut State| {
                            &mut s.settings.instructions.as_mut().unwrap().editor
                        })
                        .on_submit(|s: &mut State, _| {
                            s.settings
                                .instructions
                                .as_mut()
                                .unwrap()
                                .editor
                                .insert("\n")
                        }),
                ),
        )
    }
    let mut buttons = row().w_full().child(spacer()).gap(8.).child(
        button(t, "cancel-instructions", "Cancel").on_press(|s: &mut State| {
            if !s.settings.busy {
                s.settings.instructions = None
            }
        }),
    );
    if d.original.is_some() {
        buttons = buttons.child(
            button(
                t,
                "save-instructions",
                if s.settings.busy { "Saving…" } else { "Save" },
            )
            .on_press(State::save_instructions),
        )
    }
    out.child(note(
        t,
        "Open chats use the new instructions from their next message.",
    ))
    .child(buttons)
}
pub fn view(s: &State, t: Theme, space: f32, height: f32, root: El) -> El {
    let section = s.settings.section;
    let title = SECTIONS.iter().find(|v| v.0 == section).unwrap().1;
    let width = (space - 48.).clamp(
        220.,
        match section {
            "usage" => 912.,
            "projects" => 852.,
            _ => 672.,
        },
    );
    let mut out = col().w(width).gap(16.).pt(24.).pb(64.);
    let mut header = row()
        .w_full()
        .h(34.)
        .center_y()
        .child(label(title, 20., 600., t.ink))
        .child(spacer());
    if section == "usage" {
        header = header.child(usage::tabs(s, t))
    }
    out = out.child(header);
    if let Some(e) = &s.settings.error
        && !s.settings.projects.dialog_open()
    {
        out = out.child(note(t, e).key("settings-error").color(t.error))
    }
    out = match section {
        "appearance" => appearance(s, t, out),
        "shortcuts" => shortcuts(t, out),
        "remote" => remote::view(s, t, out),
        "projects" => projects::view(s, t, out),
        "usage" => usage::view(s, t, out, width),
        _ => general(s, t, out),
    };
    let mut page = root.child(
        col()
            .w(0.)
            .grow(1.)
            .h_full()
            .child(el().w_full().h(40.).window_drag())
            .child(
                col()
                    .key(format!("settings-{section}"))
                    .w_full()
                    .h(0.)
                    .grow(1.)
                    .items_center()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(out),
            ),
    );
    if let Some(i) = s.settings.picker {
        let mut options = group(t)
            .key("theme-picker")
            .w(236.)
            .max_h(332.)
            .padding(5.)
            .shadow(6., 14., t.shadow)
            .scroll(ScrollSpec {
                stick_bottom: false,
            });
        for (n, (name, c)) in Theme::presets(i == 1).iter().enumerate() {
            options = options.child(
                t.button(&format!("preset-{i}-{n}"), name)
                    .w_full()
                    .h(32.)
                    .child(
                        row()
                            .size(22., 22.)
                            .center()
                            .radius(11.)
                            .fill(rune::Color::srgb(c[0]))
                            .child(label("Aa", 10., 600., rune::Color::srgb(c[8]))),
                    )
                    .child(label(name, 13., 400., t.ink))
                    .child(spacer())
                    .child(label(
                        if n == s.prefs.themes[i] { "✓" } else { "" },
                        13.,
                        400.,
                        t.ink,
                    ))
                    .on_press(move |s: &mut State| {
                        s.prefs.themes[i] = n;
                        s.prefs.contrast[i] = None;
                        s.prefs.colors[i] = [None; 3];
                        s.refresh_colors(i);
                        s.settings.picker = None
                    }),
            )
        }
        page = page
            .child(
                el().absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .on_press(|s: &mut State| s.settings.picker = None),
            )
            .child(options.absolute(
                301. + (space + width) * 0.5 - 252.,
                (height - 630.).max(44.),
            ))
    }
    let overlay = s
        .settings
        .instructions
        .as_ref()
        .map(|d| instructions(s, t, d, height))
        .or_else(|| projects::overlay(s, t, height))
        .or_else(|| remote::overlay(s, t, height));
    if let Some(overlay) = overlay {
        page = page.child(
            col()
                .absolute(0., 0.)
                .w_full()
                .h_full()
                .center()
                .fill(rune::Color::srgb(0).alpha(0.5))
                .on_press(|_: &mut State| {})
                .child(overlay),
        )
    }
    page
}
