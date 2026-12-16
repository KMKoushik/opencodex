use super::*;
use rune::{Key, KeyEvent, Tx};

#[derive(Default)]
pub(super) struct Sides {
    read: rune::Latest<crate::Update>,
    plugin: rune::Latest<crate::Update>,
    hint: bool,
    quote: Option<String>,
    tabs: Vec<crate::Thread>,
    ready: bool,
    creating: bool,
    removing: Option<String>,
    deleting: bool,
    focus: bool,
    requested: Option<String>,
    error: Option<String>,
}

impl State {
    pub fn poll_side(&mut self, tx: &mut Tx) -> bool {
        let mut changed = false;
        if let Some(apply) = self.panel.sides.read.take() {
            apply(self);
            changed = true
        }
        if let Some(apply) = self.panel.sides.plugin.take() {
            apply(self);
            changed = true
        }
        if self.panel.side_active()
            && self.children.chat.info["id"].is_string()
            && std::mem::take(&mut self.panel.sides.focus)
            && let Some(id) = self.children.id()
        {
            tx.focus_when_shown(format!("draft-{id}"), false)
        }
        changed
    }
    pub fn side_hint(&self) -> bool {
        self.panel.sides.hint
    }
    pub(super) fn load_side_plugin(&mut self) {
        let dir = self.directory().unwrap_or_default().to_owned();
        self.latest(
            |s| &s.panel.sides.plugin,
            move |api| api.get::<Value>("/side-chat-plugin", &[("directory", &dir)]),
            |s, r| {
                if let Ok(v) = r
                    && let Some(state) = v["state"].as_str()
                {
                    s.panel.sides.hint = !matches!(state, "active" | "unavailable")
                }
            },
        )
    }
    pub fn side_key(&mut self, e: &KeyEvent, tx: &mut Tx) -> bool {
        if !self.panel.side_active() {
            return false;
        }
        if self.panel.sides.removing.is_some() {
            if !self.panel.sides.deleting {
                match e.key {
                    Key::Escape => self.panel.sides.removing = None,
                    Key::Enter if !tx.key_repeat() => self.delete_side(),
                    _ => {}
                }
            }
            return true;
        }
        if let Some(index) = tx
            .focused()
            .and_then(|v| v.strip_prefix("side-tab-"))
            .and_then(|i| i.parse::<usize>().ok())
        {
            let tabs = &self.panel.sides.tabs;
            if !tabs.is_empty() {
                let next = match e.key {
                    Key::Left => (index + tabs.len() - 1) % tabs.len(),
                    Key::Right => (index + 1) % tabs.len(),
                    Key::Home => 0,
                    Key::End => tabs.len() - 1,
                    _ => return false,
                };
                self.select_side(tabs[next].id.clone());
                tx.focus_when_shown(format!("side-tab-{next}"), true);
                return true;
            }
        }
        self.side_composer_key(e, tx)
    }
    fn select_side(&mut self, id: String) {
        if self.children.id() == Some(&id) {
            return;
        }
        self.dismiss_side_controls();
        self.panel_read.cancel();
        self.children.open(Some(id.clone()));
        self.prepare_side(&id);
        self.select_stream();
        self.load_children(false)
    }
    pub fn open_side(&mut self, id: String) {
        if !self.panel.side_active() {
            self.show(Page::Side)
        }
        if self.panel.sides.tabs.iter().any(|t| t.id == id) {
            self.select_side(id);
        } else {
            self.panel.sides.requested = Some(id);
            if !self.panel.sides.read.is_pending() {
                self.refresh_sides()
            }
        }
    }
    pub fn refresh_sides(&mut self) {
        if !self.panel.side_active() {
            return;
        }
        let path = format!("/sessions/{}/side-chats", self.drafts.key);
        self.latest(
            |s| &s.panel.sides.read,
            move |api| {
                list(api, &path, &[])?
                    .into_iter()
                    .map(thread_info)
                    .collect::<Result<Vec<_>>>()
            },
            |s, res| {
                let sides = &mut s.panel.sides;
                let tabs = match res {
                    Ok(t) => t,
                    Err(e) => {
                        sides.error = Some(e);
                        return;
                    }
                };
                sides.error = None;
                sides.ready = true;
                let previous = std::mem::replace(&mut sides.tabs, tabs);
                let removed: Vec<_> = previous
                    .into_iter()
                    .filter(|old| !sides.tabs.iter().any(|t| t.id == old.id))
                    .map(|t| t.id)
                    .collect();
                let mut selected = sides.requested.take();
                if selected
                    .as_ref()
                    .is_some_and(|id| !sides.tabs.iter().any(|t| t.id == *id))
                {
                    sides.error = Some("This side chat is no longer available.".into());
                    selected = None;
                }
                let quote = sides.quote.take();
                let current = sides
                    .tabs
                    .iter()
                    .find(|t| Some(t.id.as_str()) == s.children.id());
                if let Some(id) =
                    selected.or_else(|| current.or_else(|| sides.tabs.last()).map(|v| v.id.clone()))
                {
                    s.select_side(id)
                } else {
                    s.panel_read.cancel();
                    s.children.hide();
                    s.dismiss_side_controls();
                    s.select_stream()
                }
                for id in removed {
                    s.forget_side(&id)
                }
                if quote.is_some() {
                    s.ask_side(quote)
                }
            },
        )
    }
    pub fn sides_changed(&mut self, metadata: &Value) {
        if self.panel.side_active()
            && metadata["opencodexSideChats"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .ne(self.panel.sides.tabs.iter().map(|t| t.id.as_str()))
        {
            self.refresh_sides()
        }
    }
    pub fn side(&mut self, thread: crate::Thread) {
        if !self.panel.side_active() {
            self.show(Page::Side)
        }
        let id = thread.id.clone();
        let sides = &mut self.panel.sides;
        sides.error = None;
        if !sides.tabs.iter().any(|t| t.id == id) {
            sides.tabs.push(thread)
        }
        sides.focus = true;
        self.select_side(id);
        self.refresh_sides()
    }
    pub fn ask_side(&mut self, quote: Option<String>) {
        if !self.panel.side_active() {
            self.show(Page::Side)
        }
        if self.panel.sides.creating {
            return;
        }
        if let Some(text) = quote.as_ref() {
            if !self.panel.sides.ready {
                self.panel.sides.quote = quote;
                return;
            }
            if let Some(id) = self.children.id().map(str::to_owned)
                && !self.sidebar.running(&id)
                && !self.children.chat.active
            {
                self.quote_side(&id, text.clone());
                self.panel.sides.focus = true;
                return;
            }
        }
        self.panel.sides.creating = true;
        self.panel.sides.error = None;
        let key = self.drafts.key.clone();
        let path = format!("/sessions/{key}/side-chats");
        self.request(
            move |api| thread_info(api.post(&path, serde_json::json!({}))?),
            move |s, result| {
                let visible = s.drafts.key == key && s.panel.side_active();
                if visible {
                    s.panel.sides.creating = false
                }
                match result {
                    Ok(thread) => {
                        if let Some(quote) = quote {
                            s.quote_side(&thread.id, quote)
                        }
                        if visible {
                            s.side(thread)
                        }
                    }
                    Err(e) if visible => s.panel.sides.error = Some(e),
                    Err(_) => {}
                }
            },
        )
    }
    fn delete_side(&mut self) {
        let Some(id) = self.panel.sides.removing.clone() else {
            return;
        };
        if self.panel.sides.deleting {
            return;
        }
        self.panel.sides.deleting = true;
        let path = format!("/sessions/{}/side-chats/{id}", self.drafts.key);
        self.request(
            move |api| api.delete(&path),
            move |s, res| {
                if res.is_ok() {
                    s.panel.sides.tabs.retain(|t| t.id != id);
                    if s.panel.side_active() && s.children.id() == Some(&id) {
                        s.panel_read.cancel();
                        s.dismiss_side_controls();
                        s.children.hide();
                        s.select_stream()
                    }
                    s.forget_side(&id)
                }
                if s.panel.sides.removing.as_ref() != Some(&id) {
                    return;
                }
                s.panel.sides.deleting = false;
                match res {
                    Ok(_) => {
                        s.panel.sides.removing = None;
                        s.refresh_sides()
                    }
                    Err(e) => s.panel.sides.error = Some(e),
                }
            },
        )
    }
}
pub fn side_dialog(s: &State, t: Theme) -> Option<El> {
    s.panel.sides.removing.as_ref()?;
    let busy = s.panel.sides.deleting;
    let cancel = |s: &mut State| {
        if !s.panel.sides.deleting {
            s.panel.sides.removing = None
        }
    };
    let mut card = col()
        .w(420.)
        .padding(20.)
        .radius(14.)
        .fill(t.elevated)
        .border(1., t.border)
        .gap(14.)
        .child(label("Delete side chat?", 16., 600., t.ink))
        .child(
            label(
                "This deletes the side chat and its messages. The main chat isn’t affected.",
                13.,
                400.,
                t.secondary,
            )
            .w_full()
            .wrap(),
        );
    if let Some(e) = &s.panel.sides.error {
        card = card.child(label(e, 13., 400., t.error).w_full().wrap())
    }
    let actions = row()
        .w_full()
        .gap(6.)
        .child(spacer())
        .child(
            t.button("side-cancel", "Cancel")
                .disabled(busy)
                .child(label("Cancel", 13., 500., t.ink))
                .on_press(cancel),
        )
        .child(
            t.button("side-confirm", "Delete")
                .disabled(busy)
                .fill(t.ink)
                .child(label("Delete", 13., 500., t.surface))
                .on_press(State::delete_side),
        );
    Some(
        col()
            .absolute(0., 0.)
            .w_full()
            .h_full()
            .center()
            .child(
                rune::el()
                    .absolute(0., 0.)
                    .w_full()
                    .h_full()
                    .fill(rune::Color::srgb(0).alpha(0.58))
                    .on_press(cancel),
            )
            .child(card.child(actions)),
    )
}
pub(super) fn view(s: &State, t: Theme, width: f32, inset: f32, form_height: f32) -> El {
    let sides = &s.panel.sides;
    let mut tabs = row()
        .w(0.)
        .grow(1.)
        .gap(4.)
        .center_y()
        .key("side-tabs")
        .scroll_x();
    for (i, thread) in sides.tabs.iter().enumerate() {
        let id = thread.id.clone();
        let selected = s.children.id() == Some(&id);
        let title = format!("Side chat {}", i + 1);
        let mut tab = t
            .button(&format!("side-tab-{i}"), &title)
            .h(28.)
            .px(7.)
            .gap(6.)
            .help(thread.title.clone())
            .child(symbol(&glyph::BubbleChatQuestion, 14., t.secondary))
            .child(label(
                &title,
                12.5,
                450.,
                if selected { t.ink } else { t.secondary },
            ));
        if s.sidebar.running(&id) {
            tab = tab.child(rune::el().size(8., 8.).radius(4.).fill(t.accent))
        }
        let remove = id.clone();
        tabs = tabs.child(
            row()
                .key(format!("side-tab-{}", thread.id))
                .center_y()
                .radius(8.)
                .fill(if selected { t.selected } else { t.surface })
                .child(tab.on_press(move |s: &mut State| s.select_side(id.clone())))
                .child(
                    t.icon(
                        &format!("side-remove-{i}"),
                        &format!("Delete side chat {}", i + 1),
                        &glyph::Cancel01,
                    )
                    .size(22., 24.)
                    .on_press(move |s: &mut State| s.panel.sides.removing = Some(remove.clone())),
                ),
        )
    }
    if sides.tabs.is_empty() {
        tabs = tabs.child(label("Side chat", 12.5, 400., t.secondary))
    }
    let create = |s: &mut State| s.ask_side(None);
    let bar = row()
        .w_full()
        .h(40.)
        .pl(10. + inset)
        .pr(8.)
        .center_y()
        .gap(4.)
        .window_drag()
        .child(
            tabs.child(
                t.icon("new-side", "New side chat", &glyph::Add01)
                    .disabled(!sides.ready || sides.creating || sides.tabs.len() >= 8)
                    .on_press(create),
            ),
        )
        .child(
            t.icon(
                "expand-side",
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
    let mut root = col()
        .key("side-panel")
        .w(width)
        .h_full()
        .border(1., t.border)
        .fill(t.surface)
        .child(bar)
        .child(rune::el().w_full().h(1.).fill(t.border));
    if let Some(e) = &sides.error {
        root = root.child(
            t.button("retry-side", "Retry")
                .child(label(&format!("Retry · {e}"), 13., 400., t.error).wrap())
                .on_press(State::refresh_sides),
        )
    }
    if sides.creating {
        root = root.child(label("Starting a side chat…", 12., 400., t.muted).padding(12.))
    }
    if s.children.id().is_some() {
        return root.child(crate::chat::side_view(s, t, width, form_height));
    }
    if !sides.ready || sides.creating {
        return root;
    }
    root.child(col().w_full().grow(1.).center().gap(10.)
        .child(symbol(&glyph::BubbleChatQuestion,28.,t.muted))
        .child(label("Ask on the side",14.,500.,t.ink))
        .child(label("A side chat starts from this chat’s history, so you can ask questions or explore without interrupting the main chat.",13.,400.,t.secondary)
            .w((width-48.).min(360.)).wrap())
        .child(t.button("start-side","New side chat").fill(t.hover).child(label("New side chat",13.,500.,t.ink)).on_press(create)))
}
