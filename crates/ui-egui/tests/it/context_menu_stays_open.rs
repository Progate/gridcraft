//! A right-click on a cell opens its context menu, and the menu stays open until the user picks
//! an item, presses Escape or clicks elsewhere.

use egui::{Event, Modifiers, PointerButton, Pos2};
use gridcraft_engine::Session;
use gridcraft_engine::core::CellRef;
use gridcraft_ui_egui::{SheetApp, grid};

type Harness = egui_kittest::Harness<'static, SheetApp>;

fn harness() -> Harness {
    harness_at(1.0)
}

/// `ppp` physical pixels per point: 2 on a Retina display.
fn harness_at(ppp: f32) -> Harness {
    harness_sized(egui::vec2(1200.0, 800.0), ppp)
}

fn harness_sized(size: egui::Vec2, ppp: f32) -> Harness {
    let mut session = Session::new();
    session.new_workbook();
    let mut h = crate::common::builder().with_size(size).with_pixels_per_point(ppp).build_ui_state(
        |ui, app: &mut SheetApp| {
            app.logic(ui.ctx());
            app.ui(ui);
        },
        crate::common::app(session),
    );
    h.run_steps(4);
    h
}

fn center(h: &Harness, cell: &str) -> Pos2 {
    let app = h.state();
    let sh = app.session.active().unwrap().wb.active().unwrap();
    grid::Geo::new(sh, app.grid.rect.unwrap(), app.view().scroll).cell_rect(sh, CellRef::parse(cell).unwrap()).center()
}

fn button(h: &mut Harness, pos: Pos2, pressed: bool) {
    h.input_mut().events.push(Event::PointerButton { pos, button: PointerButton::Secondary, pressed, modifiers: Modifiers::NONE });
}

/// Press and release arrive in the same frame (a quick click).
fn quick_right_click(h: &mut Harness, cell: &str) {
    let pos = center(h, cell);
    h.input_mut().events.push(Event::PointerMoved(pos));
    button(h, pos, true);
    button(h, pos, false);
    h.run_steps(4);
}

/// Press and release in separate frames (a slower click).
fn slow_right_click(h: &mut Harness, cell: &str) {
    let pos = center(h, cell);
    h.input_mut().events.push(Event::PointerMoved(pos));
    h.run_steps(1);
    button(h, pos, true);
    h.run_steps(1);
    button(h, pos, false);
    h.run_steps(4);
}

#[test]
fn a_quick_right_click_keeps_the_menu_open() {
    let mut h = harness();
    quick_right_click(&mut h, "C5");
    assert!(h.state().grid.context_menu.is_some(), "the menu stays open");
}

#[test]
fn a_slow_right_click_keeps_the_menu_open() {
    let mut h = harness();
    slow_right_click(&mut h, "C5");
    assert!(h.state().grid.context_menu.is_some(), "the menu stays open");
}

#[test]
fn right_clicking_another_cell_moves_the_menu_there() {
    for quick in [true, false] {
        let mut h = harness();
        slow_right_click(&mut h, "C5");
        if quick {
            quick_right_click(&mut h, "M2");
        } else {
            slow_right_click(&mut h, "M2");
        }
        let at = h.state().grid.context_menu;
        assert!(at.is_some(), "the menu stays open (quick: {quick})");
        assert_eq!(at, Some(center(&h, "M2")), "at the second cell (quick: {quick})");
    }
}

/// A real pointer sits between pixels (x = 252.46), and the menu's corner snaps to the nearest
/// physical pixel (252.5 on a Retina display), just past the pointer. The press that comes in the
/// same frame as the release then counted as a press outside the menu and closed it at once.
#[test]
fn a_quick_right_click_between_pixels_keeps_the_menu_open_on_retina() {
    let mut h = harness_at(2.0);
    let pos = center(&h, "C5") + egui::vec2(0.46, 0.37);
    h.input_mut().events.push(Event::PointerMoved(pos));
    button(&mut h, pos, true);
    button(&mut h, pos, false);
    h.run_steps(4);
    assert!(h.state().grid.context_menu.is_some(), "the menu stays open");
}

#[test]
fn a_linked_cell_offers_to_edit_open_and_remove_its_link() {
    // #2120: the menu only offered "Link…", and its dialog was titled Insert Hyperlink.
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness();
    h.state_mut().session.execute("insert.link", serde_json::json!({"cell": "B2", "target": "#Sheet1!D9", "text": "Go"})).unwrap();
    h.run_steps(2);
    quick_right_click(&mut h, "B2");
    assert!(h.query_by_label("Edit Hyperlink…").is_some() && h.query_by_label("Open Hyperlink").is_some(), "linked cell menu");
    assert!(h.query_by_label("Link…").is_none());
    // Open Hyperlink follows it (an internal reference selects its cell).
    h.get_by_label("Open Hyperlink").click();
    h.run_steps(4);
    assert_eq!(h.state().session.active().unwrap().selection.active, CellRef::parse("D9").unwrap());
    // Edit Hyperlink opens the link's own dialog.
    quick_right_click(&mut h, "B2");
    h.get_by_label("Edit Hyperlink…").click();
    h.run_steps(4);
    let d = h.state().dialog.as_ref().expect("the link dialog");
    assert_eq!(d.title, "Edit Hyperlink");
    assert_eq!(d.values.get("target").and_then(|v| v.as_str()), Some("#Sheet1!D9"));
    h.state_mut().dialog = None;
    h.run_steps(2);
    // Remove Hyperlink takes the link away; a cell without one offers Link… again.
    quick_right_click(&mut h, "B2");
    h.get_by_label("Remove Hyperlink").click();
    h.run_steps(4);
    let sh = h.state().session.active().unwrap().wb.active().unwrap().clone();
    assert!(!sh.hyperlinks.contains_key(&CellRef::parse("B2").unwrap()));
    quick_right_click(&mut h, "B2");
    assert!(h.query_by_label("Link…").is_some() && h.query_by_label("Edit Hyperlink…").is_none());
}

fn wheel_down(h: &mut Harness) {
    h.input_mut().events.push(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        source: egui::MouseWheelSource::Unknown,
        delta: egui::vec2(0.0, -1000.0),
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(30);
}

/// In a window shorter than the menu (a laptop with the app in part of the screen), the last items
/// were drawn below the window's edge, with no way to reach them.
#[test]
fn a_menu_taller_than_the_window_scrolls_to_its_last_item() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness_sized(egui::vec2(950.0, 490.0), 1.0);
    h.state_mut().session.execute("insert.link", serde_json::json!({"cell": "B2", "target": "#Sheet1!D9", "text": "Go"})).unwrap();
    h.run_steps(2);
    quick_right_click(&mut h, "B2");
    let window = h.ctx.content_rect();
    assert!(!window.contains_rect(h.get_by_label("Remove Hyperlink").rect()), "the menu is taller than the window");
    let scroll_before = h.state().view().scroll;
    // The wheel turns right after the click, with the pointer still where it opened the menu.
    wheel_down(&mut h);
    assert!(h.state().grid.context_menu.is_some(), "the menu stays open while it scrolls");
    assert_eq!(h.state().view().scroll, scroll_before, "the sheet behind the menu stays where it is");
    assert!(window.contains_rect(h.get_by_label("Remove Hyperlink").rect()), "the last item is in the window");
    h.get_by_label("Remove Hyperlink").click();
    h.run_steps(4);
    let sh = h.state().session.active().unwrap().wb.active().unwrap().clone();
    assert!(!sh.hyperlinks.contains_key(&CellRef::parse("B2").unwrap()));
}

#[test]
fn a_header_menu_taller_than_the_window_scrolls_to_its_last_item() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness_sized(egui::vec2(950.0, 330.0), 1.0);
    let pos = center(&h, "C1") - egui::vec2(0.0, 18.0);
    h.input_mut().events.push(Event::PointerMoved(pos));
    button(&mut h, pos, true);
    button(&mut h, pos, false);
    h.run_steps(4);
    assert!(h.state().grid.header_menu.is_some(), "the column menu opens");
    let window = h.ctx.content_rect();
    let last = |h: &Harness| h.get_all_by_label("Group").map(|n| n.rect()).any(|r| window.contains_rect(r));
    assert!(!last(&h), "the menu is taller than the window");
    wheel_down(&mut h);
    assert!(last(&h), "the last item is in the window");
}

/// The menu scrolled to its last item and closed; the next one, on the same cell or another, starts
/// at its first item again.
#[test]
fn a_reopened_menu_starts_at_its_first_item() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness_sized(egui::vec2(950.0, 330.0), 1.0);
    let window = h.ctx.content_rect();
    let last_shown = |h: &Harness| window.contains_rect(h.get_by_label("Link…").rect());
    quick_right_click(&mut h, "B2");
    assert!(!last_shown(&h), "the menu opens at its first items");
    for cell in ["B2", "C3"] {
        wheel_down(&mut h);
        assert!(last_shown(&h), "the menu scrolls ({cell})");
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.state().grid.context_menu.is_none(), "Escape closes the menu ({cell})");
        quick_right_click(&mut h, cell);
        assert!(!last_shown(&h), "the reopened menu starts at the top ({cell})");
    }
}

#[test]
fn a_reopened_header_menu_starts_at_its_first_item() {
    use egui_kittest::kittest::Queryable as _;
    let mut h = harness_sized(egui::vec2(950.0, 330.0), 1.0);
    let window = h.ctx.content_rect();
    let open = |h: &mut Harness, cell: &str| {
        let pos = center(h, cell) - egui::vec2(0.0, 18.0);
        h.input_mut().events.push(Event::PointerMoved(pos));
        button(h, pos, true);
        button(h, pos, false);
        h.run_steps(4);
        assert!(h.state().grid.header_menu.is_some(), "the column menu opens ({cell})");
    };
    let last_shown = |h: &Harness| h.get_all_by_label("Group").map(|n| n.rect()).any(|r| window.contains_rect(r));
    open(&mut h, "C1");
    assert!(!last_shown(&h), "the menu opens at its first items");
    for cell in ["C1", "D1"] {
        wheel_down(&mut h);
        assert!(last_shown(&h), "the menu scrolls ({cell})");
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.state().grid.header_menu.is_none(), "Escape closes the menu ({cell})");
        open(&mut h, cell);
        assert!(!last_shown(&h), "the reopened menu starts at the top ({cell})");
    }
}
