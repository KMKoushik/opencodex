//! Live OpenCode work is independent of historical tool calls and the terminal drawer.
use super::*;
use crate::{Update, terminal::query, workbench::Page};
use rune::{Key, Latest, Tx};
use serde::Deserialize;

pub(super) enum Blocker {
    Agent(Option<String>),
    Shell(Option<String>, Option<String>),
}
impl Blocker {
    pub(super) fn read(part: &Value) -> Option<Self> {
        let state = &part["state"];
        if part["type"] != "tool" || state["status"] != "running" {
            return None;
        }
        let meta = &state["metadata"];
        match part["name"].as_str()? {
            "shell" => Some(Self::Shell(
                meta["shellID"].as_str().map(str::to_owned),
                state["input"]["command"].as_str().map(str::to_owned),
            )),
            "subagent" => Some(Self::Agent(meta["sessionID"].as_str().map(str::to_owned))),
            _ => None,
        }
    }
}
#[derive(Clone, Deserialize)]
struct Shell {
    id: String,
    command: String,
    cwd: String,
    status: String,
    exit: Option<i64>,
    metadata: Metadata,
    time: Time,
}
#[derive(Clone, Deserialize)]
struct Metadata {
    #[serde(rename = "sessionID")]
    session: Option<String>,
}
#[derive(Clone, Deserialize)]
struct Time {
    started: i64,
    completed: Option<i64>,
}
#[derive(Clone)]
struct Agent {
    id: String,
    name: String,
    title: String,
    created: i64,
    resumed: bool,
    attention: Option<&'static str>,
}
#[derive(Default)]
pub struct Tray {
    shell_read: Latest<Update>,
    agent_read: Latest<Update>,
    shells: Vec<Shell>,
    agents: Vec<Agent>,
    pub(super) questions: HashMap<String, forms::Form>,
    unrelated: HashSet<String>,
    requests_changed: HashSet<String>,
    shell_error: Option<String>,
    agent_error: Option<String>,
    shells_due: Option<Instant>,
    offline_due: Option<Instant>,
    selected: Option<bool>,
    version: u64,
    ticker: u64,
    reader: Option<Reader>,
}
impl Tray {
    pub fn rail_badge(&self, t: Theme) -> Option<El> {
        let (value, name, fill, color) = if self.agent_error.is_some() {
            (
                "!".to_owned(),
                "Could not load running subagent count".to_owned(),
                t.surface,
                t.error,
            )
        } else if self.agent_read.is_pending() || self.agents.is_empty() {
            return None;
        } else {
            let n = self.agents.len();
            (
                if n > 99 {
                    "99+".to_owned()
                } else {
                    n.to_string()
                },
                format!("{n} subagent{} running", if n == 1 { "" } else { "s" }),
                t.accent,
                rune::Color::srgb(if t.accent.luminance() > 0.179 {
                    0
                } else {
                    0xffffff
                }),
            )
        };
        let width = 13. + 5. * (value.len() - 1) as f32;
        Some(
            row()
                .role("img")
                .label(name.clone())
                .help(name)
                .absolute(37. - width, 0.)
                .size(width, 13.)
                .center()
                .fill(fill)
                .radius(7.)
                .child(label(&value, 9., 600., color)),
        )
    }
    pub(super) fn question_owner(&self) -> Option<&str> {
        self.agents
            .iter()
            .find(|a| self.questions.contains_key(&a.id))
            .map(|a| a.id.as_str())
    }
    pub(super) fn question_mut(&mut self) -> Option<&mut forms::Form> {
        let key = self
            .agents
            .iter()
            .find(|a| self.questions.contains_key(&a.id))?;
        self.questions.get_mut(&key.id)
    }
    pub fn request_changed(&mut self, id: &str) {
        // A request may arrive while we are still discovering its parent.
        // The next active snapshot restarts discovery after this event.
        if self.agent_read.is_pending() {
            self.agent_read.cancel();
        }
        if self.agents.iter().any(|a| a.id == id) {
            self.requests_changed.insert(id.into());
        }
    }
    pub fn reconnect(&mut self) {
        self.agent_read.cancel();
        self.requests_changed
            .extend(self.agents.iter().map(|a| a.id.clone()))
    }
    pub fn dialog_open(&self) -> bool {
        self.reader.is_some()
    }
    fn shell_tab(&self) -> bool {
        self.selected
            .unwrap_or(self.agents.is_empty() && self.agent_error.is_none())
    }
    fn visible(&self) -> bool {
        !self.agents.is_empty()
            || !self.shells.is_empty()
            || self.agent_error.is_some()
            || self.shell_error.is_some()
    }
}
impl State {
    pub fn shells_changed(&mut self, dir: Option<&str>) {
        if self.thread.is_some() && (dir.is_none() || dir == self.directory()) {
            self.chat
                .activity
                .shells_due
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(160));
        }
    }
    pub fn load_shells(&mut self) {
        let Some(thread) = &self.thread else { return };
        let dir = thread.directory.clone();
        let id = thread.id.clone();
        self.latest(
            |s| &s.chat.activity.shell_read,
            move |api| {
                let mut shells: Vec<Shell> = api.get("/shells", &[("directory", &dir)])?;
                shells.retain(|s| {
                    s.status == "running" && s.metadata.session.as_deref() == Some(&id)
                });
                Ok(shells)
            },
            |s, r| {
                let tray = &mut s.chat.activity;
                tray.version += 1;
                match r {
                    Ok(shells) => {
                        tray.shells = shells;
                        tray.shell_error = None
                    }
                    Err(e) => tray.shell_error = Some(e),
                }
                if let Some(reader) = &mut tray.reader {
                    reader.needs_status = true;
                    reader.due = Some(Instant::now())
                }
            },
        )
    }
    pub fn running_agents(&mut self) {
        let Some(thread) = &self.thread else { return };
        let id = thread.id.clone();
        let tray = &mut self.chat.activity;
        tray.unrelated.retain(|key| self.sidebar.running(key));
        tray.agents.retain(|a| self.sidebar.running(&a.id));
        tray.questions.retain(|id, _| self.sidebar.running(id));
        tray.requests_changed
            .retain(|key| self.sidebar.running(key));
        tray.version += 1;
        let ids: Vec<_> = self
            .sidebar
            .active_ids()
            .filter(|key| **key != id && !tray.unrelated.contains(*key))
            .cloned()
            .collect();
        if ids.is_empty() {
            tray.agent_read.cancel();
            tray.agent_error = None;
            return;
        }
        let changed = tray.requests_changed.clone();
        let offline = self.stream.offline;
        if !offline
            && changed.is_empty()
            && ids.len() == tray.agents.len()
            && tray.agent_error.is_none()
            && tray
                .agents
                .iter()
                .all(|a| a.attention != Some("Could not check requests"))
        {
            tray.agent_read.cancel();
            return;
        }
        let mut cache: HashMap<_, _> = tray
            .agents
            .iter()
            .map(|a| (a.id.clone(), a.clone()))
            .collect();
        self.latest(
            |s| &s.chat.activity.agent_read,
            move |api| {
                let mut unrelated = vec![];
                let mut agents = vec![];
                let mut questions = vec![];
                for key in ids {
                    let mut a = if let Some(a) = cache.remove(&key) {
                        if !offline
                            && !changed.contains(&key)
                            && a.attention != Some("Could not check requests")
                        {
                            agents.push(a);
                            continue;
                        }
                        a
                    } else {
                        let v: Value = api.get(&format!("/sessions/{key}"), &[])?;
                        if v["parentID"] != id {
                            unrelated.push(key);
                            continue;
                        }
                        let mut name = v["agent"].as_str().unwrap_or("Subagent").to_owned();
                        if let Some(first) = name.get_mut(..1) {
                            first.make_ascii_uppercase()
                        }
                        Agent {
                            id: key,
                            name,
                            title: v["title"]
                                .as_str()
                                .filter(|v| !v.is_empty())
                                .unwrap_or("Untitled subagent")
                                .into(),
                            created: v["time"]["created"].as_i64().unwrap_or_default(),
                            resumed: v["time"]["idle"].is_number(),
                            attention: None,
                        }
                    };
                    let permissions = api.get::<Vec<serde::de::IgnoredAny>>(
                        &format!("/sessions/{}/permissions", a.id),
                        &[],
                    );
                    let question = forms::read(api, &a.id, Scope::Main);
                    a.attention = match (&permissions, &question) {
                        (Err(_), _) | (_, Err(_)) => Some("Could not check requests"),
                        (Ok(items), _) if !items.is_empty() => Some("Needs approval"),
                        (_, Ok(Some(_))) => Some("Has a question"),
                        _ => None,
                    };
                    if let Ok(next) = question {
                        questions.push((a.id.clone(), next))
                    }
                    agents.push(a)
                }
                agents.sort_by_key(|v| v.created);
                Ok((agents, unrelated, questions))
            },
            |s, r| {
                let tray = &mut s.chat.activity;
                tray.version += 1;
                match r {
                    Ok((mut agents, unrelated, questions)) => {
                        agents.retain(|a| s.sidebar.running(&a.id));
                        for (key, next) in questions {
                            if !s.sidebar.running(&key) {
                                continue;
                            }
                            if let Some(next) = next {
                                if let Some(current) = tray.questions.get_mut(&key) {
                                    current.refresh(next)
                                } else {
                                    tray.questions.insert(key, next);
                                }
                            } else {
                                tray.questions.remove(&key);
                            }
                        }
                        tray.agents = agents;
                        tray.requests_changed.clear();
                        tray.unrelated.extend(unrelated);
                        tray.agent_error = None
                    }
                    Err(e) => tray.agent_error = Some(e),
                }
            },
        )
    }
    pub fn poll_activity(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        for apply in [
            self.chat.activity.shell_read.take(),
            self.chat.activity.agent_read.take(),
            self.chat
                .activity
                .reader
                .as_ref()
                .and_then(|r| r.read.take()),
        ]
        .into_iter()
        .flatten()
        {
            apply(self);
            changed = true
        }
        if self.thread.is_none() || self.board.title.is_some() || self.settings.active() {
            return changed;
        }
        let now = Instant::now();
        let tray = &mut self.chat.activity;
        let mut load = due(&mut tray.shells_due, now, tx);
        if self.stream.offline {
            tray.offline_due.get_or_insert(now + Duration::from_secs(5));
            if due(&mut tray.offline_due, now, tx) {
                load = true;
                self.sidebar_due()
            }
        } else {
            tray.offline_due = None
        }
        if load {
            self.load_shells()
        }
        let tray = &mut self.chat.activity;
        if tray.visible() && self.prefs.tray_open
            || tray
                .reader
                .as_ref()
                .is_some_and(|r| r.shell.status == "running")
        {
            let time = timeline::now();
            tx.wake_after(Duration::from_millis(1000 - time % 1000));
            changed |= std::mem::replace(&mut tray.ticker, time / 1000) != time / 1000
        }
        if let Some(reader) = &mut tray.reader
            && !reader.read.is_pending()
            && due(&mut reader.due, now, tx)
        {
            self.shell_output()
        }
        changed
    }
    fn open_shell(&mut self, id: &str) {
        let Some(shell) = self
            .chat
            .activity
            .shells
            .iter()
            .find(|v| v.id == id)
            .cloned()
        else {
            return;
        };
        if let Some(b) = &self.browser {
            b.freeze(self.wake.clone())
        }
        self.chat.activity.reader = Some(Reader::new(shell));
        self.shell_output()
    }
    fn close_shell(&mut self) {
        if !self
            .chat
            .activity
            .reader
            .as_ref()
            .is_some_and(|r| r.stopping)
        {
            self.chat.activity.reader = None
        }
    }
    pub fn activity_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if self.chat.activity.dialog_open() {
            if e.key == Key::Escape {
                self.close_shell()
            }
            return !matches!(e.key, Key::Command('c') | Key::Tab);
        }
        if !matches!(tx.focused(), Some("activity-agents" | "activity-shell")) {
            return false;
        }
        let shell = match e.key {
            Key::Left | Key::Right => !self.chat.activity.shell_tab(),
            Key::Home => false,
            Key::End => true,
            _ => return false,
        };
        self.chat.activity.selected = Some(shell);
        self.prefs.tray_open = true;
        tx.focus(
            if shell {
                "activity-shell"
            } else {
                "activity-agents"
            },
            false,
        );
        true
    }
}
fn due(slot: &mut Option<Instant>, now: Instant, tx: &mut Tx) -> bool {
    let Some(at) = slot else { return false };
    if *at > now {
        tx.wake_after(*at - now);
        return false;
    }
    *slot = None;
    true
}
fn item(s: &State, t: Theme, shell: bool, i: usize) -> El {
    let tray = &s.chat.activity;
    let mut b = row()
        .role("button")
        .focusable(true)
        .w_full()
        .h(30.)
        .px(8.)
        .gap(8.)
        .center_y()
        .radius(8.)
        .hover(t.hover);
    let spin = symbol(&glyph::Refresh, 11., t.muted);
    let (foreground, status) = if shell {
        let v = &tray.shells[i];
        let key = v.id.clone();
        b = b
            .label(format!("View output: {}", v.command))
            .help(v.command.clone())
            .child(spin)
            .child(
                text(v.command.clone())
                    .font(TextStyle::new(12., 400.).mono())
                    .truncate()
                    .color(t.secondary)
                    .w(0.)
                    .grow(1.)
                    .shrink(),
            )
            .on_press(move |s: &mut State| s.open_shell(&key));
        (
            s.chat.blocking.iter().any(|w| match w {
                Blocker::Shell(Some(id), _) => *id == v.id,
                Blocker::Shell(None, Some(cmd)) => *cmd == v.command,
                _ => false,
            }),
            timeline::duration(timeline::now() as i64 - v.time.started),
        )
    } else {
        let a = &tray.agents[i];
        let key = a.id.clone();
        b = b
            .label(a.title.clone())
            .help(format!("Open {}", a.title))
            .child(a.attention.map_or(spin, |v| badge(t, v)))
            .child(label(&a.name, 12., 500., t.secondary))
            .child(label(&a.title, 12., 400., t.ink).w(0.).grow(1.).shrink())
            .on_press(move |s: &mut State| s.show(Page::Children(Some(key.clone()))));
        (
            s.chat
                .blocking
                .iter()
                .any(|w| matches!(w,Blocker::Agent(Some(id)) if *id==a.id)),
            a.attention.map(str::to_owned).unwrap_or_else(|| {
                if a.resumed {
                    "Working".into()
                } else {
                    timeline::duration(timeline::now() as i64 - a.created)
                }
            }),
        )
    };
    b.child(
        row()
            .radius(6.)
            .px(6.)
            .h(18.)
            .center_y()
            .fill(if foreground {
                t.ink.alpha(0.07)
            } else {
                t.hover
            })
            .child(label(
                if foreground {
                    "Foreground"
                } else {
                    "Background"
                },
                11.,
                500.,
                if foreground { t.ink } else { t.muted },
            )),
    )
    .child(label(&status, 12., 400., t.muted))
    .child(symbol(&glyph::ArrowRight01, 14., t.muted))
}
fn badge(t: Theme, name: &str) -> El {
    let question = name == "Has a question";
    el().size(12., 12.)
        .radius(6.)
        .center()
        .label(name.to_owned())
        .fill(if question {
            t.ink
        } else if name == "Needs approval" {
            t.warning
        } else {
            t.error
        })
        .child(label(if question { "?" } else { "!" }, 9., 700., t.surface))
}
pub(super) fn view(s: &State, t: Theme, width: f32) -> Option<El> {
    let c = &s.chat;
    let tray = &c.activity;
    if !tray.visible() && c.blocking.is_empty() {
        return None;
    }
    let shell = tray.shell_tab();
    let open = s.prefs.tray_open;
    let mut header = row().w_full().gap(4.).h(30.).center_y();
    for (tab, key, name, icon, count, error) in [
        (
            false,
            "activity-agents",
            "Subagents",
            &glyph::Bot,
            tray.agents.len(),
            tray.agent_error.is_some(),
        ),
        (
            true,
            "activity-shell",
            "Shell",
            &glyph::CommandLine,
            tray.shells.len(),
            tray.shell_error.is_some(),
        ),
    ] {
        let count = if error {
            "?".to_owned()
        } else {
            count.to_string()
        };
        let color = if shell == tab { t.ink } else { t.muted };
        let mut b = t
            .button(key, &format!("{name} ({count})"))
            .role("tab")
            .focusable(true)
            .h(30.)
            .px(8.)
            .gap(6.)
            .child(symbol(icon, 14., color));
        if width > 473. || (width > 300. && c.blocking.is_empty()) {
            b = b.child(label(name, 12., 500., color))
        }
        b = b.child(label(&format!("({count})"), 12., 500., t.muted));
        if shell == tab {
            b = b.fill(t.selected)
        }
        if error {
            b = b.child(badge(t, "Could not check running activity"))
        } else if !tab
            && let Some(alert) = tray
                .agents
                .iter()
                .filter_map(|a| a.attention)
                .min_by_key(|&v| match v {
                    "Needs approval" => 1,
                    "Has a question" => 2,
                    _ => 0,
                })
        {
            b = b.child(badge(t, alert))
        }
        header = header.child(b.on_press(move |s: &mut State| {
            s.chat.activity.selected = Some(tab);
            s.prefs.tray_open = true
        }))
    }
    header = header.child(spacer());
    if !c.blocking.is_empty() {
        header = header.child(
            t.button("background", "Move to background")
                .h(30.)
                .px(8.)
                .child(label(
                    if c.moving {
                        "Moving…"
                    } else if width < 350. {
                        "Background"
                    } else {
                        "Move to background"
                    },
                    12.,
                    500.,
                    t.secondary,
                ))
                .on_press(State::background_work),
        )
    }
    header = header.child(
        t.icon(
            "activity-toggle",
            if open {
                "Collapse running activity"
            } else {
                "Expand running activity"
            },
            if open {
                &glyph::ArrowDown01
            } else {
                &glyph::ArrowRight01
            },
        )
        .on_press(|s: &mut State| s.prefs.tray_open = !s.prefs.tray_open),
    );
    let mut body = col()
        .w(width - 28.)
        .px(6.)
        .pt(4.)
        .pb(4.)
        .radius(14.)
        .border(1., t.border)
        .fill(t.under)
        .child(header);
    if open {
        let n = if shell {
            tray.shells.len()
        } else {
            tray.agents.len()
        };
        let err = if shell {
            &tray.shell_error
        } else {
            &tray.agent_error
        };
        let height = 30.
            * tray
                .shells
                .len()
                .max(tray.agents.len())
                .clamp(if err.is_some() { 2 } else { 1 }, 4) as f32;
        body = body.child(el().h(4.)).child(if let Some(msg) = err {
            t.button("activity-retry", "Retry")
                .h(height)
                .w_full()
                .help(msg.clone())
                .child(label(
                    if shell {
                        "Could not check running shell commands"
                    } else {
                        "Could not check running subagents"
                    },
                    12.,
                    400.,
                    t.error,
                ))
                .child(label("Retry", 12., 500., t.ink))
                .on_press(move |s: &mut State| {
                    if shell {
                        s.load_shells()
                    } else {
                        s.running_agents()
                    }
                })
        } else if n == 0 {
            row().h(height).pl(8.).pt(8.).child(label(
                if shell {
                    "No running shell commands"
                } else {
                    "No running subagents"
                },
                12.,
                400.,
                t.muted,
            ))
        } else {
            col()
                .key(if shell { "tray-shells" } else { "tray-agents" })
                .h(height)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .key(if shell { "shell-list" } else { "agent-list" })
                        .w_full()
                        .growth(GrowthSpec::default())
                        .virtual_rows(
                            n,
                            30.,
                            move |s: &State, i| {
                                let a = &s.chat.activity;
                                if shell {
                                    a.shells[i].id.as_str().into()
                                } else {
                                    a.agents[i].id.as_str().into()
                                }
                            },
                            move |s: &State, i| item(s, t, shell, i),
                        )
                        .virtual_rows_version(
                            tray.version
                                .wrapping_add(tray.ticker)
                                .wrapping_add(c.version),
                        ),
                )
        })
    }
    Some(body)
}

mod output;
use output::Reader;
pub use output::dialog;
