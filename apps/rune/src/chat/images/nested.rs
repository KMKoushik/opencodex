//! Rune Kit lifts free-standing images into blocks but keeps only alt text
//! inside links, styled text, headings and tables. Give these images native
//! inline slots, mapping their ranges back to the unmodified Markdown.
use super::*;
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use rune::{InlineAlign, InlineBox};
use rune_kit::{InlineBlockKind, InlineBoxItem, InlineDecorations, InputEdit, InputTransform};
use std::hash::{DefaultHasher, Hash, Hasher};

const FIRST: u32 = 0xf0000;
const MAX: usize = 256;
struct Picture {
    range: std::ops::Range<usize>,
    src: String,
    alt: String,
}
#[derive(Clone)]
pub(crate) struct Nested {
    key: u64,
    pictures: Arc<[Picture]>,
}
#[derive(Default)]
pub(crate) struct Layout {
    pub nested: Option<Nested>,
    pub trailing_image: bool,
}
impl Layout {
    pub(crate) fn scan(src: &str) -> Self {
        if !src.contains("![") || src.len() > MIB {
            return Self::default();
        }
        let mut trailing_image = false;
        let mut bytes = 0;
        let mut pictures = vec![];
        let mut depth = 0;
        let mut tags = vec![];
        let mut image: Option<Picture> = None;
        let options =
            Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
        for (event, range) in Parser::new_ext(src, options).into_offset_iter() {
            match event {
                Event::Start(tag) => {
                    if let Tag::Image { dest_url, .. } = &tag
                        && depth > 0
                        && image.is_none()
                        && !dest_url.is_empty()
                        && bytes + dest_url.len() <= MIB
                        && (dest_url.len() <= 16384 || dest_url.starts_with("data:image/"))
                        && pictures.len() < MAX
                    {
                        bytes += dest_url.len();
                        image = Some(Picture {
                            range,
                            src: dest_url.to_string(),
                            alt: String::new(),
                        });
                    }
                    let nested = matches!(
                        tag,
                        Tag::Link { .. }
                            | Tag::Strong
                            | Tag::Strikethrough
                            | Tag::Emphasis
                            | Tag::Heading { .. }
                            | Tag::TableCell
                    );
                    tags.push(nested);
                    depth += usize::from(nested);
                }
                Event::End(tag) => {
                    depth -= usize::from(tags.pop().unwrap_or_default());
                    if tag == TagEnd::Image {
                        trailing_image = true
                    }
                    if tag == TagEnd::Table {
                        trailing_image = false
                    }
                    if let Some(img) = image.take_if(|img| img.range == range) {
                        pictures.push(img);
                    }
                }
                Event::Text(v) | Event::Code(v) => {
                    trailing_image = false;
                    if let Some(img) = &mut image {
                        img.alt.push_str(&v)
                    } else if v
                        .chars()
                        .any(|c| (FIRST..FIRST + MAX as u32).contains(&(c as u32)))
                    {
                        return Self::default();
                    }
                }
                _ => trailing_image = false,
            }
        }
        let nested = (!pictures.is_empty()).then(|| {
            let mut h = DefaultHasher::new();
            src.hash(&mut h);
            Nested {
                key: h.finish(),
                pictures: pictures.into(),
            }
        });
        Self {
            nested,
            trailing_image,
        }
    }
}
impl Nested {
    pub(crate) fn transform(&self) -> InputTransform {
        let pictures = self.pictures.clone();
        // A content-specific key keeps offsets relative to the full source,
        // never to an incremental tail from a different snapshot.
        InputTransform::new(move |_| {
            pictures
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    InputEdit::new(p.range.clone(), char::from_u32(FIRST + i as u32).unwrap())
                })
                .collect()
        })
        .key(self.key)
    }
}
pub(crate) struct Inline(Frames, Nested);
impl Inline {
    pub(in crate::chat) fn contains(&self, text: &str) -> bool {
        text.chars()
            .any(|c| (c as u32).wrapping_sub(FIRST) < self.1.pictures.len() as u32)
    }
    pub(super) fn new(frames: Frames, nested: Nested) -> Self {
        Self(frames, nested)
    }
    pub(in crate::chat) fn key(&self) -> u64 {
        self.1.key
    }
    pub(in crate::chat) fn decorate(
        &self,
        kind: InlineBlockKind,
        content: &str,
        out: &mut InlineDecorations,
    ) {
        let width = match kind {
            InlineBlockKind::TableCell | InlineBlockKind::TableHeader => {
                (self.0.width - if self.0.document { 28. } else { 24. }).max(1.)
            }
            _ => self.0.width,
        };
        for (at, c) in content.char_indices() {
            let Some(i) = (c as u32).checked_sub(FIRST) else {
                continue;
            };
            let Some(p) = self.1.pictures.get(i as usize) else {
                continue;
            };
            let (mut view, [w, mut h]) = self.0.view(&p.src, &p.alt, width);
            if matches!(
                kind,
                InlineBlockKind::TableCell | InlineBlockKind::TableHeader
            ) {
                view = col().w(w).py(12.).child(view);
                h += 24.;
            }
            out.push_inline_box(
                InlineBoxItem::replace(
                    at..at + c.len_utf8(),
                    InlineBox::new(w, h).align(InlineAlign::TextCenter),
                    view,
                )
                .copy_replaced(false)
                .a11y_exclude_replaced(true),
            );
        }
    }
}
