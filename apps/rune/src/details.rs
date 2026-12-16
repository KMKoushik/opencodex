use crate::{Api, Result, State, Update, theme::*, workbench::Page};
use rune::{El, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text, text_input};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Default)]
pub struct Details {
    data: Option<Data>,
    expanded: [bool; 3],
    pub cost_read: rune::Latest<Update>,
    cost: Option<Result<Costs>>,
    cancel: Arc<AtomicBool>,
    auth: HashMap<String, Auth>,
}
impl Drop for Details {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed)
    }
}
struct Data {
    vcs: Result<Value>,
    servers: Result<Vec<Value>>,
    skills: Result<Vec<Value>>,
    canvases: Result<Vec<Value>>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Start,
    Status,
    Complete,
    Cancel,
}
#[derive(Default)]
struct Auth {
    owner: Arc<()>,
    path: String,
    url: String,
    open: bool,
    paste: bool,
    code_mode: bool,
    pasting: bool,
    code: TextEdit,
    next: Option<Instant>,
    busy: Option<Action>,
    retries: u8,
    error: Option<String>,
}
impl Auth {
    fn failed(&mut self, error: String) {
        *self = Self {
            error: Some(error),
            ..Default::default()
        }
    }
}
#[derive(Default)]
struct Costs {
    agents: HashMap<String, f64>,
    total: f64,
}
fn costs(api: &Api, id: String, cancel: &AtomicBool) -> Result<Costs> {
    let mut pending = vec![id.clone()];
    let mut seen = HashSet::from([id]);
    let mut costs = Costs::default();
    while let Some(parent) = pending.pop() {
        let mut cursors = HashSet::new();
        let mut cursor: Option<String> = None;
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err("Closed".into());
            }
            let query = cursor.as_deref().map(|c| [("cursor", c)]);
            let page: Value = api.get(
                &format!("/sessions/{parent}/subagents"),
                query.as_ref().map_or(&[], |q| q.as_slice()),
            )?;
            for child in page["data"].as_array().ok_or("Missing subagents")? {
                let id = child["id"].as_str().ok_or("Missing subagent ID")?;
                if !seen.insert(id.to_owned()) {
                    continue;
                }
                if seen.len() > 5001 {
                    return Err("Too many subagents to calculate total usage.".into());
                }
                let cost = child["cost"].as_f64().ok_or("Missing subagent cost")?;
                costs.total += cost;
                costs.agents.insert(id.to_owned(), cost);
                pending.push(id.to_owned());
            }
            let Some(next) = page["cursor"]["next"].as_str() else {
                break;
            };
            if !cursors.insert(next.to_owned()) {
                return Err("OpenCode repeated a subagent page.".into());
            }
            cursor = Some(next.to_owned())
        }
    }
    Ok(costs)
}
impl Details {
    pub fn update_cost(&mut self, id: &str, cost: f64) {
        if let Some(Ok(c)) = &mut self.cost
            && let Some(old) = c.agents.get_mut(id)
        {
            c.total += cost - *old;
            *old = cost;
        }
    }
}
impl State {
    pub fn load_details(&mut self) {
        let id = self.drafts.key.clone();
        let cancel = self.details.cancel.clone();
        self.latest(
            |s| &s.details.cost_read,
            move |api| costs(api, id, &cancel),
            |s, r| s.details.cost = Some(r),
        );
        self.reload_details()
    }
    pub fn reload_details(&mut self) {
        if !self.panel.details() {
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        let id = self.drafts.key.clone();
        self.latest(
            |s| &s.panel_read,
            move |api| {
                let q = &[("directory", dir.as_str())];
                Ok(Data {
                    vcs: api.get("/workspace/vcs", q),
                    servers: api.get("/workspace/mcp", q),
                    skills: api.get("/workspace/skills", q),
                    canvases: api.get::<Vec<Value>>("/canvases", &[]).map(|mut list| {
                        list.retain(|v| v["sessionID"] == id);
                        list
                    }),
                })
            },
            |s, r| {
                if let Ok(Data {
                    servers: Ok(servers),
                    ..
                }) = &r
                    && !s.details.auth.is_empty()
                {
                    let pending: HashSet<_> = servers
                        .iter()
                        .filter(|v| v["status"]["status"] == "needs_auth")
                        .filter_map(|v| v["name"].as_str())
                        .collect();
                    s.details
                        .auth
                        .retain(|name, _| pending.contains(name.as_str()))
                }
                s.details.data = r.ok()
            },
        )
    }
    fn context(&self) -> (Option<f32>, String) {
        let Some((tokens, m)) = &self.chat.context else {
            return (None, "Usage appears after the first response.".into());
        };
        let max = self.chat.catalog.capacity(m);
        (
            max.map(|n| *tokens as f32 / n as f32),
            format!(
                "{tokens}{} tokens",
                max.map_or(String::new(), |n| format!(" / {n}"))
            ),
        )
    }
    pub fn context_label(&self, chat: &crate::chat::Chat) -> String {
        chat.context
            .as_ref()
            .and_then(|(n, m)| {
                self.chat
                    .catalog
                    .capacity(m)
                    .map(|max| *n as f32 / max as f32)
            })
            .map_or_else(
                || "Context usage unavailable".into(),
                |f| format!("{:.1}% context used", 100. * f),
            )
    }
    fn sign_in(&mut self, server: String) {
        if self
            .details
            .auth
            .get(&server)
            .is_some_and(|a| a.busy.is_some() || !a.path.is_empty())
        {
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        let auth = Auth {
            busy: Some(Action::Start),
            ..Default::default()
        };
        let owner = auth.owner.clone();
        let name = server.clone();
        self.details.auth.insert(name.clone(), auth);
        self.request(
            move |api| {
                let v = api.post("/mcp/sign-in", json!({"directory":dir,"server":server}))?;
                let url = v["url"].as_str().ok_or("Missing browser address")?;
                if !url::Url::parse(url)
                    .is_ok_and(|u| matches!(u.scheme(), "http" | "https") && u.host().is_some())
                {
                    return Err("Invalid browser address".into());
                }
                let part = |key: &str| {
                    v[key]
                        .as_str()
                        .filter(|v| {
                            !matches!(*v, "" | "." | "..") && v.encode_utf16().count() <= 512
                        })
                        .map(|v| {
                            form_urlencoded::byte_serialize(v.as_bytes())
                                .collect::<String>()
                                .replace('+', "%20")
                        })
                        .ok_or("Invalid authorization attempt")
                };
                Ok((
                    format!(
                        "/mcp/sign-in/{}/{}",
                        part("integrationID")?,
                        part("attemptID")?
                    ),
                    url.to_owned(),
                    v["paste"] == true,
                    v["mode"] == "code",
                ))
            },
            move |s, r| {
                let Some(a) = s
                    .details
                    .auth
                    .get_mut(&name)
                    .filter(|a| Arc::ptr_eq(&owner, &a.owner))
                else {
                    return;
                };
                a.busy = None;
                match r {
                    Err(e) => a.error = Some(e),
                    Ok((path, url, paste, code_mode)) => {
                        a.path = path;
                        a.url = url;
                        a.open = true;
                        a.paste = paste;
                        a.code_mode = code_mode;
                        a.pasting = code_mode;
                        a.next = Some(Instant::now())
                    }
                }
            },
        )
    }
    pub fn poll_sign_in(&mut self, tx: &mut Tx) -> bool {
        let mut due = Vec::new();
        for (name, a) in &mut self.details.auth {
            if std::mem::take(&mut a.open)
                && !self.headless
                && let Err(e) = tx.open_url_redacted(&a.url)
            {
                a.error = Some(e.to_string())
            }
            if let Some(at) = a.next {
                let wait = at.saturating_duration_since(Instant::now());
                if wait.is_zero() {
                    due.push(name.clone())
                } else {
                    tx.wake_after(wait)
                }
            }
        }
        let changed = !due.is_empty();
        for name in due {
            self.auth_action(&name, Action::Status)
        }
        changed
    }
    fn auth_action(&mut self, name: &str, action: Action) {
        let dir = self.directory().unwrap_or_default().to_owned();
        let Some(a) = self.details.auth.get_mut(name) else {
            return;
        };
        if a.busy.is_some_and(|op| op != Action::Status) || a.path.is_empty() {
            return;
        }
        let mut code = String::new();
        if action == Action::Complete {
            let value = a.code.text.trim();
            if value.is_empty() {
                return;
            }
            if value.encode_utf16().take(8193).count() > 8192 {
                a.error = Some("Paste the full address from your browser’s address bar.".into());
                return;
            }
            code = value.to_owned()
        }
        // Cancel and Finish supersede a pending status read. A late response
        // must never settle a newer attempt or a different details popover.
        a.owner = Arc::new(());
        let owner = a.owner.clone();
        let name = name.to_owned();
        let path = a.path.clone();
        a.busy = Some(action);
        a.next = None;
        if action != Action::Status {
            a.retries = 0;
            a.error = None
        }
        self.request(
            move |api| match action {
                Action::Complete => api.post(
                    &format!("{path}/complete"),
                    json!({"directory":dir,"code":code}),
                ),
                Action::Cancel => api.delete(&format!(
                    "{path}?{}",
                    form_urlencoded::Serializer::new(String::new())
                        .append_pair("directory", &dir)
                        .finish()
                )),
                Action::Status => api.get(&path, &[("directory", &dir)]),
                Action::Start => unreachable!(),
            },
            move |s, r| {
                let Some(a) = s
                    .details
                    .auth
                    .get_mut(&name)
                    .filter(|a| Arc::ptr_eq(&a.owner, &owner))
                else {
                    return;
                };
                a.busy = None;
                match r {
                    Err(_) if action == Action::Status && a.retries < 2 => {
                        a.next = Some(Instant::now() + Duration::from_secs(1 << a.retries));
                        a.retries += 1
                    }
                    Err(e) if action == Action::Status => a.failed(e),
                    Err(e) => {
                        a.error = Some(e);
                        a.next = Some(Instant::now() + Duration::from_secs(1))
                    }
                    Ok(_) if action == Action::Cancel => {
                        s.details.auth.remove(&name);
                    }
                    Ok(_) if action == Action::Complete => a.next = Some(Instant::now()),
                    Ok(v) if v["status"] == "complete" => {
                        s.details.auth.remove(&name);
                        s.reload_details()
                    }
                    Ok(v) if v["status"] == "pending" => {
                        a.retries = 0;
                        a.next = Some(Instant::now() + Duration::from_secs(1))
                    }
                    Ok(v) if v["status"] == "expired" => {
                        a.failed("The sign-in timed out. Try again.".into())
                    }
                    Ok(v) => a.failed(format!(
                        "Sign-in failed: {}",
                        v["message"].as_str().unwrap_or("Unknown sign-in status.")
                    )),
                }
            },
        )
    }
}
fn note(t: Theme, msg: &str) -> El {
    text(msg.to_owned())
        .w_full()
        .wrap()
        .font(TextStyle::new(12., 400.).lh(18.))
        .color(t.muted)
}
fn pair(t: Theme, k: &str, v: &str) -> El {
    row()
        .w_full()
        .h(18.)
        .center_y()
        .child(label(k, 12., 500., t.ink))
        .child(spacer())
        .child(label(v, 12., 400., t.secondary))
}
fn auth(s: &State, t: Theme, name: &str) -> El {
    let mut out = col().w_full().gap(6.);
    let button = |key: &str, title: &str| {
        t.button(&format!("{key}-{name}"), title)
            .h(28.)
            .center()
            .child(label(title, 12., 400., t.ink))
    };
    let link = |key: &str, title: &str, color: rune::Color| {
        t.button(&format!("{key}-{name}"), title)
            .h(18.)
            .px(0.)
            .child(
                col()
                    .child(label(title, 12., 400., color))
                    .child(el().w_full().h(1.).fill(color.alpha(0.6))),
            )
    };
    let auth = s.details.auth.get(name);
    let Some(a) = auth.filter(|a| !a.path.is_empty()) else {
        let busy = auth.is_some_and(|a| a.busy.is_some());
        let (title, width) = if let Some(e) = auth.and_then(|a| a.error.as_ref()) {
            out = out.child(note(t, e).color(t.error));
            ("Try again", 73.)
        } else if busy {
            ("Starting…", 78.)
        } else {
            ("Sign in", 59.)
        };
        let server = name.to_owned();
        return out.child(
            button("signin", title)
                .w(width)
                .border(1., t.border)
                .disabled(busy)
                .fill(t.hover)
                .on_press(move |s: &mut State| s.sign_in(server.clone())),
        );
    };
    let busy = matches!(a.busy, Some(Action::Complete | Action::Cancel));
    let open = name.to_owned();
    let cancel = open.clone();
    out = out
        .child(note(
            t,
            if a.code_mode {
                "Sign in in your browser, then paste the code it shows."
            } else {
                "Waiting for sign-in in your browser…"
            },
        ))
        .child(
            row()
                .w_full()
                .center_y()
                .gap(8.)
                .child(link("reopen-auth", "Open sign-in page", t.ink).on_press(
                    move |s: &mut State| {
                        if let Some(a) = s.details.auth.get_mut(&open) {
                            a.open = true
                        }
                    },
                ))
                .child(
                    button("cancel-auth", "Cancel")
                        .disabled(busy)
                        .on_press(move |s: &mut State| s.auth_action(&cancel, Action::Cancel)),
                ),
        );
    if a.pasting {
        let mut form = col()
            .pt(6.)
            .w(if a.code_mode { 212. } else { 262. })
            .gap(6.);
        let (title, hint) = if a.code_mode {
            ("Sign-in code", "Code")
        } else {
            form = form.child(note(
                t,
                "If the browser shows a page that can’t load, copy its address and paste it here.",
            ));
            (
                "Address from the browser",
                "http://127.0.0.1:…/callback?code=…",
            )
        };
        let edit = name.to_owned();
        let submit = edit.clone();
        let finish = edit.clone();
        let change = edit.clone();
        let disabled = busy || a.code.text.trim().is_empty();
        out = out.child(
            form.child(
                row()
                    .w_full()
                    .center_y()
                    .gap(8.)
                    .child(
                        text_input(&a.code, TextStyle::new(12., 400.))
                            .single_line()
                            .key(format!("auth-code-{name}"))
                            .label(title)
                            .placeholder(hint, t.muted)
                            .w(0.)
                            .grow(1.)
                            .h(28.)
                            .px(8.)
                            .py(6.)
                            .color(t.ink)
                            .fill(t.hover)
                            .border(1., t.border)
                            .radius(6.)
                            .disabled(busy)
                            .on_edit_opt(move |s: &mut State| {
                                Some(&mut s.details.auth.get_mut(&edit)?.code)
                            })
                            .on_input_change(move |s: &mut State, _| {
                                if let Some(a) = s.details.auth.get_mut(&change) {
                                    a.error = None
                                }
                            })
                            .on_submit(move |s: &mut State, _| {
                                s.auth_action(&submit, Action::Complete)
                            }),
                    )
                    .child(
                        button(
                            "finish-auth",
                            if a.busy == Some(Action::Complete) {
                                "Finishing…"
                            } else {
                                "Finish"
                            },
                        )
                        .w(if a.busy == Some(Action::Complete) {
                            84.
                        } else {
                            54.
                        })
                        .border(1., t.border)
                        .disabled(disabled)
                        .opacity(if disabled { 0.5 } else { 1. })
                        .fill(t.hover)
                        .on_press(move |s: &mut State| s.auth_action(&finish, Action::Complete)),
                    ),
            ),
        );
    } else if a.paste {
        let paste = name.to_owned();
        out = out.child(
            link("paste-auth", "Browser can’t reach this computer?", t.muted).on_press(
                move |s: &mut State| {
                    if let Some(a) = s.details.auth.get_mut(&paste) {
                        a.pasting = true
                    }
                },
            ),
        )
    }
    if let Some(e) = &a.error {
        out = out.child(note(t, e).color(t.error))
    }
    out
}
pub fn view(s: &State, t: Theme) -> El {
    let d = &s.details;
    let mut out = col()
        .key("session-details")
        .role("dialog")
        .label("Session details")
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            row()
                .w_full()
                .h(34.)
                .center_y()
                .child(label("Session", 13., 600., t.ink))
                .child(spacer())
                .child(
                    t.icon("close-details", "Close session details", &glyph::Cancel01)
                        .on_press(State::close_panel),
                ),
        );
    let (ratio, hint) = s.context();
    let line = || el().w_full().h(1.).fill(t.hover);
    let item = |icon, title: &str| {
        row()
            .w_full()
            .h(18.)
            .gap(7.)
            .center_y()
            .child(symbol(icon, 14., t.secondary))
            .child(label(title, 12., 400., t.secondary))
    };
    out = out
        .child(
            col()
                .w_full()
                .pt(4.)
                .pb(8.)
                .gap(8.)
                .child(pair(
                    t,
                    "Context",
                    &ratio.map_or("—".into(), |f| format!("{:.1}%", f * 100.)),
                ))
                .child(
                    el().w_full().h(4.).radius(2.).fill(t.selected).child(
                        el().w(ratio.unwrap_or_default().clamp(0., 1.) * 262.)
                            .h(4.)
                            .radius(2.)
                            .fill(t.success),
                    ),
                )
                .child(note(t, &hint)),
        )
        .child(line());
    let Some(data) = &d.data else {
        return out.child(note(t, "Loading project…"));
    };
    let mut project = col()
        .w_full()
        .py(8.)
        .gap(6.)
        .child(item(
            &glyph::Folder01,
            s.sidebar
                .projects
                .get(s.project)
                .map_or("Project", |p| p.title()),
        ))
        .child(item(
            &glyph::FolderGit2,
            if s.chat.info["location"]["workspaceID"].is_string() {
                "Worktree"
            } else {
                "Local checkout"
            },
        ));
    match &data.vcs {
        Err(e) => project = project.child(note(t, e).color(t.error)),
        Ok(v) => {
            if let Some(branch) = v["info"]["branch"]["current"].as_str() {
                project = project.child(item(&glyph::GitBranch, branch))
            }
            if let Some(files) = v["files"].as_array() {
                let count = files.len();
                let sum = |k: &str| files.iter().filter_map(|f| f[k].as_u64()).sum::<u64>();
                let name = if count == 1 {
                    "1 file changed".into()
                } else {
                    format!("{count} files changed")
                };
                project = project.child(
                    t.button("open-changes", &name)
                        .w_full()
                        .px(0.)
                        .h(26.)
                        .gap(5.)
                        .child(symbol(&glyph::FileEdit, 14., t.secondary))
                        .child(label(&name, 12., 400., t.ink))
                        .child(spacer())
                        .child(label(
                            &format!("+{}", sum("additions")),
                            12.,
                            500.,
                            t.success,
                        ))
                        .child(label(&format!("−{}", sum("deletions")), 12., 500., t.error))
                        .on_press(|s: &mut State| s.show(Page::Changes)),
                )
            }
        }
    }
    out = out.child(project);
    let own = s.chat.info["cost"].as_f64().unwrap_or_default();
    let cost = match &d.cost {
        Some(Ok(costs)) => {
            let count = costs.agents.len();
            let cost = costs.total;
            if count > 0 {
                out = out.child(line()).child(
                    t.button("details-children", "Subagents")
                        .w_full()
                        .px(0.)
                        .child(pair(t, "Subagents", &format!("{count}  ›")))
                        .on_press(|s: &mut State| s.show(Page::Children(None))),
                )
            }
            if own + cost > 0. {
                Some(format!("${:.4}", own + cost))
            } else {
                None
            }
        }
        Some(Err(_)) => Some("Unavailable".into()),
        None => Some("Loading…".into()),
    };
    match &data.canvases {
        Ok(list) => {
            for c in list {
                if let (Some(id), Some(title)) = (c["id"].as_str(), c["title"].as_str()) {
                    let page = Page::Canvas(id.to_owned(), title.to_owned());
                    out = out.child(
                        t.button(&format!("canvas-{id}"), title)
                            .w_full()
                            .px(0.)
                            .child(item(&glyph::DashboardSquare02, title))
                            .on_press(move |s: &mut State| s.show(page.clone())),
                    )
                }
            }
        }
        Err(e) => out = out.child(note(t, e).color(t.error)),
    }
    let servers = data.servers.as_ref().map_or_else(
        |_| "Unavailable".into(),
        |v| {
            format!(
                "{}/{}",
                v.iter()
                    .filter(|v| v["status"]["status"] == "connected")
                    .count(),
                v.len()
            )
        },
    );
    let skills = data.skills.as_ref().map_or_else(
        |_| "Unavailable".into(),
        |v| format!("{} available", v.len()),
    );
    for (i, (key, name, ico, value)) in [
        ("usage", "Usage", &glyph::Coins01, cost),
        ("mcp", "MCP", &glyph::Link01, Some(servers)),
        ("skills", "Skills", &glyph::Layers01, Some(skills)),
    ]
    .into_iter()
    .enumerate()
    {
        let Some(value) = value else { continue };
        let open = d.expanded[i];
        out = out.child(line()).child(
            t.button(&format!("details-{key}"), name)
                .w_full()
                .px(0.)
                .h(36.)
                .gap(6.)
                .child(symbol(ico, 14., t.secondary))
                .child(label(name, 12., 500., t.ink))
                .child(symbol(
                    if open {
                        &glyph::ArrowDown01
                    } else {
                        &glyph::ArrowRight01
                    },
                    12.,
                    t.muted,
                ))
                .child(spacer())
                .child(label(&value, 12., 400., t.secondary))
                .on_press(move |s: &mut State| s.details.expanded[i] = !s.details.expanded[i]),
        );
        if !open {
            continue;
        }
        let mut body = col().w_full().gap(10.).pt(6.).pb(10.);
        if i == 0 {
            if let Some(cost) = &d.cost {
                match cost {
                    Ok(costs) => {
                        let n = costs.agents.len();
                        let c = costs.total;
                        body = body
                            .child(note(t, "Cost includes this session and all its subagents."))
                            .child(pair(t, "This session", &format!("${own:.4}")))
                            .child(pair(t, &format!("Subagents ({n})"), &format!("${c:.4}")))
                            .child(pair(t, "Total cost", &value))
                    }
                    Err(e) => body = body.child(note(t, e).color(t.error)),
                }
            }
            let tok = &s.chat.info["tokens"];
            body = body.child(note(t, "Token totals for this session only."));
            for (name, val) in [
                ("Input", &tok["input"]),
                ("Output", &tok["output"]),
                ("Reasoning", &tok["reasoning"]),
                ("Cache read", &tok["cache"]["read"]),
                ("Cache write", &tok["cache"]["write"]),
            ] {
                if val.is_number() {
                    body = body.child(pair(t, name, &val.to_string()))
                }
            }
        } else {
            if i == 2 {
                body = body.child(note(
                    t,
                    "Available to this project, not necessarily loaded into this conversation.",
                ))
            }
            match if i == 1 { &data.servers } else { &data.skills } {
                Err(e) => body = body.child(note(t, e).color(t.error)),
                Ok(list) if list.is_empty() => {
                    body = body.child(note(
                        t,
                        if i == 1 {
                            "No MCP servers configured."
                        } else {
                            "No skills available."
                        },
                    ))
                }
                Ok(list) => {
                    body = body.child(
                        col()
                            .key(format!("resources-{key}"))
                            .w_full()
                            .max_h(240.)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(col().w_full().growth(Default::default()).virtual_rows(
                                list.len(),
                                90.,
                                move |_: &State, n| format!("{key}-resource-{n}").into(),
                                move |s: &State, n| {
                                    let Some(data) = &s.details.data else {
                                        return col();
                                    };
                                    let list = if i == 1 { &data.servers } else { &data.skills };
                                    let Some(v) = list.as_ref().ok().and_then(|v| v.get(n)) else {
                                        return col();
                                    };
                                    let mut body = col().w_full().gap(6.);
                                    if n > 0 {
                                        body = body.pt(10.).child(
                                            el().w_full()
                                                .h(5.)
                                                .child(el().w_full().h(1.).fill(t.hover)),
                                        )
                                    }
                                    let name = v["name"].as_str().unwrap_or_default();
                                    let state = v["status"]["status"].as_str().unwrap_or_default();
                                    let status = match state {
                                        "needs_auth" => "Needs Sign-In",
                                        "connected" => "Connected",
                                        "disabled" => "Disabled",
                                        "failed" => "Failed",
                                        _ => state,
                                    };
                                    body = body.child(
                                        row()
                                            .w_full()
                                            .h(18.)
                                            .gap(8.)
                                            .center_y()
                                            .child(
                                                label(
                                                    v["title"].as_str().unwrap_or(name),
                                                    12.,
                                                    400.,
                                                    if i == 1 { t.secondary } else { t.ink },
                                                )
                                                .w(0.)
                                                .grow(1.),
                                            )
                                            .child(label(
                                                status,
                                                12.,
                                                400.,
                                                if state == "connected" {
                                                    t.success
                                                } else {
                                                    t.secondary
                                                },
                                            )),
                                    );
                                    if let Some(desc) = v["description"].as_str() {
                                        body = body.child(note(t, desc))
                                    }
                                    if let Some(err) = v["status"]["error"].as_str() {
                                        body = body.child(note(t, err).color(t.error))
                                    }
                                    if i == 1
                                        && state == "needs_auth"
                                        && v["integrationID"].is_string()
                                    {
                                        body = body.child(auth(s, t, name))
                                    }
                                    body
                                },
                            )),
                    )
                }
            }
        }
        out = out.child(body)
    }
    out
}
