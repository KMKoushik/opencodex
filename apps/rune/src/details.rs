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
    auth: Option<Auth>,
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
struct Auth {
    server: String,
    path: String,
    url: String,
    open: bool,
    paste: bool,
    code: TextEdit,
    next: Option<Instant>,
    busy: bool,
    error: Option<String>,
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
            |s, r| s.details.data = r.ok(),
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
            .as_ref()
            .is_some_and(|a| a.busy || !a.path.is_empty())
        {
            return;
        }
        let dir = self.directory().unwrap_or_default().to_owned();
        let cancel = self.details.cancel.clone();
        self.details.auth = Some(Auth {
            server: server.clone(),
            path: String::new(),
            url: String::new(),
            open: false,
            paste: false,
            code: Default::default(),
            next: None,
            busy: true,
            error: None,
        });
        self.request(
            move |api| {
                let v = api.post("/mcp/sign-in", json!({"directory":dir,"server":server}))?;
                let url = v["url"].as_str().ok_or("Missing browser address")?;
                if !url.starts_with("https://") && !url.starts_with("http://") {
                    return Err("Invalid browser address".into());
                }
                let part = |key: &str| {
                    v[key]
                        .as_str()
                        .map(|v| form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>())
                        .ok_or("Invalid authorization attempt")
                };
                Ok((
                    format!(
                        "/mcp/sign-in/{}/{}",
                        part("integrationID")?,
                        part("attemptID")?
                    ),
                    url.to_owned(),
                    v["paste"] == true || v["mode"] == "code",
                ))
            },
            move |s, r| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Some(a) = &mut s.details.auth else { return };
                a.busy = false;
                match r {
                    Err(e) => a.error = Some(e),
                    Ok((path, url, paste)) => {
                        a.path = path;
                        a.url = url;
                        a.open = true;
                        a.paste = paste;
                        a.next = Some(Instant::now())
                    }
                }
            },
        )
    }
    pub fn poll_sign_in(&mut self, tx: &mut Tx) {
        let Some(a) = &mut self.details.auth else {
            return;
        };
        if std::mem::take(&mut a.open)
            && !self.headless
            && let Err(e) = tx.open_url_redacted(&a.url)
        {
            a.error = Some(e.to_string())
        }
        if let Some(at) = a.next
            && !a.busy
        {
            if at <= Instant::now() {
                self.auth_action("status")
            } else {
                tx.wake_after(at.saturating_duration_since(Instant::now()))
            }
        }
    }
    fn auth_action(&mut self, action: &'static str) {
        let dir = self.directory().unwrap_or_default().to_owned();
        let Some(a) = &mut self.details.auth else {
            return;
        };
        if a.busy || a.path.is_empty() {
            return;
        }
        let code = a.code.text.trim().to_string();
        if action == "complete" && code.is_empty() {
            return;
        }
        let path = a.path.clone();
        let cancel = self.details.cancel.clone();
        a.busy = true;
        a.next = None;
        if action != "status" {
            a.error = None
        }
        self.request(
            move |api| match action {
                "complete" => api.post(
                    &format!("{path}/complete"),
                    json!({"directory":dir,"code":code}),
                ),
                "cancel" => api.delete(&format!(
                    "{path}?{}",
                    form_urlencoded::Serializer::new(String::new())
                        .append_pair("directory", &dir)
                        .finish()
                )),
                _ => api.get(&path, &[("directory", &dir)]),
            },
            move |s, r| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let Some(a) = &mut s.details.auth else { return };
                a.busy = false;
                match r {
                    Err(e) => a.error = Some(e),
                    Ok(v) if action == "cancel" || v["status"] == "complete" => {
                        s.details.auth = None;
                        s.load_details()
                    }
                    Ok(v) if action == "complete" || v["status"] == "pending" => {
                        a.next = Some(Instant::now() + Duration::from_secs(1))
                    }
                    Ok(v) => {
                        a.path.clear();
                        a.error = Some(
                            v["message"]
                                .as_str()
                                .unwrap_or("Sign-in expired. Try again.")
                                .into(),
                        )
                    }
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
    let mut out = col().w_full().gap(4.);
    if let Some(a) = &s.details.auth {
        if a.server != name {
            return out;
        }
        if let Some(e) = &a.error {
            out = out.child(note(t, e).color(t.error))
        }
        if !a.path.is_empty() {
            out = out
                .child(note(t, "Waiting for sign-in in your browser…"))
                .child(
                    t.button("reopen-auth", "Open browser")
                        .child(label("Open browser ↗", 12., 500., t.ink))
                        .on_press(|s: &mut State| {
                            if let Some(a) = &mut s.details.auth {
                                a.open = true
                            }
                        }),
                );
            if a.paste {
                out = out.child(
                    text_input(&a.code, TextStyle::new(12., 400.))
                        .key("auth-code")
                        .label("Sign-in code")
                        .placeholder("Paste code or redirect address", t.muted)
                        .w_full()
                        .h(30.)
                        .px(8.)
                        .color(t.ink)
                        .border(1., t.border)
                        .radius(6.)
                        .on_edit(|s: &mut State| &mut s.details.auth.as_mut().unwrap().code)
                        .on_submit(|s: &mut State, _| s.auth_action("complete")),
                )
            }
            let mut buttons = row().w_full();
            if a.paste {
                buttons = buttons.child(
                    t.button("finish-auth", "Continue")
                        .child(label("Continue", 12., 500., t.ink))
                        .on_press(|s: &mut State| s.auth_action("complete")),
                )
            }
            if a.error.is_some() {
                buttons = buttons.child(
                    t.button("check-auth", "Retry")
                        .child(label("Retry", 12., 500., t.ink))
                        .on_press(|s: &mut State| s.auth_action("status")),
                )
            }
            return out.child(
                buttons.child(
                    t.button("cancel-auth", "Cancel")
                        .child(label("Cancel", 12., 500., t.secondary))
                        .on_press(|s: &mut State| s.auth_action("cancel")),
                ),
            );
        }
        if a.busy {
            return out.child(note(t, "Starting…"));
        }
    }
    let name = name.to_owned();
    out.child(
        t.button(&format!("signin-{name}"), "Sign in")
            .fill(t.hover)
            .child(label("Sign in", 12., 500., t.ink))
            .on_press(move |s: &mut State| s.sign_in(name.clone())),
    )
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
                                    let mut body = col().w_full().gap(5.).pb(10.);
                                    if n > 0 {
                                        body = body.child(el().w_full().h(1.).fill(t.hover))
                                    }
                                    let name = v["name"].as_str().unwrap_or_default();
                                    let state = v["status"]["status"].as_str().unwrap_or_default();
                                    body = body.child(pair(
                                        t,
                                        v["title"].as_str().unwrap_or(name),
                                        if state == "needs_auth" {
                                            "Needs sign-in"
                                        } else {
                                            state
                                        },
                                    ));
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
