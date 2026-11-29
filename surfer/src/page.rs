mod find;
mod markdown;

use std::collections::HashMap;

use egui::{
    Align, Button, Color32, CursorIcon, FontSelection, Frame, Label, Layout, Margin, Rect,
    Response, RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, WidgetInfo, WidgetText,
    WidgetType, vec2,
};
use pulldown_cmark::HeadingLevel;

use crate::engine::{Action, Control, ControlKind, Link, Page};
use find::{Matches, SpanKey};
use markdown::{Block, Kind, Paragraph, Span};

const PAPER: Color32 = Color32::from_rgb(249, 247, 239);
const INK: Color32 = Color32::from_rgb(28, 46, 47);
const MUTED: Color32 = Color32::from_rgb(71, 91, 87);
const TEAL: Color32 = Color32::from_rgb(0, 104, 97);
const RULE: Color32 = Color32::from_rgb(209, 219, 208);
const FIELD: Color32 = Color32::from_rgb(255, 254, 250);
const TINT: Color32 = Color32::from_rgb(234, 240, 231);
const MATCH: Color32 = Color32::from_rgb(251, 229, 152);
const ACTIVE_MATCH: Color32 = Color32::from_rgb(247, 177, 78);

#[derive(Clone, Copy, Default)]
pub(crate) struct FindStatus {
    pub(crate) total: usize,
    pub(crate) active: Option<usize>,
    pub(crate) truncated: bool,
}

#[derive(Default)]
pub(crate) struct PageView {
    generation: Option<u64>,
    markdown: String,
    blocks: Vec<Block>,
    drafts: HashMap<String, Draft>,
    query: String,
    matches: Matches,
    follow_match: bool,
    find_truncated: bool,
}

#[derive(Default)]
struct Draft {
    value: String,
    remote: Option<String>,
    dirty: bool,
    commit_on_release: bool,
}

struct Controls<'a> {
    links: HashMap<&'a str, &'a Link>,
    fields: HashMap<&'a str, &'a Control>,
}

impl PageView {
    fn update_document(&mut self, page: &Page, generation: u64, query: &str) {
        self.find_truncated = !query.is_empty() && page.markdown_truncated;
        let navigated = self.generation != Some(generation);
        if navigated {
            self.generation = Some(generation);
            self.drafts.clear();
        }
        let changed = self.markdown != page.markdown;
        if changed {
            self.blocks = markdown::parse(&page.markdown);
            self.markdown.clone_from(&page.markdown);
        }
        if changed || navigated || self.query != query {
            let links = page
                .links
                .iter()
                .map(|link| (link.handle.as_str(), link))
                .collect();
            self.query.clear();
            self.query.push_str(query);
            self.matches.rebuild(query, &self.blocks, &links);
            self.follow_match = self.matches.active().is_some();
        }
    }

    pub(crate) fn find(&mut self, page: &Page, generation: u64, query: &str) -> FindStatus {
        self.update_document(page, generation, query);
        self.find_status()
    }

    pub(crate) fn step_find(&mut self, backwards: bool) -> FindStatus {
        self.matches.step(backwards);
        self.follow_match = self.matches.active().is_some();
        self.find_status()
    }

    fn find_status(&self) -> FindStatus {
        FindStatus {
            total: self.matches.len(),
            active: self.matches.active(),
            truncated: self.find_truncated,
        }
    }

    pub(crate) fn show(
        &mut self,
        ui: &mut Ui,
        page: &Page,
        generation: u64,
        zoom: f32,
    ) -> Vec<Action> {
        if self.generation != Some(generation) || self.markdown != page.markdown {
            let query = self.query.clone();
            self.update_document(page, generation, &query);
        }
        let zoom = if zoom.is_finite() {
            zoom.clamp(0.5, 2.0)
        } else {
            1.0
        };
        let controls = Controls {
            links: page
                .links
                .iter()
                .map(|link| (link.handle.as_str(), link))
                .collect(),
            fields: page
                .controls
                .iter()
                .map(|field| (field.handle.as_str(), field))
                .collect(),
        };
        let mut edits = Vec::new();
        let mut presses = Vec::new();
        let compact = ui.available_width() <= 700.0;
        let margin = if compact { 24.0 } else { 52.0 };
        let mut painter = ReadingView {
            controls,
            drafts: &mut self.drafts,
            edits: &mut edits,
            presses: &mut presses,
            matches: &self.matches,
            scroll_anchor: self
                .follow_match
                .then(|| self.matches.active_anchor())
                .flatten(),
            active_rect: None,
            zoom,
            narrow_heading: ui.available_width() - 2.0 * margin < 590.0,
        };

        ui.painter().rect_filled(ui.max_rect(), 0.0, PAPER);
        set_style(ui, zoom);
        ScrollArea::vertical()
            .id_salt(("document", generation))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let available = ui.available_width();
                let margin = (margin * zoom).min(available * 0.16);
                let width = (available - 2.0 * margin).clamp(1.0, 850.0 * zoom);
                ui.set_min_width(available);
                ui.add_space(if compact { 25.0 } else { 48.0 } * zoom);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space((available - width) / 2.0);
                    ui.allocate_ui_with_layout(
                        vec2(width, 0.0),
                        Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(width);
                            if self.blocks.is_empty() {
                                if page.failure.is_none() {
                                    ui.label(
                                        RichText::new("This page has no readable document.")
                                            .size(18.0 * zoom)
                                            .color(MUTED),
                                    );
                                }
                            } else {
                                for (index, block) in self.blocks.iter().enumerate() {
                                    ui.push_id(index, |ui| match block {
                                        Block::Paragraph(paragraph) => {
                                            painter.paragraph(ui, index, paragraph)
                                        }
                                        Block::Table(rows) => painter.table(ui, index, rows),
                                    });
                                }
                            }
                            if page.markdown_truncated {
                                ui.separator();
                                ui.label(
                                    RichText::new("Surf returned part of this page.")
                                        .size(14.0 * zoom)
                                        .color(MUTED),
                                );
                            }
                        },
                    );
                });
                ui.add_space(50.0 * zoom);
                if let Some(rect) = painter.active_rect {
                    ui.scroll_to_rect(rect, Some(Align::Center));
                }
            });
        if painter.active_rect.is_some() {
            self.follow_match = false;
        }

        edits.append(&mut presses);
        edits
    }
}

fn scaled_corner(points: f32, zoom: f32) -> u8 {
    (points * zoom).round() as u8
}

fn scaled_margin(horizontal: f32, vertical: f32, zoom: f32) -> Margin {
    Margin::symmetric(
        (horizontal * zoom).round() as i8,
        (vertical * zoom).round() as i8,
    )
}

fn repeated_control_label(leading: &[Span], marker: &Span) -> bool {
    matches!((leading, marker),
        ([Span::Text(text, _)], Span::Control { label, .. }) if text.trim() == label)
}

fn set_style(ui: &mut Ui, zoom: f32) {
    let style = ui.style_mut();
    for font in style.text_styles.values_mut() {
        font.size *= zoom;
    }
    style.spacing.item_spacing *= zoom;
    style.spacing.button_padding *= zoom;
    style.spacing.interact_size *= zoom;
    style.spacing.icon_width *= zoom;
    style.spacing.icon_width_inner *= zoom;
    style.spacing.icon_spacing *= zoom;
    let visuals = &mut style.visuals;
    visuals.override_text_color = Some(INK);
    visuals.extreme_bg_color = FIELD;
    visuals.faint_bg_color = TINT;
    visuals.selection.bg_fill = Color32::from_rgb(199, 228, 219);
    visuals.selection.stroke = Stroke::new(1.0_f32, TEAL);
    visuals.widgets.inactive.bg_fill = FIELD;
    visuals.widgets.inactive.weak_bg_fill = FIELD;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, RULE);
    visuals.widgets.hovered.bg_fill = TINT;
    visuals.widgets.hovered.weak_bg_fill = TINT;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, TEAL);
    visuals.widgets.active.bg_fill = TINT;
    visuals.widgets.active.weak_bg_fill = TINT;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, TEAL);
}

struct ReadingView<'a, 'b> {
    controls: Controls<'a>,
    drafts: &'b mut HashMap<String, Draft>,
    edits: &'b mut Vec<Action>,
    presses: &'b mut Vec<Action>,
    matches: &'b Matches,
    scroll_anchor: Option<SpanKey>,
    active_rect: Option<Rect>,
    zoom: f32,
    narrow_heading: bool,
}

impl ReadingView<'_, '_> {
    fn paragraph(&mut self, ui: &mut Ui, block: usize, paragraph: &Paragraph) {
        let zoom = self.zoom;
        let key = SpanKey {
            block,
            cell: None,
            span: 0,
        };
        let (size, before, after) = match paragraph.kind {
            Kind::Heading(HeadingLevel::H1) => {
                let size = if self.narrow_heading { 33.0 } else { 40.0 };
                (size, 0.0, 16.0)
            }
            Kind::Heading(HeadingLevel::H2) => (25.0, 16.0, 8.0),
            Kind::Heading(HeadingLevel::H3) => (21.0, 12.0, 7.0),
            Kind::Heading(_) => (18.0, 10.0, 6.0),
            Kind::Body if paragraph.indent > 0 => (17.0, 1.0, 7.0),
            _ => (17.0, 0.0, 11.0),
        };
        let size = size * zoom;
        ui.add_space(before * zoom);
        match paragraph.kind {
            Kind::Rule => {
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 13.0 * zoom), Sense::hover());
                ui.painter()
                    .hline(rect.x_range(), rect.center().y, Stroke::new(1.0_f32, RULE));
            }
            Kind::Code => {
                Frame::NONE
                    .fill(TINT)
                    .stroke(Stroke::new(1.0_f32, RULE))
                    .corner_radius(scaled_corner(8.0, zoom))
                    .inner_margin(scaled_margin(16.0, 12.0, zoom))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            for (index, span) in paragraph.spans.iter().enumerate() {
                                if let Span::Text(text, _) = span {
                                    let text = if index + 1 == paragraph.spans.len() {
                                        text.trim_end_matches('\n')
                                    } else {
                                        text
                                    };
                                    self.label(
                                        ui,
                                        SpanKey { span: index, ..key },
                                        RichText::new(text).monospace().size(15.0 * zoom),
                                        None,
                                    );
                                }
                            }
                        });
                    });
            }
            _ => {
                let quote = paragraph.quote_depth.min(4);
                let indent = paragraph.indent.min(7);
                ui.horizontal_top(|ui| {
                    if quote + indent > 0 {
                        let width = ui.available_width();
                        ui.add_space(
                            (((quote * 16 + indent.saturating_sub(1) * 22) as f32) * zoom)
                                .min(width / 3.0),
                        );
                    }
                    if let Some(bullet) = &paragraph.bullet {
                        ui.label(RichText::new(bullet).color(TEAL).strong().size(size));
                        ui.add_space(8.0 * zoom);
                    } else if indent > 0 {
                        ui.add_space(19.0 * zoom);
                    }
                    let text = ui.vertical(|ui| {
                        self.flow(
                            ui,
                            key,
                            &paragraph.spans,
                            size,
                            matches!(paragraph.kind, Kind::Heading(_)),
                            quote > 0,
                        );
                    });
                    if quote > 0 {
                        let rect = text.response.rect;
                        ui.painter().vline(
                            rect.left() - 9.0 * zoom,
                            rect.y_range(),
                            Stroke::new(2.0_f32, TEAL),
                        );
                    }
                });
            }
        }
        ui.add_space(after * zoom);
    }

    fn table(&mut self, ui: &mut Ui, block: usize, rows: &[Vec<Vec<Span>>]) {
        let zoom = self.zoom;
        Frame::NONE
            .stroke(Stroke::new(1.0_f32, RULE))
            .corner_radius(scaled_corner(7.0, zoom))
            .inner_margin(scaled_margin(10.0, 10.0, zoom))
            .show(ui, |ui| {
                // Give wrapping widgets a width on the grid's first measurement pass.
                // On narrow windows, wider tables can scroll horizontally.
                let columns = rows.first().map_or(1, |row| row.len().max(1));
                let gap = 18.0 * zoom;
                let column_width =
                    ((ui.available_width() + gap) / columns as f32 - gap).max(140.0 * zoom);
                ScrollArea::horizontal().show(ui, |ui| {
                    egui::Grid::new("document table")
                        .max_col_width(column_width)
                        .striped(true)
                        .spacing([gap, 8.0 * zoom])
                        .show(ui, |ui| {
                            for (index, row) in rows.iter().enumerate() {
                                for (column, cell) in row.iter().enumerate() {
                                    // A cell occupies one grid slot, even when empty or
                                    // when its text and controls need several layout rows.
                                    ui.vertical(|cell_ui| {
                                        let key = SpanKey {
                                            block,
                                            cell: Some((index, column)),
                                            span: 0,
                                        };
                                        self.flow(
                                            cell_ui,
                                            key,
                                            cell,
                                            15.0 * zoom,
                                            index == 0,
                                            false,
                                        );
                                    });
                                }
                                ui.end_row();
                            }
                        });
                    if self
                        .scroll_anchor
                        .is_some_and(|anchor| anchor.block == block)
                        && let Some(rect) = self.active_rect
                    {
                        ui.scroll_to_rect(rect, Some(Align::Center));
                    }
                });
            });
        ui.add_space(13.0 * zoom);
    }

    fn flow(
        &mut self,
        ui: &mut Ui,
        key: SpanKey,
        spans: &[Span],
        size: f32,
        strong: bool,
        quote: bool,
    ) {
        let mut from = 0;
        while from < spans.len() {
            let Some(offset) = spans[from..]
                .iter()
                .position(|span| matches!(span, Span::Control { .. }))
            else {
                self.inline(
                    ui,
                    SpanKey { span: from, ..key },
                    &spans[from..],
                    size,
                    strong,
                    quote,
                );
                return;
            };
            let control = from + offset;
            let mut end = control + 1;
            while let Some(Span::Text(text, _)) = spans.get(end)
                && text.trim().is_empty()
                && matches!(spans.get(end + 1), Some(Span::Control { .. }))
            {
                end += 2;
            }
            let leading = &spans[from..control];
            if !repeated_control_label(leading, &spans[control]) {
                self.inline(
                    ui,
                    SpanKey { span: from, ..key },
                    leading,
                    size,
                    strong,
                    quote,
                );
            }
            ui.add_space(3.0 * self.zoom);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(12.0, 8.0) * self.zoom;
                for span in &spans[control..end] {
                    if let Span::Control { handle, label } = span {
                        if let Some(field) = self.controls.fields.get(handle.as_str()).copied() {
                            if !field.hidden {
                                ui.push_id(handle, |ui| self.field(ui, field));
                            }
                        } else if !label.is_empty() {
                            ui.label(RichText::new(label).size(15.0 * self.zoom).color(MUTED));
                        }
                    }
                }
            });
            from = end;
        }
    }

    fn inline(
        &mut self,
        ui: &mut Ui,
        key: SpanKey,
        spans: &[Span],
        size: f32,
        strong: bool,
        quote: bool,
    ) {
        if spans
            .iter()
            .all(|span| matches!(span, Span::Text(text, _) if text.trim().is_empty()))
        {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0 * self.zoom);
            for (index, span) in spans.iter().enumerate() {
                let key = SpanKey {
                    span: key.span + index,
                    ..key
                };
                match span {
                    Span::Text(text, style) => {
                        let mut rich =
                            RichText::new(text)
                                .size(size)
                                .color(if quote { MUTED } else { INK });
                        if strong || style.strong {
                            rich = rich.strong();
                        }
                        if quote || style.italic {
                            rich = rich.italics();
                        }
                        if style.code {
                            rich = rich
                                .monospace()
                                .size(size - self.zoom)
                                .background_color(TINT);
                        }
                        if style.strike {
                            rich = rich.strikethrough();
                        }
                        self.label(ui, key, rich, None);
                    }
                    Span::Link { label, handle } => {
                        let link = self.controls.links.get(handle.as_str()).copied();
                        let text = if label.is_empty() {
                            link.map_or(label.as_str(), |link| link.label.as_str())
                        } else {
                            label
                        };
                        if let Some(link) = link.filter(|link| !link.hidden && !link.unresolved) {
                            let response = self
                                .label(
                                    ui,
                                    key,
                                    RichText::new(text).size(size).color(TEAL).underline(),
                                    Some(Sense::click()),
                                )
                                .on_hover_cursor(CursorIcon::PointingHand)
                                .on_hover_text(&link.target);
                            if response.has_focus() {
                                ui.painter().rect_stroke(
                                    response.rect.expand(2.0),
                                    3,
                                    Stroke::new(1.0_f32, TEAL),
                                    egui::StrokeKind::Outside,
                                );
                            }
                            if response.clicked() {
                                self.presses.push(Action::Follow(handle.clone()));
                            }
                        } else {
                            self.label(ui, key, RichText::new(text).size(size).color(INK), None);
                        }
                    }
                    Span::Control { label, .. } => {
                        ui.label(RichText::new(label).color(MUTED).size(size));
                    }
                }
            }
        });
    }

    fn label(
        &mut self,
        ui: &mut Ui,
        key: SpanKey,
        text: RichText,
        sense: Option<Sense>,
    ) -> Response {
        let highlights = self.matches.highlights(key);
        let (widget_text, anchor_char) = if highlights.is_empty() {
            (WidgetText::from(text), None)
        } else {
            let mut job = WidgetText::from(text).into_layout_job(
                ui.style(),
                FontSelection::Default,
                ui.text_valign(),
            );
            let base = job.sections.remove(0);
            let active = self.matches.active();
            let mut previous_end = 0;
            let mut anchor_char = None;
            for highlight in highlights {
                let is_active = active == Some(highlight.occurrence);
                if previous_end != highlight.range.start {
                    let mut section = base.clone();
                    section.byte_range = previous_end..highlight.range.start;
                    job.sections.push(section);
                }
                if is_active && self.scroll_anchor == Some(key) {
                    anchor_char = Some(job.text[..highlight.range.start].chars().count());
                }
                let color = if is_active { ACTIVE_MATCH } else { MATCH };
                if let Some(section) = job.sections.last_mut()
                    && section.byte_range.end == highlight.range.start
                    && section.format.background == color
                {
                    section.byte_range.end = highlight.range.end;
                } else {
                    let mut section = base.clone();
                    section.byte_range = highlight.range.clone();
                    section.format.background = color;
                    if is_active {
                        section.format.color = INK;
                    }
                    job.sections.push(section);
                }
                previous_end = highlight.range.end;
            }
            if previous_end < job.text.len() {
                let mut section = base;
                section.byte_range = previous_end..job.text.len();
                job.sections.push(section);
            }
            (WidgetText::from(job), anchor_char)
        };
        let mut label = Label::new(widget_text).wrap();
        if let Some(sense) = sense {
            label = label.selectable(false).sense(sense);
        }
        let Some(index) = anchor_char else {
            return ui.add(label);
        };

        // Use the rendered galley's character position. A row can be off-screen inside a
        // wrapped label whose first row is already visible.
        let (pos, galley, response) = label.layout_in_ui(ui);
        let cursor = egui::text::CCursor {
            index,
            prefer_next_row: true,
        };
        self.active_rect = Some(galley.pos_from_ccursor(cursor).translate(pos.to_vec2()));
        response
            .widget_info(|| WidgetInfo::labeled(WidgetType::Label, ui.is_enabled(), galley.text()));
        if ui.is_rect_visible(response.rect) {
            let color = ui.visuals().text_color();
            if sense.is_none() && ui.style().interaction.selectable_labels {
                egui::text_selection::LabelSelectionState::label_text_selection(
                    ui,
                    &response,
                    pos,
                    galley,
                    color,
                    Stroke::NONE,
                );
            } else {
                ui.painter().galley(pos, galley, color);
            }
        }
        response
    }

    fn field(&mut self, ui: &mut Ui, field: &Control) {
        let label = control_label(field);
        let handle = &field.handle;
        let zoom = self.zoom;
        ui.add_enabled_ui(!field.disabled, |ui| match field.kind {
            ControlKind::Checkbox => {
                let mut set = field.checked;
                if ui.checkbox(&mut set, &label).changed() {
                    self.edits.push(Action::Pick {
                        handle: handle.clone(),
                        value: if set { "on" } else { "off" }.into(),
                    });
                }
            }
            ControlKind::Radio => {
                if ui.radio(field.checked, &label).clicked() && !field.checked {
                    self.edits.push(Action::Pick {
                        handle: handle.clone(),
                        value: "on".into(),
                    });
                }
            }
            ControlKind::Button => {
                let pressed = ui.add_sized(
                    [84.0 * zoom, 39.0 * zoom],
                    Button::new(
                        RichText::new(label)
                            .size(16.0 * zoom)
                            .color(Color32::WHITE)
                            .strong(),
                    )
                    .fill(TEAL)
                    .stroke(Stroke::NONE)
                    .corner_radius(scaled_corner(7.0, zoom)),
                );
                if pressed.clicked() {
                    self.presses.push(Action::Press(handle.clone()));
                }
            }
            ControlKind::File => {
                ui.label(RichText::new(format!("{label} · File input unavailable")).color(MUTED));
            }
            ControlKind::Text
            | ControlKind::Password
            | ControlKind::Textarea
            | ControlKind::Select => {
                self.edit(ui, field, &label);
            }
        });
    }

    fn edit(&mut self, ui: &mut Ui, field: &Control, label: &str) {
        let secret = matches!(field.kind, ControlKind::Password);
        let select = matches!(field.kind, ControlKind::Select);
        let incoming = (!secret).then(|| field.value.clone()).flatten();
        let draft = self.drafts.entry(field.handle.clone()).or_default();
        if incoming != draft.remote {
            draft.remote = incoming;
            if !draft.dirty {
                draft.value = draft.remote.clone().unwrap_or_default();
            }
        }
        let zoom = self.zoom;
        let width = ui.available_width().clamp(1.0, 318.0 * zoom);
        let hint = if select {
            "Enter an option label or value"
        } else if secret && field.password_set {
            "Password set"
        } else {
            ""
        };
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 5.0 * zoom;
            ui.label(RichText::new(label).size(13.0 * zoom).strong().color(MUTED));
            let text = match field.kind {
                ControlKind::Textarea => TextEdit::multiline(&mut draft.value).desired_rows(3),
                _ => TextEdit::singleline(&mut draft.value),
            };
            let response = ui.add(
                text.id_salt("document field")
                    .desired_width(width)
                    .margin(scaled_margin(9.0, 8.0, zoom))
                    .font(egui::FontId::proportional(16.0 * zoom))
                    .password(secret)
                    .interactive(!field.readonly)
                    .hint_text(hint),
            );
            if field.readonly {
                response.clone().on_hover_text("Read-only field");
            } else if select {
                response
                    .clone()
                    .on_hover_text("Enter an option label or value, then press Enter or Tab.");
            } else {
                response
                    .clone()
                    .on_hover_text("Tab moves to the next control.");
            }
            draft.dirty |= response.changed();
            let enter = !matches!(field.kind, ControlKind::Textarea)
                && response.has_focus()
                && ui.input(|input| input.key_pressed(egui::Key::Enter));
            let pointer_down = ui.input(|input| input.pointer.any_down());
            if draft.dirty && response.lost_focus() && pointer_down {
                // A button receives its click on release. Keep the fill in the same batch.
                draft.commit_on_release = true;
            }
            let commit =
                enter || (!pointer_down && (response.lost_focus() || draft.commit_on_release));
            if draft.dirty && commit {
                let handle = field.handle.clone();
                let action = if secret {
                    Action::FillSecret {
                        handle,
                        value: std::mem::take(&mut draft.value),
                    }
                } else if select {
                    Action::Pick {
                        handle,
                        value: draft.value.clone(),
                    }
                } else {
                    Action::Fill {
                        handle,
                        value: draft.value.clone(),
                    }
                };
                draft.dirty = false;
                draft.commit_on_release = false;
                self.edits.push(action);
            }
        });
    }
}

fn control_label(field: &Control) -> String {
    let label = if field.label.is_empty() {
        match field.kind {
            ControlKind::Password => "Password",
            ControlKind::Select => "Select",
            ControlKind::Checkbox => "Checkbox",
            ControlKind::Radio => "Option",
            ControlKind::File => "File",
            ControlKind::Button => "Button",
            _ => "Text field",
        }
    } else {
        &field.label
    };
    if field.required {
        format!("{label} *")
    } else {
        label.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{
        CentralPanel, Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect,
        Shape,
    };

    fn frame(
        ctx: &Context,
        view: &mut PageView,
        page: &Page,
        events: Vec<Event>,
    ) -> (Vec<Action>, FullOutput) {
        frame_at_zoom(ctx, view, page, 1.0, events)
    }

    fn frame_at_zoom(
        ctx: &Context,
        view: &mut PageView,
        page: &Page,
        zoom: f32,
        events: Vec<Event>,
    ) -> (Vec<Action>, FullOutput) {
        let mut actions = Vec::new();
        let time = ctx.input(|input| input.time) + 0.25;
        let output = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(900.0, 650.0))),
                time: Some(time),
                events,
                ..RawInput::default()
            },
            |ctx| {
                actions = CentralPanel::default()
                    .show(ctx, |ui| view.show(ui, page, 1, zoom))
                    .inner;
            },
        );
        (actions, output)
    }

    fn text_rect(output: &FullOutput, text: &str) -> Rect {
        text_shape(output, text).visual_bounding_rect()
    }

    fn text_shape<'a>(output: &'a FullOutput, text: &str) -> &'a egui::epaint::TextShape {
        fn search<'a>(shape: &'a Shape, text: &str) -> Option<&'a egui::epaint::TextShape> {
            match shape {
                Shape::Text(shape) if shape.galley.text() == text => Some(shape),
                Shape::Vec(shapes) => shapes.iter().find_map(|shape| search(shape, text)),
                _ => None,
            }
        }
        output
            .shapes
            .iter()
            .find_map(|shape| search(&shape.shape, text))
            .expect(text)
    }

    #[test]
    fn find_highlights_active_row_in_a_wrapped_paragraph_and_scrolls_once() {
        let body = format!("Needle {} needle.", "between ".repeat(400));
        let page = Page {
            markdown: body.clone(),
            ..Page::default()
        };
        let ctx = Context::default();
        let mut view = PageView::default();
        let find = view.find(&page, 1, "needle");
        assert_eq!((find.active, find.total), (Some(0), 2));
        let (_, output) = frame(&ctx, &mut view, &page, vec![]);
        let first = text_shape(&output, &body);
        let active = first.galley.job.sections.first().unwrap();
        assert_eq!(
            (&body[active.byte_range.clone()], active.format.background),
            ("Needle", ACTIVE_MATCH)
        );
        assert!(
            first
                .galley
                .job
                .sections
                .iter()
                .any(|section| section.format.background == MATCH)
        );

        assert_eq!(view.step_find(false).active, Some(1));
        let mut draw = || frame(&ctx, &mut view, &page, vec![]).1;
        draw();
        draw();
        let output = draw();
        let last = text_shape(&output, &body);
        let last_match = last
            .galley
            .job
            .sections
            .iter()
            .find(|section| section.format.background == ACTIVE_MATCH)
            .unwrap();
        assert_eq!(&body[last_match.byte_range.clone()], "needle");
        let cursor = egui::text::CCursor {
            index: body[..last_match.byte_range.start].chars().count(),
            prefer_next_row: true,
        };
        let y = last.galley.pos_from_ccursor(cursor).top() + last.pos.y;
        assert!((0.0..650.0).contains(&y), "active y={y}");
        assert!(!view.follow_match);

        let pointer = Event::PointerMoved(egui::pos2(400.0, 320.0));
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 130.0),
            modifiers: Modifiers::NONE,
        };
        frame(&ctx, &mut view, &page, vec![pointer, wheel]);
        view.find(&page, 1, "needle");
        let (_, output) = frame(&ctx, &mut view, &page, vec![]);
        let scrolled = text_shape(&output, &body);
        assert!(scrolled.galley.pos_from_ccursor(cursor).top() + scrolled.pos.y > y);
    }

    #[test]
    fn find_reveals_a_match_below_and_to_the_right_in_a_table() {
        let markdown = format!(
            "{}\n| {} Needle |\n| {} --- |",
            "Filler paragraph.\n\n".repeat(60),
            "Column | ".repeat(9),
            "--- | ".repeat(9)
        );
        let page = Page {
            markdown,
            ..Page::default()
        };
        let ctx = Context::default();
        let mut view = PageView::default();
        assert_eq!(view.find(&page, 1, "needle").active, Some(0));
        frame(&ctx, &mut view, &page, vec![]);
        frame(&ctx, &mut view, &page, vec![]);
        let (_, output) = frame(&ctx, &mut view, &page, vec![]);
        let needle = text_shape(&output, "Needle");
        assert_eq!(
            needle.galley.job.sections[0].format.background,
            ACTIVE_MATCH
        );
        let center = needle.visual_bounding_rect().center();
        assert!(Rect::from_min_max(Pos2::ZERO, egui::pos2(900.0, 650.0)).contains(center));
    }

    #[test]
    fn zoom_scales_document_text_and_submit_controls() {
        let page = Page {
            markdown: "# Document\n\n[@b1 button: Apply]".into(),
            controls: vec![control("b1", ControlKind::Button, "Apply")],
            ..Page::default()
        };
        let ctx = Context::default();
        let mut view = PageView::default();
        let (_, normal) = frame(&ctx, &mut view, &page, vec![]);
        let (_, enlarged) = frame_at_zoom(&ctx, &mut view, &page, 1.5, vec![]);
        for text in ["Document", "Apply"] {
            let size = |output| {
                text_shape(output, text).galley.job.sections[0]
                    .format
                    .font_id
                    .size
            };
            assert_eq!(size(&enlarged), size(&normal) * 1.5);
        }
    }

    fn pointer(pos: Pos2, pressed: bool) -> Vec<Event> {
        vec![
            Event::PointerMoved(pos),
            Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            },
        ]
    }

    fn control(handle: &str, kind: ControlKind, label: &str) -> Control {
        Control {
            handle: handle.into(),
            kind,
            label: label.into(),
            value: None,
            hidden: false,
            disabled: false,
            checked: false,
            required: false,
            readonly: false,
            password_set: false,
            submits: None,
        }
    }

    #[test]
    fn table_cells_keep_their_columns_and_submit_buttons_work() {
        let page = Page {
            markdown: "| Item | Action |\n| --- | --- |\n| | Before [@b1 button: Apply] after |\n| Last | Done |".into(),
            controls: vec![control("b1", ControlKind::Button, "Apply")],
            ..Page::default()
        };
        let ctx = Context::default();
        let mut view = PageView::default();
        frame(&ctx, &mut view, &page, vec![]);
        let (_, output) = frame(&ctx, &mut view, &page, vec![]);
        let first_column = text_rect(&output, "Item");
        let second_column = text_rect(&output, "Action");
        let button = text_rect(&output, "Apply").center();
        assert!(second_column.left() > first_column.right());
        assert!(button.x >= second_column.left());
        assert!(text_rect(&output, "Done").top() > button.y);
        frame(&ctx, &mut view, &page, pointer(button, true));
        let (actions, _) = frame(&ctx, &mut view, &page, pointer(button, false));
        assert!(matches!(actions.as_slice(), [Action::Press(handle)] if handle == "b1"));
    }

    #[test]
    fn submit_click_batches_blurred_field_before_press() {
        let page = Page {
            markdown: "Search term [@f1 text: Search term] [@b1 button: Submit form]".into(),
            controls: vec![
                control("f1", ControlKind::Text, "Search term"),
                control("b1", ControlKind::Button, "Submit form"),
            ],
            ..Page::default()
        };
        let ctx = Context::default();
        let mut view = PageView::default();
        frame(&ctx, &mut view, &page, Vec::new());
        let (_, output) = frame(&ctx, &mut view, &page, Vec::new());
        let label = text_rect(&output, "Search term");
        let field = label.left_bottom() + vec2(25.0, 20.0);
        let submit = text_rect(&output, "Submit form").center();
        frame(&ctx, &mut view, &page, pointer(field, true));
        frame(&ctx, &mut view, &page, pointer(field, false));
        frame(
            &ctx,
            &mut view,
            &page,
            vec![Event::Text("shortcuts".into())],
        );

        let (mouse_down, _) = frame(&ctx, &mut view, &page, pointer(submit, true));
        assert!(mouse_down.is_empty());
        let (mouse_up, _) = frame(&ctx, &mut view, &page, pointer(submit, false));
        assert!(matches!(
            mouse_up.as_slice(),
            [Action::Fill { handle, value }, Action::Press(button)]
                if handle == "f1" && value == "shortcuts" && button == "b1"
        ));
    }
}
