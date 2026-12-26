//! Data ▸ From Web: the host fetches the page, the Navigator lists its tables, Load adds a sheet.

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{Services, SheetApp};
use serde_json::json;

type Harness = egui_kittest::Harness<'static, SheetApp>;

const PAGE: &str = "<table><caption>Prices</caption><tr><th>Item</th><th>Price</th></tr><tr><td>Tea</td><td>120</td></tr></table>";

fn harness(services: Services) -> Harness {
    let mut s = Session::new();
    s.new_workbook();
    let mut app = crate::common::prepare(SheetApp::new(s, services));
    app.ui.ribbon_tab = "Data".into();
    crate::support::app_harness(app, 4)
}

/// A host that knows one page and refuses every other address.
fn one_page() -> Services {
    Services {
        fetch_web: Some(Box::new(|url, inbox| {
            let answer = if url == "http://shop.example/prices.html" { ("ok", PAGE) } else { ("error", "No such page.") };
            inbox.lock().unwrap().push((answer.0.into(), answer.1.as_bytes().to_vec()));
        })),
        ..Services::default()
    }
}

fn connect(h: &mut Harness, url: &str) {
    h.state_mut().open_dialog("fromWeb", json!({"url": url}));
    h.run_steps(3);
    h.get_by_label("   OK   ").click();
    h.run_steps(4);
}

#[test]
fn the_button_needs_a_host_that_can_fetch() {
    assert!(harness(Services::default()).query_by_label("From Web").is_none());
    let mut h = harness(one_page());
    h.get_by_label("From Web").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("fromWeb"));
}

#[test]
fn load_brings_the_chosen_table_in_as_a_new_sheet() {
    let mut h = harness(one_page());
    connect(&mut h, "http://shop.example/prices.html");
    h.get_by_label("Prices").click();
    h.run_steps(3);
    h.get_by_label("   Load   ").click();
    h.run_steps(4);
    assert!(h.state().dialog.is_none(), "{:?}", h.state().message);
    let sheet = &h.state().session.active().unwrap().wb.sheets;
    assert_eq!(sheet.len(), 2);
    let prices = sheet.iter().find(|s| s.name == "Prices").unwrap();
    assert_eq!(prices.value(gridcraft_engine::core::CellRef::parse("B2").unwrap()).display(), "120");
    assert_eq!(prices.tables.len(), 1, "the data arrives as a table");
}

#[test]
fn a_page_that_cannot_be_fetched_says_why_and_keeps_the_dialog() {
    let mut h = harness(one_page());
    connect(&mut h, "http://other.example/");
    h.get_by_label("No such page.");
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("fromWeb"));
    assert_eq!(h.state().session.active().unwrap().wb.sheets.len(), 1);
}

#[test]
fn a_host_that_cannot_fetch_says_so() {
    let mut h = harness(Services::default());
    connect(&mut h, "http://shop.example/prices.html");
    h.get_by_label("This app can't open web pages.");
}
