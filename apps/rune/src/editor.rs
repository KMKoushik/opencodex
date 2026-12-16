use crate::{State, theme::*};
use rune::{El, ScrollSpec, TextEdit, TextStyle, col, row, text_input};
use rune_kit::syntax::{Highlighter, SyntaxTheme, lang_for_path};
use serde_json::json;
use std::collections::HashMap;

type File = (String, String);
#[derive(Default)]
pub struct Edits {
    visible: Option<File>,
    drafts: HashMap<File, Draft>,
}
pub struct Draft {
    text: TextEdit,
    version: String,
    revision: u64,
    saving: bool,
    error: Option<String>,
}
impl Draft {
    pub fn new(src: &str, version: String) -> Self {
        Self {
            text: TextEdit::new(src),
            version,
            revision: 0,
            saving: false,
            error: None,
        }
    }
}
impl Edits {
    pub fn active(&self) -> bool {
        self.visible.is_some()
    }
    pub fn hide(&mut self) {
        if let Some(key) = self.visible.take()
            && self.drafts[&key].revision == 0
            && !self.drafts[&key].saving
        {
            self.drafts.remove(&key);
        }
    }
    pub fn start(&mut self, dir: String, path: String, draft: Draft) {
        let key = (dir, path);
        self.drafts.entry(key.clone()).or_insert(draft);
        self.visible = Some(key);
    }
    pub fn resume(&mut self, dir: String, path: String) {
        let key = (dir, path);
        if self.drafts.contains_key(&key) {
            self.visible = Some(key)
        }
    }
    fn current(&mut self) -> &mut Draft {
        self.drafts.get_mut(self.visible.as_ref().unwrap()).unwrap()
    }
}
impl State {
    pub fn save_file(&mut self) {
        let Some(key) = self.edits.visible.clone() else {
            return;
        };
        let draft = self.edits.current();
        if draft.saving {
            return;
        }
        draft.saving = true;
        draft.error = None;
        let revision = draft.revision;
        let (directory, path) = key.clone();
        let version = draft.version.clone();
        let text = draft.text.text.clone();
        self.request(
            move |api| {
                let v = api.save_file(
                    json!({"directory":directory,"path":path,"text":text,"version":version}),
                )?;
                v["version"]
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| "No file version returned".into())
            },
            move |s, res| {
                let Some(draft) = s.edits.drafts.get_mut(&key) else {
                    return;
                };
                draft.saving = false;
                match res {
                    Ok(version) if draft.revision != revision => draft.version = version,
                    Err(e) => draft.error = Some(e),
                    Ok(_) => {
                        let visible = s.edits.visible.as_ref() == Some(&key);
                        if visible {
                            s.edits.visible = None
                        }
                        s.edits.drafts.remove(&key);
                        if visible {
                            s.reload_file()
                        }
                    }
                }
            },
        )
    }
    fn discard(&mut self) {
        if self.edits.current().saving {
            return;
        }
        if let Some(key) = self.edits.visible.take() {
            self.edits.drafts.remove(&key);
        }
        self.reload_file()
    }
}
pub fn view(s: &State, t: Theme) -> El {
    let key = s.edits.visible.as_ref().unwrap();
    let draft = &s.edits.drafts[key];
    let spans = Highlighter::builtin().shared_spans(
        lang_for_path(&key.1),
        &draft.text.text,
        &SyntaxTheme::neutral(t.dark),
        0,
    );
    let mut out = col().w_full().h(0.).grow(1.).gap(6.);
    if let Some(e) = &draft.error {
        out = out.child(label(e, 13., 450., t.error).wrap())
    }
    out.child(
        col()
            .key("editing")
            .w_full()
            .h(0.)
            .grow(1.)
            .padding(8.)
            .fill(t.surface)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                text_input(&draft.text, TextStyle::new(12.5, 400.).mono().lh(20.))
                    .spans_shared(spans)
                    .key("file-editor")
                    .label("File contents")
                    .color(t.ink)
                    .w_full()
                    .min_h(140.)
                    .wrap()
                    .return_inserts_newline(true)
                    .on_edit(|s: &mut State| &mut s.edits.current().text)
                    .on_input_change(|s: &mut State, tx| {
                        s.edits.current().revision += 1;
                        tx.follow_edge()
                    }),
            ),
    )
    .child(
        row()
            .w_full()
            .center_y()
            .child(label(
                if draft.saving {
                    "Saving…"
                } else if draft.revision > 0 {
                    "Unsaved changes"
                } else {
                    "Editing"
                },
                12.,
                450.,
                t.muted,
            ))
            .child(spacer())
            .child(
                t.button("discard", "Discard edits")
                    .child(label("Discard edits", 13., 500., t.secondary))
                    .on_press(State::discard),
            ),
    )
}
