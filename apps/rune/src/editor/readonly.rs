use super::*;

/// An app source tab shares syntax, selection and find with workspace files.
/// It never enters the workspace draft cache or the file save path.
pub struct ReadOnly {
    draft: Draft,
    pub(super) find: Option<Find>,
    width: f32,
    height: f32,
}

impl ReadOnly {
    pub fn new(name: &str, source: &str) -> Self {
        let draft = Draft::new(source, String::new(), name);
        Self {
            draft,
            find: None,
            width: 0.,
            height: 0.,
        }
    }
    pub fn restore(&mut self, previous: &mut Self) {
        if self.draft.text.text == previous.draft.text.text {
            std::mem::swap(self, previous);
            return;
        }
        self.height = previous.height;
        self.width = previous.width;
        self.find = previous.find.take().map(|mut f| {
            f.search_source(&self.draft.text.text, 0);
            f
        })
    }
    pub(super) fn search(&mut self, tx: &mut Tx) {
        let Some(f) = &mut self.find else { return };
        let text = &self.draft.text;
        f.search_source(&text.text, text.anchor.min(text.focus));
        self.step(0, tx)
    }
    pub(super) fn step(&mut self, delta: isize, tx: &mut Tx) {
        if let Some(f) = &mut self.find
            && f.advance(delta)
        {
            self.draft
                .select_match(f.ranges[f.index].clone(), self.width, self.height, tx)
        }
    }
    pub fn view(&self, t: Theme, name: &str) -> El {
        let mut viewer = CodeEditor::new(&self.draft.text)
            .key("app-code")
            .label("Source code")
            .language_opt(lang_for_path(name).map(str::to_owned))
            .plain()
            .style(TextStyle::new(12., 400.).mono().lh(ROW))
            .height(self.height.max(40.))
            .highlight_active_line(false)
            .read_only(true)
            .on_key(State::editor_key)
            .on_edit_opt(|s: &mut State| Some(&mut s.apps.code_mut()?.draft.text));
        if let Some(f) = &self.find {
            viewer = viewer.text_highlights(f.highlights(t))
        }
        let mut out = col()
            .key(format!("app-source-{name}"))
            .w_full()
            .h(0.)
            .grow(1.)
            .clip_rounded(0.)
            .on_layout_tx(|s: &mut State, [_, _, w, h], _| {
                if let Some(code) = s.apps.code_mut() {
                    code.width = w;
                    code.height = h
                }
            })
            .child(viewer.build(&Kit::neutral(t.dark)));
        if let Some(f) = &self.find {
            out = out.child(
                col()
                    .absolute(0., 8.)
                    .w_full()
                    .px(10.)
                    .items_end()
                    .child(find_bar(t, f, false)),
            )
        }
        out
    }
}
