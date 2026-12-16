use super::*;
use crate::{
    api::{Api, Result},
    chat::prompt,
};

#[derive(Default)]
struct Restored {
    text: String,
    files: Vec<Attachment>,
    mentions: Vec<suggest::Mention>,
}

// Decode on the worker only on demand. A failed restore must leave both
// the staged boundary and the current draft untouched.
fn restore(api: &Api, session: &str, message: &str, cursor: Option<String>) -> Result<Restored> {
    let mut original = prompt::original(api, session, message, cursor)?;
    let Value::String(text) = original["text"].take() else {
        return Err("Unable to restore the original prompt.".into());
    };
    if text.encode_utf16().count() > 200_000 {
        return Err("This message is too long to restore into the composer.".into());
    }
    Ok(Restored {
        text,
        files: Attachment::restore(&original)?,
        mentions: suggest::Mention::restored(&original),
    })
}
impl State {
    pub fn rewind(&mut self, undo: bool, slash: bool) {
        let d = &mut self.drafts.current;
        if d.sending || d.reading {
            return;
        }
        if self.chat.active {
            d.error = Some("Stop the current response before undoing or redoing.".into());
            return;
        }
        let target = if undo {
            let Some((id, cursor)) = self.chat.last_prompt() else {
                d.error =
                    Some("No earlier user message is loaded. Load earlier history to undo.".into());
                return;
            };
            if !slash
                && (!d.editor.text.is_empty() || !d.files.is_empty() || !d.comments.is_empty())
            {
                d.error =
                    Some("Save or clear your draft before restoring the previous prompt.".into());
                return;
            }
            Some((id.to_owned(), cursor.map(str::to_owned)))
        } else {
            if !self.chat.info["revert"].is_object() {
                d.error = Some("There is nothing to redo.".into());
                return;
            }
            None
        };
        let revision = d.revision;
        d.sending = true;
        d.error = None;
        let key = self.drafts.key.clone();
        let session = key.clone();
        self.request(
            move |api| {
                let (body, restored) = if let Some((id, cursor)) = target {
                    let restored = restore(api, &session, &id, cursor)?;
                    (json!({"action":"undo","messageID":id}), Some(restored))
                } else {
                    (json!({"action":"redo"}), None)
                };
                api.post(&format!("/sessions/{session}/action"), body)?;
                Ok(restored)
            },
            move |s, result| {
                let draft = s.drafts.get_mut(&key);
                draft.sending = false;
                match result {
                    Err(e) => draft.error = Some(e),
                    Ok(content) if revision == draft.revision => {
                        if content.is_some() || slash {
                            let content = content.unwrap_or_default();
                            draft.editor = TextEdit::new(content.text);
                            draft.files = content.files;
                            draft.mentions = content.mentions;
                            draft.comments.clear();
                            draft.revision += 1;
                        }
                        s.store.dirty = true;
                        if s.drafts.key == key {
                            s.sync_diff_annotations();
                            s.thumbnails();
                        }
                    }
                    Ok(_) => {}
                }
                if s.drafts.key == key {
                    s.refresh();
                    s.sidebar_due()
                }
            },
        )
    }
}
