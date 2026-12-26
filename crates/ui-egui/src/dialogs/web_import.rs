//! Data ▸ From Web: the page's address, then the Navigator (its tables on the left, a preview of
//! the chosen one on the right) and Load.

use super::{Dialog, Json, SheetApp, json, vec2};

pub(super) fn params(d: &Dialog) -> Json {
    json!({"html": d.values.get("html"), "table": d.values.get("table"), "url": d.values.get("url")})
}

pub(super) fn from_web(app: &mut SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    let t = crate::theme::Tokens::get(ui.ctx());
    let arrived = d.picture_inbox.as_ref().and_then(|i| i.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop());
    if let Some((kind, bytes)) = arrived {
        d.picture_inbox = None;
        let text = String::from_utf8_lossy(&bytes).into_owned();
        if kind == "ok" {
            match app.session.run("data.webTables", json!({"html": text})) {
                Ok(tables) if tables.as_array().is_some_and(|x| !x.is_empty()) => {
                    d.result = Some(tables);
                    d.values.insert("html".into(), json!(text));
                    d.title = "Navigator".into();
                }
                Ok(_) => {
                    d.values.insert("error".into(), json!(lang.tr("The page has no tables.")));
                }
                Err(e) => {
                    d.values.insert("error".into(), json!(crate::clean_error(&e)));
                }
            }
        } else {
            d.values.insert("error".into(), json!(text));
        }
    }
    let accent = |label: &str| egui::Button::new(egui::RichText::new(format!("   {label}   ")).color(t.on_accent)).fill(t.accent);
    let Some(tables) = d.result.as_ref().and_then(Json::as_array).cloned() else {
        let label = ui.label(egui::RichText::new("URL").strong());
        let mut url = d.values.get("url").and_then(Json::as_str).unwrap_or_default().to_string();
        let edit = ui.add(egui::TextEdit::singleline(&mut url).desired_width(f32::INFINITY)).labelled_by(label.id);
        if !d.focus_initialized {
            edit.request_focus();
            d.focus_initialized = true;
        }
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        d.values.insert("url".into(), json!(url.clone()));
        let busy = d.picture_inbox.is_some();
        if busy {
            ui.label(lang.tr("Connecting…"));
        } else if let Some(e) = d.values.get("error").and_then(Json::as_str) {
            ui.colored_label(ui.visuals().error_fg_color, e);
        }
        ui.add_space(10.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button(format!(" {} ", lang.tr("Cancel"))).clicked() {
                *open = false;
            }
            let ok = ui.add_enabled(!busy && !url.trim().is_empty(), accent("OK")).clicked();
            if (ok || enter) && !busy && !url.trim().is_empty() {
                d.values.remove("error");
                if let Some(fetch) = &app.services.fetch_web {
                    let inbox = crate::Inbox::default();
                    fetch(url.trim(), inbox.clone());
                    d.picture_inbox = Some(inbox);
                } else {
                    // The ribbon hides the button, but Alt, A, F, W still opens the dialog.
                    d.values.insert("error".into(), json!(lang.tr("This app can't open web pages.")));
                }
            }
        });
        return;
    };
    let chosen = d.values.get("table").and_then(Json::as_u64).map(|i| i as usize);
    let mut pick = None;
    // The separator takes all the height it is given, so an unbounded row would push the buttons out of the window.
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 330.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
        ui.vertical(|ui| {
            ui.set_width(220.0);
            ui.set_min_height(320.0);
            ui.label(egui::RichText::new(d.values.get("url").and_then(Json::as_str).unwrap_or_default()).small());
            ui.add_space(4.0);
            for (i, table) in tables.iter().enumerate() {
                if ui.selectable_label(chosen == Some(i), table["name"].as_str().unwrap_or_default()).clicked() {
                    pick = Some(i);
                }
            }
        });
        ui.separator();
        ui.vertical(|ui| {
            let Some(table) = chosen.and_then(|i| tables.get(i)) else {
                ui.label(lang.tr("Select a table to preview it."));
                return;
            };
            ui.label(egui::RichText::new(table["name"].as_str().unwrap_or_default()).strong());
            ui.add_space(4.0);
            egui::ScrollArea::both().max_height(290.0).auto_shrink([false, false]).show(ui, |ui| {
                egui::Grid::new("web_import_preview").striped(true).spacing(vec2(18.0, 4.0)).show(ui, |ui| {
                    for (r, row) in table["rows"].as_array().into_iter().flatten().take(50).enumerate() {
                        for cell in row.as_array().into_iter().flatten() {
                            let text = egui::RichText::new(cell.as_str().unwrap_or_default());
                            ui.label(if r == 0 { text.strong() } else { text });
                        }
                        ui.end_row();
                    }
                });
            });
        });
    });
    if let Some(i) = pick {
        d.values.insert("table".into(), json!(i));
    }
    ui.add_space(8.0);
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 28.0), egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button(format!(" {} ", lang.tr("Cancel"))).clicked() {
            *open = false;
        }
        if ui.add_enabled(chosen.is_some(), accent(lang.tr("Load"))).clicked() {
            *confirm = true;
        }
    });
}
