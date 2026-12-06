//! The Series dialog (Home ▸ Fill ▸ Series…) fills what its typed Step and Stop values say.

use egui::{Event, Key, Modifiers, accesskit::Role};
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use gridcraft_engine::Session;
use gridcraft_engine::core::{CellRef, Value};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, gridcraft_ui_egui::SheetApp>;

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

/// Clicks the first widget labelled `label` (Type's Date comes before Date unit's choices).
fn click_label(h: &mut Harness, label: &str) {
    let at = h.get_all_by_label(label).next().unwrap().rect().center();
    h.input_mut().events.push(Event::PointerMoved(at));
    h.run_steps(1);
    h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.input_mut().events.push(Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    h.run_steps(2);
}

/// Clicks the field labelled `label`, selects what it holds and types `text`, one
/// key per frame as a person types.
fn type_into(h: &mut Harness, label: &str, text: &str, select_all: bool) {
    // The field is labelled by its label: the node with that name that is not the label itself.
    let field = h.get_all_by_label(label).find(|n| n.accesskit_node().role() != Role::Label).unwrap().rect();
    h.input_mut().events.push(Event::PointerMoved(field.center()));
    h.run_steps(1);
    h.input_mut().events.push(Event::PointerButton {
        pos: field.center(),
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    });
    h.input_mut().events.push(Event::PointerButton {
        pos: field.center(),
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(2);
    if select_all {
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        h.run_steps(1);
    }
    for c in text.chars() {
        h.input_mut().events.push(Event::Text(c.to_string()));
        h.run_steps(2);
    }
}

fn session(start: &str, cell: &str, range: &str) -> Session {
    let mut session = crate::support::blank_session();
    session.execute("cell.set", json!({"cell": cell, "input": start})).unwrap();
    session.execute("selection.set", json!({"range": range})).unwrap();
    session
}

#[test]
fn a_typed_step_value_fills_the_series() {
    let mut h = crate::support::harness(session("2025/4/1", "B7", "B7:E7"), 4);
    h.state_mut().open_dialog("series", json!({}));
    h.run_steps(3);
    click_label(&mut h, "Rows");
    click_label(&mut h, "Date");
    click_label(&mut h, "Month");
    type_into(&mut h, "Step value:", "3", true);
    h.key_press(Key::Tab);
    h.run_steps(2);
    let ok = h.get_by_label_contains("OK").rect().center();
    h.input_mut().events.push(Event::PointerMoved(ok));
    h.run_steps(1);
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    assert_eq!(value(&h, "B7"), Value::Number(45748.0));
    // 2025/7/1, 2025/10/1, 2026/1/1: three months apart.
    assert_eq!([value(&h, "C7"), value(&h, "D7"), value(&h, "E7")], [Value::Number(45839.0), Value::Number(45931.0), Value::Number(46023.0)]);
}

#[test]
fn a_typed_stop_value_fills_weekdays_up_to_it() {
    let mut h = crate::support::harness(session("2026/4/1", "A2", "A2"), 4);
    h.state_mut().open_dialog("series", json!({}));
    h.run_steps(3);
    click_label(&mut h, "Date");
    click_label(&mut h, "Weekday");
    type_into(&mut h, "Stop value:", "2026/4/30", false);
    let ok = h.get_by_label_contains("OK").rect().center();
    h.input_mut().events.push(Event::PointerMoved(ok));
    h.run_steps(1);
    h.get_by_label_contains("OK").click();
    h.run_steps(3);
    assert!(h.state().dialog.is_none());
    // April 2026 has 22 weekdays: A2 (Wed 4/1) to A23 (Thu 4/30), with nothing after.
    assert_eq!(value(&h, "A23"), Value::Number(46142.0));
    assert!(value(&h, "A24").is_empty());
}
