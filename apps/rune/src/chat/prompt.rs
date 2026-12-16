use super::*;
use crate::docx::{self, Word};
use base64::prelude::*;
use rune::{Pixels, SurfaceFit, Tx};
use std::sync::Arc;

#[derive(Clone)]
pub(super) enum Bytes {
    Draft(Arc<[u8]>),
    Sent {
        session: String,
        message: String,
        index: usize,
        cursor: Option<String>,
    },
}
impl Bytes {
    fn load(self, api: &Api) -> Result<Arc<[u8]>> {
        match self {
            Self::Draft(data) => Ok(data),
            Self::Sent {
                session,
                message,
                index,
                cursor,
            } => {
                let m = original(api, &session, &message, cursor)?;
                let data = m["files"][index]["data"]
                    .as_str()
                    .ok_or("Attachment unavailable")?;
                BASE64_STANDARD
                    .decode(data)
                    .map(Into::into)
                    .map_err(|e| e.to_string())
            }
        }
    }
}
// Use the original page anchor. A busy thread may have moved the newest
// page since the thumbnail or undo action was rendered.
pub fn original(
    api: &Api,
    session: &str,
    message: &str,
    mut cursor: Option<String>,
) -> Result<Value> {
    for _ in 0..3 {
        let query = cursor.as_deref().map(|v| [("cursor", v)]);
        let mut page: Value = api.get(
            &format!("/sessions/{session}/messages"),
            query.as_ref().map_or(&[], |q| q.as_slice()),
        )?;
        if let Some(m) = page["data"]
            .as_array_mut()
            .into_iter()
            .flatten()
            .find(|m| m["id"] == message && m["type"] == "user")
        {
            return Ok(m.take());
        }
        cursor = page["cursor"]["next"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Err("Could not find the original prompt. Reload this chat.".into())
}
pub(super) enum Preview {
    Word(String, Bytes, Option<Result<Box<Word>>>),
    Image(String, Option<Result<Pixels>>),
    Annotations(String, Arc<[Annotation]>),
}
#[derive(Default)]
pub(super) struct Annotation {
    title: String,
    label: String,
    quote: String,
    comment: String,
    code: bool,
}
struct File {
    name: String,
    kind: String,
    index: usize,
    image: bool,
    thumb: Option<Pixels>,
}
impl State {
    pub fn attachment_word(&self) -> Option<&Word> {
        if let Some(Preview::Word(_, _, Some(Ok(doc)))) = &self.chat.preview {
            Some(doc)
        } else {
            None
        }
    }
    pub fn attachment_word_mut(&mut self) -> Option<&mut Word> {
        if let Some(Preview::Word(_, _, Some(Ok(doc)))) = &mut self.chat.preview {
            Some(doc)
        } else {
            None
        }
    }
    pub fn preview_open(&self) -> bool {
        self.chat.preview.is_some()
    }
    pub fn dismiss_preview(&mut self) {
        self.chat.image_read.cancel();
        self.chat.preview = None
    }
    fn preview(&mut self, preview: Preview) {
        if let Some(b) = &self.browser {
            b.freeze(self.wake.clone())
        }
        self.chat.preview = Some(preview)
    }
    pub fn draft_file(&mut self, name: String, data: Arc<[u8]>, image: bool, tx: &mut rune::Tx) {
        self.open_attachment(name, Bytes::Draft(data), image, tx)
    }
    pub(super) fn preview_picture(&mut self, name: String, pixels: Pixels) {
        self.preview(Preview::Image(name, Some(Ok(pixels))))
    }
    fn open_attachment(&mut self, name: String, source: Bytes, image: bool, tx: &mut rune::Tx) {
        if docx::supported(&name) {
            self.preview(Preview::Word(name, source.clone(), None));
            tx.focus_when_shown("word-dialog", false);
            return self.latest(
                |s| &s.chat.image_read,
                move |api| Word::read(&source.load(api)?),
                |s, r| {
                    if let Some(Preview::Word(_, _, data)) = &mut s.chat.preview {
                        *data = Some(r)
                    }
                },
            );
        }
        if !image {
            return self.download_attachment(name, source, tx);
        }
        self.preview(Preview::Image(name, None));
        self.latest(
            |s| &s.chat.image_read,
            move |api| {
                let bytes = source.load(api)?;
                let (w, h, rgba) =
                    rune::raster_rgba_contain(&bytes, 2200, 1800, Default::default())
                        .map_err(|_| "Image could not be decoded.")?;
                Ok(Pixels::from_rgba(w, h, rgba))
            },
            |s, r| {
                if let Some(Preview::Image(_, data)) = &mut s.chat.preview {
                    *data = Some(r)
                }
            },
        )
    }
    fn download_attachment(&mut self, name: String, source: Bytes, tx: &mut rune::Tx) {
        if self.headless {
            return;
        }
        let file_name = std::path::Path::new(&name)
            .file_name()
            .map(|v| v.to_string_lossy().into_owned());
        tx.save_file(
            rune::FileDialogOptions {
                file_name,
                ..Default::default()
            },
            move |s: &mut State, result, _| match result {
                Ok(Some(path)) => s.request(
                    move |api| {
                        let bytes = source.load(api)?;
                        std::fs::write(path, bytes).map_err(|e| e.to_string())
                    },
                    |s, r| {
                        if let Err(e) = r {
                            s.chat.failure = Some(e)
                        }
                    },
                ),
                Err(e) => s.chat.failure = Some(e.to_string()),
                _ => {}
            },
        );
    }
}
pub fn overlay(s: &State, t: Theme, (w, h): (f32, f32)) -> Option<El> {
    let preview = s.chat.preview.as_ref()?;
    let mut root = col().absolute(0., 0.).w_full().h_full().center();
    let backdrop = el()
        .absolute(0., 0.)
        .w_full()
        .h_full()
        .on_press(State::dismiss_preview);
    match preview {
        Preview::Word(name, source, data) => {
            let width = (w - 32.).clamp(180., 1000.);
            let body = match data {
                Some(Ok(doc)) => doc.view(t, name, width - 2., true),
                Some(Err(e)) => {
                    let (file, bytes) = (name.clone(), source.clone());
                    docx::pending(
                        t,
                        preview_error(t, e, move |s, tx| {
                            s.open_attachment(file.clone(), bytes.clone(), false, tx)
                        }),
                    )
                }
                None => docx::pending(
                    t,
                    label("Loading document…", 13., 400., t.muted).padding(16.),
                ),
            };
            let source = source.clone();
            let file = name.clone();
            let header = row()
                .w_full()
                .h(48.)
                .center_y()
                .px(16.)
                .gap(12.)
                .child(label(name, 14., 400., t.ink).grow(1.))
                .child(
                    t.button("word-download", "Download")
                        .child(label("Download", 13., 500., t.ink))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            s.download_attachment(file.clone(), source.clone(), tx)
                        }),
                )
                .child(
                    t.icon("close-document", "Close document preview", &glyph::Cancel01)
                        .on_press(State::dismiss_preview),
                );
            root = root
                .child(backdrop.fill(rune::Color::srgb(0).alpha(0.58)))
                .child(
                    col()
                        .key("word-dialog")
                        .role("dialog")
                        .label(format!("Document preview: {name}"))
                        .focusable(true)
                        .size(width, (h - 32.).clamp(100., 900.))
                        .fill(t.surface)
                        .border(1., t.border)
                        .clip_rounded(12.)
                        .radius(12.)
                        .shadow(6., 20., t.shadow)
                        .child(header)
                        .child(el().w_full().h(1.).fill(t.border))
                        .child(body),
                )
        }
        Preview::Image(name, data) => {
            let width = (w - 32.).clamp(180., 1100.);
            let max = (h - 116.).max(80.);
            let image = match data {
                Some(Ok(pixels)) => {
                    let (iw, ih) = pixels.size();
                    let height = ((width - 26.) * ih as f32 / iw.max(1) as f32).min(max);
                    el().w_full()
                        .h(height)
                        .radius(8.)
                        .pixels_fit(pixels, SurfaceFit::Fit)
                }
                Some(Err(e)) => label(e, 13., 400., t.error),
                None => label("Loading…", 13., 400., t.muted),
            };
            root = root
                .child(backdrop.fill(rune::Color::srgb(0).alpha(0.58)))
                .child(
                    col()
                        .w(width)
                        .padding(13.)
                        .gap(12.)
                        .fill(t.surface)
                        .radius(16.)
                        .border(1., t.border)
                        .shadow(6., 20., t.shadow)
                        .child(
                            row()
                                .h(44.)
                                .pl(8.)
                                .center_y()
                                .w_full()
                                .child(label(name, 14., 400., t.ink).shrink())
                                .child(spacer())
                                .child(
                                    t.icon("close-image", "Close image preview", &glyph::Cancel01)
                                        .size(44., 44.)
                                        .on_press(State::dismiss_preview),
                                ),
                        )
                        .child(image),
                )
        }
        Preview::Annotations(key, items) => {
            let mut card = col()
                .key("sent-comments")
                .w((w - 32.).clamp(160., 400.))
                .max_h((h - 32.).clamp(100., 320.))
                .radius(12.)
                .fill(t.elevated)
                .border(1., t.border)
                .shadow(6., 18., t.shadow)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                });
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    card = card.child(el().w_full().h(1.).fill(t.border))
                }
                let mut block = col().w_full().px(12.).py(10.).gap(4.).child(label(
                    &item.title,
                    12.,
                    500.,
                    t.secondary,
                ));
                if !item.label.is_empty() {
                    block = block.child(label(&item.label, 11., 400., t.muted))
                }
                for (title, value, quote) in [
                    ("Selected text:", &item.quote, true),
                    ("User comment:", &item.comment, false),
                ] {
                    if value.is_empty() {
                        continue;
                    }
                    let style = if quote && item.code {
                        TextStyle::new(12., 400.).mono()
                    } else {
                        TextStyle::new(13., 400.)
                    };
                    block = block.child(label(title, 11., 500., t.muted).pt(4.)).child(
                        col()
                            .key(format!("excerpt-{i}-{quote}"))
                            .w_full()
                            .max_h(120.)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(
                                text(value.clone())
                                    .font(style.lh(19.))
                                    .color(if quote { t.secondary } else { t.ink })
                                    .pl(if quote { 10. } else { 0. })
                                    .w_full()
                                    .wrap_anywhere()
                                    .selectable(true),
                            ),
                    )
                }
                card = card.child(block)
            }
            root = root.child(backdrop).child(card.anchored_fit(
                key.clone(),
                rune::Side::Bottom,
                rune::Align::End,
                6.,
            ))
        }
    }
    Some(root)
}

#[derive(Default)]
pub(super) struct Context {
    pub(super) mentions: Vec<(usize, usize)>,
    end: Option<usize>,
    summary: String,
    files: Vec<File>,
    pub(super) cursor: Option<String>,
    side: Option<String>,
    annotations: Arc<[Annotation]>,
}
fn utf8_index(text: &str, end: usize) -> Option<usize> {
    if end > text.len() {
        return None;
    }
    if text.is_ascii() {
        return Some(end);
    }
    let mut units = 0;
    for (idx, c) in text.char_indices() {
        if units == end {
            return Some(idx);
        }
        units += c.len_utf16();
        if units > end {
            return None;
        }
    }
    (units == end).then_some(text.len())
}
fn thumbnail(file: &Value, budget: &mut usize) -> Option<Pixels> {
    if *budget == 0 || !file["mime"].as_str()?.starts_with("image/") {
        return None;
    }
    *budget -= 1;
    let data = file["data"].as_str()?;
    let bytes = BASE64_STANDARD.decode(data).ok()?;
    let (w, h, rgba) = rune::raster_rgba_contain(&bytes, 320, 240, Default::default()).ok()?;
    Some(Pixels::from_rgba(w, h, rgba))
}
impl Context {
    pub fn read(m: &Value, budget: &mut usize, cursor: Option<&str>) -> Self {
        let mut out = Self {
            cursor: cursor.map(str::to_owned),
            side: m["metadata"]["opencodexFromSideChat"]["sessionID"]
                .as_str()
                .map(str::to_owned),
            ..Default::default()
        };
        let text = m["text"].as_str().unwrap_or_default();
        for source in ["files", "skills"] {
            for mention in m[source]
                .as_array()
                .into_iter()
                .flatten()
                .take(100)
                .map(|v| &v["mention"])
            {
                if let (Some(start), Some(end), Some(token)) = (
                    mention["start"].as_u64(),
                    mention["end"].as_u64(),
                    mention["text"].as_str(),
                ) && end > start
                    && end - start == token.encode_utf16().count() as u64
                    && let Some(i) = utf8_index(text, start as usize)
                    && text[i..].starts_with(token)
                {
                    out.mentions.push((i, i + token.len()))
                }
            }
        }
        out.mentions.sort_unstable();
        let mut end = 0;
        out.mentions.retain(|&(i, j)| {
            if i < end {
                return false;
            }
            end = j;
            true
        });
        let meta = &m["metadata"]["opencodexAnnotations"];
        if let (Some(end), Some(items)) = (meta["end"].as_u64(), meta["items"].as_array())
            && (1..=64).contains(&items.len())
        {
            out.end = utf8_index(m["text"].as_str().unwrap_or_default(), end as usize);
            let mut counts = vec![];
            for kind in ["annotation", "comment"] {
                let count = items.iter().filter(|v| v["kind"] == kind).count();
                if count != 0 {
                    counts.push(format!(
                        "{count} {kind}{}",
                        if count > 1 { "s" } else { "" }
                    ))
                }
            }
            out.summary = counts.join(", ");
            let body = m["text"].as_str().unwrap_or_default();
            let mut numbers = [0, 0];
            let mut annotations = Vec::new();
            for item in items {
                let code = item["kind"] == "comment";
                let number = &mut numbers[usize::from(code)];
                *number += 1;
                let range = |key: &str| -> Option<&str> {
                    let v = &item[key];
                    let a = utf8_index(body, v[0].as_u64()? as usize)?;
                    let b = utf8_index(body, v[1].as_u64()? as usize)?;
                    body.get(a..b)
                };
                annotations.push(Annotation {
                    code,
                    title: format!("{} {number}", if code { "Comment" } else { "Annotation" }),
                    label: item["label"].as_str().unwrap_or_default().into(),
                    quote: range("quote")
                        .unwrap_or_default()
                        .lines()
                        .map(|line| {
                            line.strip_prefix("> ")
                                .or_else(|| line.strip_prefix('>'))
                                .unwrap_or(line)
                        })
                        .collect::<Vec<_>>()
                        .join("\n"),
                    comment: range("comment").unwrap_or_default().into(),
                });
            }
            out.annotations = annotations.into();
            if out.summary.is_empty() {
                out.end = None
            }
        }
        for (index, file) in m["files"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .filter(|(_, f)| f["mention"].is_null())
            .take(100)
        {
            let name = file["name"]
                .as_str()
                .or_else(|| file["mime"].as_str())
                .unwrap_or("Attachment");
            let image = matches!(
                file["mime"].as_str(),
                Some("image/png" | "image/jpeg" | "image/gif" | "image/webp")
            );
            let kind = name
                .rsplit_once('.')
                .map_or("File".into(), |(_, v)| v.to_uppercase());
            out.files.push(File {
                name: name.into(),
                index,
                image,
                kind,
                thumb: thumbnail(file, budget),
            })
        }
        out
    }
    pub fn own<'a>(&self, text: &'a str) -> &'a str {
        if let Some(end) = self.end
            && let Some(own) = text.get(..end)
        {
            return own.trim_end();
        }
        text
    }
    pub fn render(&self, body: Option<El>, t: Theme, key: &str, width: f32, scope: Scope) -> El {
        let mut bubble = col()
            .items_end()
            .gap(8.)
            .max_w(if scope == Scope::Child {
                width
            } else {
                width * 0.82
            })
            .shrink();
        if let Some(id) = &self.side {
            let id = id.clone();
            bubble = bubble.child(
                t.button(&format!("from-{key}"), "From side chat")
                    .child(symbol(&glyph::BubbleChatQuestion, 13., t.muted))
                    .child(label("From side chat", 12., 400., t.secondary))
                    .on_press(move |s: &mut State| {
                        s.open_side(id.clone());
                    }),
            )
        }
        if self.end.is_some() {
            let id = format!("annotations-{key}");
            let items = self.annotations.clone();
            bubble = bubble.child(
                t.button(&format!("annotations-{key}"), &self.summary)
                    .h(30.)
                    .radius(15.)
                    .fill(t.user)
                    .px(12.)
                    .child(symbol(&glyph::BubbleChatQuestion, 14., t.secondary))
                    .child(label(&self.summary, 12., 500., t.secondary))
                    .on_press(move |s: &mut State| {
                        s.preview(Preview::Annotations(id.clone(), items.clone()))
                    }),
            )
        }
        if let Some(body) = body {
            bubble = bubble.child(body)
        }
        for file in &self.files {
            let name = &file.name;
            let element = if let Some(pixels) = &file.thumb {
                let (w, h) = pixels.size();
                let scale = (96. / w as f32).min(76. / h as f32);
                rune::el()
                    .label(name.clone())
                    .size(w as f32 * scale, h as f32 * scale)
                    .radius(9.)
                    .pixels_fit(pixels, SurfaceFit::Fit)
            } else {
                row()
                    .h(76.)
                    .w(240f32.min(width * 0.82))
                    .radius(10.)
                    .fill(t.hover)
                    .center_y()
                    .px(12.)
                    .gap(6.)
                    .child(symbol(&glyph::File01, 15., t.secondary))
                    .child(
                        col()
                            .gap(4.)
                            .shrink()
                            .child(label(name, 12., 500., t.ink).shrink())
                            .child(label(&file.kind, 11., 400., t.muted)),
                    )
            };
            let name = name.clone();
            let (index, image) = (file.index, file.image);
            let message = key.to_owned();
            let cursor = self.cursor.clone();
            bubble = bubble.child(
                element
                    .key(format!("attachment-{message}-{index}"))
                    .label(format!(
                        "{} {name}",
                        if image || docx::supported(&name) {
                            "Preview"
                        } else {
                            "Download"
                        }
                    ))
                    .on_press(move |s: &mut State, tx: &mut rune::Tx| {
                        let session = scope.id(s).to_owned();
                        s.open_attachment(
                            name.clone(),
                            Bytes::Sent {
                                session,
                                message: message.clone(),
                                cursor: cursor.clone(),
                                index,
                            },
                            image,
                            tx,
                        )
                    }),
            )
        }
        bubble
    }
}
