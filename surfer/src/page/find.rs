//! Literal find in the text the page reader draws.

use std::{collections::HashMap, ops::Range};

use crate::engine::Link;

use super::{
    markdown::{Block, Kind, Span},
    repeated_control_label,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) struct SpanKey {
    pub block: usize,
    pub cell: Option<(usize, usize)>,
    pub span: usize,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Highlight {
    pub range: Range<usize>,
    pub occurrence: usize,
}

#[derive(Default)]
pub(super) struct Matches {
    highlights: HashMap<SpanKey, Vec<Highlight>>,
    anchors: Vec<Anchor>,
    count: usize,
    active: Option<usize>,
}

struct Anchor {
    occurrence: usize,
    key: SpanKey,
}

impl Matches {
    /// Rebuild only when the query or rendered document changes.
    pub fn rebuild(&mut self, query: &str, blocks: &[Block], links: &HashMap<&str, &Link>) {
        self.highlights.clear();
        self.anchors.clear();
        self.count = 0;
        self.active = None;
        if query.is_empty() {
            return;
        }

        let needle: String = query.chars().flat_map(char::to_lowercase).collect();
        let mut search = Search {
            needle: &needle,
            folded: String::new(),
            scalars: Vec::new(),
            spans: Vec::new(),
            matches: self,
        };
        for (block, item) in blocks.iter().enumerate() {
            match item {
                Block::Paragraph(paragraph) if paragraph.kind == Kind::Code => {
                    search.code(block, &paragraph.spans);
                }
                Block::Paragraph(paragraph) => {
                    search.flow(block, None, &paragraph.spans, links);
                }
                Block::Table(rows) => {
                    for (row, cells) in rows.iter().enumerate() {
                        for (column, cell) in cells.iter().enumerate() {
                            search.flow(block, Some((row, column)), cell, links);
                        }
                    }
                }
            }
        }
        self.active = (self.count > 0).then_some(0);
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn active(&self) -> Option<usize> {
        self.active
    }

    pub fn step(&mut self, backwards: bool) {
        if let Some(active) = self.active {
            self.active = Some(if backwards {
                active.checked_sub(1).unwrap_or(self.len() - 1)
            } else {
                (active + 1) % self.len()
            });
        }
    }

    pub fn active_anchor(&self) -> Option<SpanKey> {
        let active = self.active?;
        let next = self
            .anchors
            .partition_point(|anchor| anchor.occurrence <= active);
        Some(self.anchors[next - 1].key)
    }

    pub fn highlights(&self, key: SpanKey) -> &[Highlight] {
        self.highlights.get(&key).map_or(&[], Vec::as_slice)
    }

    fn start_occurrence(&mut self, key: SpanKey) -> usize {
        let occurrence = self.count;
        self.count += 1;
        if self.anchors.last().is_none_or(|anchor| anchor.key != key) {
            self.anchors.push(Anchor { occurrence, key });
        }
        occurrence
    }
}

struct Search<'a> {
    needle: &'a str,
    folded: String,
    scalars: Vec<Scalar>,
    spans: Vec<SpanText>,
    matches: &'a mut Matches,
}

struct SpanText {
    key: SpanKey,
    len: usize,
    highlights: Vec<Highlight>,
}

struct Scalar {
    span: usize,
    original_end: usize,
    folded_end: usize,
}

impl Search<'_> {
    fn flow(
        &mut self,
        block: usize,
        cell: Option<(usize, usize)>,
        spans: &[Span],
        links: &HashMap<&str, &Link>,
    ) {
        let mut from = 0;
        for (index, marker) in spans
            .iter()
            .enumerate()
            .filter(|(_, span)| matches!(span, Span::Control { .. }))
        {
            let leading = &spans[from..index];
            if !repeated_control_label(leading, marker) {
                self.inline(
                    SpanKey {
                        block,
                        cell,
                        span: from,
                    },
                    leading,
                    links,
                );
            }
            from = index + 1;
        }
        self.inline(
            SpanKey {
                block,
                cell,
                span: from,
            },
            &spans[from..],
            links,
        );
    }

    fn inline(&mut self, first: SpanKey, spans: &[Span], links: &HashMap<&str, &Link>) {
        if spans
            .iter()
            .all(|span| matches!(span, Span::Text(text, _) if text.trim().is_empty()))
        {
            return;
        }
        for (offset, span) in spans.iter().enumerate() {
            let text = match span {
                Span::Text(text, _) => text,
                Span::Link { label, handle } if label.is_empty() => {
                    links.get(handle.as_str()).map_or(label, |link| &link.label)
                }
                Span::Link { label, .. } => label,
                Span::Control { .. } => unreachable!("controls split inline text"),
            };
            self.push(
                SpanKey {
                    span: first.span + offset,
                    ..first
                },
                text,
            );
        }
        self.scan();
    }

    fn code(&mut self, block: usize, spans: &[Span]) {
        // The code renderer omits trailing newlines after the last line of the block.
        let Some(last) = spans.iter().rposition(
            |span| matches!(span, Span::Text(text, _) if !text.trim_end_matches('\n').is_empty()),
        ) else {
            return;
        };
        for (span, item) in spans[..=last].iter().enumerate() {
            if let Span::Text(text, _) = item {
                let text = if span == last {
                    text.trim_end_matches('\n')
                } else {
                    text
                };
                self.push(
                    SpanKey {
                        block,
                        cell: None,
                        span,
                    },
                    text,
                );
            }
        }
        self.scan();
    }

    fn push(&mut self, key: SpanKey, text: &str) {
        if text.is_empty() {
            return;
        }
        let span = self.spans.len();
        self.spans.push(SpanText {
            key,
            len: text.len(),
            highlights: Vec::new(),
        });
        for (start, scalar) in text.char_indices() {
            self.folded.extend(scalar.to_lowercase());
            self.scalars.push(Scalar {
                span,
                original_end: start + scalar.len_utf8(),
                folded_end: self.folded.len(),
            });
        }
    }

    fn scan(&mut self) {
        if self.folded.len() >= self.needle.len() {
            let mut cursor = 0;
            for (start, found) in self.folded.match_indices(self.needle) {
                while self.scalars[cursor].folded_end <= start {
                    cursor += 1;
                }
                let first = &self.scalars[cursor];
                let original_start = cursor
                    .checked_sub(1)
                    .map(|previous| &self.scalars[previous])
                    .filter(|previous| previous.span == first.span)
                    .map_or(0, |previous| previous.original_end);
                let end = start + found.len();
                while self.scalars[cursor].folded_end < end {
                    cursor += 1;
                }
                let last = &self.scalars[cursor];

                // The folded match may end inside an expansion such as İ to i + dot.
                // Highlight the whole original scalar, whose UTF-8 boundaries remain valid.
                let occurrence = self.matches.start_occurrence(self.spans[first.span].key);
                for (offset, span) in self.spans[first.span..=last.span].iter_mut().enumerate() {
                    let index = first.span + offset;
                    let start = if index == first.span {
                        original_start
                    } else {
                        0
                    };
                    let end = if index == last.span {
                        last.original_end
                    } else {
                        span.len
                    };
                    span.highlights.push(Highlight {
                        range: start..end,
                        occurrence,
                    });
                }
            }
        }
        self.folded.clear();
        self.scalars.clear();
        for span in self
            .spans
            .drain(..)
            .filter(|span| !span.highlights.is_empty())
        {
            self.matches.highlights.insert(span.key, span.highlights);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::page::markdown;

    fn find(source: &str, query: &str) -> Matches {
        let mut results = Matches::default();
        results.rebuild(query, &markdown::parse(source), &HashMap::new());
        results
    }

    fn key(block: usize, span: usize) -> SpanKey {
        SpanKey {
            block,
            cell: None,
            span,
        }
    }

    #[test]
    fn crosses_inline_styles_and_links_with_one_occurrence() {
        let source = "A **small** [Rust guide](</private-path>) [@l1]. Small rust guide.";
        let matches = find(source, "SMALL RUST GUIDE");
        assert_eq!(matches.len(), 2);
        assert_eq!(matches.active_anchor(), Some(key(0, 1)));
        assert_eq!(
            matches.highlights(key(0, 1)),
            &[Highlight {
                range: 0..5,
                occurrence: 0
            }],
        );
        assert_eq!(
            matches.highlights(key(0, 3)),
            &[Highlight {
                range: 0..10,
                occurrence: 0
            }],
        );
        assert_eq!(find(source, "private-path").len(), 0);
        assert_eq!(find(source, "[@l1]").len(), 0);
    }

    #[test]
    fn preserves_utf8_offsets_through_expansion_and_styled_spans() {
        let source = "É **İ**stanbul and **İ** now.";
        let partial = find(source, "i");
        assert_eq!(partial.len(), 2);
        let expansion = find(source, "i\u{307}stanbul");
        assert_eq!(expansion.len(), 1);
        assert_eq!(
            partial.highlights(key(0, 1)),
            &[Highlight {
                range: 0..'İ'.len_utf8(),
                occurrence: 0
            }],
        );
        assert_eq!(
            expansion.highlights(key(0, 2)),
            &[Highlight {
                range: 0..7,
                occurrence: 0
            }],
        );
    }

    #[test]
    fn respects_paragraph_cell_and_widget_boundaries() {
        let source = concat!(
            "Between\n\nblocks left [@f1 password: Private widget] right.\n\n",
            "Replaced label [@f2 text: Replaced label]\n\n",
            "| left **cell** | right cell |\n",
            "| :--- | :--- |\n",
            "| 1945 | 2026 |\n",
        );
        assert_eq!(find(source, "Between blocks").len(), 0);
        assert_eq!(find(source, "left  right").len(), 0);
        assert_eq!(find(source, "private widget").len(), 0);
        assert_eq!(find(source, "replaced label").len(), 0);
        assert_eq!(find(source, "cell right").len(), 0);
        assert_eq!(find(source, "1945 2026").len(), 0);
        let matches = find(source, "left cell");
        assert_eq!(matches.len(), 1);
        assert_eq!(
            matches.active_anchor(),
            Some(SpanKey {
                block: 3,
                cell: Some((0, 0)),
                span: 0
            }),
        );
    }

    #[test]
    fn walks_individual_occurrences_with_wraparound_and_clears_stale_results() {
        let blocks = markdown::parse("Rust rust\n\nRUST");
        let mut matches = Matches::default();
        matches.rebuild("rust", &blocks, &HashMap::new());
        assert_eq!(matches.len(), 3);
        assert_eq!(matches.active(), Some(0));
        assert_eq!(matches.highlights(key(0, 0))[1].range, 5..9);
        matches.step(true);
        assert_eq!(matches.active(), Some(2));
        assert_eq!(matches.active_anchor(), Some(key(1, 0)));
        matches.step(false);
        assert_eq!(matches.active(), Some(0));
        matches.rebuild("", &blocks, &HashMap::new());
        matches.step(true);
        assert_eq!(matches.active(), None);
        assert_eq!(matches.len(), 0);
        assert!(matches.highlights(key(0, 0)).is_empty());
    }

    #[test]
    fn finds_actual_link_label_fallback() {
        let blocks = vec![Block::Paragraph(markdown::Paragraph {
            spans: vec![Span::Link {
                label: String::new(),
                handle: "l1".into(),
            }],
            ..Default::default()
        })];
        let link = Link {
            handle: "l1".into(),
            label: "Fallback label".into(),
            target: "/unsearchable".into(),
            hidden: false,
            unresolved: false,
        };
        let links = HashMap::from([("l1", &link)]);
        let mut matches = Matches::default();
        matches.rebuild("label", &blocks, &links);
        assert_eq!(matches.highlights(key(0, 0))[0].range, 9..14);
        matches.rebuild("unsearchable", &blocks, &links);
        assert_eq!(matches.len(), 0);
    }

    #[test]
    fn reaches_the_last_match_in_a_full_size_document() {
        let bytes = 8 * 32_768;
        let mut matches = find(&"a".repeat(bytes), "a");
        assert_eq!(matches.len(), bytes);
        matches.step(true);
        assert_eq!(matches.active(), Some(bytes - 1));
        assert_eq!(matches.active_anchor(), Some(key(0, 0)));
        assert_eq!(
            matches.highlights(key(0, 0)).last().unwrap().range,
            bytes - 1..bytes
        );
    }
}
