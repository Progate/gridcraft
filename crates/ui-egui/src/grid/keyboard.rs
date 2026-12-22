use super::geo::Geo;
use super::menus::is_checkbox;
use super::{CellRef, Drag, Sheet, SheetApp, json};

/// Whether the grid (or a chart sheet in its place) takes this frame's keys: no editor, dialog,
/// menu or other field has them. It also gives the grid the focus and its arrows, Tab and Escape.
fn takes_keyboard(app: &SheetApp, ctx: &egui::Context, resp: &egui::Response) -> bool {
    // Focus left on an editor that no longer exists goes back to the grid.
    let stale = [
        egui::Id::unique("gridcraft.cell_editor"),
        egui::Id::unique("gridcraft.formula_bar"),
        crate::text_box::editor_id(),
        crate::chart_text::editor_id(),
    ];
    let editing = app.editor.is_some() || app.text_box_editor.is_some() || app.editing_chart_text();
    if !editing && ctx.memory(|m| m.focused()).is_some_and(|f| stale.contains(&f)) {
        resp.request_focus();
    }
    let other_focus = ctx.memory(|m| m.focused()).is_some_and(|f| f != resp.id && (editing || !stale.contains(&f)));
    // An open filter menu owns the keyboard even when a click inside it left focus on nothing (#1516).
    // So do the fill menu (its Esc closes it, not the copy) and the right-drag that opens it (an
    // arrow key would move the selection the menu fills from), and a macro's question.
    if editing
        || app.dialog.is_some()
        || app.grid.pivot_menu.is_some()
        || other_focus
        || app.message.is_some()
        || app.validation_alert.is_some()
        || app.grid.filter_menu.is_some()
        || app.grid.fill_menu.is_some()
        || matches!(app.grid.drag, Drag::Fill { menu: true, .. })
        || app.macros.question.is_some()
    {
        return false;
    }
    if ctx.memory(|m| m.focused()).is_none() {
        resp.request_focus();
    }
    // The grid owns arrows, Tab and Escape (egui would otherwise move focus between widgets).
    ctx.memory_mut(|m| {
        m.set_focus_lock_filter(resp.id, egui::EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true })
    });
    true
}

/// `first` and the text typed after it in the same frame. The editor only takes the keyboard from
/// the next frame on, so characters typed faster than the frames would otherwise be lost. A key
/// that edits or ends the entry (Backspace, an arrow, Enter…) stops it: text after that key is not
/// a plain continuation of what came before.
fn typed_run(first: String, rest: impl Iterator<Item = egui::Event>) -> String {
    use egui::Key;
    let mut typed = first;
    for ev in rest {
        match ev {
            egui::Event::Text(text) if text.chars().all(|c| !c.is_control()) => typed.push_str(&text),
            egui::Event::Text(_) | egui::Event::Ime(_) | egui::Event::Paste(_) | egui::Event::PointerButton { .. } => break,
            egui::Event::Key {
                key:
                    Key::Enter
                    | Key::Tab
                    | Key::Escape
                    | Key::Backspace
                    | Key::Delete
                    | Key::ArrowUp
                    | Key::ArrowDown
                    | Key::ArrowLeft
                    | Key::ArrowRight
                    | Key::Home
                    | Key::End
                    | Key::PageUp
                    | Key::PageDown,
                pressed: true,
                ..
            } => break,
            _ => {}
        }
    }
    typed
}

/// Keys on a chart sheet, which has no cells: typing over the selected title, F2, Delete and Esc
/// on it, Ctrl+Page Up/Down to the next sheet, and the file and undo shortcuts (Ctrl+S, Ctrl+Z…).
/// The cell keys (arrows, fill, formats) have nothing to act on there, as in Excel.
pub(super) fn chart_sheet_keyboard(app: &mut SheetApp, ctx: &egui::Context, resp: &egui::Response) {
    if !takes_keyboard(app, ctx, resp) {
        return;
    }
    let events = ctx.input(|i| i.events.clone());
    let shortcut_pressed =
        events.iter().any(|e| matches!(e, egui::Event::Key { pressed: true, modifiers: m, .. } if !m.alt && (m.ctrl || m.command)));
    let mut events = events.into_iter();
    while let Some(ev) = events.next() {
        match ev {
            egui::Event::Text(text) if !shortcut_pressed && !text.is_empty() && text.chars().all(|c| !c.is_control()) => {
                if let Some((id, el)) = app.selected_chart_element() {
                    app.begin_chart_text_edit(id, el, Some(typed_run(text, events)));
                    return;
                }
            }
            egui::Event::Key { key, pressed: true, modifiers: m, .. } => {
                use egui::Key;
                match key {
                    Key::Delete | Key::Backspace if delete_chart_element(app) => {}
                    Key::F2 if let Some((id, el)) = app.selected_chart_element() => {
                        app.begin_chart_text_edit(id, el, None);
                    }
                    Key::Escape => app.grid.chart_element = None,
                    Key::PageDown if m.command => app.run_or_alert("sheet.next", json!({})),
                    Key::PageUp if m.command => app.run_or_alert("sheet.previous", json!({})),
                    Key::S | Key::Z | Key::Y | Key::O | Key::N | Key::W | Key::P
                        if m.command && !crate::keymap::altgr_text(ctx, m, ctx.os() == egui::os::OperatingSystem::Mac) =>
                    {
                        crate::ribbon::shortcut(app, key, m)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Grid keyboard handling when no text field has focus.
#[allow(clippy::cognitive_complexity)] // Excel's grid keys in one place, one branch per key.
pub(super) fn keyboard(app: &mut SheetApp, ctx: &egui::Context, resp: &egui::Response, geo: &Geo, sh: &Sheet) {
    if !takes_keyboard(app, ctx, resp) {
        return;
    }
    let events = grid_events(app, ctx, sh);
    // A shortcut key that also types a character (Shift+Space sends Text(" ")) must not start an edit.
    let shortcut_pressed = events.iter().any(|e| {
        matches!(e, egui::Event::Key { pressed: true, modifiers: m, key, .. }
            if !m.alt && (m.ctrl || m.command || (m.shift && *key == egui::Key::Space)))
    });
    let page = ((geo.cells.height() / geo.z) / sh.default_row_height).floor().max(1.0) as i64;
    // Alt shortcuts type their character too on Windows and Linux (Alt+= sends Text("=")): once
    // a shortcut ran, that text must not start an edit over what it just did.
    let mut shortcut_ran = false;
    let mut events = events.into_iter();
    while let Some(ev) = events.next() {
        match ev {
            egui::Event::Copy => {
                app.copy_to_clipboard(ctx, "edit.copy");
            }
            egui::Event::Cut => {
                app.copy_to_clipboard(ctx, "edit.cut");
            }
            egui::Event::Paste(text) => app.paste_external(text),
            // A picture with no text on the clipboard (a screenshot, a browser image) is pasted as
            // a floating picture at the active cell, as Excel does.
            egui::Event::PasteImage(image) => app.paste_color_image(&image),
            // PRIMARY middle-click paste belongs to egui's TextEdit; the grid has no caret to
            // insert text at, so a middle click on a cell is deliberately not a paste.
            egui::Event::MiddleClickPaste { .. } => {}
            egui::Event::Text(_) if shortcut_pressed || shortcut_ran => {}
            // Typing with a chart title selected replaces its text, as in Excel.
            egui::Event::Text(text) if text.chars().all(|c| !c.is_control()) && !text.is_empty() && app.selected_chart_element().is_some() => {
                if let Some((id, el)) = app.selected_chart_element() {
                    app.begin_chart_text_edit(id, el, Some(typed_run(text, events)));
                }
                return;
            }
            egui::Event::Text(text) if text.chars().all(|c| !c.is_control()) && !text.is_empty() => {
                app.begin_edit(Some(typed_run(text, events)), false);
                if let Some(ed) = app.editor.as_mut() {
                    ed.caret = ed.text.chars().count();
                }
                return;
            }
            egui::Event::Key { key, physical_key, pressed: true, modifiers: m, .. } => {
                use egui::Key;
                if crate::keymap::dispatch(app, ctx, key, physical_key, m, geo, sh) {
                    shortcut_ran = true;
                    continue;
                }
                let cmd = m.command;
                let shift = m.shift;
                let mv = |app: &mut SheetApp, dr: i64, dc: i64| {
                    let from = app.session.active().map(|d| if shift { d.selection.moving_end() } else { d.selection.active });
                    let _ = app.session.run("selection.move", json!({"dr": dr, "dc": dc, "extend": shift, "jump": cmd}));
                    app.grid.ensure_visible = true;
                    app.grid.reveal_moving_end = shift;
                    app.grid.reveal_from = from;
                };
                match key {
                    Key::ArrowUp => mv(app, -1, 0),
                    Key::ArrowDown => mv(app, 1, 0),
                    // Arrows follow the screen: on a right-to-left sheet Left goes to the next column.
                    Key::ArrowLeft => mv(app, 0, if sh.right_to_left { 1 } else { -1 }),
                    Key::ArrowRight => mv(app, 0, if sh.right_to_left { -1 } else { 1 }),
                    Key::PageDown if !cmd => mv(app, page, 0),
                    Key::PageUp if !cmd => mv(app, -page, 0),
                    Key::PageDown => app.run_or_alert("sheet.next", json!({})),
                    Key::PageUp => app.run_or_alert("sheet.previous", json!({})),
                    Key::Home if cmd => {
                        let r = sh.freeze.map(|f| f.0).unwrap_or(0);
                        let c = sh.freeze.map(|f| f.1).unwrap_or(0);
                        let _ = app.session.run("selection.set", json!({"cell": CellRef::new(r, c).a1()}));
                        app.grid.ensure_visible = true;
                    }
                    Key::End if cmd => {
                        let end = sh.used_range().map(|u| u.end).unwrap_or_default();
                        let _ = app.session.run("selection.set", json!({"cell": end.a1()}));
                        app.grid.ensure_visible = true;
                    }
                    Key::Home => {
                        let a = app.session.active().map(|d| d.selection.active).unwrap_or_default();
                        let _ = app.session.run("selection.set", json!({"cell": CellRef::new(a.row, 0).a1()}));
                        app.grid.ensure_visible = true;
                    }
                    // Excel: Enter while a copied range is marked pastes it and ends copy mode.
                    Key::Enter if !m.alt && !m.ctrl && !shift && !cmd && app.session.clipboard.is_some() => {
                        app.run_or_alert("edit.paste", json!({}));
                        app.session.clipboard = None;
                        app.grid.ensure_visible = true;
                    }
                    Key::Enter => {
                        if m.alt || m.ctrl {
                            app.begin_edit(None, false);
                        } else {
                            app.move_after_enter(if shift { -1 } else { 1 }, 0);
                        }
                    }
                    // A selected title: Delete removes that title, not the chart (Excel), F2 edits it.
                    Key::Delete | Key::Backspace if delete_chart_element(app) => {}
                    Key::F2 if let Some((id, el)) = app.selected_chart_element() => {
                        app.begin_chart_text_edit(id, el, None);
                    }
                    Key::Escape if app.selected_chart_element().is_some() => app.grid.chart_element = None,
                    Key::Tab => app.move_after_enter(0, if shift { -1 } else { 1 }),
                    Key::F2 => app.begin_edit(None, false),
                    // With an object selected, Delete and Backspace delete it, not the cells.
                    Key::Delete if app.delete_selected_object() => {}
                    Key::Delete => app.run_or_alert("edit.clearContents", json!({})),
                    Key::Backspace if app.delete_selected_object() => {}
                    Key::Backspace => {
                        // Excel for Mac: Delete clears the cell and starts editing it.
                        app.run_or_alert("edit.clearContents", json!({}));
                        if app.session.active().is_some_and(|d| d.selection.is_single_cell()) {
                            app.begin_edit(Some(String::new()), false);
                        }
                    }
                    Key::Escape if app.selected_object.is_some() => app.selected_object = None,
                    Key::Escape => {
                        app.session.clipboard = None;
                        app.session.format_painter = None;
                    }
                    Key::Space if !cmd && !shift && is_checkbox(sh, app) => app.run_or_alert("cell.toggleCheckbox", json!({})),
                    Key::F8 if m.alt => {
                        app.open_dialog("macros", json!({}));
                    }
                    Key::F9 => app.run_or_alert("formulas.calculateNow", json!({})),
                    Key::F4 if !cmd => repeat_on_f4(app, m),
                    // Ctrl+Shift+letter (⌘⇧letter) runs the macro with that shortcut, unless GridCraft uses it.
                    _ if cmd && shift && !m.alt && crate::macro_ui::run_shortcut(app, key) => {}
                    _ if cmd && !crate::keymap::altgr_text(ctx, m, ctx.os() == egui::os::OperatingSystem::Mac) => {
                        crate::ribbon::shortcut(app, key, m)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Removes the selected chart title or axis title (Add Chart Element ▸ … ▸ None); false when no
/// title is selected.
fn delete_chart_element(app: &mut SheetApp) -> bool {
    let Some((id, el)) = app.selected_chart_element() else { return false };
    let params = match el {
        gridcraft_chart::ChartElement::Title => json!({"chart": id, "element": "title", "on": false}),
        gridcraft_chart::ChartElement::HorizontalAxisTitle => json!({"chart": id, "element": "axisTitle", "axis": "horizontal", "on": false}),
        gridcraft_chart::ChartElement::VerticalAxisTitle => json!({"chart": id, "element": "axisTitle", "axis": "vertical", "on": false}),
        gridcraft_chart::ChartElement::SecondaryVerticalAxisTitle => {
            json!({"chart": id, "element": "axisTitle", "axis": "secondaryVertical", "on": false})
        }
    };
    app.run_or_alert("chart.addElement", params);
    app.grid.chart_element = None;
    true
}

/// Excel: F4 outside a formula repeats the last action on the selection (in a formula, the cell
/// editor has it and cycles the reference's `$`).
fn repeat_on_f4(app: &mut SheetApp, m: egui::Modifiers) {
    if !m.alt && !m.shift && gridcraft_engine::cmd::edit::can_repeat(&app.session).is_ok() {
        app.run_or_alert("edit.repeat", json!({}));
        app.grid.ensure_visible = true;
    }
}

/// This frame's input events, without those the focused form control took.
fn grid_events(app: &mut SheetApp, ctx: &egui::Context, sh: &Sheet) -> Vec<egui::Event> {
    let events = ctx.input(|i| i.events.clone());
    events.into_iter().filter(|ev| !form_control_event(app, sh, ev)).collect()
}

/// Whether the focused form control takes `ev`: arrows, Page Up and Down, Home, End, Space and
/// Enter without Ctrl, Cmd or Alt, and the space a Space press types when it must not start a
/// cell edit: for a button, which Space presses, and on a checkbox cell, which the Space key
/// toggles (a slider or spin button doesn't take Space, so Space on a cell does what it does with
/// no control focused: it toggles a checkbox cell, or its space starts a cell edit like any other
/// character). A key press the control doesn't take goes to the grid, and a focused button gives
/// the keyboard back with it.
fn form_control_event(app: &mut SheetApp, sh: &Sheet, ev: &egui::Event) -> bool {
    match ev {
        egui::Event::Text(text) => {
            text == " "
                && app.selected_object.is_none()
                && app.grid.focused_control.is_some()
                && (crate::form_controls::focused_button(app, sh) || is_checkbox(sh, app))
        }
        egui::Event::Key { key, pressed: true, repeat, modifiers: m, .. } => {
            if !m.command && !m.ctrl && !m.alt && crate::form_controls::key(app, sh, *key, *repeat) {
                return true;
            }
            crate::form_controls::key_to_grid(app, sh);
            false
        }
        _ => false,
    }
}
