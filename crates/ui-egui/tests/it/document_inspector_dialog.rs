//! File ▸ Info ▸ Check for Issues ▸ Inspect Document: inspect, then remove what one kind found.

use egui_kittest::kittest::Queryable as _;
use gridcraft_engine::Session;
use gridcraft_ui_egui::{SheetApp, backstage::Page};
use serde_json::json;

fn harness() -> egui_kittest::Harness<'static, SheetApp> {
    let mut s = Session::new();
    s.new_workbook();
    s.execute("home.insertSheet", json!({})).unwrap();
    s.execute("sheet.rename", json!({"name": "Hidden"})).unwrap();
    s.execute("sheet.hide", json!({"sheet": "Hidden"})).unwrap();
    crate::support::app_harness(crate::common::app(s), 4)
}

fn sheet_names(h: &egui_kittest::Harness<'static, SheetApp>) -> Vec<String> {
    h.state().session.active().unwrap().wb.sheets.iter().map(|s| s.name.clone()).collect()
}

#[test]
fn the_info_page_opens_it() {
    let mut h = harness();
    h.state_mut().open_backstage(Page::Info);
    h.run_steps(3);
    h.get_by_label_contains("Check for Issues").click();
    h.run_steps(3);
    h.get_by_label("Inspect Document").click();
    h.run_steps(3);
    assert_eq!(h.state().dialog.as_ref().map(|d| d.name()), Some("documentInspector"));
}

#[test]
fn remove_all_deletes_the_hidden_sheet_and_leaves_the_rest() {
    let mut h = harness();
    h.state_mut().open_dialog("documentInspector", json!({}));
    h.run_steps(3);
    // Only hidden worksheets are looked for.
    for label in ["Comments and Notes", "Document Properties and Personal Information", "Headers and Footers", "Hidden Rows and Columns"] {
        h.get_by_role_and_label(egui::accesskit::Role::CheckBox, label).click();
        h.run_steps(2);
    }
    h.get_by_label("   Inspect   ").click();
    h.run_steps(3);
    assert_eq!(sheet_names(&h), ["Sheet1", "Hidden"], "inspecting changes nothing");
    h.get_by_label("Items found: 1");
    h.get_by_label("Remove All").click();
    h.run_steps(3);
    assert_eq!(sheet_names(&h), ["Sheet1"], "{:?}", h.state().message);
    h.get_by_label("Removed.");
    h.get_by_label("   Reinspect   ").click();
    h.run_steps(3);
    h.get_by_label("No items were found.");
}
