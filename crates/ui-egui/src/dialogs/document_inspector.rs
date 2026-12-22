//! File ▸ Info ▸ Check for Issues ▸ Inspect Document, as Excel's Document Inspector: choose what
//! to look for, Inspect, then Remove All per kind and Reinspect.

use super::{Dialog, Json, SheetApp, json};

const LABELS: [(&str, &str); 5] = [
    ("comments", "Comments and Notes"),
    ("properties", "Document Properties and Personal Information"),
    ("headersFooters", "Headers and Footers"),
    ("hiddenLines", "Hidden Rows and Columns"),
    ("hiddenSheets", "Hidden Worksheets"),
];

fn inspect(app: &mut SheetApp, d: &mut Dialog) {
    match app.session.run("file.inspectDocument", json!({})) {
        Ok(r) => d.result = Some(r),
        Err(e) => app.message = Some((d.title.clone(), crate::clean_error(&e))),
    }
    for (k, _) in LABELS {
        d.values.remove(&format!("removed.{k}"));
    }
}

pub(super) fn document_inspector(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let t = crate::theme::Tokens::get(ui.ctx());
    let results = d.result.clone();
    ui.label(lang.tr(if results.is_none() {
        "To check the document for the selected content, click Inspect."
    } else {
        "Review the inspection results."
    }));
    ui.add_space(8.0);
    egui::Frame::new().stroke(egui::Stroke::new(1.0, t.input_border)).inner_margin(10.0).show(ui, |ui| {
        ui.set_min_width(500.0);
        for (i, (kind, label)) in LABELS.into_iter().enumerate() {
            let on = d.values.get(kind).and_then(Json::as_bool).unwrap_or(true);
            let Some(found) = &results else {
                let mut v = on;
                if ui.checkbox(&mut v, lang.tr(label)).changed() {
                    d.values.insert(kind.into(), json!(v));
                }
                ui.add_space(4.0);
                continue;
            };
            if !on {
                continue;
            }
            let count = found[i]["count"].as_u64().unwrap_or(0);
            let removed = d.values.contains_key(&format!("removed.{kind}"));
            ui.horizontal(|ui| {
                // Painted, not text: a font without a check mark would stop the app at its missing glyph.
                let (mark, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                if count > 0 {
                    ui.painter().text(mark.center(), egui::Align2::CENTER_CENTER, "!", crate::theme::ui_bold(18.0), ui.visuals().error_fg_color);
                } else {
                    crate::icons::paint(ui.painter(), mark, crate::icons::Icon::Check, t.accent);
                }
                ui.vertical(|ui| {
                    ui.set_width(330.0);
                    ui.label(egui::RichText::new(lang.tr(label)).strong());
                    ui.label(if removed {
                        lang.tr("Removed.").to_string()
                    } else if count > 0 {
                        format!("{} {count}", lang.tr("Items found:"))
                    } else {
                        lang.tr("No items were found.").to_string()
                    });
                });
                if count > 0 && ui.button(lang.tr("Remove All")).clicked() {
                    match app.session.run("file.inspectRemove", json!({"kind": kind})) {
                        Ok(_) => {
                            app.after_engine();
                            if let Ok(r) = app.session.run("file.inspectDocument", json!({})) {
                                d.result = Some(r);
                            }
                            d.values.insert(format!("removed.{kind}"), json!(true));
                        }
                        Err(e) => app.message = Some((lang.tr("Document Inspector").into(), crate::clean_error(&e))),
                    }
                }
            });
            ui.separator();
        }
    });
    if results.is_some() {
        ui.add_space(4.0);
        ui.label(egui::RichText::new(lang.tr("Note: some changes cannot be undone.")).small());
    }
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(format!(" {} ", lang.tr("Close"))).clicked() {
            *open = false;
        }
        let label = lang.tr(if results.is_none() { "Inspect" } else { "Reinspect" });
        if ui.add(egui::Button::new(egui::RichText::new(format!("   {label}   ")).color(t.on_accent)).fill(t.accent)).clicked() {
            inspect(app, d);
        }
    });
}
