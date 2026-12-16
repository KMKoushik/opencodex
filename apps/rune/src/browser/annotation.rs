//! The browser overlay and the opaque-origin canvas both return untrusted
//! marks. Page identity and the screenshot always come from the host.
use super::*;
use std::time::Instant;

const TIMEOUT: Duration = Duration::from_secs(5);

pub(super) struct Capture {
    started: Instant,
    pub quote: String,
    pub comment: String,
}

fn bounded<'a>(value: &'a Value, name: &str, limit: usize) -> Option<&'a str> {
    value[name]
        .as_str()
        .filter(|s| s.encode_utf16().count() <= limit)
}

fn parse(result: &Value, canvas: Option<&Canvas>) -> Option<(Capture, Option<[f64; 4]>)> {
    let a = &result["annotation"];
    let comment = bounded(a, "comment", 4000)?;
    let elements = a["elements"].as_array().filter(|list| list.len() <= 20)?;
    let mut lines = Vec::new();
    if let Some(c) = canvas {
        lines.push(format!("canvas folder: {}", c.path));
    }
    for e in elements {
        let tag = bounded(e, "tag", 100)?;
        let text = bounded(e, "text", 200)?;
        let selector = bounded(e, "selector", 500)?;
        let html = bounded(e, "html", 500)?
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let content = if text.is_empty() {
            String::new()
        } else {
            format!(" \"{text}\"")
        };
        lines.push(format!(
            "<{tag}>{content}\n  selector: {selector}\n  html: {html}"
        ));
    }
    let mut marks = Vec::new();
    for (key, noun) in [("regions", "marked region"), ("drawings", "drawing")] {
        let n = a[key].as_u64().filter(|n| *n <= 50)?;
        if n > 0 {
            marks.push(format!("{n} {noun}{}", if n == 1 { "" } else { "s" }));
        }
    }
    if !marks.is_empty() {
        lines.push(marks.join(", "));
    } else if elements.is_empty() {
        return None;
    }
    let crop = match result.get("crop")? {
        Value::Null => None,
        rect => {
            let coord = |name: &str| rect[name].as_u64().filter(|n| *n <= 16384);
            let (w, h) = (coord("width")?, coord("height")?);
            if w == 0 || h == 0 {
                return None;
            }
            Some([coord("x")?, coord("y")?, w, h].map(|v| v as f64))
        }
    };
    Some((
        Capture {
            started: Instant::now(),
            quote: lines.join("\n"),
            comment: comment.into(),
        },
        crop,
    ))
}

impl Browser {
    pub(super) fn cancel(&mut self) {
        if !self.annotating {
            return;
        }
        self.annotating = false;
        self.review_id += 1;
        self.capture = None;
        let mut pending = self.updates.lock().unwrap();
        pending.comment = None;
        pending.marked = None;
        drop(pending);
        // cancel settles a pending overlay; close removes marks if submission
        // already settled but the WebKit snapshot is still in flight.
        if let Some(c) = &self.canvas {
            c.end("cancel");
            c.end("close");
        } else if let Some(web) = &self.web {
            opencodex_webkit::isolated(
                web,
                "const a=globalThis.__opencodexAnnotation; a?.cancel(); a?.close()",
                |_| {},
            );
        }
    }

    pub(super) fn poll_annotation(
        &mut self,
        pending: &mut tabs::Pending,
        tx: &mut Tx,
        wake: &rune::Waker,
    ) -> Option<(Capture, Option<Vec<u8>>)> {
        if !self.annotating {
            return None;
        }
        if let Some((id, result)) = pending.comment.take()
            && id == self.review_id
            && self.capture.is_none()
        {
            let Some((capture, crop)) = parse(&result, self.canvas.as_ref()) else {
                self.cancel();
                return None;
            };
            let Some(web) = &self.web else {
                self.cancel();
                return None;
            };
            if crop.is_none() && self.canvas.is_some() {
                self.cancel();
                return Some((capture, None));
            }
            self.capture = Some(capture);
            let updates = self.updates.clone();
            let wake = wake.clone();
            opencodex_webkit::snapshot(web, crop, move |image| {
                let mut pending = updates.lock().unwrap();
                if pending.marked.as_ref().is_none_or(|(other, _)| *other < id) {
                    pending.marked = Some((id, image));
                }
                drop(pending);
                wake()
            });
        }
        let elapsed = self.capture.as_ref()?.started.elapsed();
        let image = match pending.marked.take() {
            Some((id, image)) if id == self.review_id => image,
            _ if elapsed >= TIMEOUT => None,
            _ => {
                tx.wake_after(TIMEOUT - elapsed);
                return None;
            }
        };
        let capture = self.capture.take()?;
        self.cancel();
        Some((capture, image))
    }
}
