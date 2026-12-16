use super::*;
use rune::{Key, TextEdit, Tx, text_input};

pub(super) struct Rename {
    field: TextEdit,
    pending: bool,
    error: Option<String>,
}
impl State {
    fn rename_thread(&mut self, tx: &mut Tx) {
        let Some(thread) = &self.thread else { return };
        let mut field = TextEdit::new(&thread.title);
        field.set_selection(0, thread.title.len());
        self.chat.rename = Some(Rename {
            field,
            pending: false,
            error: None,
        });
        tx.focus_when_shown("rename", false)
    }
    fn save_title(&mut self) {
        let Some(thread) = &self.thread else { return };
        let Some(edit) = self.chat.rename.as_mut() else {
            return;
        };
        if edit.pending {
            return;
        }
        let title = edit.field.text.trim().to_owned();
        if title.is_empty() || title == thread.title {
            self.chat.rename = None;
            return;
        }
        edit.pending = true;
        edit.error = None;
        let generation = self.generation;
        let path = format!("/sessions/{}/action", thread.id);
        let input = serde_json::json!({"action":"rename","title":title});
        self.request(
            move |api| api.post(&path, input),
            move |s, result| {
                if s.generation != generation {
                    s.sidebar_due();
                    return;
                }
                match result {
                    Ok(_) => {
                        s.chat.rename = None;
                        if let Some(thread) = &mut s.thread {
                            thread.title = title;
                            if !s.child_reader
                                && !s.chat.info["metadata"]["opencodexSideChat"].is_object()
                            {
                                s.sidebar.upsert(s.project, thread.clone())
                            }
                        }
                        s.refresh();
                        s.refresh_threads();
                    }
                    Err(error) => {
                        if let Some(edit) = s.chat.rename.as_mut() {
                            edit.error = Some(error);
                            edit.pending = false
                        }
                    }
                }
            },
        )
    }
}
pub fn view(s: &State, t: Theme, title: &str) -> El {
    if s.thread.is_none() || s.chat.info.is_null() || s.child_reader {
        return label(title, 13., 500., t.ink);
    }
    if let Some(edit) = &s.chat.rename {
        return text_input(&edit.field, TextStyle::new(13., 500.).lh(20.))
            .key("rename")
            .label("Conversation title")
            .h(30.)
            .w(480.)
            .shrink()
            .min_w(0.)
            .px(4.)
            .py(5.)
            .selection_color(t.accent.alpha(0.55))
            .color(t.ink)
            .fill(t.under)
            .border(1., t.border)
            .radius(4.)
            .input_budget(rune::InputBudget::utf16(256))
            .read_only(edit.pending)
            .on_edit_opt(|s: &mut State| Some(&mut s.chat.rename.as_mut()?.field))
            .on_input_key(|s: &mut State, e, tx| {
                match e.key {
                    Key::Escape if s.chat.rename.as_ref().is_some_and(|r| !r.pending) => {
                        s.chat.rename = None;
                        tx.focus_when_shown("thread-title", false)
                    }
                    Key::Enter => s.save_title(),
                    _ => return false,
                }
                true
            })
            .on_focus_within_change(|s: &mut State, on, _| {
                if !on {
                    s.save_title()
                }
            });
    }
    t.button("thread-title", &format!("Rename conversation: {title}"))
        .help("Rename conversation")
        .shrink()
        .min_w(0.)
        .px(4.)
        .radius(4.)
        .child(label(title, 13., 500., t.ink).shrink().truncate_fade())
        .on_press(State::rename_thread)
}
pub fn error(s: &State, t: Theme, cx: &rune::Cx<State>, root: El) -> El {
    let Some(error) = s.chat.rename.as_ref().and_then(|r| r.error.as_ref()) else {
        return root;
    };
    let Some([x, y, _, h]) = cx.window_layout("rename") else {
        return root;
    };
    root.child(
        text(error.clone())
            .key("rename-error")
            .role("alert")
            .absolute(x.min(cx.window_size().0 - 328.), y + h + 6.)
            .w(320.)
            .wrap()
            .font(TextStyle::new(12., 400.).lh(18.))
            .color(t.error)
            .px(10.)
            .py(8.)
            .fill(t.elevated)
            .border(1., t.border)
            .radius(6.)
            .shadow(4., 12., t.shadow),
    )
}
