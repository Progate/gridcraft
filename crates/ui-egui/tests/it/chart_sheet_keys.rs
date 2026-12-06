//! A chart sheet takes Ctrl+S, and its chart's title is picked with a click and typed over, as on
//! a worksheet's chart.

use std::sync::{Arc, Mutex};

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Shape};
use serde_json::json;

type Harness = crate::common::Harness;

fn chart_sheet() -> Harness {
    let mut s = crate::support::blank_session();
    s.execute("range.setValues", json!({"range": "A1", "values": [["Month", "Sales"], ["Jan", 3], ["Feb", 5]]})).unwrap();
    s.execute("selection.set", json!({"range": "A1:B3"})).unwrap();
    let id = s.execute("insert.chart", json!({"type": "column", "at": "D3"})).unwrap()["chart"].as_u64().unwrap();
    s.execute("chart.set", json!({"chart": id, "title": "Old Title"})).unwrap();
    s.execute("chart.move", json!({"chart": id, "newSheet": "Chart1"})).unwrap();
    let mut h = crate::support::harness(s, 6);
    assert!(h.state().session.active().unwrap().wb.active().unwrap().chart_sheet);
    h.run_steps(3);
    h
}

fn text_at(h: &Harness, text: &str) -> Pos2 {
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.job.text == text => Some(t.visual_bounding_rect().center()),
            _ => None,
        })
        .next_back()
        .unwrap_or_else(|| panic!("{text} is drawn"))
}

fn click(h: &mut Harness, at: Pos2) {
    for pressed in [true, false] {
        h.input_mut().events.push(Event::PointerMoved(at));
        h.input_mut().events.push(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
        h.step();
    }
    h.run_steps(2);
}

fn key(h: &mut Harness, key: Key, modifiers: Modifiers) {
    h.input_mut().events.push(Event::ModifiersChanged(modifiers));
    h.input_mut().events.push(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
    h.input_mut().events.push(Event::Key { key, physical_key: None, pressed: false, repeat: false, modifiers });
    h.step();
    h.input_mut().events.push(Event::ModifiersChanged(Modifiers::NONE));
    h.run_steps(2);
}

fn title(h: &Harness) -> Option<String> {
    h.state().session.active().unwrap().wb.active().unwrap().charts.first().and_then(|c| c.title.clone())
}

#[test]
fn ctrl_s_on_a_chart_sheet_saves_the_workbook() {
    let mut h = chart_sheet();
    let downloaded = Arc::new(Mutex::new(Vec::new()));
    let sink = downloaded.clone();
    h.state_mut().services.download = Some(Box::new(move |_, bytes| *sink.lock().unwrap() = bytes.to_vec()));
    key(&mut h, Key::S, Modifiers::COMMAND);
    let bytes = downloaded.lock().unwrap().clone();
    assert!(!bytes.is_empty(), "Ctrl+S saved the workbook");
    let (saved, _) = gridcraft_engine::io::open_bytes("saved.xlsx", &bytes).unwrap();
    assert!(saved.sheets.iter().any(|s| s.chart_sheet && !s.charts.is_empty()));
}

#[test]
fn clicking_a_chart_sheet_title_and_typing_replaces_it() {
    let mut h = chart_sheet();
    let at = text_at(&h, "Old Title");
    click(&mut h, at);
    assert_eq!(h.state().selected_chart_element().map(|(_, e)| e), Some(gridcraft_chart::ChartElement::Title));
    for c in ["N", "e", "w"] {
        h.input_mut().events.push(Event::Text(c.into()));
        h.run_steps(2);
    }
    key(&mut h, Key::Enter, Modifiers::NONE);
    assert_eq!(title(&h).as_deref(), Some("New"));
}
