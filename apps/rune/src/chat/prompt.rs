use super::*;
use base64::prelude::*;
use rune::{Pixels, SurfaceFit};

#[derive(Default)]
pub(super) struct Context {
    end: Option<usize>,
    summary: String,
    files: Vec<(String, Option<Pixels>)>,
}
fn utf8_index(text: &str, end: usize) -> Option<usize> {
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
    pub fn read(m: &Value, budget: &mut usize) -> Self {
        let mut out = Self::default();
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
            out.summary = counts.join(" · ");
            if out.summary.is_empty() {
                out.end = None
            }
        }
        for file in m["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|f| f["mention"].is_null())
            .take(32)
        {
            let name = file["name"]
                .as_str()
                .or_else(|| file["mime"].as_str())
                .unwrap_or("Attachment");
            out.files.push((name.to_owned(), thumbnail(file, budget)))
        }
        out
    }
    pub fn own<'a>(&self, text: &'a str, expanded: bool) -> &'a str {
        if !expanded
            && let Some(end) = self.end
            && let Some(own) = text.get(..end)
        {
            return own.trim_end();
        }
        text
    }
    pub fn render(&self, body: Option<El>, t: Theme, key: &str, width: f32) -> El {
        let mut bubble = col().items_end().gap(8.).max_w(width * 0.82).shrink();
        if self.end.is_some() {
            let id = key.to_owned();
            bubble = bubble.child(
                t.button(&format!("annotations-{key}"), &self.summary)
                    .h(30.)
                    .radius(15.)
                    .fill(t.user)
                    .px(12.)
                    .child(symbol(&glyph::BubbleChatQuestion, 14., t.secondary))
                    .child(label(&self.summary, 12., 500., t.secondary))
                    .on_press(move |s: &mut State| s.chat.toggle(&id)),
            )
        }
        if let Some(body) = body {
            bubble = bubble.child(body)
        }
        for (name, image) in &self.files {
            bubble = bubble.child(if let Some(pixels) = image {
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
                    .child(label(name, 12., 500., t.ink).shrink())
            })
        }
        bubble
    }
}
