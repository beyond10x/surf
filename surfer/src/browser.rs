use crate::{
    engine::{Action, Engine, Page},
    page::{FindStatus, PageView},
};
use egui::{
    Align, Button, CentralPanel, Color32, Context, FontId, Frame, Id, Key, KeyboardShortcut, Label,
    Layout, Margin, Modifiers, Pos2, RichText, Sense, Stroke, StrokeKind, TextEdit, TopBottomPanel,
    Ui, WidgetInfo, WidgetType, text::CCursor, text::CCursorRange, vec2,
};
use std::{collections::VecDeque, path::Path};

#[cfg(test)]
mod tests;

const CHROME: Color32 = Color32::from_rgb(23, 50, 51);
const TAB_FILL: Color32 = Color32::from_rgb(228, 238, 234);
const INK: Color32 = Color32::from_rgb(26, 48, 48);
const MUTED: Color32 = Color32::from_rgb(79, 102, 98);
const SOFT: Color32 = Color32::from_rgb(241, 246, 243);
const RULE: Color32 = Color32::from_rgb(191, 210, 204);
const MINT: Color32 = Color32::from_rgb(140, 218, 186);
const ACCENT: Color32 = Color32::from_rgb(16, 117, 91);
const ERROR: Color32 = Color32::from_rgb(132, 46, 33);
const PAPER: Color32 = Color32::from_rgb(248, 246, 239);
const DEFAULT_ZOOM: u16 = 100;
const MIN_ZOOM: u16 = 50;
const MAX_ZOOM: u16 = 200;
const ZOOM_STEP: u16 = 10;

pub(crate) struct Browser {
    engine: Result<Engine, String>,
    home: String,
    tabs: Vec<Tab>,
    active: usize,
    next_tab: u64,
}

struct Tab {
    id: u64,
    address: String,
    address_edited: bool,
    error: Option<String>,
    page: Option<Page>,
    view: PageView,
    generation: u64,
    pending: Option<Pending>,
    find: Find,
    zoom: u16,
}

#[derive(Default)]
struct Find {
    open: bool,
    query: String,
}

struct Pending {
    message: &'static str,
    navigates: bool,
    rest: VecDeque<Action>,
}

impl Browser {
    pub(crate) fn new(
        engine: Option<&Path>,
        initial_url: Option<String>,
        home: String,
        wake: impl Fn() + Send + 'static,
    ) -> Self {
        let mut browser = Self {
            engine: Engine::start(engine, wake),
            home,
            tabs: Vec::new(),
            active: 0,
            next_tab: 1,
        };
        browser.open(initial_url);
        browser
    }

    fn open(&mut self, initial_url: Option<String>) {
        let mut tab = Tab {
            id: self.next_tab,
            address: initial_url.unwrap_or_else(|| self.home.clone()),
            address_edited: false,
            error: None,
            page: None,
            view: PageView::default(),
            generation: 0,
            pending: None,
            find: Find::default(),
            zoom: DEFAULT_ZOOM,
        };
        if let Ok(engine) = &self.engine {
            tab.go(engine);
        }
        self.next_tab += 1;
        self.tabs.push(tab);
        self.active = self.tabs.len() - 1;
    }

    fn close(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        if let Ok(engine) = &self.engine {
            let _ = engine.send(tab.id, Action::Close);
        }
        if self.tabs.is_empty() {
            self.open(None);
        } else if self.active > index {
            self.active -= 1;
        } else {
            self.active = self.active.min(self.tabs.len() - 1);
        }
    }

    pub(crate) fn receive(&mut self) {
        let Ok(engine) = &self.engine else { return };
        while let Some(update) = engine.try_recv() {
            if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == update.tab) {
                tab.receive(engine, update.result);
            }
        }
    }

    pub(crate) fn run(&mut self, ctx: &Context, mut input: egui::RawInput) -> egui::FullOutput {
        // egui applies Tab focus traversal before widgets can consume shortcuts.
        // A browser tab switch must reach only the tab bar.
        let mut offset = 0isize;
        input.events.retain(|event| {
            if let egui::Event::Key {
                key: Key::Tab,
                modifiers,
                pressed,
                ..
            } = event
                && modifiers.ctrl
                && !modifiers.alt
                && !modifiers.mac_cmd
            {
                if *pressed {
                    offset += if modifiers.shift { -1 } else { 1 };
                }
                return false;
            }
            true
        });
        ctx.run(input, |ctx| self.draw(ctx, std::mem::take(&mut offset)))
    }

    fn draw(&mut self, ctx: &Context, tab_offset: isize) {
        let mut shortcuts = shortcuts(ctx);
        let previous_tab = self.tabs[self.active].id;
        let cycle = (tab_offset != 0).then_some(TabCommand::Cycle(tab_offset));
        if let Some(command) = self.tab_bar(ctx).or(shortcuts.tab.take()).or(cycle) {
            match command {
                TabCommand::Open => {
                    self.open(None);
                    shortcuts.focus_address = true;
                }
                TabCommand::Close(index) => self.close(index),
                TabCommand::Select(index) => self.active = index,
                TabCommand::CloseActive => self.close(self.active),
                TabCommand::Cycle(offset) => {
                    self.active = (self.active as isize + offset)
                        .rem_euclid(self.tabs.len() as isize)
                        as usize;
                }
            }
            ctx.request_repaint();
        }
        let tab = &mut self.tabs[self.active];
        if tab.id != previous_tab
            && tab.find.open
            && !shortcuts.focus_address
            && !shortcuts.focus_find
        {
            ctx.memory_mut(|memory| memory.request_focus(tab.find_id()));
        }
        tab.draw(ctx, self.engine.as_ref(), &self.home, shortcuts);
    }
}

impl Tab {
    fn go(&mut self, engine: &Engine) {
        if self.pending.is_some() {
            return;
        }
        match web_address(&self.address) {
            Ok(url) => {
                self.address = url.clone();
                self.start_actions(engine, vec![Action::Go(url)]);
            }
            Err(error) => self.error = Some(error.into()),
        }
    }

    fn start_actions(&mut self, engine: &Engine, actions: Vec<Action>) {
        if self.pending.is_some() || actions.is_empty() {
            return;
        }
        self.error = None;
        self.address_edited = false;
        let mut rest = VecDeque::from(actions);
        let first = rest.pop_front().expect("actions has at least one entry");
        let pending = Pending::with(&first, rest);
        self.pending = match engine.send(self.id, first) {
            Ok(()) => Some(pending),
            Err(error) => {
                self.error = Some(error);
                None
            }
        };
    }

    fn receive(&mut self, engine: &Engine, result: Result<Option<Page>, String>) {
        let Some(mut pending) = self.pending.take() else {
            return;
        };
        let snapshot = match result {
            Ok(Some(snapshot)) => snapshot,
            Ok(None) => return,
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        if snapshot.failure.is_none()
            && let Some(next) = pending.rest.pop_front()
        {
            match engine.send(self.id, next) {
                Ok(()) => self.pending = Some(pending),
                Err(error) => self.error = Some(error),
            }
            return;
        }
        if pending.navigates {
            self.generation = self.generation.wrapping_add(1);
        }
        if !self.address_edited && !snapshot.url.is_empty() {
            self.address.clone_from(&snapshot.url);
        }
        self.page = Some(snapshot);
    }

    fn draw(
        &mut self,
        ctx: &Context,
        engine: Result<&Engine, &String>,
        home: &str,
        shortcuts: Shortcuts,
    ) {
        if let Some(zoom) = shortcuts.zoom {
            self.zoom(zoom);
        }
        let find_id = self.find_id();
        if shortcuts.focus_find {
            self.open_find(ctx, find_id);
        }
        let find_key = self.find_key(ctx, find_id);
        let focus_address = shortcuts.focus_address && !shortcuts.focus_find;
        let (clicked, open_find) = self.address_bar(ctx, focus_address, engine.is_ok());
        if let Ok(engine) = engine
            && let Some(command) = clicked.or(shortcuts.navigation)
        {
            self.navigate(engine, home, command);
        }
        if open_find {
            self.open_find(ctx, find_id);
        }
        if self.find.open {
            self.find_bar(ctx, find_id, find_key);
        }
        self.status_bar(ctx, engine.ok());
        if let Some(error) = &self.error
            && self.page.is_some()
        {
            TopBottomPanel::top("surf-command-error")
                .frame(
                    Frame::new()
                        .fill(Color32::from_rgb(251, 233, 224))
                        .inner_margin(Margin::symmetric(16, 8)),
                )
                .show(ctx, |ui| {
                    ui.label(RichText::new(error).color(ERROR));
                });
        }
        let response = CentralPanel::default()
            .frame(Frame::new().fill(PAPER))
            .show(ctx, |ui| {
                if let Some(page) = &self.page {
                    if let Some(failure) = &page.failure {
                        message(ui, "Page could not load", failure, ERROR);
                        return Vec::new();
                    }
                    ui.push_id(self.id, |ui| {
                        ui.add_enabled_ui(self.pending.is_none(), |ui| {
                            self.view
                                .show(ui, page, self.generation, f32::from(self.zoom) / 100.0)
                        })
                        .inner
                    })
                    .inner
                } else {
                    if let Err(error) = engine {
                        message(ui, "Surf engine unavailable", error, ERROR);
                    } else if let Some(error) = &self.error {
                        message(ui, "Page could not load", error, ERROR);
                    } else if let Some(pending) = &self.pending {
                        message(ui, pending.message, &self.address, MUTED);
                    }
                    Vec::new()
                }
            });
        if let Ok(engine) = engine {
            self.start_actions(engine, response.inner);
        }
    }

    fn navigate(&mut self, engine: &Engine, home: &str, command: Navigation) {
        if self.pending.is_some() {
            return;
        }
        match command {
            Navigation::Go => self.go(engine),
            Navigation::Home => {
                self.address = home.to_owned();
                self.go(engine);
            }
            Navigation::Back if self.page.as_ref().is_some_and(|p| p.can_back) => {
                self.start_actions(engine, vec![Action::Back]);
            }
            Navigation::Forward if self.page.as_ref().is_some_and(|p| p.can_forward) => {
                self.start_actions(engine, vec![Action::Forward]);
            }
            Navigation::Reload if self.page.as_ref().is_some_and(|page| page.can_reload) => {
                self.start_actions(engine, vec![Action::Reload]);
            }
            Navigation::Reload if self.page.is_none() => self.go(engine),
            Navigation::Back | Navigation::Forward | Navigation::Reload => {}
        }
    }

    fn title(&self) -> &str {
        self.page
            .as_ref()
            .and_then(|p| p.title.as_deref())
            .filter(|title| !title.trim().is_empty())
            .unwrap_or("New page")
    }
}

impl Browser {
    fn tab_bar(&self, ctx: &Context) -> Option<TabCommand> {
        TopBottomPanel::top("surfer-tab")
            .frame(Frame::new().fill(CHROME).inner_margin(Margin {
                left: 14,
                right: 14,
                top: 7,
                bottom: 0,
            }))
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let (icon, _) = ui.allocate_exact_size(vec2(24.0, 26.0), Sense::hover());
                    wave(ui, icon.center(), MINT);
                    ui.label(
                        RichText::new("Surfer")
                            .size(17.0)
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.add_space(13.0);
                    self.tabs_ui(ui, ctx)
                })
                .inner
            })
            .inner
    }

    fn tabs_ui(&self, ui: &mut Ui, ctx: &Context) -> Option<TabCommand> {
        let mut command = None;
        let available = (ui.available_width() - 38.0).max(80.0);
        let tab_width = (available / self.tabs.len() as f32 - 4.0).clamp(99.0, 189.0);
        let scroll_id = Id::new("surfer-active-tab");
        let last_active = ctx.data_mut(|data| {
            let old = data.get_temp::<u64>(scroll_id);
            data.insert_temp(scroll_id, self.tabs[self.active].id);
            old
        });
        egui::ScrollArea::horizontal()
            .id_salt("browser-tabs")
            .max_width(available)
            .auto_shrink([true, true])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 3.0;
                    for (index, tab) in self.tabs.iter().enumerate() {
                        let active = self.active == index;
                        let scroll_to = active && last_active != Some(tab.id);
                        if let Some(action) =
                            tab_entry(ui, tab, index, active, tab_width, scroll_to)
                        {
                            command = Some(action);
                        }
                    }
                });
            });
        let button = egui::Button::new(RichText::new("+").size(21.0).color(MINT))
            .frame(false)
            .min_size(vec2(28.0, 29.0));
        if ui.add(button).on_hover_text("New tab (Ctrl+T)").clicked() {
            command = Some(TabCommand::Open);
        }
        command
    }
}

impl Tab {
    fn address_bar(
        &mut self,
        ctx: &Context,
        focus: bool,
        connected: bool,
    ) -> (Option<Navigation>, bool) {
        let mut command = None;
        let mut open_find = false;
        let ready = self.pending.is_none() && connected;
        TopBottomPanel::top("surfer-toolbar")
            .frame(
                Frame::new()
                    .fill(TAB_FILL)
                    .inner_margin(Margin::symmetric(13, 7)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0;
                    let can_back = ready && self.page.as_ref().is_some_and(|p| p.can_back);
                    let can_forward = ready && self.page.as_ref().is_some_and(|p| p.can_forward);
                    let can_reload = self.page.as_ref().is_none_or(|page| page.can_reload);
                    for (control, enabled, reason) in [
                        (Navigation::Back, can_back, None),
                        (Navigation::Forward, can_forward, None),
                        (
                            Navigation::Reload,
                            ready && can_reload,
                            (!can_reload).then_some("Surf cannot reload this page safely"),
                        ),
                        (Navigation::Home, ready, None),
                    ] {
                        if toolbar_button(ui, control, enabled, reason) {
                            command = Some(control);
                        }
                    }
                    ui.add_space(4.0);
                    let id = Id::new(("surfer-address", self.id));
                    if focus {
                        focus_and_select(ctx, id, &self.address);
                    }
                    let text_width = (ui.available_width() - 226.0).max(80.0);
                    ui.visuals_mut().extreme_bg_color = SOFT;
                    let address = ui.add_sized(
                        [text_width, 33.0],
                        TextEdit::singleline(&mut self.address)
                            .id(id)
                            .hint_text("Enter a web address")
                            .font(FontId::proportional(14.0))
                            .margin(Margin::symmetric(10, 7))
                            .desired_width(text_width),
                    );
                    self.address_edited |= address.changed();
                    if address.lost_focus()
                        && ctx.input(|input| input.key_pressed(Key::Enter))
                        && ready
                    {
                        command = Some(Navigation::Go);
                    }
                    if address.has_focus() && ctx.input(|input| input.key_pressed(Key::Escape)) {
                        if let Some(page) = &self.page {
                            self.address.clone_from(&page.url);
                            self.address_edited = false;
                        }
                        address.surrender_focus();
                    }
                    let go = egui::Button::new(RichText::new("Go").strong().color(Color32::WHITE))
                        .fill(ACCENT)
                        .corner_radius(7)
                        .min_size(vec2(42.0, 30.0));
                    if ui.add_enabled(ready, go).clicked() {
                        command = Some(Navigation::Go);
                    }
                    ui.add_space(3.0);
                    self.zoom_controls(ui);
                    let find = Button::new(RichText::new("Find").size(12.5).color(INK))
                        .fill(if self.find.open { RULE } else { SOFT })
                        .corner_radius(6)
                        .min_size(vec2(41.0, 29.0));
                    open_find = ui
                        .add(find)
                        .on_hover_text("Find in page (Ctrl+F)")
                        .clicked();
                });
            });
        (command, open_find)
    }

    fn zoom_controls(&mut self, ui: &mut Ui) {
        let percent = format!("{}%", self.zoom);
        let controls = [
            (
                "−",
                "Zoom out (Ctrl+−)",
                30.0,
                self.zoom > MIN_ZOOM,
                Zoom::Out,
            ),
            (
                percent.as_str(),
                "Reset page zoom (Ctrl+0)",
                45.0,
                self.zoom != DEFAULT_ZOOM,
                Zoom::Reset,
            ),
            (
                "+",
                "Zoom in (Ctrl++)",
                30.0,
                self.zoom < MAX_ZOOM,
                Zoom::In,
            ),
        ];
        for (label, help, width, enabled, direction) in controls {
            if chrome_button(ui, label, help, width, enabled) {
                self.zoom(direction);
                ui.ctx().request_repaint();
            }
        }
    }

    fn zoom(&mut self, direction: Zoom) {
        self.zoom = match direction {
            Zoom::In => (self.zoom + ZOOM_STEP).min(MAX_ZOOM),
            Zoom::Out => self.zoom.saturating_sub(ZOOM_STEP).max(MIN_ZOOM),
            Zoom::Reset => DEFAULT_ZOOM,
        };
    }

    fn open_find(&mut self, ctx: &Context, id: Id) {
        self.find.open = true;
        focus_and_select(ctx, id, &self.find.query);
    }

    fn find_id(&self) -> Id {
        Id::new(("surfer-find", self.id))
    }

    fn close_find(&mut self, ctx: &Context, id: Id) {
        self.find.open = false;
        ctx.memory_mut(|memory| memory.surrender_focus(id));
        if let Some(page) = &self.page {
            self.view.find(page, self.generation, "");
        }
    }

    fn find_key(&mut self, ctx: &Context, id: Id) -> Option<bool> {
        if !self.find.open {
            return None;
        }
        let focused = ctx.memory(|memory| memory.has_focus(id));
        let (close, step) = ctx.input_mut(|input| {
            let close = input.consume_key(Modifiers::NONE, Key::Escape);
            let step = if focused {
                let backwards = input.consume_key(Modifiers::SHIFT, Key::Enter);
                let forwards = input.consume_key(Modifiers::NONE, Key::Enter);
                (backwards || forwards).then_some(backwards)
            } else {
                None
            };
            (close, step)
        });
        if close {
            self.close_find(ctx, id);
        }
        step
    }

    fn find_bar(&mut self, ctx: &Context, id: Id, step: Option<bool>) {
        let close = TopBottomPanel::top("surfer-find")
            .frame(
                Frame::new()
                    .fill(SOFT)
                    .inner_margin(Margin::symmetric(13, 6)),
            )
            .show(ctx, |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let width = ui.available_width().min(432.0);
                    ui.allocate_ui_with_layout(
                        vec2(width, 29.0),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let field_width = (width - 202.0).max(105.0);
                            ui.add_sized(
                                [field_width, 29.0],
                                TextEdit::singleline(&mut self.find.query)
                                    .id(id)
                                    .hint_text("Find in page")
                                    .font(FontId::proportional(13.0))
                                    .margin(Margin::symmetric(8, 5)),
                            );
                            let mut status = self
                                .page
                                .as_ref()
                                .filter(|page| page.failure.is_none())
                                .map(|page| self.view.find(page, self.generation, &self.find.query))
                                .unwrap_or_default();
                            if status.total > 0
                                && let Some(backwards) = step
                            {
                                status = self.view.step_find(backwards);
                            }
                            let label = Label::new(
                                RichText::new(find_count(&self.find.query, status))
                                    .size(12.0)
                                    .color(MUTED),
                            );
                            ui.add_sized([84.0, 27.0], label);
                            let previous = chrome_button(
                                ui,
                                "↑",
                                "Previous match (Shift+Enter)",
                                29.0,
                                status.total > 0,
                            );
                            let next = chrome_button(
                                ui,
                                "↓",
                                "Next match (Enter)",
                                29.0,
                                status.total > 0,
                            );
                            if previous || next {
                                self.view.step_find(previous);
                                ctx.request_repaint();
                            }
                            chrome_button(ui, "×", "Close Find (Escape)", 29.0, true)
                        },
                    )
                    .inner
                })
                .inner
            })
            .inner;
        if close {
            self.close_find(ctx, id);
            ctx.request_repaint();
        }
    }

    fn status_bar(&self, ctx: &Context, engine: Option<&Engine>) {
        TopBottomPanel::bottom("surfer-status")
            .frame(
                Frame::new()
                    .fill(SOFT)
                    .inner_margin(Margin::symmetric(14, 6)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let state = if let Some(pending) = &self.pending {
                        ui.add(egui::Spinner::new().size(12.0).color(ACCENT));
                        pending.message.to_owned()
                    } else if engine.is_none() {
                        "Engine unavailable".to_owned()
                    } else if self.error.is_some()
                        || self.page.as_ref().is_some_and(|p| p.failure.is_some())
                    {
                        "Navigation failed".to_owned()
                    } else if let Some(page) = &self.page {
                        let protocol = if page.url.starts_with("https://") {
                            "HTTPS"
                        } else {
                            "HTTP"
                        };
                        match page.status {
                            Some(code) => format!("{protocol}  {code}"),
                            None => protocol.to_owned(),
                        }
                    } else {
                        "Ready".to_owned()
                    };
                    ui.label(RichText::new(state).size(11.5).color(MUTED));
                    if let Some(engine) = engine {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new("Surf engine").size(11.5).color(MUTED))
                                .on_hover_text(engine.path().display().to_string());
                            if self.page.as_ref().is_some_and(|p| p.markdown_truncated) {
                                ui.label(
                                    RichText::new("Page text clipped").size(11.5).color(MUTED),
                                );
                            }
                        });
                    }
                });
            });
    }
}

impl Pending {
    fn with(first: &Action, rest: VecDeque<Action>) -> Self {
        let last = rest.back().unwrap_or(first);
        let submits_form = matches!(last, Action::Press(_));
        let navigates = matches!(
            last,
            Action::Go(_)
                | Action::Follow(_)
                | Action::Back
                | Action::Forward
                | Action::Reload
                | Action::Press(_)
        );
        Self {
            message: if submits_form {
                "Submitting form"
            } else if navigates {
                "Loading page"
            } else {
                "Updating form"
            },
            navigates,
            rest,
        }
    }
}

#[derive(Clone, Copy)]
enum Navigation {
    Back,
    Forward,
    Reload,
    Home,
    Go,
}

enum TabCommand {
    Open,
    Close(usize),
    CloseActive,
    Select(usize),
    Cycle(isize),
}

enum Zoom {
    In,
    Out,
    Reset,
}

struct Shortcuts {
    focus_address: bool,
    focus_find: bool,
    navigation: Option<Navigation>,
    tab: Option<TabCommand>,
    zoom: Option<Zoom>,
}

fn shortcuts(ctx: &Context) -> Shortcuts {
    ctx.input_mut(|input| {
        let mut pressed = |mods, key| input.consume_shortcut(&KeyboardShortcut::new(mods, key));
        let focus_address = pressed(Modifiers::COMMAND, Key::L);
        let focus_find = pressed(Modifiers::COMMAND, Key::F);
        let navigation = if pressed(Modifiers::ALT, Key::ArrowLeft) {
            Some(Navigation::Back)
        } else if pressed(Modifiers::ALT, Key::ArrowRight) {
            Some(Navigation::Forward)
        } else if pressed(Modifiers::ALT, Key::Home) {
            Some(Navigation::Home)
        } else if pressed(Modifiers::NONE, Key::F5) || pressed(Modifiers::COMMAND, Key::R) {
            Some(Navigation::Reload)
        } else {
            None
        };
        let tab = if pressed(Modifiers::COMMAND, Key::T) {
            Some(TabCommand::Open)
        } else if pressed(Modifiers::COMMAND, Key::W) {
            Some(TabCommand::CloseActive)
        } else {
            None
        };
        let zoom_in =
            pressed(Modifiers::COMMAND, Key::Plus) | pressed(Modifiers::COMMAND, Key::Equals);
        let zoom_out = pressed(Modifiers::COMMAND, Key::Minus);
        let zoom_reset = pressed(Modifiers::COMMAND, Key::Num0);
        let zoom = if zoom_reset {
            Some(Zoom::Reset)
        } else if zoom_in {
            Some(Zoom::In)
        } else if zoom_out {
            Some(Zoom::Out)
        } else {
            None
        };
        Shortcuts {
            focus_address,
            focus_find,
            navigation,
            tab,
            zoom,
        }
    })
}

fn focus_and_select(ctx: &Context, id: Id, text: &str) {
    ctx.memory_mut(|memory| memory.request_focus(id));
    let mut state = TextEdit::load_state(ctx, id).unwrap_or_default();
    let last = CCursor::new(text.chars().count());
    state
        .cursor
        .set_char_range(Some(CCursorRange::two(CCursor::new(0), last)));
    TextEdit::store_state(ctx, id, state);
}

fn find_count(query: &str, status: FindStatus) -> String {
    match status.active {
        Some(active) => {
            let suffix = if status.truncated { "+" } else { "" };
            format!("{} of {}{suffix}", active + 1, status.total)
        }
        None if query.trim().is_empty() => String::new(),
        None => "No matches".into(),
    }
}

fn chrome_button(ui: &mut Ui, text: &str, help: &str, width: f32, enabled: bool) -> bool {
    let button = Button::new(RichText::new(text).size(12.5).color(INK))
        .min_size(vec2(width, 29.0))
        .fill(SOFT)
        .corner_radius(6);
    ui.add_enabled(enabled, button)
        .on_hover_text(help)
        .on_disabled_hover_text(help)
        .clicked()
}

fn tab_entry(
    ui: &mut Ui,
    tab: &Tab,
    index: usize,
    selected: bool,
    width: f32,
    scroll_to: bool,
) -> Option<TabCommand> {
    let background = if selected {
        TAB_FILL
    } else {
        Color32::from_rgb(37, 68, 66)
    };
    let text = if selected {
        INK
    } else {
        Color32::from_rgb(221, 238, 231)
    };
    let title = tab.title();
    let frame = Frame::new()
        .fill(background)
        .corner_radius(egui::CornerRadius {
            nw: 8,
            ne: 8,
            sw: 0,
            se: 0,
        })
        .inner_margin(Margin::symmetric(6, 0))
        .show(ui, |ui| {
            ui.horizontal_centered(|ui| {
                ui.set_height(31.0);
                ui.spacing_mut().item_spacing.x = 0.0;
                let loading_space = if tab.pending.is_some() {
                    ui.add_sized([15.0, 23.0], egui::Spinner::new().size(12.0).color(text));
                    15.0
                } else {
                    0.0
                };
                let selection = ui
                    .add_sized(
                        [width - 37.0 - loading_space, 28.0],
                        egui::Button::new(RichText::new(title).size(13.0).color(text))
                            .frame(false)
                            .truncate(),
                    )
                    .on_hover_text(title);
                let close = ui
                    .add_sized(
                        [24.0, 23.0],
                        egui::Button::new(RichText::new("×").size(15.0).color(text)).frame(false),
                    )
                    .on_hover_text("Close tab (Ctrl+W)")
                    .clicked();
                if close {
                    Some(TabCommand::Close(index))
                } else if selection.clicked() {
                    Some(TabCommand::Select(index))
                } else {
                    None
                }
            })
            .inner
        });
    if scroll_to {
        frame.response.scroll_to_me(Some(Align::Center));
    }
    frame.inner
}

fn web_address(address: &str) -> Result<String, &'static str> {
    let address = address.trim();
    if address.is_empty() || address.chars().any(char::is_whitespace) {
        return Err("Enter a web address with no spaces.");
    }
    let lowercase = address.to_ascii_lowercase();
    if lowercase.starts_with("https://") || lowercase.starts_with("http://") {
        return Ok(address.to_owned());
    }
    if address.contains("://") {
        return Err("Surfer opens HTTP and HTTPS addresses.");
    }
    let host = lowercase.split(['/', '?', '#']).next().unwrap_or_default();
    let local = host == "localhost"
        || host.starts_with("localhost:")
        || host.starts_with("127.")
        || host.starts_with("[::1]");
    let scheme = if local { "http" } else { "https" };
    Ok(format!("{scheme}://{address}"))
}

fn message(ui: &mut Ui, heading: &str, detail: &str, color: Color32) {
    ui.vertical_centered(|ui| {
        ui.add_space((ui.available_height() * 0.25).min(140.0));
        ui.set_max_width(520.0);
        ui.label(RichText::new(heading).size(26.0).strong().color(INK));
        ui.add_space(9.0);
        ui.label(RichText::new(detail).size(15.0).color(color));
    });
}

fn wave(ui: &Ui, center: Pos2, color: Color32) {
    let points = [
        (-10.0, 3.0),
        (-5.0, 3.0),
        (0.0, -5.0),
        (4.0, -5.0),
        (8.0, 3.0),
        (11.0, 3.0),
    ];
    ui.painter().add(egui::Shape::line(
        points
            .into_iter()
            .map(|(x, y)| center + vec2(x, y))
            .collect(),
        Stroke::new(2.0_f32, color),
    ));
}

fn toolbar_button(ui: &mut Ui, nav: Navigation, enabled: bool, reason: Option<&str>) -> bool {
    let (rect, response) = ui.allocate_exact_size(
        vec2(33.0, 33.0),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let painter = ui.painter();
    if response.hovered() && enabled {
        painter.rect_filled(rect, 7, RULE);
    }
    let center = rect.center();
    let color = if enabled {
        INK
    } else {
        Color32::from_rgb(139, 162, 157)
    };
    let stroke = Stroke::new(1.65_f32, color);
    let point = |x, y| center + vec2(x, y);
    let line = |a, b| painter.line_segment([a, b], stroke);
    let tooltip = match nav {
        Navigation::Back | Navigation::Forward => {
            let x = if matches!(nav, Navigation::Back) {
                -1.0
            } else {
                1.0
            };
            line(point(-6.0 * x, 0.0), point(6.0 * x, 0.0));
            line(point(1.0 * x, -5.0), point(6.0 * x, 0.0));
            line(point(6.0 * x, 0.0), point(1.0 * x, 5.0));
            if matches!(nav, Navigation::Back) {
                "Back (Alt+Left)"
            } else {
                "Forward (Alt+Right)"
            }
        }
        Navigation::Reload => {
            let points = (0..=19)
                .map(|i| {
                    let angle = i as f32 * 0.26 + 0.23;
                    center + egui::Vec2::angled(angle) * 6.4
                })
                .collect();
            painter.add(egui::Shape::line(points, stroke));
            line(point(5.8, -6.8), point(5.8, -2.6));
            line(point(5.8, -2.6), point(1.6, -2.6));
            "Reload (Ctrl+R)"
        }
        Navigation::Home => {
            line(point(-8.0, -0.5), point(0.0, -7.0));
            line(point(0.0, -7.0), point(8.0, -0.5));
            painter.rect_stroke(
                egui::Rect::from_min_max(point(-5.1, -1.0), point(5.1, 6.0)),
                0,
                stroke,
                StrokeKind::Middle,
            );
            "Home (Alt+Home)"
        }
        Navigation::Go => unreachable!("Go has a labeled button in the address bar"),
    };
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, tooltip));
    response.on_hover_text(reason.unwrap_or(tooltip)).clicked()
}
