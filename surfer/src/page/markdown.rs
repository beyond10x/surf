use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Style {
    pub strong: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Span {
    Text(String, Style),
    Link { label: String, handle: String },
    Control { label: String, handle: String },
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Kind {
    #[default]
    Body,
    Heading(HeadingLevel),
    Code,
    Rule,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Paragraph {
    pub kind: Kind,
    pub quote_depth: usize,
    pub indent: usize,
    pub bullet: Option<String>,
    pub spans: Vec<Span>,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Block {
    Paragraph(Paragraph),
    Table(Vec<Vec<Vec<Span>>>),
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    spans: Vec<Span>,
    link: Option<(String, Option<String>)>,
    kind: Kind,
    quote_depth: usize,
    lists: Vec<Option<u64>>,
    bullet: Option<String>,
    styles: Vec<TagEnd>,
    table: Option<Vec<Vec<Vec<Span>>>>,
}

impl Document {
    fn text(&mut self, text: &str, code: bool) {
        if text.is_empty() {
            return;
        }
        if let Some((label, _)) = &mut self.link {
            label.push_str(text);
            return;
        }
        let style = Style {
            strong: self.styles.contains(&TagEnd::Strong),
            italic: self.styles.contains(&TagEnd::Emphasis),
            code,
            strike: self.styles.contains(&TagEnd::Strikethrough),
        };
        if let Some(Span::Text(last, previous)) = self.spans.last_mut()
            && *previous == style
        {
            last.push_str(text);
        } else {
            self.spans.push(Span::Text(text.into(), style));
        }
    }

    fn flush(&mut self) {
        if self.table.is_some() {
            return;
        }
        let spans = std::mem::take(&mut self.spans);
        if self.kind != Kind::Rule
            && spans
                .iter()
                .all(|span| matches!(span, Span::Text(text, _) if text.trim().is_empty()))
        {
            return;
        }
        self.blocks.push(Block::Paragraph(Paragraph {
            kind: self.kind,
            quote_depth: self.quote_depth,
            indent: self.lists.len(),
            bullet: self.bullet.take(),
            spans,
        }));
    }

    fn start(&mut self, tag: Tag<'_>) {
        match tag {
            Tag::Heading { level, .. } => {
                self.flush();
                self.kind = Kind::Heading(level);
            }
            Tag::CodeBlock(_) => {
                self.flush();
                self.kind = Kind::Code;
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote_depth += 1;
            }
            Tag::List(first) => {
                self.flush();
                self.lists.push(first);
            }
            Tag::Item => {
                self.flush();
                self.bullet = Some(match self.lists.last_mut().and_then(Option::as_mut) {
                    Some(next) => {
                        let bullet = format!("{next}.");
                        *next += 1;
                        bullet
                    }
                    None => "•".into(),
                });
            }
            Tag::Table(_) => {
                self.flush();
                self.table = Some(Vec::new());
            }
            Tag::TableHead | Tag::TableRow => {
                if let Some(table) = &mut self.table {
                    table.push(Vec::new());
                }
            }
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough => self.styles.push(tag.to_end()),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Paragraph => self.flush(),
            TagEnd::Heading(_) | TagEnd::CodeBlock => {
                self.flush();
                self.kind = Kind::Body;
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote_depth -= 1;
            }
            TagEnd::Item => {
                self.flush();
                self.bullet = None;
            }
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::Link => {
                if let Some((label, handle)) = self.link.take() {
                    match handle {
                        Some(handle) => self.spans.push(Span::Link { label, handle }),
                        None => self.text(&label, false),
                    }
                }
            }
            TagEnd::TableCell => {
                if let Some(row) = self.table.as_mut().and_then(|table| table.last_mut()) {
                    row.push(std::mem::take(&mut self.spans));
                }
            }
            TagEnd::Table => {
                if let Some(table) = self.table.take() {
                    self.blocks.push(Block::Table(table));
                }
            }
            TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                self.styles.pop();
            }
            _ => {}
        }
    }
}

struct Marker<'a> {
    handle: &'a str,
    label: Option<&'a str>,
    end: usize,
}

fn escaped(source: &str, offset: usize) -> bool {
    source.as_bytes()[..offset]
        .iter()
        .rev()
        .take_while(|&&byte| byte == b'\\')
        .count()
        % 2
        != 0
}

// Surf escapes brackets in document text and leaves handle annotations unescaped.
fn marker(source: &str, offset: usize) -> Option<Marker<'_>> {
    let rest = source.get(offset..)?.strip_prefix("[@")?;
    if escaped(source, offset) || !rest.starts_with(['l', 'f', 'b']) {
        return None;
    }
    let length = 1 + rest[1..].bytes().take_while(u8::is_ascii_digit).count();
    if length == 1 {
        return None;
    }
    let (handle, tail) = rest.split_at(length);
    if tail.starts_with(']') && handle.starts_with('l') {
        return Some(Marker {
            handle,
            label: None,
            end: offset + 3 + length,
        });
    }
    let body_offset = offset + 2 + length;
    let body = tail.strip_prefix(' ')?.split('\n').next()?;
    let close = body.match_indices(']').find_map(|(i, _)| {
        let pos = body_offset + 1 + i;
        (!escaped(source, pos) && !source[..pos].ends_with("[cut")).then_some(i)
    })?;
    let body = &body[..close];
    let label = body.split_once(": ").map_or(body, |(_, label)| label);
    Some(Marker {
        handle,
        label: Some(label),
        end: body_offset + close + 2,
    })
}

fn landmark(line: &str) -> bool {
    let Some(inner) = line
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(" lines]"))
    else {
        return false;
    };
    let Some((name, count)) = inner.split_once(' ') else {
        return false;
    };
    matches!(name, "nav" | "header" | "footer" | "main" | "aside") && count.parse::<usize>().is_ok()
}

pub(super) fn parse(source: &str) -> Vec<Block> {
    let mut doc = Document::default();
    let mut skip = 0;
    let options = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH;
    for (event, offset) in Parser::new_ext(source, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { .. }) => {
                let suffix = &source[offset.end..];
                let gap = suffix.len() - suffix.trim_start_matches([' ', '\t']).len();
                let handle = marker(source, offset.end + gap).and_then(|mark| {
                    if !mark.handle.starts_with('l') || mark.label.is_some() {
                        return None;
                    }
                    skip = mark.end;
                    Some(mark.handle.to_owned())
                });
                doc.link = Some((String::new(), handle));
            }
            Event::Start(tag) => doc.start(tag),
            Event::End(tag) => doc.end(tag),
            Event::Text(text) if doc.kind == Kind::Code || doc.link.is_some() => {
                doc.text(&text, false);
            }
            Event::Text(text) => {
                if offset.start < skip {
                    if offset.end > skip {
                        doc.text(&source[skip..offset.end], false);
                    }
                    continue;
                }
                if let Some(mark) = marker(source, offset.start)
                    && let Some(label) = mark.label
                {
                    doc.spans.push(Span::Control {
                        label: label.replace("\\[", "[").replace("\\]", "]"),
                        handle: mark.handle.into(),
                    });
                    skip = mark.end;
                    continue;
                }
                if offset.start == 0 || source.as_bytes()[offset.start - 1] == b'\n' {
                    let line = source[offset.start..].split('\n').next().unwrap_or("");
                    if landmark(line) {
                        skip = offset.start + line.len() + 1;
                        continue;
                    }
                }
                doc.text(&text, false);
            }
            Event::Code(text) => doc.text(&text, true),
            Event::SoftBreak if offset.start >= skip => doc.text(" ", false),
            Event::HardBreak => doc.text("\n", false),
            Event::Rule => {
                doc.flush();
                doc.kind = Kind::Rule;
                doc.flush();
                doc.kind = Kind::Body;
            }
            _ => {}
        }
    }
    doc.flush();
    doc.blocks
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_generated_handles_outside_code_and_escaped_text() {
        let source = concat!(
            "[main 7 lines]\n",
            "# Fruit shop\n\n",
            "Visit [our offers](</offers>) [@l1]. [Unbound](</other>)\n\n",
            "\\[@f7 text: literal\\] [@f1 text: E-mail] [@b1 button: Subscribe]\n\n",
            "\x60[@f3 text: code]\x60\n",
        );
        let blocks = parse(source);
        let Block::Paragraph(heading) = &blocks[0] else {
            panic!("missing heading");
        };
        assert_eq!(heading.kind, Kind::Heading(HeadingLevel::H1));
        let spans: Vec<_> = blocks
            .iter()
            .filter_map(|block| match block {
                Block::Paragraph(paragraph) => Some(paragraph.spans.iter()),
                Block::Table(_) => None,
            })
            .flatten()
            .collect();
        let links: Vec<_> = spans
            .iter()
            .filter_map(|span| match span {
                Span::Link { handle, .. } => Some(handle.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(links, ["l1"]);
        assert!(
            spans
                .iter()
                .any(|span| matches!(span, Span::Text(text, _) if text == ". Unbound"),)
        );
        let controls: Vec<_> = spans
            .iter()
            .filter_map(|span| match span {
                Span::Control { handle, .. } => Some(handle.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(controls, ["f1", "b1"]);
        assert!(spans.iter().any(
            |span| matches!(span, Span::Text(text, _) if text.contains("[@f7 text: literal]")),
        ));
    }
}
