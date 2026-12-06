#[cfg(test)]
use super::show::build_params;
use super::show::{form_fields, ok_cancel};
use super::{Dialog, Field, Json, SheetApp, json, vec2};

/// Data › Get Data › From Clipboard…, and the cell menu's Paste Data… with the cell `at`: the
/// separator to split the clipboard text at, starting on the one the text seems to use. The text
/// read now is the text OK imports, whatever the clipboard holds by then. With no text to import
/// that is said now, not after OK.
pub(super) fn from_clipboard_form(app: &mut SheetApp, at: Option<&str>) -> Option<Dialog> {
    use Field::{Choice, Note, Ref, Text};
    let text = match app.clipboard_text_to_import() {
        Ok(text) => text,
        Err(e) => {
            app.alert(e);
            return None;
        }
    };
    let separator = match gridcraft_engine::io::guess_separator(&text) {
        '\t' => "tab",
        ';' => "semicolon",
        _ => "comma",
    };
    // From Paste Data… the columns go in at the cell; from Get Data, into a new sheet. As a
    // reference box the cell means the sheet the dialog opened on, whichever is shown by OK.
    let mut fields = Vec::new();
    if at.is_some() {
        fields.push(Note("The columns replace what is there.".into()));
        fields.push(Ref { key: "at", label: "Paste at:" });
    }
    fields.extend([
        Choice {
            key: "separator",
            label: "Separator",
            // Keyed as Text to Columns keys it: the separator, not the Comma cell style.
            options: vec![("comma", "Text to Columns|Comma"), ("semicolon", "Semicolon"), ("tab", "Tab"), ("space", "Space"), ("other", "Other")],
        },
        Text { key: "other", label: "Other separator:" },
    ]);
    let title = if at.is_some() { "Paste Data" } else { "Import from Clipboard" };
    Some(Dialog::form("fromClipboard", title, "data.fromTextCsv", fields, json!({"separator": separator, "other": "", "at": at, "text": text})))
}

/// Initial values of the Data Validation form: the rule stored on the active cell, so OK without
/// edits keeps it; a plain list rule when the cell has none.
pub(super) fn validation_defaults(app: &SheetApp) -> Json {
    let mut v = json!({
        "type": "list",
        "operator": "between",
        "ignoreBlank": true,
        "dropdown": true,
        "showInputMessage": true,
        "showErrorMessage": true,
        "errorStyle": "stop"
    });
    let Some(doc) = app.session.active() else { return v };
    let Some(dv) = doc.wb.active().and_then(|s| s.validations.iter().find(|d| d.ranges.iter().any(|r| r.contains(doc.selection.active)))) else {
        return v;
    };
    // The enums serialize as their variant names; the command takes them in camelCase.
    let camel = |x: Json| {
        let name = x.as_str().unwrap_or_default();
        let mut chars = name.chars();
        chars.next().map(|c| c.to_lowercase().chain(chars).collect::<String>()).unwrap_or_default()
    };
    v["type"] = json!(camel(json!(dv.kind)));
    v["operator"] = json!(camel(json!(dv.op)));
    v["errorStyle"] = json!(camel(json!(dv.error_style)));
    let shown = |f: &str| bound_text(dv.kind, f, app.ui.language, doc.wb.date_system);
    v["formula1"] = json!(shown(&dv.f1));
    if let Some(f2) = &dv.f2 {
        v["formula2"] = json!(shown(f2));
    }
    v["ignoreBlank"] = json!(dv.allow_blank);
    v["dropdown"] = json!(dv.in_cell_dropdown);
    v["showInputMessage"] = json!(dv.show_input);
    v["showErrorMessage"] = json!(dv.show_error);
    v["inputTitle"] = json!(dv.input_title);
    v["inputMessage"] = json!(dv.input_message);
    v["errorTitle"] = json!(dv.error_title);
    v["errorMessage"] = json!(dv.error_message);
    v
}

/// A Date or Time rule's bound as the Data Validation dialog shows it: the serial number a file
/// stores (`46113`, `0.375`) as the date or time Excel shows (`2026/4/1` in Japanese, `4/1/2026`
/// otherwise; `9:00`), which OK reads back to the same serial. A formula is shown as one (`=TODAY()`),
/// a quoted list source as its items; other rules show the stored text.
fn bound_text(
    kind: gridcraft_engine::model::ValidationKind,
    f: &str,
    lang: crate::i18n::Language,
    sys: gridcraft_engine::core::DateSystem,
) -> String {
    use gridcraft_engine::model::ValidationKind;
    let date = kind == ValidationKind::Date;
    if kind == ValidationKind::List || kind == ValidationKind::Custom {
        // A literal list shows as typed (`a,b`), a source formula with its `=` (`=INDIRECT($D2)`):
        // shown bare, OK took `INDIRECT($D2)` for a one-item literal list.
        return match f.strip_prefix('"').and_then(|x| x.strip_suffix('"')) {
            Some(body) if kind == ValidationKind::List => body.replace("\"\"", "\""),
            _ if f.is_empty() || f.starts_with('=') => f.to_string(),
            _ => format!("={f}"),
        };
    }
    if !date && kind != ValidationKind::Time {
        return f.to_string();
    }
    let Ok(n) = f.trim().parse::<f64>() else {
        return if f.is_empty() { String::new() } else { format!("={f}") };
    };
    let day = if lang == crate::i18n::Language::Ja { "yyyy/m/d" } else { "m/d/yyyy" };
    let seconds = ((n * 86_400.0).round() as i64) % 60 != 0;
    let time = if seconds { "h:mm:ss" } else { "h:mm" };
    let code = match (date, n.fract() != 0.0, n >= 1.0) {
        (true, false, _) => day.to_string(),
        (true, true, _) | (false, _, true) => format!("{day} {time}"),
        (false, _, false) => time.to_string(),
    };
    gridcraft_engine::numfmt::text_function(&gridcraft_engine::core::Value::Number(n), &code, sys).unwrap_or_else(|_| f.to_string())
}

/// The range Remove Duplicates starts with. A block selection is used as given; with only the
/// cursor placed, the table's data rows or the current region, as the command picks when it gets
/// no range (a single-cell range would remove nothing).
pub(super) fn remove_duplicates_range(app: &SheetApp, sel: &str) -> String {
    let Some(d) = app.session.active() else { return sel.to_string() };
    let Some(sh) = d.wb.active() else { return sel.to_string() };
    if !d.selection.current().is_single() {
        return sel.to_string();
    }
    let range = match sh.table_at(d.selection.active) {
        Some(t) => t.data_range().map(|dr| gridcraft_engine::core::RangeRef::new(t.range.start, dr.end)).unwrap_or(t.range),
        None => gridcraft_engine::selection::current_region(sh, d.selection.active),
    };
    range.a1()
}

/// The columns Remove Duplicates lists for `range` on `sheet` (by name, else the active sheet):
/// (column letter, label). With "My data has headers" ticked a column is named by its header
/// text, as in Excel; otherwise, or when the header is blank, it is `Column A` (列 A).
pub(super) fn remove_duplicates_columns(app: &SheetApp, range: &str, header: bool) -> Vec<(String, String)> {
    use gridcraft_engine::core::{CellRef, RangeRef, col_to_letters, split_sheet};
    let lang = app.ui.language;
    let (sheet_name, a1) = split_sheet(range.trim());
    let Some(r) = RangeRef::parse(a1) else { return vec![] };
    let doc = app.session.active();
    let sheet = doc.and_then(|d| match &sheet_name {
        Some(name) => d.wb.sheet_index(name).and_then(|i| d.wb.sheet(i)),
        None => d.wb.active(),
    });
    // At most one column per sheet column: a whole-row range must not build 16,384 rows of check boxes forever.
    (r.start.col..=r.end.col.min(r.start.col.saturating_add(1023)))
        .map(|c| {
            let letter = col_to_letters(c);
            let text = match (header, doc, sheet) {
                (true, Some(d), Some(sh)) => gridcraft_engine::display::cell_text(&d.wb, sh, CellRef::new(r.start.row, c)),
                _ => String::new(),
            };
            let label = if text.trim().is_empty() { lang.tr("Column {col}").replace("{col}", &letter) } else { text };
            (letter, label)
        })
        .collect()
}

/// Remove Duplicates as Excel draws it: Select All / Unselect All, "My data has headers", and a
/// check box per column of the range. Unticked columns are kept in `unchecked` (letters), so every
/// column of a range typed later starts ticked.
pub(super) fn remove_duplicates_form(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = app.ui.language;
    d.fields = vec![Field::Text { key: "range", label: "Range:" }];
    form_fields(app, ui, d);
    let range = d.values.get("range").and_then(Json::as_str).unwrap_or("").to_string();
    let mut header = d.values.get("header").and_then(Json::as_bool).unwrap_or(true);
    let columns = remove_duplicates_columns(app, &range, header);
    let mut unchecked: Vec<String> = d
        .values
        .get("unchecked")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .unwrap_or_default();
    ui.label(lang.tr("To delete duplicate values, select one or more columns that contain duplicates."));
    ui.horizontal(|ui| {
        if ui.button(lang.tr("Select All")).clicked() {
            unchecked.clear();
        }
        if ui.button(lang.tr("Unselect All")).clicked() {
            unchecked = columns.iter().map(|(letter, _)| letter.clone()).collect();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.checkbox(&mut header, lang.tr("My data has headers"));
        });
    });
    ui.label(egui::RichText::new(lang.tr("Columns")).strong());
    egui::ScrollArea::vertical().max_height(180.0).show(ui, |ui| {
        for (letter, label) in &columns {
            let mut on = !unchecked.contains(letter);
            if ui.checkbox(&mut on, label.as_str()).changed() {
                if on {
                    unchecked.retain(|x| x != letter);
                } else {
                    unchecked.push(letter.clone());
                }
            }
        }
    });
    d.values.insert("header".into(), json!(header));
    d.values.insert("unchecked".into(), json!(unchecked));
    let none = !columns.is_empty() && columns.iter().all(|(letter, _)| unchecked.contains(letter));
    let mut ok = false;
    ok_cancel(ui, &mut ok, open);
    // With no column ticked there is nothing to compare: OK does nothing, as Excel greys it out.
    *confirm |= ok && !none;
}

/// Excel's message after Remove Duplicates, from the command's `{removed, remaining}`.
pub(super) fn remove_duplicates_message(lang: crate::i18n::Language, r: &Json) -> String {
    let removed = r.get("removed").and_then(Json::as_u64).unwrap_or(0);
    let remaining = r.get("remaining").and_then(Json::as_u64).unwrap_or(0);
    if removed == 0 {
        return lang.tr("No duplicate values found.").to_string();
    }
    lang.tr("{removed} duplicate values found and removed; {remaining} unique values remain.")
        .replace("{removed}", &removed.to_string())
        .replace("{remaining}", &remaining.to_string())
}

/// Whether Remove Duplicates opens with "My data has headers" ticked: a table's own header row
/// setting inside a table, else ticked.
pub(super) fn remove_duplicates_header(app: &SheetApp) -> bool {
    app.session.active().and_then(|d| d.wb.active().and_then(|sh| sh.table_at(d.selection.active)).map(|t| t.header_row)).unwrap_or(true)
}

pub(super) fn abs(r: &gridcraft_engine::core::RangeRef) -> String {
    let a = |c: gridcraft_engine::core::CellRef| format!("${}${}", gridcraft_engine::core::col_to_letters(c.col), c.row + 1);
    if r.is_single() { a(r.start) } else { format!("{}:{}", a(r.start), a(r.end)) }
}

/// The Data Validation dialog's tabs, in Excel's order: the English name `open_dialog`'s `tab` and
/// `ui.dialog.set` use, and the label drawn.
pub(super) const DV_TABS: [(&str, &str); 3] =
    [("Settings", "Data Validation|Settings"), ("Input Message", "Data Validation|Input Message"), ("Error Alert", "Data Validation|Error Alert")];

/// Every field of the Data Validation dialog, tab by tab (Settings, Input Message, Error Alert).
/// The criterion controls in Excel's Settings tab depend on both Allow and Data.
/// `formula1` is the sole source for a list or custom rule; `formula2` is a
/// second bound only for Between and Not between.
pub(super) fn data_validation_fields(kind: &str, operator: &str) -> Vec<Field> {
    DV_TABS.iter().flat_map(|(tab, _)| data_validation_tab_fields(tab, kind, operator)).collect()
}

/// The fields of one tab of the Data Validation dialog.
pub(super) fn data_validation_tab_fields(tab: &str, kind: &str, operator: &str) -> Vec<Field> {
    use Field::*;
    match tab {
        "Settings" => settings_fields(kind, operator),
        "Input Message" => vec![
            Check { key: "showInputMessage", label: "Show input message when cell is selected" },
            Note("When cell is selected, show this input message:".into()),
            Text { key: "inputTitle", label: "Data Validation|Title:" },
            Text { key: "inputMessage", label: "Data Validation|Input message:" },
        ],
        "Error Alert" => vec![
            Check { key: "showErrorMessage", label: "Show error alert after invalid data is entered" },
            Note("When user enters invalid data, show this error alert:".into()),
            Choice {
                key: "errorStyle",
                label: "Data Validation|Style:",
                options: vec![
                    ("stop", "Data Validation|Stop"),
                    ("warning", "Data Validation|Warning"),
                    ("information", "Data Validation|Information"),
                ],
            },
            Text { key: "errorTitle", label: "Data Validation|Title:" },
            Text { key: "errorMessage", label: "Data Validation|Error message:" },
        ],
        _ => vec![],
    }
}

fn settings_fields(kind: &str, operator: &str) -> Vec<Field> {
    use Field::*;
    let mut fields = vec![Choice {
        key: "type",
        label: "Allow",
        options: vec![
            ("any", "Any value"),
            ("whole", "Whole number"),
            ("decimal", "Decimal"),
            ("list", "List"),
            ("date", "Date"),
            ("time", "Time"),
            ("textLength", "Text length"),
            ("custom", "Custom"),
        ],
    }];
    let two_bounds = matches!(operator, "between" | "notBetween");
    match kind {
        "list" => {
            fields.push(Text { key: "formula1", label: "Source:" });
            fields.push(Check { key: "ignoreBlank", label: "Ignore blank" });
            fields.push(Check { key: "dropdown", label: "Data Validation|In-cell dropdown" });
        }
        "custom" => {
            fields.push(Text { key: "formula1", label: "Formula:" });
            fields.push(Check { key: "ignoreBlank", label: "Ignore blank" });
        }
        "whole" | "decimal" | "date" | "time" | "textLength" => {
            fields.push(Choice {
                key: "operator",
                label: "Data",
                options: vec![
                    ("between", "between"),
                    ("notBetween", "not between"),
                    ("equal", "equal to"),
                    ("notEqual", "not equal to"),
                    ("greater", "greater than"),
                    ("less", "less than"),
                    ("greaterOrEqual", "greater than or equal to"),
                    ("lessOrEqual", "less than or equal to"),
                ],
            });
            let lower = matches!(operator, "greater" | "greaterOrEqual");
            let (first, second) = match kind {
                "date" => (
                    if two_bounds || lower {
                        "Start date:"
                    } else if matches!(operator, "less" | "lessOrEqual") {
                        "End date:"
                    } else {
                        "Date:"
                    },
                    "End date:",
                ),
                "time" => (
                    if two_bounds || lower {
                        "Start time:"
                    } else if matches!(operator, "less" | "lessOrEqual") {
                        "End time:"
                    } else {
                        "Time:"
                    },
                    "End time:",
                ),
                _ => (
                    if two_bounds || lower {
                        "Minimum:"
                    } else if matches!(operator, "less" | "lessOrEqual") {
                        "Maximum:"
                    } else {
                        "Value:"
                    },
                    "Maximum:",
                ),
            };
            fields.push(Text { key: "formula1", label: first });
            if two_bounds {
                fields.push(Text { key: "formula2", label: second });
            }
            fields.push(Check { key: "ignoreBlank", label: "Ignore blank" });
        }
        _ => {}
    }
    fields
}

/// Opens Data Validation on `tab` (Settings when it names none of Settings, Input Message, Error
/// Alert), on the active cell's rule.
pub(super) fn data_validation_open(app: &SheetApp, tab: Option<&str>) -> Dialog {
    let mut d =
        Dialog::form("dataValidation", "Data Validation", "data.validation", data_validation_fields("any", "between"), validation_defaults(app));
    d.tab = DV_TABS.iter().map(|(t, _)| *t).find(|t| Some(*t) == tab).unwrap_or("Settings").to_string();
    d
}

/// The cells that share the active cell's rule, as `A1:A5,C1:C5`: what Excel's "Apply these
/// changes to all other cells with the same settings" extends the change to. None when the active
/// cell has no rule.
fn same_rule_ranges(app: &SheetApp) -> Option<String> {
    let doc = app.session.active()?;
    let dv = doc.wb.active()?.validations.iter().find(|d| d.ranges.iter().any(|r| r.contains(doc.selection.active)))?;
    Some(dv.ranges.iter().map(|r| r.a1()).collect::<Vec<_>>().join(","))
}

/// The values "Clear All" leaves: Excel's empty rule (Any value, no messages, the boxes on), which
/// OK turns into removing the rule.
fn cleared_values() -> Json {
    json!({
        "type": "any",
        "operator": "between",
        "ignoreBlank": true,
        "dropdown": true,
        "showInputMessage": true,
        "showErrorMessage": true,
        "errorStyle": "stop",
        "inputTitle": "", "inputMessage": "", "errorTitle": "", "errorMessage": ""
    })
}

/// Excel's three-tab Data Validation dialog: the tab strip, the shown tab's fields (on Settings
/// also "Apply these changes to all other cells with the same settings" when the active cell has a
/// rule), then Clear All at the left and OK and Cancel at the right.
pub(super) fn data_validation_form(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    let lang = crate::i18n::current(ui.ctx());
    if !DV_TABS.iter().any(|(t, _)| *t == d.tab) {
        d.tab = "Settings".into();
    }
    ui.horizontal(|ui| {
        for (tab, label) in DV_TABS {
            if ui.selectable_label(d.tab == tab, lang.tr(label)).clicked() {
                d.tab = tab.to_string();
            }
        }
    });
    ui.separator();
    let kind = d.values.get("type").and_then(Json::as_str).unwrap_or("any").to_string();
    let operator = d.values.get("operator").and_then(Json::as_str).unwrap_or("between").to_string();
    if d.tab == "Settings" {
        ui.label(egui::RichText::new(lang.tr("Validation criteria")).strong());
    }
    d.fields = data_validation_tab_fields(&d.tab, &kind, &operator);
    form_fields(app, ui, d);
    if d.tab == "Settings" {
        let same = same_rule_ranges(app);
        let mut on = d.values.get("applyToAll").and_then(Json::as_bool).unwrap_or(false);
        ui.add_space(4.0);
        if ui
            .add_enabled(same.is_some(), egui::Checkbox::new(&mut on, lang.tr("Apply these changes to all other cells with the same settings")))
            .changed()
        {
            d.values.insert("applyToAll".into(), json!(on));
            match same.filter(|_| on) {
                Some(ranges) => {
                    d.values.insert("sameRanges".into(), json!(ranges));
                }
                None => {
                    d.values.remove("sameRanges");
                }
            }
        }
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui.button(lang.tr("Clear All")).clicked() {
            let keep: Vec<(String, Json)> =
                ["applyToAll", "sameRanges", "range"].iter().filter_map(|k| d.values.get(*k).map(|v| (k.to_string(), v.clone()))).collect();
            d.values = cleared_values().as_object().cloned().unwrap_or_default();
            d.values.extend(keep);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let t = crate::theme::Tokens::get(ui.ctx());
            let ok = ui.add(egui::Button::new(egui::RichText::new(format!("   {}   ", lang.tr("OK"))).color(t.on_accent)).fill(t.accent));
            if ok.clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                *confirm = true;
            }
            if ui.button(format!(" {} ", lang.tr("Cancel"))).clicked() {
                *open = false;
            }
        });
    });
}

/// Reshapes the Data Validation form into `data.validation` params: only what the chosen Allow and
/// Data use; the cells sharing the rule when "Apply these changes…" is ticked; and an empty rule
/// (Any value without messages, what Clear All leaves) as removing the rule, as Excel does.
pub(super) fn data_validation_params(d: &Dialog, v: &mut Json) {
    let kind = d.values.get("type").and_then(Json::as_str).unwrap_or("any");
    let operator = d.values.get("operator").and_then(Json::as_str).unwrap_or("between");
    let Some(m) = v.as_object_mut() else { return };
    if !matches!(operator, "between" | "notBetween") || matches!(kind, "any" | "list" | "custom") {
        m.remove("formula2");
    }
    if matches!(kind, "any" | "list" | "custom") {
        m.remove("operator");
    }
    if kind == "any" {
        m.remove("formula1");
    }
    if kind != "list" {
        m.remove("dropdown");
    }
    m.remove("applyToAll");
    if let Some(ranges) = m.remove("sameRanges").filter(|_| d.values.get("applyToAll").and_then(Json::as_bool) == Some(true)) {
        m.insert("range".into(), ranges);
    }
    let blank = |k: &str| m.get(k).and_then(Json::as_str).is_none_or(|t| t.is_empty());
    if kind == "any" && ["inputTitle", "inputMessage", "errorTitle", "errorMessage"].iter().all(|k| blank(k)) {
        let range = m.remove("range");
        m.clear();
        if let Some(range) = range {
            m.insert("range".into(), range);
        }
        m.insert("clear".into(), json!(true));
    }
}

pub(super) fn advanced_filter_form(app: &SheetApp, ui: &mut egui::Ui, d: &mut Dialog, confirm: &mut bool, open: &mut bool) {
    use Field::*;
    let copy = d.values.get("action").and_then(Json::as_str) == Some("copy");
    d.fields = vec![
        Choice {
            key: "action",
            label: "Action",
            options: vec![("inPlace", "Show matching rows in place"), ("copy", "Copy matching rows elsewhere")],
        },
        Text { key: "range", label: "List range:" },
        Text { key: "criteria", label: "Criteria range (optional):" },
    ];
    if copy {
        d.fields.push(Text { key: "copyTo", label: "Copy to:" });
    }
    d.fields.push(Check { key: "unique", label: "Unique rows only" });
    form_fields(app, ui, d);
    // Constrain the button row: the shared right-to-left layout otherwise
    // consumes the window's remaining height instead of fitting the buttons.
    ui.allocate_ui(vec2(ui.available_width(), ui.spacing().interact_size.y + 8.0), |ui| ok_cancel(ui, confirm, open));
}

// Custom Sort lives in its own module; `show` reaches it from here.
pub(super) use super::sort_dialog::sort;

#[cfg(test)]
mod data_validation_tests {
    use super::*;

    #[test]
    fn list_uses_one_source_and_does_not_submit_a_second_list() {
        let fields = data_validation_fields("list", "between");
        assert!(fields.iter().any(|f| matches!(f, Field::Text { key: "formula1", label: "Source:" })));
        assert!(!fields.iter().any(|f| matches!(f, Field::Text { key: "formula2", .. } | Field::Choice { key: "operator", .. })));

        let dialog = Dialog::form(
            "dataValidation",
            "Data Validation",
            "data.validation",
            fields,
            json!({"type": "list", "operator": "between", "formula1": "ABC,DEF", "formula2": "GHI,JKL", "dropdown": true}),
        );
        let params = build_params(&dialog);
        assert_eq!(params["formula1"], "ABC,DEF");
        assert!(params.get("formula2").is_none());
        assert!(params.get("operator").is_none());
    }

    #[test]
    fn only_between_operators_show_and_submit_two_bounds() {
        let two = data_validation_fields("whole", "between");
        assert!(two.iter().any(|f| matches!(f, Field::Text { key: "formula2", label: "Maximum:" })));
        let one = data_validation_fields("date", "lessOrEqual");
        assert!(one.iter().any(|f| matches!(f, Field::Text { key: "formula1", label: "End date:" })));
        assert!(!one.iter().any(|f| matches!(f, Field::Text { key: "formula2", .. })));

        let dialog = Dialog::form(
            "dataValidation",
            "Data Validation",
            "data.validation",
            one,
            json!({"type": "date", "operator": "lessOrEqual", "formula1": "2026-10-12", "formula2": "2030-01-01"}),
        );
        let params = build_params(&dialog);
        assert_eq!(params["operator"], "lessOrEqual");
        assert_eq!(params["formula1"], "2026-10-12");
        assert!(params.get("formula2").is_none());
    }

    #[test]
    fn message_tabs_follow_excel_order_with_titles_and_show_flags() {
        let keys: Vec<&str> = data_validation_fields("whole", "greater")
            .iter()
            .filter_map(|f| match f {
                Field::Text { key, .. } | Field::Check { key, .. } | Field::Choice { key, .. } => Some(*key),
                _ => None,
            })
            .skip_while(|k| *k != "showInputMessage")
            .collect();
        assert_eq!(keys, ["showInputMessage", "inputTitle", "inputMessage", "showErrorMessage", "errorStyle", "errorTitle", "errorMessage"]);
    }

    #[test]
    fn titles_and_show_flags_are_prefilled_from_the_rule_and_submitted() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let rule = json!({"range": "A1", "type": "whole", "operator": "greater", "formula1": "0", "inputTitle": "Quantity", "inputMessage": "Whole units",
            "errorTitle": "Not a quantity", "errorMessage": "Type a whole number", "showInputMessage": false});
        session.execute("data.validation", rule).unwrap();
        let app = SheetApp::new(session, Default::default());
        let v = validation_defaults(&app);
        assert_eq!(v["inputTitle"], "Quantity");
        assert_eq!(v["errorTitle"], "Not a quantity");
        assert_eq!(v["showInputMessage"], false);
        assert_eq!(v["showErrorMessage"], true);
        let dialog = Dialog::form("dataValidation", "Data Validation", "data.validation", data_validation_fields("whole", "greater"), v);
        let params = build_params(&dialog);
        for key in ["inputTitle", "inputMessage", "errorTitle", "errorMessage", "showInputMessage", "showErrorMessage"] {
            assert_eq!(params[key], dialog.values[key], "{key}");
        }
    }

    #[test]
    fn three_tabs_in_excel_order_open_on_settings_or_the_named_tab() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        let app = SheetApp::new(session, Default::default());
        assert_eq!(DV_TABS.map(|(t, _)| t), ["Settings", "Input Message", "Error Alert"]);
        assert_eq!(data_validation_open(&app, None).tab, "Settings");
        assert_eq!(data_validation_open(&app, Some("Error Alert")).tab, "Error Alert");
        let keys = |tab| -> Vec<&str> {
            data_validation_tab_fields(tab, "list", "between")
                .iter()
                .filter_map(|f| match f {
                    Field::Text { key, .. } | Field::Check { key, .. } | Field::Choice { key, .. } => Some(*key),
                    _ => None,
                })
                .collect()
        };
        assert_eq!(keys("Settings"), ["type", "formula1", "ignoreBlank", "dropdown"]);
        assert_eq!(keys("Input Message"), ["showInputMessage", "inputTitle", "inputMessage"]);
        assert_eq!(keys("Error Alert"), ["showErrorMessage", "errorStyle", "errorTitle", "errorMessage"]);
    }

    #[test]
    fn excel_wording_in_japanese() {
        let ja = crate::i18n::Language::Ja;
        let label = |tab, key: &str| {
            data_validation_tab_fields(tab, "list", "between")
                .into_iter()
                .find_map(|f| match f {
                    Field::Text { key: k, label } | Field::Check { key: k, label } if k == key => Some(label),
                    _ => None,
                })
                .unwrap()
        };
        assert_eq!(DV_TABS.map(|(_, l)| ja.tr(l)), ["設定", "入力時メッセージ", "エラー メッセージ"]);
        assert_eq!(ja.tr(label("Settings", "dropdown")), "ドロップダウン リストから選択する");
        assert_eq!(ja.tr(label("Input Message", "inputTitle")), "タイトル:");
        assert_eq!(ja.tr(label("Input Message", "inputMessage")), "入力時メッセージ:");
        let Some(Field::Choice { label, options, .. }) = data_validation_tab_fields("Error Alert", "any", "between").into_iter().nth(2) else {
            panic!()
        };
        assert_eq!(ja.tr(label), "スタイル:");
        assert_eq!(options.iter().map(|(_, t)| ja.tr(t)).collect::<Vec<_>>(), ["停止", "注意", "情報"]);
        assert_eq!(crate::i18n::Language::En.tr(options[1].1), "Warning");
    }

    #[test]
    fn clear_all_then_ok_removes_the_rule() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session
            .execute("data.validation", json!({"range": "A1:A3", "type": "whole", "operator": "greater", "formula1": "0", "inputTitle": "Qty"}))
            .unwrap();
        session.execute("selection.set", json!({"range": "A1:A3"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        let mut d = data_validation_open(&app, None);
        d.values = cleared_values().as_object().cloned().unwrap();
        let params = build_params(&d);
        assert_eq!(params, json!({"clear": true}));
        app.run("data.validation", params).unwrap();
        assert!(app.session.active().unwrap().wb.active().unwrap().validations.is_empty());
    }

    #[test]
    fn apply_to_all_cells_with_the_same_settings_sends_every_range_of_the_rule() {
        let mut session = gridcraft_engine::Session::default();
        session.new_workbook();
        session.execute("data.validation", json!({"range": "A1:A3,C1:C3", "type": "whole", "operator": "greater", "formula1": "0"})).unwrap();
        session.execute("selection.set", json!({"range": "A1"})).unwrap();
        let mut app = SheetApp::new(session, Default::default());
        assert_eq!(same_rule_ranges(&app).as_deref(), Some("A1:A3,C1:C3"));
        let mut d = data_validation_open(&app, None);
        d.values.insert("formula1".into(), json!("10"));
        d.values.insert("applyToAll".into(), json!(true));
        d.values.insert("sameRanges".into(), json!("A1:A3,C1:C3"));
        let params = build_params(&d);
        assert_eq!(params["range"], "A1:A3,C1:C3");
        assert!(params.get("applyToAll").is_none() && params.get("sameRanges").is_none());
        app.run("data.validation", params).unwrap();
        let rules = app.session.active().unwrap().wb.active().unwrap().validations.clone();
        assert_eq!(rules.len(), 1);
        assert_eq!((rules[0].f1.as_str(), rules[0].ranges.len()), ("10", 2));
    }
}
