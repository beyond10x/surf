use super::*;
use egui::{Event, RawInput};

#[test]
fn returning_from_address_to_find_preserves_keyboard_navigation() {
    let mut browser = Browser {
        engine: Err("offline".into()),
        home: "http://localhost/".into(),
        tabs: Vec::new(),
        active: 0,
        next_tab: 1,
    };
    browser.open(None);
    browser.tabs[0].page = Some(Page {
        markdown: "Coast coast coast".into(),
        ..Default::default()
    });
    browser.tabs[0].find.query = "coast".into();
    let find_id = browser.tabs[0].find_id();
    let ctx = Context::default();
    let mut press = |key, modifiers| {
        let _ = browser.run(
            &ctx,
            RawInput {
                modifiers,
                events: vec![Event::Key {
                    key,
                    modifiers,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                }],
                ..Default::default()
            },
        );
    };

    let ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    // Start with an active result and let a new tab focus its address bar.
    press(Key::F, ctrl);
    press(Key::Enter, Modifiers::NONE);
    press(Key::T, ctrl);
    press(Key::Tab, ctrl);
    assert!(ctx.memory(|m| m.has_focus(find_id)));
    press(Key::Enter, Modifiers::NONE);
    press(Key::Tab, ctrl | Modifiers::SHIFT);
    press(Key::Tab, ctrl | Modifiers::SHIFT);
    assert!(ctx.memory(|m| m.has_focus(find_id)));
    press(Key::Tab, Modifiers::NONE);
    assert!(!ctx.memory(|m| m.has_focus(find_id)));
    assert_eq!(browser.active, 0);
    let tab = &mut browser.tabs[0];
    let status = tab
        .view
        .find(tab.page.as_ref().unwrap(), tab.generation, &tab.find.query);
    assert_eq!(status.active, Some(2));
}
