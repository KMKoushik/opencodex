use super::*;
use base64::prelude::*;
use std::{io::Read, path::PathBuf, sync::Arc};

const MIB: usize = 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Attachment {
    name: String,
    mime: String,
    #[serde(with = "encoded")]
    bytes: Arc<[u8]>,
    #[serde(skip)]
    thumbnail: Option<Option<rune::Pixels>>,
}
mod encoded {
    use super::*;
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&BASE64_STANDARD.encode(v))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Arc<[u8]>, D::Error> {
        BASE64_STANDARD
            .decode(String::deserialize(d)?)
            .map(Into::into)
            .map_err(serde::de::Error::custom)
    }
}
impl Attachment {
    pub(super) fn restore(message: &Value) -> crate::Result<Vec<Self>> {
        let mut files = Vec::new();
        let mut images = 0;
        for file in message["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|v| v["mention"].is_null())
        {
            if files.len() == 100 {
                return Err("Attach up to 100 files per message.".into());
            }
            let name = file["name"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("attachment");
            let mime = file["mime"].as_str().unwrap_or("application/octet-stream");
            let image = matches!(
                mime,
                "image/png" | "image/jpeg" | "image/webp" | "image/gif"
            );
            let limit = if image { 10 } else { 20 };
            let data = file["data"]
                .as_str()
                .ok_or("The original attachment is unavailable.")?;
            let size = data.trim_end_matches('=').len() * 3 / 4;
            if size > limit * MIB {
                return Err(format!("{name} exceeds the {limit} MiB limit"));
            }
            let bytes = BASE64_STANDARD
                .decode(data)
                .map_err(|e| format!("{name}: {e}"))?;
            if image {
                images += bytes.len();
                if images > 80 * MIB {
                    return Err("Images must total 80 MiB or less per message.".into());
                }
            }
            files.push(Self {
                name: name.into(),
                mime: mime.into(),
                bytes: bytes.into(),
                thumbnail: None,
            })
        }
        Ok(files)
    }
    fn file(path: PathBuf) -> crate::Result<Self> {
        let name = path
            .file_name()
            .and_then(|v| v.to_str())
            .ok_or("Invalid file name")?
            .to_owned();
        let mime = match path
            .extension()
            .and_then(|v| v.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase()
            .as_str()
        {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "webp" => "image/webp",
            "pdf" => "application/pdf",
            _ => "",
        };
        let meta = path.metadata().map_err(|e| format!("{name}: {e}"))?;
        if !meta.is_file() {
            return Err(format!("{name} is not a regular file"));
        }
        let limit = if mime.starts_with("image/") { 10 } else { 20 };
        let max = (limit * MIB) as u64;
        let kind = if mime.starts_with("image/") {
            "image"
        } else {
            "file"
        };
        let error = || format!("{name} exceeds the {limit} MiB {kind} limit.");
        if meta.len() > max {
            return Err(error());
        }
        let mut bytes = Vec::with_capacity(meta.len() as usize);
        std::fs::File::open(path)
            .and_then(|f| f.take(max + 1).read_to_end(&mut bytes))
            .map_err(|e| format!("{name}: {e}"))?;
        if bytes.len() as u64 > max {
            return Err(error());
        }
        let sample = &bytes[..bytes.len().min(8192)];
        let controls = sample
            .iter()
            .filter(|&&v| v < 9 || (14..32).contains(&v))
            .count();
        let mime = if !mime.is_empty() {
            mime
        } else if sample.contains(&0)
            || controls * 10 > sample.len()
            || std::str::from_utf8(sample).is_err_and(|e| e.error_len().is_some())
        {
            "application/octet-stream"
        } else {
            "text/plain"
        };
        Ok(Self {
            name,
            mime: mime.into(),
            bytes: bytes.into(),
            thumbnail: None,
        })
    }
    pub fn payload(&self) -> Value {
        let mut uri = format!("data:{};base64,", self.mime);
        BASE64_STANDARD.encode_string(&self.bytes, &mut uri);
        json!({"name":self.name,"uri":uri})
    }
}
impl Draft {
    pub(super) fn attach_page(&mut self, bytes: Vec<u8>) -> bool {
        if bytes.len() > 10 * MIB {
            self.attachment_error = Some("The screenshot exceeds the 10 MiB image limit.".into());
            return false;
        }
        let count = self.files.len();
        self.add(vec![Attachment {
            name: format!("page-{}.png", count + 1),
            mime: "image/png".into(),
            bytes: bytes.into(),
            thumbnail: None,
        }]);
        self.files.len() > count
    }
    fn add(&mut self, files: Vec<Attachment>) {
        if self.files.len() + files.len() > 100 {
            self.attachment_error = Some("Attach up to 100 files per message.".into());
            return;
        }
        let images = self
            .files
            .iter()
            .chain(&files)
            .filter(|f| f.mime.starts_with("image/"))
            .map(|f| f.bytes.len())
            .sum::<usize>();
        if images > 80 * MIB {
            self.attachment_error = Some("Images must total 80 MiB or less per message.".into());
            return;
        }
        self.files.extend(files);
        self.revision += 1;
        self.attachment_error = None;
    }
}
impl State {
    pub fn thumbnails(&mut self) {
        self.load_thumbs(Pane::Main)
    }
    pub(super) fn load_thumbs(&mut self, pane: Pane) {
        let slot: fn(&State) -> &rune::Latest<crate::Update> = match pane {
            Pane::Main => |s| &s.drafts.thumbs,
            Pane::Side => |s| &s.drafts.side_thumbs,
        };
        slot(self).cancel();
        let key = pane.key(self).to_owned();
        let pending = pane
            .draft(self)
            .files
            .iter()
            .filter(|file| file.mime.starts_with("image/") && file.thumbnail.is_none())
            .map(|file| file.bytes.clone())
            .collect::<Vec<_>>();
        if pending.is_empty() {
            return;
        }
        self.latest(
            slot,
            move |_| {
                Ok(pending
                    .into_iter()
                    .map(|bytes| {
                        let pixels =
                            rune::raster_rgba_contain(&bytes, 112, 112, Default::default())
                                .ok()
                                .map(|(w, h, data)| rune::Pixels::from_rgba(w, h, data));
                        (bytes, pixels)
                    })
                    .collect::<Vec<_>>())
            },
            move |s, r| {
                if pane.key(s) != key {
                    return;
                }
                if let Ok(items) = r {
                    for (bytes, pixels) in items {
                        if let Some(file) = pane
                            .edit(s)
                            .files
                            .iter_mut()
                            .find(|file| Arc::ptr_eq(&bytes, &file.bytes))
                        {
                            file.thumbnail = Some(pixels)
                        }
                    }
                }
            },
        )
    }
    pub(super) fn attach(&mut self, pane: Pane, paths: &[PathBuf], tx: &mut Tx) {
        self.drafts.drop_target = None;
        let key = pane.key(self).to_owned();
        tx.focus_when_shown(format!("draft-{key}"), false);
        let d = pane.edit(self);
        if paths.len() + d.files.len() > 100 {
            d.attachment_error = Some("Attach up to 100 files per message.".into());
            return;
        }
        if d.reading || d.sending {
            return;
        }
        d.reading = true;
        let paths = paths.to_vec();
        self.work(
            move || {
                let mut files = vec![];
                let mut images = 0;
                for path in paths {
                    let file = Attachment::file(path)?;
                    if file.mime.starts_with("image/") {
                        images += file.bytes.len()
                    }
                    if images > 80 * MIB {
                        return Err("Images must total 80 MiB or less per message.".into());
                    }
                    files.push(file)
                }
                Ok(files)
            },
            move |s, result| {
                let Some(d) = s.drafts.existing(&key) else {
                    return;
                };
                s.store.dirty = true;
                d.reading = false;
                match result {
                    Ok(files) => d.add(files),
                    Err(e) => d.attachment_error = Some(e),
                }
                if pane.key(s) == key {
                    s.load_thumbs(pane)
                }
            },
        )
    }
    pub(super) fn paste_prompt(
        &mut self,
        pane: Pane,
        content: &rune::ClipboardContent,
        tx: &mut Tx,
    ) -> bool {
        // Plain text uses Rune's normal selection, undo and input-change path.
        // Some pasteboards supply a caption alongside a file or PNG.
        if content.files().is_empty() && content.image().is_none() {
            return false;
        }
        if !content.text().is_empty() {
            pane.edit(self).editor.paste(content.text());
            self.input_changed(pane, tx)
        }
        if !content.files().is_empty() {
            self.attach(pane, content.files(), tx);
            return true;
        }
        let d = pane.edit(self);
        if let Some(img) = content.image() {
            let bytes = img.png();
            let name = format!("image-{}.png", d.files.len() + 1);
            if bytes.len() > 10 * MIB {
                d.attachment_error = Some(format!("{name} exceeds the 10 MiB image limit."));
                return true;
            }
            d.add(vec![Attachment {
                name,
                mime: "image/png".into(),
                bytes: Arc::from(bytes),
                thumbnail: None,
            }]);
            self.load_thumbs(pane);
        }
        true
    }
    pub(super) fn choose_files(&mut self, pane: Pane, tx: &mut Tx) {
        let key = pane.key(self).to_owned();
        tx.open_files(Default::default(), move |s: &mut State, r, tx| {
            if key == pane.key(s) {
                match r {
                    Ok(Some(files)) => s.attach(pane, &files, tx),
                    Ok(None) => {}
                    Err(e) => pane.edit(s).attachment_error = Some(e.to_string()),
                }
            }
        })
    }
}
pub(super) fn chips(d: &Draft, t: Theme, pane: Pane) -> El {
    let mut out = row().gap(8.);
    for (i, f) in d.files.iter().enumerate() {
        let size = match f.bytes.len() {
            n if n < 1024 => format!("{n} B"),
            n if n < MIB => format!("{} KB", n.div_ceil(1024)),
            n => format!("{:.1} MB", n as f64 / MIB as f64),
        };
        out = out.child(
            row()
                .key(format!("attachment-{i}"))
                .w(220.)
                .h(58.)
                .px(7.)
                .radius(12.)
                .fill(t.hover)
                .border(1., t.border)
                .gap(8.)
                .center_y()
                .child({
                    let thumb = row()
                        .key(format!("draft-file-{i}"))
                        .size(44., 44.)
                        .radius(6.)
                        .fill(t.user)
                        .center()
                        .role("button")
                        .focusable(true)
                        .label(format!(
                            "{} {}",
                            if f.mime.starts_with("image/") || crate::docx::supported(&f.name) {
                                "Preview"
                            } else {
                                "Download"
                            },
                            f.name
                        ))
                        .on_press(move |s: &mut State, tx: &mut Tx| {
                            if let Some(file) = pane.draft(s).files.get(i) {
                                s.draft_file(
                                    file.name.clone(),
                                    file.bytes.clone(),
                                    file.mime.starts_with("image/"),
                                    tx,
                                )
                            }
                        });
                    if let Some(Some(image)) = &f.thumbnail {
                        thumb.pixels_fit(image, rune::SurfaceFit::Fill)
                    } else {
                        thumb.child(symbol(&glyph::Attachment01, 20., t.secondary))
                    }
                })
                .child(
                    col()
                        .w(0.)
                        .grow(1.)
                        .gap(6.)
                        .child(label(&f.name, 12., 400., t.ink).help(f.name.clone()))
                        .child(label(&size, 11., 400., t.muted)),
                )
                .child(
                    t.icon(
                        &format!("detach-{i}"),
                        &format!("Remove {}", f.name),
                        &glyph::Cancel01,
                    )
                    .on_press(move |s: &mut State, tx: &mut Tx| {
                        let d = pane.edit(s);
                        if i < d.files.len() {
                            d.files.remove(i);
                            d.attachment_error = None;
                            d.revision += 1;
                            tx.focus_when_shown(format!("draft-{}", pane.key(s)), false)
                        }
                    }),
                ),
        )
    }
    col()
        .key("attachments")
        .label("Attachments")
        .w_full()
        .px(4.)
        .pb(4.)
        .child(
            rune::el()
                .key("file-strip")
                .scroll_x()
                .w_full()
                .h(58.)
                .child(out),
        )
}
