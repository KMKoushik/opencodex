//! Delegated sessions and side chats share one visible reader and a
//! single live subscription alongside the main thread.
use super::*;
use crate::workbench::Page as PanelPage;

struct Entry {
    id: String,
    title: String,
    agent: String,
    status: &'static str,
}
pub(super) fn outcome(info: &Value) -> &'static str {
    match info["outcome"].as_str() {
        Some("succeeded") => "Completed",
        Some("interrupted") => "Stopped",
        Some("failed") => "Failed",
        _ => "Idle",
    }
}

#[derive(Default)]
pub struct Children {
    pub(crate) chat: Chat,
    visible: bool,
    selected: Option<String>,
    items: Vec<Entry>,
    running: Vec<usize>,
    filter: bool,
    next: Option<String>,
    revision: u64,
}
impl Children {
    pub fn clear_overlay(&mut self) {
        self.chat.clear_overlay()
    }
    pub fn part(&mut self, key: String, reasoning: bool, delta: Option<&str>) {
        self.chat.part(key, reasoning, delta)
    }
    pub fn id(&self) -> Option<&str> {
        self.selected.as_deref()
    }
    pub fn open(&mut self, id: Option<String>) {
        self.visible = true;
        self.selected = id;
        self.chat = Chat::default()
    }
    pub fn hide(&mut self) {
        self.visible = false;
        self.selected = None;
        self.chat = Chat::default()
    }
    pub fn invalidate(&mut self, id: Option<&str>) {
        if self.visible && (id.is_none() || self.selected.is_none() || id == self.id()) {
            self.chat
                .due
                .get_or_insert_with(|| Instant::now() + Duration::from_millis(180));
        }
    }
    fn update(&mut self, mut items: Vec<Entry>, next: Option<String>, active: Value, append: bool) {
        if append {
            let seen: HashSet<_> = self.items.iter().map(|v| &v.id).collect();
            items.retain(|v| !seen.contains(&v.id));
            self.items.append(&mut items);
            self.next = next
        } else {
            if let Some(last) = items.last()
                && let Some(at) = self.items.iter().position(|v| v.id == last.id)
                && at + 1 < self.items.len()
                && next.is_some()
            {
                items.extend(self.items.drain(at + 1..))
            } else {
                self.next = next
            }
            self.items = items
        }
        self.running = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| active.get(&item.id).map(|_| i))
            .collect();
        self.revision += 1;
    }
    fn item(&self, i: usize) -> &Entry {
        &self.items[if self.filter { self.running[i] } else { i }]
    }
}
impl State {
    pub fn poll_children(&mut self, tx: &mut rune::Tx) -> bool {
        if let Some(due) = self.children.chat.due {
            let remaining = due.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                self.children.chat.due = None;
                self.load_children(false)
            } else {
                tx.wake_after(remaining)
            }
        }
        self.children.chat.tick(tx)
    }
    fn children_loaded(&mut self, error: Option<String>) {
        let c = &mut self.children.chat;
        c.loading = false;
        c.failure = error;
        if std::mem::take(&mut c.again) {
            self.load_children(false)
        }
    }
    pub(crate) fn child_requests_changed(&mut self, session: &str) {
        if self.children.id() == Some(session) {
            // A read that began before the reply can still contain the old card.
            self.panel_read.cancel();
            self.children.chat.loading = false;
            self.children.chat.again = false;
            self.children.chat.due = None;
            self.load_children(false);
        }
        self.chat.activity.request_changed(session);
        self.running_agents();
    }
    pub fn load_children(&mut self, more: bool) {
        let children = &mut self.children;
        if !children.visible {
            return;
        }
        if children.chat.loading {
            children.chat.again |= !more;
            return;
        }
        children.chat.loading = true;
        if let Some(id) = children.selected.clone() {
            let parent = self.panel.side_active().then(|| self.drafts.key.clone());
            let cached = children.chat.cached_prompts();
            self.latest(
                |s| &s.panel_read,
                move |api| {
                    let path = format!("/sessions/{id}");
                    let info: Value = api.get(&path, &[])?;
                    if let Some(parent) = parent {
                        if info["metadata"]["opencodexSideChat"]["parentID"] != parent {
                            return Err("This side chat belongs to another chat.".into());
                        }
                    } else if !info["parentID"].is_string() {
                        return Err("Not a delegated session.".into());
                    }
                    let messages = page(api, &id, None, side_start(&info), cached)?;
                    let active: Value = api.get("/sessions/active", &[])?;
                    let permissions = permissions::read(api, &id)?;
                    let form = forms::read(api, &id, Scope::Child)?;
                    Ok((
                        info,
                        messages,
                        active.get(&id).is_some(),
                        inbox(api, &id)?,
                        permissions,
                        form,
                    ))
                },
                |s, r| match r {
                    Ok((info, messages, active, waiting, pending, form)) => {
                        let c = &mut s.children.chat;
                        c.model = serde_json::from_value(info["model"].clone()).ok();
                        c.active = active;
                        c.waiting = waiting;
                        c.set_permissions(pending);
                        c.update_form(form);
                        c.replace(messages, info);
                        s.children_loaded(None)
                    }
                    Err(e) => s.children_loaded(Some(e)),
                },
            )
        } else {
            let cursor = more.then(|| children.next.clone()).flatten();
            let path = format!("/sessions/{}/subagents", self.drafts.key);
            self.latest(
                |s| &s.panel_read,
                move |api| {
                    let query = cursor.as_deref().map(|v| [("cursor", v)]);
                    let page: Value =
                        api.get(&path, query.as_ref().map_or(&[], |q| q.as_slice()))?;
                    let mut items = vec![];
                    for child in page["data"].as_array().ok_or("Missing subagents")? {
                        items.push(Entry {
                            id: child["id"].as_str().ok_or("Missing subagent ID")?.into(),
                            title: child["title"]
                                .as_str()
                                .unwrap_or("Untitled subagent")
                                .into(),
                            agent: child["agent"].as_str().unwrap_or("Subagent").into(),
                            status: outcome(child),
                        })
                    }
                    Ok((
                        items,
                        page["cursor"]["next"].as_str().map(str::to_owned),
                        api.get("/sessions/active", &[])?,
                    ))
                },
                move |s, r| match r {
                    Ok((items, next, active)) => {
                        s.children.update(items, next, active, more);
                        s.children_loaded(None)
                    }
                    Err(e) => s.children_loaded(Some(e)),
                },
            )
        }
    }
}
fn entry(s: &State, t: Theme, i: usize) -> El {
    let list = &s.children;
    let item = list.item(i);
    let running = list.filter || list.running.binary_search(&i).is_ok();
    let status = if running { "Running" } else { item.status };
    let id = item.id.clone();
    t.button(&format!("child-{i}"), &item.title)
        .w_full()
        .h(59.)
        .px(12.)
        .gap(10.)
        .child(
            row()
                .size(28., 28.)
                .radius(14.)
                .center()
                .fill(t.selected)
                .child(symbol(&glyph::Bot, 18., t.ink)),
        )
        .child(
            col()
                .w(0.)
                .grow(1.)
                .gap(4.)
                .child(label(&item.title, 14., 400., t.secondary))
                .child(label(
                    &format!("{}  ·  {status}", item.agent),
                    12.,
                    400.,
                    if status == "Failed" { t.error } else { t.muted },
                )),
        )
        .child(symbol(&glyph::ArrowRight01, 14., t.muted))
        .on_press(move |s: &mut State| s.show(PanelPage::Children(Some(id.clone()))))
}
pub fn view(s: &State, t: Theme, width: f32, inset: f32, form_height: f32) -> El {
    let list = &s.children;
    let c = &list.chat;
    let bar = row()
        .w_full()
        .h(40.)
        .center_y()
        .px(12.)
        .pl(inset + 12.)
        .window_drag()
        .gap(4.)
        .child(label("Subagents", 13., 500., t.ink))
        .child(spacer())
        .child(
            t.icon(
                "expand-children",
                "Expand workspace panel",
                if s.panel.expanded() {
                    &glyph::MinimizeScreen
                } else {
                    &glyph::MaximizeScreen
                },
            )
            .on_press(|s: &mut State| s.panel.files.expanded_panel = !s.panel.files.expanded_panel),
        )
        .child(
            t.icon("close", "Close workspace panel", &glyph::Cancel01)
                .on_press(State::close_panel),
        );
    let rule = || el().w_full().h(1.).fill(t.border);
    let mut root = col()
        .key("subagent-panel")
        .w(width)
        .h_full()
        .fill(t.surface)
        .border(1., t.border)
        .child(bar)
        .child(rule());
    if let Some(err) = c.failure.as_ref().or(c.permission_error.as_ref()) {
        root = root.child(
            row()
                .w_full()
                .px(12.)
                .center_y()
                .child(label(err, 13., 400., t.error).wrap().shrink())
                .child(
                    t.button("retry-child", "Retry")
                        .child(label("Retry", 13., 500., t.ink))
                        .on_press(|s: &mut State| s.load_children(false)),
                ),
        )
    }
    if let Some(id) = list.id() {
        let mut details = col().w(0.).grow(1.).gap(4.).child(label(
            c.info["title"].as_str().unwrap_or("Subagent session"),
            14.,
            500.,
            t.ink,
        ));
        if let Some(model) = &c.model {
            details = details.child(
                row()
                    .gap(6.)
                    .center_y()
                    .child(symbol(
                        composer::provider_icon(&model.provider),
                        14.,
                        t.muted,
                    ))
                    .child(label(&s.chat.catalog.display(model), 12., 400., t.muted)),
            )
        }
        root = root
            .child(
                row()
                    .w_full()
                    .h(67.)
                    .center_y()
                    .px(12.)
                    .gap(12.)
                    .child(
                        t.icon("children-back", "Back to subagents", &glyph::ArrowLeft01)
                            .on_press(|s: &mut State| s.show(PanelPage::Children(None))),
                    )
                    .child(details),
            )
            .child(rule());
        if c.loading && c.info.is_null() {
            return root.child(label("Loading messages…", 13., 400., t.muted).padding(12.));
        }
        let width = width - 34.;
        let timeline = transcript(
            s,
            t,
            width,
            Scope::Child,
            col()
                .key(format!("reader-{id}"))
                .w_full()
                .h(0.)
                .grow(1.)
                .items_center(),
        );
        root = root.child(timeline);
        if let Some(dock) = c.questions(t, width + 10., form_height, Scope::Child) {
            root = root.child(col().w_full().items_center().pb(12.).child(dock))
        }
        return root;
    }
    let mut filter = row().center_y().radius(9.).padding(2.).fill(t.under);
    for (on, name, count) in [
        (false, "All", list.items.len()),
        (true, "Running", list.running.len()),
    ] {
        let count = format!(
            "{name}  {count}{}",
            if !on && list.next.is_some() { "+" } else { "" }
        );
        let button = t
            .button(name, name)
            .h(26.)
            .child(label(&count, 12., 500., t.secondary))
            .on_press(move |s: &mut State| s.children.filter = on);
        filter = filter.child(if on == list.filter {
            button.fill(t.selected)
        } else {
            button
        })
    }
    root = root
        .child(
            row()
                .h(40.)
                .w_full()
                .px(10.)
                .center_y()
                .child(label("Delegated sessions", 14., 500., t.ink).shrink())
                .child(spacer())
                .child(filter),
        )
        .child(rule());
    let count = if list.filter {
        list.running.len()
    } else {
        list.items.len()
    };
    if count == 0 {
        if c.loading {
            return root.child(label("Loading subagents…", 13., 400., t.muted).padding(12.));
        }
        if c.failure.is_some() {
            return root;
        }
        let (title, note) = if list.items.is_empty() {
            (
                "No subagents yet",
                "Delegated sessions will appear here as the agent starts them.",
            )
        } else {
            (
                "No subagents running",
                "Subagents the agent is running now will appear here.",
            )
        };
        root = root.child(
            col()
                .w_full()
                .grow(1.)
                .center()
                .gap(8.)
                .child(symbol(&glyph::Bot, 24., t.muted))
                .child(label(title, 14., 500., t.ink))
                .child(label(note, 13., 400., t.muted).wrap()),
        )
    } else {
        root = root.child(
            col()
                .key("child-list")
                .h(0.)
                .grow(1.)
                .w_full()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    col()
                        .w_full()
                        .growth(Default::default())
                        .virtual_rows(
                            count,
                            59.,
                            |s: &State, i| s.children.item(i).id.as_str().into(),
                            move |s: &State, i| entry(s, t, i),
                        )
                        .virtual_rows_version((list.revision, list.filter)),
                ),
        )
    }
    if list.next.is_some() {
        root = root.child(
            t.button("more-children", "More subagents")
                .child(label("More subagents", 13., 500., t.secondary))
                .on_press(|s: &mut State| s.load_children(true)),
        )
    }
    root
}
