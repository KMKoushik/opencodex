use super::*;
use crate::chat::Chat;

// Only the child timeline in a side panel has an editable draft. Keep it
// in the same per-session store as main drafts, even while switching tabs.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Pane {
    #[default]
    Main,
    Side,
}
impl Pane {
    pub(super) fn key(self, s: &State) -> &str {
        match self {
            Self::Main => &s.drafts.key,
            Self::Side => s.children.id().unwrap_or_default(),
        }
    }
    pub(super) fn chat(self, s: &State) -> &Chat {
        match self {
            Self::Main => &s.chat,
            Self::Side => &s.children.chat,
        }
    }
    pub(super) fn draft(self, s: &State) -> &Draft {
        match self {
            Self::Main => &s.drafts.current,
            Self::Side => &s.drafts.others[self.key(s)],
        }
    }
    pub(super) fn edit(self, s: &mut State) -> &mut Draft {
        match self {
            Self::Main => &mut s.drafts.current,
            Self::Side => s.drafts.others.get_mut(s.children.id().unwrap()).unwrap(),
        }
    }
    pub(super) fn model(self, s: &State) -> Option<&Model> {
        self.draft(s)
            .model
            .as_ref()
            .or(self.chat(s).model.as_ref())
            .or_else(|| {
                s.drafts
                    .project_models
                    .iter()
                    .rev()
                    .find(|(dir, _)| Some(dir.as_str()) == s.directory())
                    .map(|(_, m)| m)
            })
            .or(s.chat.catalog.default.as_ref())
    }
    pub(super) fn choice(self, s: &State) -> Option<&Choice> {
        let m = self.model(s)?;
        s.chat
            .catalog
            .data
            .iter()
            .find(|c| c.model.id == m.id && c.model.provider == m.provider)
    }
}
impl State {
    pub fn prepare_side(&mut self, id: &str) {
        self.drafts.others.entry(id.to_owned()).or_default();
        self.load_thumbs(Pane::Side)
    }
    pub fn forget_side(&mut self, id: &str) {
        self.drafts.others.remove(id);
        self.store.dirty = true;
    }
    pub fn dismiss_side_controls(&mut self) {
        if self.drafts.drop_target == Some(Pane::Side) {
            self.drafts.drop_target = None
        }
        if self.drafts.picker == Pane::Side {
            self.drafts.picker = Pane::Main;
            self.drafts.menu = None;
        }
        if self.drafts.suggestions.pane == Pane::Side {
            self.drafts.lookup.cancel();
            self.drafts.suggestions = Default::default()
        }
        self.drafts.side_thumbs.cancel();
    }
    pub fn quote_side(&mut self, id: &str, quote: String) {
        let d = self.drafts.others.entry(id.to_owned()).or_default();
        let mut text = d.editor.text.trim_end().to_owned();
        if !text.is_empty() {
            text.push_str("\n\n")
        }
        text.push_str("> ");
        text.push_str(&quote.replace('\n', "\n> "));
        text.push_str("\n\n");
        d.editor = TextEdit::new(text);
        d.revision += 1;
        self.store.dirty = true
    }
    pub fn side_composer_key(&mut self, e: &rune::KeyEvent, tx: &mut Tx) -> bool {
        if e.key == rune::Key::Escape
            && (self.drafts.picker == Pane::Side && self.drafts.menu.is_some()
                || self.drafts.suggestions.pane == Pane::Side && self.suggesting())
        {
            self.drafts.menu = None;
            self.drafts.suggestions.hide();
            return true;
        }
        if e.mods.cmd
            && e.key == rune::Key::Enter
            && tx
                .focused()
                .and_then(|v| v.strip_prefix("draft-"))
                .is_some_and(|id| Some(id) == self.children.id())
        {
            self.submit_side(tx);
            return true;
        }
        false
    }
    pub(super) fn submit_side(&mut self, tx: &mut Tx) {
        let Some(id) = self.children.id().map(str::to_owned) else {
            return;
        };
        let d = Pane::Side.draft(self);
        if tx.key_repeat()
            || self.drafts.checkout.removed
            || self.children.chat.info["id"] != id
            || d.sending
            || d.reading
            || (d.editor.text.trim().is_empty() && d.files.is_empty() && d.comments.is_empty())
        {
            return;
        }
        self.drafts.menu = None;
        self.drafts.suggestions.hide();
        if self.side_command() {
            return;
        }
        tx.scroll_to_bottom(format!("timeline-{id}"));
        self.admit_side(id)
    }
    pub(super) fn admit_side(&mut self, id: String) {
        let mut input = self.prompt_body(Pane::Side);
        if let Some(model) = Pane::Side.model(self) {
            input["model"] = json!(model)
        }
        let draft = Pane::Side.edit(self);
        draft.sending = true;
        draft.error = None;
        let capture = (draft.revision, input, draft.files.clone());
        self.admit(id, capture)
    }
    pub(super) fn stop_side(&mut self) {
        let Some(id) = self.children.id().map(str::to_owned) else {
            return;
        };
        let chat = &mut self.children.chat;
        if !chat.active || chat.stopping {
            return;
        }
        chat.stopping = true;
        let path = format!("/sessions/{id}/interrupt");
        self.request(
            move |api| api.post(&path, json!({})),
            move |s, r| {
                if s.panel.side_active() && s.children.id() == Some(&id) {
                    s.children.chat.stopping = false;
                    if let Err(e) = r {
                        Pane::Side.edit(s).error = Some(e)
                    }
                    s.load_children(false)
                }
            },
        )
    }
}
pub fn side_view(s: &State, t: Theme, width: f32) -> El {
    compose(s, t, width, Pane::Side)
}
