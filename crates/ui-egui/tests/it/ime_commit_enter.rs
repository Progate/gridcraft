//! Text confirmed by an input method and the Enter pressed right after it can reach the app in
//! the same frame (a browser host hands them over together): the text goes into the cell being
//! typed in, and Enter then moves down, as in Excel.

use egui::{Event, ImeEvent, Key, Modifiers};
use gridcraft_engine::core::{CellRef, Value};
use serde_json::json;

type Harness = crate::common::Harness;

fn value(h: &Harness, cell: &str) -> Value {
    h.state().session.active().unwrap().wb.active().unwrap().value(CellRef::parse(cell).unwrap())
}

fn active(h: &Harness) -> String {
    h.state().session.active().unwrap().selection.active.a1()
}

fn enter() -> [Event; 2] {
    [true, false].map(|pressed| Event::Key { key: Key::Enter, physical_key: Some(Key::Enter), pressed, repeat: false, modifiers: Modifiers::NONE })
}

fn harness() -> Harness {
    let mut s = crate::support::blank_session();
    s.execute("selection.set", json!({"cell": "A1"})).unwrap();
    crate::support::harness(s, 4)
}

#[test]
fn typed_text_and_enter_in_one_frame_fill_the_cell_and_move_down() {
    let mut h = harness();
    h.input_mut().events.push(Event::Text("日本".into()));
    h.input_mut().events.extend(enter());
    h.run_steps(3);
    assert_eq!(value(&h, "A1"), Value::text("日本"));
    assert_eq!(active(&h), "A2");
    assert!(h.state().editor.is_none());
}

#[test]
fn an_ime_commit_and_enter_in_one_frame_while_editing_fill_the_cell_and_move_down() {
    let mut h = harness();
    // The first key starts the edit as plain text; the input method then composes in the editor.
    h.input_mut().events.push(Event::Text("n".into()));
    h.run_steps(3);
    assert!(h.state().editor.is_some());
    for preedit in ["にほ", "にほん"] {
        h.input_mut().events.push(Event::Ime(ImeEvent::Preedit { text: preedit.into(), active_range_chars: None }));
        h.run_steps(2);
    }
    h.input_mut().events.push(Event::Ime(ImeEvent::Commit("日本".into())));
    h.input_mut().events.extend(enter());
    h.run_steps(3);
    assert_eq!(value(&h, "A1"), Value::text("n日本"));
    assert_eq!(active(&h), "A2");
    assert!(h.state().editor.is_none());
}
