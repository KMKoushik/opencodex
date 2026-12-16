use super::*;
use crate::Result;
use roxmltree::{Document, Node, ParsingOptions};
use std::{
    collections::HashMap,
    io::{Cursor, Read},
};
use zip::ZipArchive;

type Package<'a> = ZipArchive<Cursor<&'a [u8]>>;
const LARGE: &str = "This document is too large for preview. Download it to open in Word.";

fn part(pkg: &mut Package, name: &str, max: u64) -> Result<Vec<u8>> {
    let file = pkg.by_name(name).map_err(|e| e.to_string())?;
    if file.size() > max {
        return Err(LARGE.into());
    }
    let mut bytes = Vec::new();
    file.take(max + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > max {
        return Err(LARGE.into());
    }
    Ok(bytes)
}
fn xml(bytes: &[u8]) -> Result<Document<'_>> {
    let source = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    Document::parse_with_options(
        source,
        ParsingOptions {
            nodes_limit: 200_000,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())
}
fn attr<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.attributes()
        .find(|a| a.name() == name)
        .map(|a| a.value())
}
fn prop<'a>(node: Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|n| n.has_tag_name(name))
        .and_then(|n| attr(n, "val"))
}

// Only local, embedded raster relationships. Package names are never mapped
// to host paths or fetched over the network. Decode each image at most once.
#[derive(Default)]
struct Images {
    names: HashMap<String, String>,
    decoded: HashMap<String, Option<Pixels>>,
    size: usize,
}
impl Images {
    fn read(pkg: &mut Package) -> Result<Self> {
        let mut images = Self::default();
        let name = "word/_rels/document.xml.rels";
        if pkg.index_for_name(name).is_none() {
            return Ok(images);
        }
        let bytes = part(pkg, name, 1024 * 1024)?;
        let rels = xml(&bytes)?;
        for rel in rels.root_element().children().filter(Node::is_element) {
            if rel.attribute("TargetMode") == Some("External")
                || !rel.attribute("Type").is_some_and(|t| t.ends_with("/image"))
            {
                continue;
            }
            if let (Some(id), Some(target)) = (rel.attribute("Id"), rel.attribute("Target"))
                && let Some(file) = target.trim_start_matches("/word/").strip_prefix("media/")
                && !file.contains(['/', '\\'])
                && matches!(
                    file.rsplit('.')
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase()
                        .as_str(),
                    "jpeg" | "jpg" | "png" | "gif" | "webp"
                )
            {
                images.names.insert(id.into(), format!("word/media/{file}"));
            }
        }
        Ok(images)
    }
    fn get(&mut self, pkg: &mut Package, id: &str) -> Option<Pixels> {
        let name = self.names.get(id)?;
        if let Some(result) = self.decoded.get(name) {
            return result.clone();
        }
        if self.decoded.len() >= 32 || self.size >= 24 * 1024 * 1024 {
            return None;
        }
        let result = part(pkg, name, 750_000).ok().and_then(|bytes| {
            let (w, h, data) =
                rune::raster_rgba_contain(&bytes, 1280, 1280, Default::default()).ok()?;
            if data.len() > 24 * 1024 * 1024 - self.size {
                return None;
            }
            self.size += data.len();
            Some(Pixels::from_rgba(w, h, data))
        });
        self.decoded.insert(name.clone(), result.clone());
        result
    }
}

#[derive(Default)]
struct Lists {
    formats: HashMap<(u32, u32), bool>,
    numbers: HashMap<(u32, u32), usize>,
}
impl Lists {
    fn read(pkg: &mut Package) -> Result<Self> {
        let mut lists = Self::default();
        let name = "word/numbering.xml";
        if pkg.index_for_name(name).is_none() {
            return Ok(lists);
        }
        let bytes = part(pkg, name, 2 * 1024 * 1024)?;
        let doc = xml(&bytes)?;
        let mut styles = HashMap::new();
        for style in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("abstractNum"))
        {
            let Some(num) = attr(style, "abstractNumId") else {
                continue;
            };
            for level in style.children().filter(|n| n.has_tag_name("lvl")) {
                let index = attr(level, "ilvl")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                styles.insert((num, index), prop(level, "numFmt") != Some("bullet"));
            }
        }
        for n in doc
            .root_element()
            .children()
            .filter(|n| n.has_tag_name("num"))
        {
            if let (Some(num), Some(style)) = (
                attr(n, "numId").and_then(|s| s.parse().ok()),
                prop(n, "abstractNumId"),
            ) {
                for level in 0..9 {
                    if let Some(&ordered) = styles.get(&(style, level)) {
                        lists.formats.insert((num, level), ordered);
                    }
                }
            }
        }
        Ok(lists)
    }
    fn prefix(&mut self, props: Node, style: &str, p: &mut Paragraph) {
        let num = props.children().find(|n| n.has_tag_name("numPr"));
        let id = num
            .and_then(|n| prop(n, "numId"))
            .and_then(|v| v.parse().ok());
        if id == Some(0) || id.is_none() && !matches!(style, "listbullet" | "listnumber") {
            return;
        }
        let level = num
            .and_then(|n| prop(n, "ilvl"))
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(0)
            .min(8);
        let key = (id.unwrap_or(0), level);
        p.indent = level as f32 * 18.;
        if self
            .formats
            .get(&key)
            .copied()
            .unwrap_or(style == "listnumber")
        {
            let n = self.numbers.entry(key).or_default();
            *n += 1;
            p.text = format!("{n}.  ");
        } else {
            p.text.push_str("•  ");
        }
        p.list = true;
    }
}

struct Reader<'a> {
    pkg: Package<'a>,
    lists: Lists,
    images: Images,
    text: usize,
    runs: usize,
    nodes: usize,
}
impl Reader<'_> {
    fn paragraph(&mut self, node: Node) -> Result<Paragraph> {
        let mut p = Paragraph::default();
        if let Some(props) = node.children().find(|n| n.has_tag_name("pPr")) {
            let style = prop(props, "pStyle")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .replace(' ', "");
            p.heading = style
                .strip_prefix("heading")
                .and_then(|h| h.parse::<u8>().ok())
                .unwrap_or(0)
                .min(6);
            self.lists.prefix(props, &style, &mut p);
        }
        for run in node.descendants().filter(|n| n.has_tag_name("r")) {
            if run.ancestors().take(33).count() > 32 {
                return Err(LARGE.into());
            }
            if run.ancestors().any(|n| n.has_tag_name("del")) {
                continue;
            }
            let start = p.text.len();
            let mut style = Style::default();
            for item in run.children().filter(Node::is_element) {
                match item.tag_name().name() {
                    "t" => p.text.push_str(item.text().unwrap_or_default()),
                    "tab" => p.text.push('\t'),
                    "br" | "cr" => p.text.push('\n'),
                    "rPr" => {
                        for v in item.children().filter(Node::is_element) {
                            if matches!(attr(v, "val"), Some("false" | "0" | "none" | "off")) {
                                continue;
                            }
                            match v.tag_name().name() {
                                "b" => style.bold = true,
                                "i" => style.italic = true,
                                "u" => style.underline = true,
                                "strike" | "dstrike" => style.strike = true,
                                "vertAlign" => style.small = true,
                                _ => {}
                            }
                        }
                    }
                    "drawing" => {
                        for image in item.descendants().filter(|n| n.has_tag_name("blip")) {
                            if let Some(id) = attr(image, "embed")
                                && let Some(image) = self.images.get(&mut self.pkg, id)
                            {
                                p.images.push(image);
                                if p.images.len() > 32 {
                                    return Err(LARGE.into());
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }
            if style != Style::default() && start < p.text.len() {
                p.styles.push((start..p.text.len(), style))
            }
            self.runs += 1;
            if self.runs > 20_000 || p.text.len() > 128 * 1024 {
                return Err(LARGE.into());
            }
        }
        self.text += p.text.len();
        if self.text > 2_000_000 {
            return Err(LARGE.into());
        }
        Ok(p)
    }
    // Keep top-level rows virtual. Nested tables live in a single row, so
    // bound both their depth and the work needed to mount one virtual item.
    fn blocks(&mut self, parent: Node, depth: usize, out: &mut Vec<Block>) -> Result<()> {
        if depth > 8 {
            return Err(LARGE.into());
        }
        for node in parent.children().filter(Node::is_element) {
            self.nodes += 1;
            if self.nodes > 20_000 {
                return Err(LARGE.into());
            }
            match node.tag_name().name() {
                "p" => {
                    let p = self.paragraph(node)?;
                    if !p.text.is_empty() || !p.images.is_empty() {
                        out.push(Block::Text(p))
                    }
                }
                "sdt" | "sdtContent" | "customXml" | "ins" | "moveTo" => {
                    self.blocks(node, depth + 1, out)?
                }
                "tbl" => {
                    for tr in node.children().filter(|n| n.has_tag_name("tr")) {
                        let start = self.nodes;
                        let mut cells = vec![];
                        for tc in tr.children().filter(|n| n.has_tag_name("tc")) {
                            let span = tc
                                .children()
                                .find(|n| n.has_tag_name("tcPr"))
                                .and_then(|n| prop(n, "gridSpan"))
                                .and_then(|n| n.parse::<u8>().ok())
                                .unwrap_or(1)
                                .clamp(1, 64);
                            let mut blocks = vec![];
                            self.nodes += 1;
                            self.blocks(tc, depth + 1, &mut blocks)?;
                            if self.nodes - start > 256 || cells.len() >= 64 || blocks.len() > 128 {
                                return Err(LARGE.into());
                            }
                            cells.push(Cell { span, blocks });
                        }
                        if !cells.is_empty() {
                            out.push(Block::Row(cells))
                        }
                        if out.len() > 10_000 {
                            return Err(LARGE.into());
                        }
                    }
                }
                _ => {}
            }
            if out.len() > 10_000 {
                return Err(LARGE.into());
            }
        }
        Ok(())
    }
}
pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Block>> {
    let mut pkg = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| "Could not preview this Word document. The file is invalid or incomplete.")?;
    if pkg.len() > 4096 {
        return Err(LARGE.into());
    }
    let content = part(&mut pkg, "word/document.xml", 16 * 1024 * 1024)?;
    let doc = xml(&content)?;
    let body = doc
        .root_element()
        .children()
        .find(|n| n.has_tag_name("body"))
        .ok_or("Missing Word document body.")?;
    let mut reader = Reader {
        images: Images::read(&mut pkg)?,
        lists: Lists::read(&mut pkg)?,
        pkg,
        text: 0,
        runs: 0,
        nodes: 0,
    };
    let mut blocks = Vec::new();
    reader.blocks(body, 0, &mut blocks)?;
    Ok(blocks)
}
