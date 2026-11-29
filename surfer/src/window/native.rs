//! SDL input and OpenGL presentation for egui widgets.
use egui::{CursorIcon, Event, Key, Modifiers, OutputCommand, Pos2, RawInput, ViewportId};
use sdl2::{
    VideoSubsystem,
    event::{Event as SdlEvent, WindowEvent},
    keyboard::{Keycode, Mod, Scancode},
    mouse::{Cursor, MouseButton, MouseUtil, MouseWheelDirection, SystemCursor},
    video::Window,
};
use std::{
    error::Error,
    fs,
    process::Command,
    sync::Arc,
    time::{Duration, Instant},
};

pub(super) struct Native {
    ctx: egui::Context,
    painter: egui_glow::Painter,
    input: RawInput,
    start: Instant,
    repaint: Option<Instant>,
    cursor: Option<(CursorIcon, Cursor)>,
}

fn inter(ctx: &egui::Context) {
    let Ok(matched) = Command::new("fc-match")
        .args(["-f", "%{family}\n%{index}\n%{file}", "Inter:style=Regular"])
        .output()
    else {
        return;
    };
    let Ok(matched) = String::from_utf8(matched.stdout) else {
        return;
    };
    let mut fields = matched.lines();
    if !fields
        .next()
        .is_some_and(|s| s.split(',').any(|f| f.trim() == "Inter"))
    {
        return;
    }
    let index = fields.next().and_then(|s| s.parse().ok()).unwrap_or(0);
    let Some(path) = fields.next() else { return };
    let Ok(bytes) = fs::read(path) else { return };
    let mut face = egui::FontData::from_owned(bytes);
    face.index = index;
    let mut defs = egui::FontDefinitions::default();
    defs.font_data.insert("Inter".into(), Arc::new(face));
    defs.families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "Inter".into());
    ctx.set_fonts(defs);
}

fn modifiers(m: Mod) -> Modifiers {
    let altgr = m.intersects(Mod::MODEMOD | Mod::RALTMOD);
    let ctrl = !altgr && m.intersects(Mod::LCTRLMOD | Mod::RCTRLMOD);
    let mac_cmd = cfg!(target_os = "macos") && m.intersects(Mod::LGUIMOD | Mod::RGUIMOD);
    Modifiers {
        alt: m.intersects(Mod::LALTMOD),
        ctrl,
        shift: m.intersects(Mod::LSHIFTMOD | Mod::RSHIFTMOD),
        mac_cmd,
        command: ctrl || mac_cmd,
    }
}

impl Native {
    pub fn new(gl: Arc<glow::Context>) -> Result<Self, Box<dyn Error>> {
        let ctx = egui::Context::default();
        ctx.options_mut(|options| options.zoom_with_keyboard = false);
        ctx.set_visuals(egui::Visuals::light());
        inter(&ctx);
        ctx.style_mut(|style| {
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(14.0));
            style.interaction.selectable_labels = true;
        });
        let painter = egui_glow::Painter::new(gl, "", None, false)?;
        let input = RawInput {
            max_texture_side: Some(painter.max_texture_side()),
            ..Default::default()
        };
        Ok(Self {
            ctx,
            painter,
            input,
            start: Instant::now(),
            repaint: None,
            cursor: None,
        })
    }

    pub fn wait(&self) -> Option<u32> {
        self.repaint.map(|when| {
            when.saturating_duration_since(Instant::now())
                .as_millis()
                .clamp(1, u32::MAX as u128 / 2) as u32
        })
    }

    fn position(&self, x: i32, y: i32) -> Pos2 {
        let zoom = self.ctx.zoom_factor();
        egui::pos2(x as f32 / zoom, y as f32 / zoom)
    }

    pub fn event(&mut self, event: &SdlEvent, mods: Mod, video: &VideoSubsystem) {
        self.input.modifiers = modifiers(mods);
        let next = match *event {
            SdlEvent::MouseMotion { x, y, .. } => Event::PointerMoved(self.position(x, y)),
            SdlEvent::MouseButtonDown {
                mouse_btn, x, y, ..
            }
            | SdlEvent::MouseButtonUp {
                mouse_btn, x, y, ..
            } => {
                let button = match mouse_btn {
                    MouseButton::Left => egui::PointerButton::Primary,
                    MouseButton::Middle => egui::PointerButton::Middle,
                    MouseButton::Right => egui::PointerButton::Secondary,
                    MouseButton::X1 => egui::PointerButton::Extra1,
                    MouseButton::X2 => egui::PointerButton::Extra2,
                    MouseButton::Unknown => return,
                };
                let pos = self.position(x, y);
                self.input.events.push(Event::PointerMoved(pos));
                Event::PointerButton {
                    pos,
                    button,
                    pressed: matches!(event, SdlEvent::MouseButtonDown { .. }),
                    modifiers: self.input.modifiers,
                }
            }
            SdlEvent::MouseWheel {
                precise_x,
                precise_y,
                x,
                y,
                direction,
                mouse_x,
                mouse_y,
                ..
            } => {
                let pos = self.position(mouse_x, mouse_y);
                self.input.events.push(Event::PointerMoved(pos));
                let sign = if direction == MouseWheelDirection::Flipped {
                    -1.0
                } else {
                    1.0
                };
                let dx = if precise_x == 0.0 {
                    x as f32
                } else {
                    precise_x
                };
                let dy = if precise_y == 0.0 {
                    y as f32
                } else {
                    precise_y
                };
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(dx, dy) * sign,
                    modifiers: self.input.modifiers,
                }
            }
            SdlEvent::Window {
                win_event: WindowEvent::Leave,
                ..
            } => Event::PointerGone,
            SdlEvent::Window {
                win_event: WindowEvent::FocusGained | WindowEvent::FocusLost,
                ..
            } => {
                let focused = matches!(
                    event,
                    SdlEvent::Window {
                        win_event: WindowEvent::FocusGained,
                        ..
                    }
                );
                self.input.focused = focused;
                Event::WindowFocused(focused)
            }
            SdlEvent::KeyDown {
                keycode: Some(code),
                keymod,
                ..
            } if modifiers(keymod).command
                && matches!(code, Keycode::C | Keycode::X | Keycode::V) =>
            {
                match code {
                    Keycode::C => Event::Copy,
                    Keycode::X => Event::Cut,
                    _ => {
                        let Ok(text) = video.clipboard().clipboard_text() else {
                            return;
                        };
                        Event::Paste(text.replace("\r\n", "\n"))
                    }
                }
            }
            SdlEvent::KeyDown {
                keycode: Some(code),
                scancode,
                keymod,
                repeat,
                ..
            }
            | SdlEvent::KeyUp {
                keycode: Some(code),
                scancode,
                keymod,
                repeat,
                ..
            } => {
                let modifiers = modifiers(keymod);
                let Some(key) = key(code, scancode, modifiers.command) else {
                    return;
                };
                Event::Key {
                    key,
                    physical_key: None,
                    pressed: matches!(event, SdlEvent::KeyDown { .. }),
                    repeat,
                    modifiers,
                }
            }
            SdlEvent::TextInput { ref text, .. }
                if !self.input.modifiers.command && !text.chars().any(char::is_control) =>
            {
                Event::Text(text.clone())
            }
            _ => return,
        };
        self.input.events.push(next);
    }

    fn cursor(&mut self, icon: CursorIcon, mouse: &MouseUtil) {
        if self
            .cursor
            .as_ref()
            .is_some_and(|(active, _)| *active == icon)
        {
            return;
        }
        mouse.show_cursor(icon != CursorIcon::None);
        let style = match icon {
            CursorIcon::Text | CursorIcon::VerticalText => SystemCursor::IBeam,
            CursorIcon::PointingHand | CursorIcon::Grab | CursorIcon::Grabbing => {
                SystemCursor::Hand
            }
            CursorIcon::ResizeHorizontal | CursorIcon::ResizeColumn => SystemCursor::SizeWE,
            CursorIcon::ResizeVertical | CursorIcon::ResizeRow => SystemCursor::SizeNS,
            CursorIcon::Crosshair => SystemCursor::Crosshair,
            CursorIcon::Move | CursorIcon::AllScroll => SystemCursor::SizeAll,
            CursorIcon::NotAllowed | CursorIcon::NoDrop => SystemCursor::No,
            CursorIcon::Wait => SystemCursor::Wait,
            _ => SystemCursor::Arrow,
        };
        if let Ok(cursor) = Cursor::from_system(style) {
            cursor.set();
            self.cursor = Some((icon, cursor));
        }
    }

    pub fn draw(
        &mut self,
        window: &Window,
        video: &VideoSubsystem,
        mouse: &MouseUtil,
        browser: &mut crate::browser::Browser,
    ) {
        let (width, height) = window.drawable_size();
        let (logical_w, logical_h) = window.size();
        let native_scale = width as f32 / logical_w.max(1) as f32;
        let zoom = self.ctx.zoom_factor();
        let size = egui::vec2(logical_w as f32, logical_h as f32) / zoom;
        self.input.screen_rect = Some(egui::Rect::from_min_size(Pos2::ZERO, size));
        self.input.time = Some(self.start.elapsed().as_secs_f64());
        self.input.focused = window.has_input_focus();
        let viewport = self.input.viewports.entry(ViewportId::ROOT).or_default();
        viewport.native_pixels_per_point = Some(native_scale);
        viewport.focused = Some(self.input.focused);
        viewport.inner_rect = self.input.screen_rect;
        let output = browser.run(&self.ctx, self.input.take());
        let shapes = self.ctx.tessellate(output.shapes, output.pixels_per_point);
        self.painter.clear([width, height], [0.06, 0.08, 0.10, 1.0]);
        self.painter.paint_and_update_textures(
            [width, height],
            output.pixels_per_point,
            &shapes,
            &output.textures_delta,
        );
        let platform = output.platform_output;
        self.cursor(platform.cursor_icon, mouse);
        for command in platform.commands {
            if let OutputCommand::CopyText(text) = command {
                let _ = video.clipboard().set_clipboard_text(&text);
            }
        }
        let delay = output
            .viewport_output
            .get(&ViewportId::ROOT)
            .map_or(Duration::MAX, |v| v.repaint_delay);
        self.repaint = Instant::now().checked_add(delay.max(Duration::from_millis(12)));
    }
}

fn key(code: Keycode, scancode: Option<Scancode>, command: bool) -> Option<Key> {
    // On some layouts the keypad 0 reports Insert with Num Lock off.
    if command && scancode == Some(Scancode::Kp0) {
        return Some(Key::Num0);
    }
    Some(match code {
        Keycode::RETURN | Keycode::KP_ENTER => Key::Enter,
        Keycode::PLUS | Keycode::KP_PLUS => Key::Plus,
        Keycode::EQUALS | Keycode::KP_EQUALS => Key::Equals,
        Keycode::MINUS | Keycode::KP_MINUS => Key::Minus,
        Keycode::NUM_0 | Keycode::KP_0 => Key::Num0,
        Keycode::ESCAPE => Key::Escape,
        Keycode::LEFT => Key::ArrowLeft,
        Keycode::RIGHT => Key::ArrowRight,
        Keycode::UP => Key::ArrowUp,
        Keycode::DOWN => Key::ArrowDown,
        Keycode::PAGEUP => Key::PageUp,
        Keycode::PAGEDOWN => Key::PageDown,
        Keycode::SPACE => Key::Space,
        code => return Key::from_name(&code.name()),
    })
}

impl Drop for Native {
    fn drop(&mut self) {
        self.painter.destroy()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keys_from_the_main_keyboard_and_keypad() {
        for (code, expected) in [
            (Keycode::EQUALS, Key::Equals),
            (Keycode::PLUS, Key::Plus),
            (Keycode::MINUS, Key::Minus),
            (Keycode::NUM_0, Key::Num0),
            (Keycode::KP_PLUS, Key::Plus),
            (Keycode::KP_EQUALS, Key::Equals),
            (Keycode::KP_MINUS, Key::Minus),
            (Keycode::KP_0, Key::Num0),
        ] {
            assert_eq!(key(code, None, true), Some(expected));
        }
        assert_eq!(
            key(Keycode::INSERT, Some(Scancode::Kp0), true),
            Some(Key::Num0)
        );
        assert_eq!(
            key(Keycode::INSERT, Some(Scancode::Kp0), false),
            Some(Key::Insert)
        );
    }
}
