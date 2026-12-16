use super::*;
use base64::prelude::*;
use rune::{PdfPreview, Pixels, Player, PlayerState, SurfaceFit};
use rune_kit::{
    Markdown, MarkdownStyle,
    syntax::{Highlighter, SyntaxTheme, lang_for_path},
};

pub enum Document {
    Text {
        rows: Vec<String>,
        markdown: Option<String>,
        draft: Option<Box<crate::editor::Draft>>,
    },
    Diff(diff::Patch),
    Directory(Vec<(String, bool)>),
    Image(Pixels),
    Pdf {
        bytes: Arc<[u8]>,
        index: usize,
        count: usize,
        image: Pixels,
    },
    Video(Player),
    Word(Vec<String>),
    Binary(u64),
}
fn pdf(bytes: Arc<[u8]>, index: usize) -> Result<Document> {
    let pdf = PdfPreview::open(bytes.clone()).map_err(|e| e.to_string())?;
    let page = pdf.rasterize(index, 1800).map_err(|e| e.to_string())?;
    Ok(Document::Pdf {
        bytes,
        index,
        count: pdf.page_count(),
        image: Pixels::from_rgba(page.width, page.height, page.rgba),
    })
}
fn word(bytes: Vec<u8>) -> Result<Vec<String>> {
    use quick_xml::events::Event;
    use std::io::{Cursor, Read};
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let xml = archive
        .by_name("word/document.xml")
        .map_err(|e| e.to_string())?;
    const LIMIT: u64 = 16 * 1024 * 1024;
    let mut content = Vec::new();
    xml.take(LIMIT + 1)
        .read_to_end(&mut content)
        .map_err(|e| e.to_string())?;
    if content.len() as u64 > LIMIT {
        return Err("Word document exceeds the 16 MiB preview limit.".into());
    }
    let mut reader = quick_xml::Reader::from_reader(content.as_slice());
    let mut paragraphs = vec![];
    let mut paragraph = String::new();
    let mut in_text = false;
    loop {
        match reader.read_event().map_err(|e| e.to_string())? {
            Event::Start(e) if e.local_name().as_ref() == b"t" => in_text = true,
            Event::End(e) if e.local_name().as_ref() == b"t" => in_text = false,
            Event::Text(e) if in_text => {
                paragraph.push_str(&e.decode().map_err(|e| e.to_string())?)
            }
            Event::GeneralRef(r) if in_text => {
                let entity = format!("&{};", r.decode().map_err(|e| e.to_string())?);
                paragraph
                    .push_str(&quick_xml::escape::unescape(&entity).map_err(|e| e.to_string())?)
            }
            Event::Empty(e) if e.local_name().as_ref() == b"tab" => paragraph.push('\t'),
            Event::Empty(e) if e.local_name().as_ref() == b"br" => paragraph.push('\n'),
            Event::End(e) if e.local_name().as_ref() == b"p" => {
                paragraphs.push(std::mem::take(&mut paragraph))
            }
            Event::Eof => break,
            _ => {}
        }
        if paragraphs.len() > 200_000 || paragraph.len() > 128 * 1024 {
            return Err("Document too large to preview.".into());
        }
    }
    Ok(paragraphs)
}
pub fn load(
    api: &Api,
    dir: &str,
    path: &str,
    diff: bool,
    mode: &str,
    full: bool,
) -> Result<Document> {
    let mut params = vec![("directory", dir), ("path", path)];
    if diff {
        params.push(("mode", mode));
        if full {
            params.push(("full", "1"))
        }
        return diff::Patch::parse(&api.get("/workspace/diff", &params)?, full).map(Document::Diff);
    }
    let v: Value = api.get("/workspace/file", &params)?;
    match v["kind"].as_str() {
        Some("text") => {
            let src = string(&v, "text")?;
            let rows = lines(&src)?;
            let draft = if src.len() <= 128 * 1024 {
                Some(Box::new(crate::editor::Draft::new(
                    &src,
                    string(&v, "version")?,
                )))
            } else {
                None
            };
            let markdown = (src.len() <= 200_000
                && matches!(
                    path.rsplit('.')
                        .next()
                        .unwrap_or_default()
                        .to_lowercase()
                        .as_str(),
                    "md" | "markdown" | "mdx"
                ))
            .then_some(src);
            Ok(Document::Text {
                rows,
                draft,
                markdown,
            })
        }
        Some("image") => {
            let uri = string(&v, "uri")?;
            let bytes = if uri.starts_with("/api/workspace/media?") {
                api.media(dir, path)?
            } else {
                let (_, data) = uri.split_once(',').ok_or("Invalid image URI")?;
                BASE64_STANDARD.decode(data).map_err(|e| e.to_string())?
            };
            let (w, h, pixels) = rune::raster_rgba_contain(&bytes, 2560, 2560, Default::default())
                .map_err(|e| e.to_string())?;
            Ok(Document::Image(Pixels::from_rgba(w, h, pixels)))
        }
        Some("pdf") => pdf(api.media(dir, path)?.into(), 0),
        Some("video") => {
            let query = form_urlencoded::Serializer::new(String::new())
                .extend_pairs(params)
                .finish();
            Ok(Document::Video(Player::url(format!(
                "{}/api/workspace/media?{query}",
                api.origin
            ))))
        }
        Some("docx") => word(
            BASE64_STANDARD
                .decode(string(&v, "data")?)
                .map_err(|e| e.to_string())?,
        )
        .map(Document::Word),
        Some("directory") => {
            let mut entries = Vec::new();
            for entry in v["entries"].as_array().ok_or("Missing directory listing")? {
                entries.push((string(entry, "path")?, entry["type"] == "directory"))
            }
            Ok(Document::Directory(entries))
        }
        _ => Ok(Document::Binary(v["bytes"].as_u64().unwrap_or_default())),
    }
}
impl State {
    fn edit_document(&mut self) {
        let Some(Page::Document(path, diff)) = self.panel.page.clone() else {
            return;
        };
        if diff {
            return self.show(Page::Document(path, false));
        }
        if let Some(Ok(Content::Document(doc))) = &mut self.panel.data
            && let Document::Text { draft, .. } = doc.as_mut()
            && let Some(draft) = draft.take()
        {
            self.panel.files.preview = None;
            self.edits
                .start(self.panel.files.directory.clone(), path, *draft)
        }
    }
    fn next_pdf(&mut self, next: bool) {
        let Some(Document::Pdf {
            bytes,
            count,
            index,
            ..
        }) = self.document()
        else {
            return;
        };
        let index = if next {
            (index + 1).min(count.saturating_sub(1))
        } else {
            index.saturating_sub(1)
        };
        let bytes = bytes.clone();
        self.latest(
            |s| &s.panel_read,
            move |_| pdf(bytes, index),
            |s, res| {
                s.panel.revision += 1;
                s.panel.data = Some(res.map(|d| Content::Document(Box::new(d))))
            },
        )
    }
}
pub fn toolbar(s: &State, t: Theme, mut bar: El) -> El {
    if let Some(Page::Document(path, diff)) = &s.panel.page {
        let f = &s.panel.files;
        let target =
            crate::composer::review::Comment::file(&f.directory, path, diff.then(|| f.mode()));
        bar = bar.child(
            t.icon("file-comment", "Comment", &glyph::BubbleChatQuestion)
                .size(24., 26.)
                .on_press(move |s: &mut State, tx: &mut Tx| s.comment(target.clone(), tx)),
        )
    }
    if s.edits.active() {
        return bar.child(
            t.button("save-file", "Save file")
                .child(label("Save", 12., 500., t.ink))
                .on_press(State::save_file),
        );
    }
    match s.document() {
        Some(Document::Diff(_)) => {
            for (n, title) in ["Unified", "Split"].iter().enumerate() {
                let mut b = t
                    .icon(
                        &format!("diff-{n}"),
                        title,
                        if n == 0 {
                            &glyph::LeftToRightListBullet
                        } else {
                            &glyph::PanelRightOpen
                        },
                    )
                    .size(26., 26.);
                if s.prefs.diff_split == (n == 1) {
                    b = b.fill(t.hover)
                }
                bar = bar.child(b.on_press(move |s: &mut State| {
                    s.prefs.diff_split = n == 1;
                    s.panel.revision += 1
                }))
            }
            bar = bar.child(
                t.icon("edit", "Edit file", &glyph::PencilEdit02)
                    .on_press(State::edit_document),
            )
        }
        Some(Document::Text {
            draft, markdown, ..
        }) => {
            if markdown.is_some() {
                let name = if s.panel.files.source {
                    "Preview"
                } else {
                    "Source"
                };
                bar = bar.child(
                    t.button("source", name)
                        .h(26.)
                        .child(label(name, 12., 450., t.secondary))
                        .on_press(|s: &mut State| s.panel.files.source = !s.panel.files.source),
                )
            }
            if draft.is_some() {
                bar = bar.child(
                    t.icon("edit", "Edit file", &glyph::PencilEdit02)
                        .on_press(State::edit_document),
                )
            }
        }
        Some(doc @ (Document::Image(_) | Document::Pdf { .. })) => {
            if let Document::Pdf { index, count, .. } = doc {
                bar = bar
                    .child(
                        t.icon("prev-page", "Previous page", &glyph::ArrowLeft02)
                            .on_press(|s: &mut State| s.next_pdf(false)),
                    )
                    .child(label(&format!("{} / {count}", index + 1), 12., 400., t.ink))
                    .child(
                        t.icon("next-page", "Next page", &glyph::ArrowRight02)
                            .on_press(|s: &mut State| s.next_pdf(true)),
                    )
            }
            for (key, value, step) in [("smaller", "−", -0.25), ("larger", "+", 0.25)] {
                bar = bar.child(
                    t.button(key, value)
                        .size(24., 26.)
                        .center()
                        .px(0.)
                        .child(label(value, 15., 500., t.ink))
                        .on_press(move |s: &mut State| {
                            s.panel.files.zoom = (s.panel.files.zoom + step).clamp(0.25, 4.)
                        }),
                )
            }
        }
        _ => {}
    }
    bar
}
pub fn code_line(path: &str, line: &str, t: Theme) -> El {
    let spans = Highlighter::builtin().shared_spans(
        lang_for_path(path),
        line,
        &SyntaxTheme::neutral(t.dark),
        0,
    );
    text(line.to_owned())
        .w(0.)
        .grow(1.)
        .font(TextStyle::new(12.5, 400.).mono().lh(20.))
        .color(t.ink)
        .spans_shared(spans)
        .wrap_anywhere()
        .selectable(true)
}
pub fn list_view(s: &State, count: usize, render: impl Fn(&State, usize) -> El + 'static) -> El {
    col()
        .key(format!("file-scroll-{}", s.panel.revision))
        .w_full()
        .h(0.)
        .grow(1.)
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            col()
                .w_full()
                .key("file-rows")
                .growth(GrowthSpec::default())
                .virtual_rows(
                    count,
                    20.,
                    |_: &State, i| format!("line-{i}").into(),
                    render,
                )
                .virtual_rows_version(s.panel.revision),
        )
}
fn markdown_link(s: &mut State, url: &str, tx: &mut Tx) {
    if s.session_link(url) {
        return;
    }
    if crate::browser::local(url) {
        return s.browse(url);
    }
    if let Some(Page::Document(path, _)) = &s.panel.page
        && let Some(dir) = s.directory()
        && let Some(folder) = std::path::Path::new(dir).join(path).parent()
        && let Some(link) = folder
            .to_str()
            .and_then(|p| crate::browser::html_link(p, url))
    {
        return s.browse(&link);
    }
    if url.starts_with("http://") || url.starts_with("https://") || url.starts_with("mailto:") {
        if !s.headless
            && let Err(e) = tx.open_url(url)
        {
            s.panel.files.error = Some(e.to_string())
        }
        return;
    }
    if url.starts_with(['#', '/']) || url.contains(':') {
        return;
    }
    let Some(Page::Document(path, _)) = &s.panel.page else {
        return;
    };
    let mut segments = path.split('/').collect::<Vec<_>>();
    segments.pop();
    for part in url.split('#').next().unwrap_or_default().split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if segments.pop().is_none() {
                    return;
                }
            }
            _ => segments.push(part),
        }
    }
    s.show(Page::Document(segments.join("/"), false))
}
pub fn view(s: &State, t: Theme, width: f32) -> El {
    let Some(doc) = s.document() else {
        return label("Loading…", 13., 400., t.muted).padding(12.);
    };
    let path = s.panel.page.as_ref().unwrap().title();
    match doc {
        Document::Text {
            markdown: Some(src),
            ..
        } if !s.panel.files.source => {
            let pad = if width > 380. { 32. } else { 16. };
            col()
                .key("file-markdown")
                .w_full()
                .h(0.)
                .grow(1.)
                .padding(pad)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(
                    Markdown::new(src.clone())
                        .key(format!("preview-{}", s.panel.revision))
                        .on_link_tx(markdown_link)
                        .selectable(true)
                        .tasks_read_only()
                        .windowed(true)
                        .render(
                            &MarkdownStyle::neutral(t.dark)
                                .text(t.ink)
                                .muted(t.muted)
                                .body_font(TextStyle::new(14., 400.).lh(24.))
                                .heading_font(1, TextStyle::new(25., 600.).lh(34.))
                                .heading_margin(1, 0., 20.)
                                .prose_width(width - pad * 2.),
                        ),
                )
        }
        Document::Text { rows, .. } => list_view(s, rows.len(), move |s, i| {
            let Some(Document::Text { rows, .. }) = s.document() else {
                return col();
            };
            row()
                .w_full()
                .min_h(20.)
                .px(10.)
                .gap(8.)
                .child(
                    label(&(i + 1).to_string(), 11., 400., t.muted)
                        .w(32.)
                        .pt(3.),
                )
                .child(code_line(
                    s.panel.page.as_ref().unwrap().title(),
                    &rows[i],
                    t,
                ))
        }),
        Document::Diff(patch) => patch.view(s, t, path),
        Document::Directory(entries) => list_view(s, entries.len(), move |s, i| {
            let Some(Document::Directory(entries)) = s.document() else {
                return col();
            };
            let (path, folder) = &entries[i];
            let path = path.clone();
            t.button(&format!("entry-{i}"), &path)
                .w_full()
                .h(30.)
                .child(symbol(
                    if *folder {
                        &glyph::Folder01
                    } else {
                        &glyph::File01
                    },
                    15.,
                    t.secondary,
                ))
                .child(label(&path, 12., 400., t.ink))
                .on_press(move |s: &mut State| s.show(Page::Document(path.clone(), false)))
        }),
        Document::Word(paragraphs) => col()
            .w_full()
            .h(0.)
            .grow(1.)
            .fill(t.under)
            .child(
                label("Word document · Read-only preview", 11., 400., t.muted)
                    .w_full()
                    .padding(12.)
                    .fill(t.surface),
            )
            .child(col().w_full().h(0.).grow(1.).padding(32.).child(list_view(
                s,
                paragraphs.len(),
                move |s, i| {
                    let Some(Document::Word(paragraphs)) = s.document() else {
                        return col();
                    };
                    text(paragraphs[i].clone())
                        .font(TextStyle::new(15., 400.).lh(24.))
                        .color(t.ink)
                        .w_full()
                        .fill(t.surface)
                        .px(40.)
                        .py(8.)
                        .pt(if i == 0 { 48. } else { 8. })
                        .pb(if i + 1 == paragraphs.len() { 48. } else { 8. })
                        .wrap_anywhere()
                        .selectable(true)
                },
            ))),
        Document::Image(image) | Document::Pdf { image, .. } => {
            let (iw, ih) = image.size();
            let w = (width - 28.) * s.panel.files.zoom;
            let h = w * ih as f32 / iw.max(1) as f32;
            let mut picture = el().size(w, h).pixels_fit(image, SurfaceFit::Fit);
            let f = &s.panel.files;
            if matches!(doc, Document::Image(_)) && f.annotate {
                let target = crate::composer::review::Comment::file(&f.directory, path, None);
                picture=picture.key("image-point").label("Choose an image point").on_press(move|s:&mut State,tx:&mut Tx|{
                    if let Some(pt)=tx.press_point(){
                        let scale=(pt.w/iw as f32).min(pt.h/ih as f32);
                        let (x,y)=(50.+100.*(pt.x-pt.w/2.)/(scale*iw as f32),50.+100.*(pt.y-pt.h/2.)/(scale*ih as f32));
                        if !(0. ..=100.).contains(&x)||!(0. ..=100.).contains(&y){return}
                        s.panel.files.annotate=false;
                        s.comment(target.clone().quoted(format!("Image point: {x:.1}% from left, {y:.1}% from top. Original dimensions: {iw} × {ih}.")),tx)
                    }
                })
            }
            if matches!(doc, Document::Image(_)) && s.panel.files.zoom <= 1. {
                return col()
                    .w_full()
                    .h(0.)
                    .grow(1.)
                    .fill(t.under)
                    .child(
                        row()
                            .w_full()
                            .h(38.)
                            .px(12.)
                            .center_y()
                            .fill(t.surface)
                            .child(label(&format!("{iw} × {ih}"), 11., 400., t.muted))
                            .child(spacer())
                            .child(label(
                                &format!("{:.0}%", 100. * w / iw as f32),
                                12.,
                                400.,
                                t.secondary,
                            ))
                            .child(
                                t.button("fit", "Fit image")
                                    .child(label("Fit", 12., 450., t.ink))
                                    .on_press(|s: &mut State| s.panel.files.zoom = 1.),
                            ),
                    )
                    .child(
                        col()
                            .w_full()
                            .h(0.)
                            .grow(1.)
                            .center()
                            .padding(12.)
                            .child(picture.shrink().max_h(640.)),
                    )
                    .child(
                        row()
                            .w_full()
                            .h(38.)
                            .px(8.)
                            .center_y()
                            .fill(t.surface)
                            .child(spacer())
                            .child(
                                t.button("annotate-point", "Annotate point")
                                    .child(label(
                                        if f.annotate {
                                            "Cancel"
                                        } else {
                                            "Annotate point"
                                        },
                                        12.,
                                        450.,
                                        t.secondary,
                                    ))
                                    .on_press(|s: &mut State| {
                                        s.panel.files.annotate = !s.panel.files.annotate
                                    }),
                            )
                            .child(
                                t.button("image-comment", "Comment")
                                    .child(label("Comment", 12., 450., t.ink))
                                    .on_press(|s: &mut State, tx: &mut Tx| {
                                        if let Some(Page::Document(path, _)) = &s.panel.page {
                                            s.comment(
                                                crate::composer::review::Comment::file(
                                                    &s.panel.files.directory,
                                                    path,
                                                    None,
                                                ),
                                                tx,
                                            )
                                        }
                                    }),
                            ),
                    );
            }
            col()
                .key(format!("picture-{}", s.panel.revision))
                .w_full()
                .h(0.)
                .grow(1.)
                .items_center()
                .padding(12.)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(row().w_full().key("picture-x").scroll_x().child(picture))
        }
        Document::Video(p) => video(t, p, width, false),
        Document::Binary(bytes) => label(
            &format!("Binary file · {bytes} bytes. Text preview is unavailable."),
            13.,
            400.,
            t.muted,
        )
        .wrap()
        .padding(12.),
    }
}
impl State {
    pub fn full_video(&self, t: Theme, width: f32) -> Option<El> {
        if !self.panel.files.video_full {
            return None;
        }
        let Document::Video(p) = self.document()? else {
            return None;
        };
        Some(
            col()
                .w_full()
                .h_full()
                .fill(t.under)
                .child(video(t, p, width, true)),
        )
    }
    pub fn video_key(&mut self, e: &rune::KeyEvent) -> bool {
        if !self.panel.files.video_full || e.mods.cmd {
            return false;
        }
        let Some(Document::Video(p)) = self.document() else {
            return false;
        };
        match &e.key {
            rune::Key::Escape => self.panel.files.video_full = false,
            rune::Key::Text(s) if s == " " => {
                if p.is_playing() {
                    p.pause()
                } else {
                    p.play()
                }
            }
            rune::Key::Text(s) if s == "m" => p.set_muted(!p.muted()),
            rune::Key::Up => volume(p, p.volume() + 0.05),
            rune::Key::Down => volume(p, p.volume() - 0.05),
            rune::Key::Right => p.seek((p.time() + 5.).min(p.duration().unwrap_or(f64::MAX))),
            rune::Key::Left => p.seek((p.time() - 5.).max(0.)),
            _ => {}
        }
        true
    }
}
fn volume(p: &Player, value: f32) {
    p.set_volume(value.clamp(0., 1.));
    p.set_muted(value <= 0.);
}
fn video(t: Theme, p: &Player, width: f32, full: bool) -> El {
    if let PlayerState::Failed(e) = p.state() {
        return col()
            .w_full()
            .grow(1.)
            .center()
            .gap(10.)
            .padding(12.)
            .child(label(&e, 13., 400., t.error).wrap())
            .child(
                t.button("video-retry", "Retry")
                    .fill(t.hover)
                    .child(label("Retry", 13., 500., t.ink))
                    .on_press(|s: &mut State| {
                        s.panel.files.video_full = false;
                        s.load_document()
                    }),
            );
    }
    let mut controls = row().w_full().h(42.).center_y().px(8.).gap(4.);
    for (key, title) in [
        ("play", if p.is_playing() { "Pause" } else { "Play" }),
        ("rewind", "−10s"),
        ("forward", "+10s"),
        ("mute", if p.muted() { "Unmute" } else { "Mute" }),
    ] {
        if width < 420. && matches!(key, "rewind" | "forward") {
            continue;
        }
        let player = p.clone();
        controls = controls.child(
            t.button(key, title)
                .px(6.)
                .child(label(title, 12., 500., t.ink))
                .on_press(move |_: &mut State| match key {
                    "play" => {
                        if player.is_playing() {
                            player.pause()
                        } else {
                            player.play()
                        }
                    }
                    "mute" => player.set_muted(!player.muted()),
                    _ => player.seek(
                        (player.time() + if key == "rewind" { -10. } else { 10. })
                            .clamp(0., player.duration().unwrap_or(f64::MAX)),
                    ),
                }),
        )
    }
    if width >= 520. {
        let drag = p.clone();
        let tap = p.clone();
        let level = if p.muted() {
            0.
        } else {
            p.volume().clamp(0., 1.)
        };
        controls = controls.child(
            row()
                .key("video-volume")
                .role("slider")
                .label(format!("Volume {:.0}%", level * 100.))
                .size(80., 28.)
                .center()
                .child(
                    row()
                        .size(80., 4.)
                        .radius(2.)
                        .fill(t.border)
                        .child(el().size(80. * level, 4.).radius(2.).fill(t.ink)),
                )
                .on_drag(move |_: &mut State, d, _| volume(&drag, d.x / 80.))
                .on_press(move |_: &mut State, tx: &mut Tx| {
                    if let Some(pt) = tx.press_point() {
                        volume(&tap, pt.x / 80.)
                    }
                }),
        );
    }
    let plane = el()
        .w_full()
        .video(p, SurfaceFit::Fit)
        .on_double_press(|s: &mut State| s.panel.files.video_full = !s.panel.files.video_full);
    let mut out = col()
        .w_full()
        .h(0.)
        .grow(1.)
        .fill(if full { rune::Color::srgb(0) } else { t.under })
        .px(if full { 0. } else { 14. });
    if full {
        out = out.child(plane.h_full().absolute(0., 0.)).child(spacer());
        controls = controls.fill(t.under.alpha(0.94));
    } else {
        out = out.child(plane.h(0.).grow(1.))
    }
    if let Some(duration) = p.duration().filter(|d| *d > 0.) {
        let track = (width - 40.).max(100.);
        let seek = p.clone();
        let drag = p.clone();
        out = out.child(
            row().w_full().h(16.).center().child(
                row()
                    .key("seek-video")
                    .w(track)
                    .h(5.)
                    .radius(3.)
                    .fill(t.border)
                    .child(
                        el().h(5.)
                            .w((p.time() / duration).clamp(0., 1.) as f32 * track)
                            .radius(3.)
                            .fill(t.ink),
                    )
                    .on_drag(move |_: &mut State, d, _| {
                        drag.seek_fast(duration * (d.x / track).clamp(0., 1.) as f64)
                    })
                    .on_press(move |_: &mut State, tx: &mut Tx| {
                        if let Some(pt) = tx.press_point() {
                            seek.seek(duration * (pt.x / track).clamp(0., 1.) as f64)
                        }
                    }),
            ),
        )
    }
    out.child(
        controls
            .child(spacer())
            .child(label(
                &format!("{:.0} / {:.0}s", p.time(), p.duration().unwrap_or_default()),
                12.,
                400.,
                t.muted,
            ))
            .child(
                t.icon(
                    "video-full",
                    if full {
                        "Exit full screen"
                    } else {
                        "Full screen"
                    },
                    if full {
                        &glyph::MinimizeScreen
                    } else {
                        &glyph::MaximizeScreen
                    },
                )
                .on_press(|s: &mut State| s.panel.files.video_full = !s.panel.files.video_full),
            ),
    )
}
