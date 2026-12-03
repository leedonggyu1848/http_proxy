use super::*;
use crate::style::tokens::Layout;
use crate::workbench::chrome;

#[test]
fn steps_wrap_around_both_ends() {
    assert_eq!(
        DetailTab::Headers.stepped(TabStep::Next, false),
        DetailTab::Body
    );
    assert_eq!(
        DetailTab::Body.stepped(TabStep::Next, false),
        DetailTab::Timing
    );
    assert_eq!(
        DetailTab::Timing.stepped(TabStep::Next, false),
        DetailTab::Process
    );
    assert_eq!(
        DetailTab::Process.stepped(TabStep::Next, false),
        DetailTab::Headers
    );
    assert_eq!(
        DetailTab::Headers.stepped(TabStep::Previous, false),
        DetailTab::Process
    );
    assert_eq!(
        DetailTab::Body.stepped(TabStep::Previous, false),
        DetailTab::Headers
    );
}

#[test]
fn steps_include_websocket_tab_when_available() {
    assert_eq!(
        DetailTab::Process.stepped(TabStep::Next, true),
        DetailTab::WebSocket
    );
    assert_eq!(
        DetailTab::WebSocket.stepped(TabStep::Next, true),
        DetailTab::Headers
    );
    assert_eq!(
        DetailTab::Headers.stepped(TabStep::Previous, true),
        DetailTab::WebSocket
    );
    assert_eq!(
        DetailTab::WebSocket.stepped(TabStep::Previous, true),
        DetailTab::Process
    );
}

#[test]
fn maps_only_exact_tab_shortcuts() {
    assert_eq!(tab_step(Key::F6, Modifiers::NONE), Some(TabStep::Next));
    assert_eq!(
        tab_step(Key::PageDown, Modifiers::CTRL),
        Some(TabStep::Next)
    );
    assert_eq!(
        tab_step(Key::PageUp, Modifiers::CTRL),
        Some(TabStep::Previous)
    );
    // Linux and Windows deliver Ctrl as both `ctrl` and `command`.
    let linux_ctrl = Modifiers::CTRL | Modifiers::COMMAND;
    assert_eq!(tab_step(Key::PageDown, linux_ctrl), Some(TabStep::Next));
    assert_eq!(tab_step(Key::PageUp, linux_ctrl), Some(TabStep::Previous));
    // Plain paging belongs to the request list, and other modifier
    // combinations stay available to egui and the platform.
    assert_eq!(tab_step(Key::PageDown, Modifiers::NONE), None);
    assert_eq!(tab_step(Key::PageUp, Modifiers::NONE), None);
    assert_eq!(tab_step(Key::F6, Modifiers::SHIFT), None);
    assert_eq!(
        tab_step(Key::PageDown, Modifiers::CTRL | Modifiers::SHIFT),
        None
    );
    assert_eq!(tab_step(Key::Tab, Modifiers::CTRL), None);
}

fn key_press(key: Key, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

#[test]
fn exposes_tabs_and_consumes_only_tab_shortcuts() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut tab = DetailTab::Headers;
    let input = egui::RawInput {
        events: vec![
            key_press(Key::PageDown, Modifiers::CTRL | Modifiers::COMMAND),
            key_press(Key::PageDown, Modifiers::NONE),
        ],
        ..Default::default()
    };
    let mut remaining = Vec::new();
    let mut bar = egui::Rect::NOTHING;
    let mut output = ctx.run_ui(input, |ui| {
        apply_shortcuts(ui, &mut tab, false);
        remaining = ui.input(|input| input.events.clone());
        bar = chrome::pane_header(ui, "tabs", |ui| {
            show(ui, &mut tab, Language::English, false)
        });
    });
    // The tabs fill the pane header and leave the rest of the panel to
    // the details below it.
    assert!(
        (bar.height() - Layout::PANE_HEADER_HEIGHT).abs() < 1.0,
        "tab bar is {bar:?}"
    );
    assert_eq!(tab, DetailTab::Body);
    output.textures_delta.clear();
    assert!(matches!(
        remaining.as_slice(),
        [egui::Event::Key {
            key: Key::PageDown,
            modifiers: Modifiers::NONE,
            ..
        }]
    ));

    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    let node = |id| {
        tree.nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .map(|(_, node)| node)
    };
    let (_, list) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::TabList)
        .ok_or("missing tab list")?;
    assert_eq!(list.label(), Some("Request details"));
    let tabs: Vec<_> = list
        .children()
        .iter()
        .filter_map(|&id| node(id))
        .map(|tab| {
            (
                tab.role(),
                tab.label().unwrap_or_default().to_owned(),
                tab.is_selected(),
                tab.toggled(),
            )
        })
        .collect();
    assert_eq!(
        tabs,
        vec![
            (egui::Role::Tab, "Headers".to_owned(), Some(false), None),
            (egui::Role::Tab, "Body".to_owned(), Some(true), None),
            (egui::Role::Tab, "Timing".to_owned(), Some(false), None),
            (egui::Role::Tab, "Process".to_owned(), Some(false), None),
        ]
    );
    Ok(())
}

#[test]
fn exposes_websocket_tab_when_enabled() -> Result<(), Box<dyn std::error::Error>> {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    let mut tab = DetailTab::Process;
    let input = egui::RawInput {
        events: vec![key_press(Key::F6, Modifiers::NONE)],
        ..Default::default()
    };
    let mut output = ctx.run_ui(input, |ui| {
        apply_shortcuts(ui, &mut tab, true);
        let _ = chrome::pane_header(ui, "tabs", |ui| show(ui, &mut tab, Language::English, true));
    });
    assert_eq!(tab, DetailTab::WebSocket);
    output.textures_delta.clear();

    let tree = output
        .platform_output
        .accesskit_update
        .ok_or("missing accessibility tree")?;
    let node = |id| {
        tree.nodes
            .iter()
            .find(|(node_id, _)| *node_id == id)
            .map(|(_, node)| node)
    };
    let (_, list) = tree
        .nodes
        .iter()
        .find(|(_, node)| node.role() == egui::Role::TabList)
        .ok_or("missing tab list")?;
    let tabs: Vec<_> = list
        .children()
        .iter()
        .filter_map(|&id| node(id))
        .map(|tab| {
            (
                tab.label().unwrap_or_default().to_owned(),
                tab.is_selected(),
            )
        })
        .collect();
    assert_eq!(
        tabs,
        vec![
            ("Headers".to_owned(), Some(false)),
            ("Body".to_owned(), Some(false)),
            ("Timing".to_owned(), Some(false)),
            ("Process".to_owned(), Some(false)),
            ("WebSocket".to_owned(), Some(true)),
        ]
    );
    Ok(())
}
