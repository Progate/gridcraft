//! Insert tab: tables, charts, sparklines, pictures, shapes, hyperlinks, comments and notes,
//! conditional formatting (Home › Styles) and symbols.

use gridcraft_core::{CellRef, MAX_COLS, MAX_ROWS, RangeRef};
use gridcraft_formula::adjust::{Axis, Edit};
use gridcraft_model::{
    Anchor, Cell, CellPicture, Chart, ChartKind, Color, Comment, Formula, Hyperlink, Image, LegendPos, ObjKind, ObjRef, Series, Shape, ShapeKind,
    Sheet, Sparkline, SparklineKind, Style, Table, TableColumn, TotalsFn, Underline, Workbook,
};
use serde_json::{Value as Json, json};

use super::cond_format::{add_cf, clear_cf, manage_cf};
use super::sheet::{rewrite, shift_cell_features};
use super::{
    CommandSpec, EngineError, PROTECTED, Result, Session, anchor_mode_name, anchor_mode_param, bad, bool_param, cell_param, cell_param_on, cmd, edit,
    f64_param, has_doc, locked_cell_error, ok, split_sheet, str_param, target_range, target_ranges, target_sheet, u32_param,
};
use crate::selection::current_region;
mod chart;
mod cond_format;
mod links;
mod objects;
mod table;

pub(super) use chart::update_data_table;
pub(crate) use chart::{apply_combo, make_combo, series_block, series_from_areas};
pub use chart::{
    build_chart, chart_kind, combo_series_kind, is_chartex_kind, recommend_charts, scatter_x_from_first, series_from_range, series_in_rows,
    shown_chart_title,
};
use chart::{chart_delete, chart_set, chart_switch, insert_chart};
use cond_format::insert_icon;
use links::{comment, delete_comment, insert_link, open_link, reply_comment, resolve_comment, show_note};
use objects::{alt_text, delete_object, insert_picture, insert_shape, insert_sparkline, move_object, set_anchor_mode, shape_set_text, sparkline_set};
use table::{format_as_table, insert_table, table_convert, table_flag, table_rename, table_style, table_total_fn};
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "insert.table",
            "Table",
            ["Insert", "Tables"],
            Some("Cmd+T"),
            "{range?, header?: true, style?: \"TableStyleMedium2\", name?, prompt?: bool (opens Create Table with the current region and the guessed header box, and makes nothing)}",
            has_doc,
            insert_table
        ),
        cmd!(
            "home.formatAsTable",
            "Format as Table",
            ["Home", "Styles"],
            None,
            "{range?, style: \"TableStyleMedium2\", header?} (inside a table: restyles it)",
            has_doc,
            format_as_table
        ),
        cmd!(
            "table.totalRow",
            "Total Row",
            ["Table", "Table Style Options"],
            None,
            "{table?, on?: bool, label?: \"Total\" (the first column's label; Excel's Japanese UI writes 集計)}",
            has_doc,
            |s, p| table_flag(s, p, "totals")
        ),
        cmd!("table.bandedRows", "Banded Rows", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s,
            p,
            "bandedRows"
        )),
        cmd!("table.bandedColumns", "Banded Columns", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s,
            p,
            "bandedCols"
        )),
        cmd!("table.headerRow", "Header Row", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(s, p, "header")),
        cmd!("table.firstColumn", "First Column", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(
            s, p, "firstCol"
        )),
        cmd!("table.lastColumn", "Last Column", ["Table", "Table Style Options"], None, "{table?, on?}", has_doc, |s, p| table_flag(s, p, "lastCol")),
        cmd!("table.style", "Table Styles", ["Table", "Table Styles"], None, "{table?, style}", has_doc, table_style),
        cmd!("table.rename", "Table Name", ["Table", "Properties"], None, "{table?, name}", has_doc, table_rename),
        cmd!(
            "table.convertToRange",
            "Convert to Range",
            ["Table", "Tools"],
            None,
            "{table?, prompt?: bool (asks first, in the Convert to Range question, and converts nothing)}: the table becomes a normal range keeping its look; structured references to it in formulas, names and charts become A1 references (`=SUM(T[Sales])` → `=SUM($C$2:$C$9)`, sheet-qualified from another sheet; `[@Sales]` → `C2`)",
            has_doc,
            table_convert
        ),
        cmd!(
            "table.totalFunction",
            "Totals Function",
            [],
            None,
            "{table?, column: \"Sales\", function: sum|average|count|countNums|max|min|stdDev|var|none}",
            has_doc,
            table_total_fn
        ),
        cmd!(
            "insert.chart",
            "Insert Chart",
            ["Insert", "Charts"],
            None,
            "{range?, type?: column|bar|line|pie|doughnut|area|scatter|bubble|radar|combo|histogram|pareto|waterfall|funnel|treemap|sunburst|boxWhisker|stock, subtype?: clustered|stacked|stacked100|markers|stacked100Markers, combo?: [{type?: column|line|area, subtype?, secondary?: bool} per series] (as chart.set), title?, at?: \"H2\", width?, height?}",
            has_doc,
            insert_chart
        ),
        cmd!(
            "insert.recommendedCharts",
            "Recommended Charts",
            ["Insert", "Charts"],
            None,
            "{range?, type?, subtype?} (no type: the first of insert.chartRecommendations; the ribbon button opens the dialog)",
            has_doc,
            |s, p| insert_chart(s, &if p.get("type").is_some() { p.clone() } else { with(p, "type", json!("auto")) })
        ),
        cmd!(
            query "insert.chartRecommendations",
            "Chart Recommendations",
            [],
            None,
            "{range?} → [{type, subtype, label}] chart types that suit the data's shape, best first",
            has_doc,
            |s, p| Ok(Json::Array(recommend_charts(s, p)?.into_iter().map(|(t, sub, label)| json!({"type": t, "subtype": sub, "label": label})).collect()))
        ),
        cmd!(
            "chart.set",
            "Chart Properties",
            ["Chart Design"],
            None,
            "{chart?: id, type?, subtype?, combo?: [{type?: column|line|area, subtype?, secondary?: bool} per series, in order] (Combo ▸ Custom Combination: per-series chart type and Secondary Axis; makes the chart a combo), title?: text (literal; \"\" removes the title), autoTitle?: true (Excel's automatic title: the series name for one series, else Chart Title), legend?: none|bottom|top|left|right, dataLabels?, gridlines?, dataTable?: bool, dataTableKeys?: bool, dataTableHorizontalBorder?: bool, dataTableVerticalBorder?: bool, dataTableOutline?: bool (data tables: column/bar/line/area and compatible combo charts), quartiles?: exclusive|inclusive, style?: n (Chart Styles gallery: Style n, 1 to 14 for a column chart; saved as Excel's chart style id), titlePosition?: above|overlay (Chart Title ▸ Above Chart / Centered Overlay), holeSize?, firstSliceAngle?, xTitle?, yTitle?, y2Title? (secondary vertical axis), bins?: auto, binWidth?, binCount?, overflow?: number|null, underflow?: number|null (histogram: Format Axis ▸ Bins), at?, width?, height?, dx?, dy?}",
            has_doc,
            chart_set
        ),
        cmd!("chart.switchRowColumn", "Switch Row/Column", ["Chart Design", "Data"], None, "{chart?}", has_doc, chart_switch),
        cmd!("chart.delete", "Delete Chart", [], None, "{chart?}", has_doc, chart_delete),
        cmd!(
            "insert.sparkline",
            "Sparklines",
            ["Insert", "Sparklines"],
            None,
            "{range: \"B2:M2\" (or \"B4:M7\" with a location range), location: \"N2\" | \"N4:N7\" (one sparkline per cell, one group), type?: line|column|winLoss, markers?}",
            has_doc,
            insert_sparkline
        ),
        cmd!(
            "sparkline.set",
            "Sparkline",
            ["Sparkline"],
            None,
            "{range?: \"O2\" | \"O2:O6\" (default: the selection; every sparkline group with a sparkline there changes), type?: line|column|winLoss, markers?: bool, high?: bool (High Point), low?: bool (Low Point)}",
            has_doc,
            sparkline_set
        ),
        cmd!(
            "insert.picture",
            "Picture",
            ["Insert", "Illustrations"],
            None,
            "{path? | base64?: \"...\", mime?, at?: \"B2\", width?, height?, alt?, mode?: moveOnly|moveAndSize|absolute, placement?: cell|overCells}",
            has_doc,
            insert_picture
        ),
        cmd!(
            "insert.shape",
            "Shapes",
            ["Insert", "Illustrations"],
            None,
            "{kind: rectangle|roundedRectangle|ellipse|triangle|line|arrow|textBox, at?, width?, height?, text?, fill?, line?}",
            has_doc,
            insert_shape
        ),
        cmd!(
            "insert.icons",
            "Icons",
            ["Insert", "Illustrations"],
            None,
            "{name: chart|table|sum|filter|lock|comment|picture|book|folder|search|calc|check|… , at?, size?: 48, color?: hex}",
            has_doc,
            insert_icon
        ),
        cmd!("insert.textBox", "Text Box", ["Insert", "Text"], None, "{at?, width?, height?, text?}", has_doc, |s, p| insert_shape(
            s,
            &with(p, "kind", json!("textBox"))
        )),
        cmd!("shape.setText", "Edit Text Box", [], None, "{id: textBox id, text: string}", has_doc, shape_set_text),
        cmd!("object.delete", "Delete Object", [], None, "{kind: chart|image|shape|slicer|equation|control, id}", has_doc, delete_object),
        cmd!(
            "object.move",
            "Move Object",
            [],
            None,
            "{kind: chart|image|shape|slicer|equation|control, id, at?: \"C3\", dx?, dy?, width?, height? (each at most 10,000 points, or the object's current size when a file made it larger), rotation?: degrees clockwise (shapes, not ink)}",
            has_doc,
            move_object
        ),
        cmd!(
            "object.setAnchorMode",
            "Object Properties",
            [],
            None,
            "{kind: chart|image|shape|slicer|equation|control, id, mode: moveAndSize|moveOnly|absolute}",
            has_doc,
            set_anchor_mode
        ),
        cmd!(
            "object.altText",
            "Alt Text",
            ["Format", "Accessibility"],
            None,
            "{kind: chart|image, id, title?, description?, decorative?: bool} → {title, description, decorative} (only the given fields change; none: reads them)",
            has_doc,
            alt_text
        ),
        cmd!(
            "insert.link",
            "Link",
            ["Insert", "Links"],
            Some("Cmd+K"),
            "{cell?, target: \"https://…\" | \"Book.xlsx\" | \"Sheet2!A1\" | \"mailto:…\", text?, tooltip?, remove?: bool}",
            has_doc,
            insert_link
        ),
        cmd!(
            "link.open",
            "Open Hyperlink",
            [],
            None,
            "{url?: \"https://…\" | \"mailto:…\" | \"Sheet2!A1\", cell?} (default: the cell's link); a reference selects; a web or e-mail address is an error unless the host allows it: the user opens those by clicking the link and confirming; any scheme but http, https and mailto is always an error",
            has_doc,
            open_link
        ),
        cmd!("review.newNote", "New Note", ["Review", "Notes"], Some("Shift+F2"), "{cell?, text, author?}", has_doc, |s, p| comment(s, p, false)),
        cmd!(
            "review.newComment",
            "New Comment",
            ["Review", "Comments"],
            Some("Cmd+Shift+F2"),
            "{cell?, text, author?} (on a cell that has a comment thread, adds a reply to it, as Excel does; `edit: true` instead rewrites the thread's first comment, Excel's Edit comment)",
            has_doc,
            |s, p| comment(s, p, true)
        ),
        cmd!("review.replyComment", "Reply", [], None, "{cell?, text, author?}", has_doc, reply_comment),
        cmd!("review.resolveComment", "Resolve Thread", [], None, "{cell?, resolved?: true}", has_doc, resolve_comment),
        cmd!("review.deleteComment", "Delete Comment", ["Review", "Comments"], None, "{cell?}", has_doc, delete_comment),
        cmd!("review.showNote", "Show/Hide Note", ["Review", "Notes"], None, "{cell?}", has_doc, show_note),
        cmd!(
            "insert.symbol",
            "Symbol",
            ["Insert", "Symbols"],
            None,
            "{char: \"€\"} (inserted at the end of the active cell's text)",
            has_doc,
            insert_symbol
        ),
        cmd!(
            "home.conditionalFormat",
            "Conditional Formatting",
            ["Home", "Styles"],
            None,
            "{range?, sheet?, rule: {type: cellIs|expression|containsText|notContainsText|beginsWith|endsWith|blanks|noBlanks|errors|noErrors|duplicate|unique|top10|aboveAverage|timePeriod|colorScale|dataBar|iconSet, operator?: greaterThan|lessThan|between|notBetween|equal|notEqual|greaterThanOrEqual|lessThanOrEqual, value?, value2?, formula?, text?, rank?, bottom?, percent?, below?, equal?, stdDev?: 1|2|3, period?: today|yesterday|tomorrow|last7Days|lastWeek|thisWeek|nextWeek|lastMonth|thisMonth|nextMonth, stops?: [{type: min|num|percent|percentile|formula|max, value?, color}] (2 or 3), colors?: [..], min?/max?: {type, value}, color?, gradient?, showValue?, set?, thresholds?: [{type, value}] (one per icon after the first, lowest first), reverse?, stopIfTrue?, style?: {font?: {bold?, italic?, underline?, strike?, color?}, fill?: \"#FFC7CE\" | {pattern?, fg?, bg?}, borders?, num_fmt?} (colours \"#RRGGBB\") | preset?: lightRedFillDarkRedText|yellowFillDarkYellowText|greenFillDarkGreenText|lightRedFill|redText|redBorder}; a text `value` is matched as text, or kept when already a quoted literal}",
            has_doc,
            add_cf
        ),
        cmd!("home.clearRules", "Clear Rules", ["Home", "Styles", "Conditional Formatting"], None, "{range?|sheet: true}", has_doc, clear_cf),
        cmd!(
            "home.manageRules",
            "Manage Rules…",
            ["Home", "Styles", "Conditional Formatting"],
            None,
            "{sheet?} lists the rules in priority order; edits: {set: [{appliesTo, rule, stopIfTrue?}]} replaces them all, or {index, rule?, appliesTo?, stopIfTrue?}, {duplicate: index}, {delete: index}, {moveUp: index}, {moveDown: index}",
            has_doc,
            manage_cf
        ),
    ]
}

fn with(p: &Json, k: &str, v: Json) -> Json {
    let mut m = p.as_object().cloned().unwrap_or_default();
    m.insert(k.into(), v);
    Json::Object(m)
}

fn block(s: &Session, p: &Json) -> Result<RangeRef> {
    if p.get("range").is_some() {
        return target_range(s, p);
    }
    let d = s.doc()?;
    let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
    let sel = d.selection.current();
    if !sel.is_single() {
        return Ok(sel);
    }
    Ok(current_region(sh, d.selection.active))
}
/// Largest offset (points) `object.move` accepts from the anchor cell.
const MAX_OBJECT_OFFSET: f64 = 100_000.0;

/// Largest width or height (points) `object.move` and `chart.set` give an object that is not
/// already larger: see [`size_cap`].
const MAX_OBJECT_SIZE: f64 = 10_000.0;

/// The most a command may make a dimension that is `current` now: [`MAX_OBJECT_SIZE`], or the
/// current size when a file made the object larger (the XLSX reader accepts anchors far past the
/// limit). Such an object keeps its size when it is moved and shrinks by what a resize asks, but
/// it never grows further, so hostile input is still capped. Never NaN: `f64::max` drops one.
fn size_cap(current: f32) -> f64 {
    MAX_OBJECT_SIZE.max(f64::from(current))
}

fn insert_symbol(s: &mut Session, p: &Json) -> Result<Json> {
    let ch = str_param(p, "char").unwrap_or("").to_string();
    let d = s.doc()?;
    let at = d.selection.active;
    let cur = d.wb.active().and_then(|sh| sh.cell(at)).map(|c| c.input_text()).unwrap_or_default();
    s.execute("cell.set", json!({"cell": at.a1(), "input": format!("{cur}{ch}")}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chart_from_whole_columns_uses_the_rows_in_use() {
        // #3114: selecting two whole columns of data refused the chart as "range too large".
        let mut s = Session::new();
        s.new_workbook();
        let values: Vec<Vec<String>> = (1..=5).map(|i| vec![i.to_string(), (i * 10).to_string()]).collect();
        s.execute("range.setValues", json!({"range": "A1:B5", "values": values})).unwrap();
        s.execute("selection.set", json!({"range": "A:B"})).unwrap();
        s.execute("insert.chart", json!({"type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$A$1:$A$5", "Sheet1!$B$1:$B$5"]);
        // A block that really is too large still is.
        s.execute("cell.set", json!({"cell": "B600000", "input": "1"})).unwrap();
        assert!(s.execute("insert.chart", json!({"range": "A:B", "type": "line"})).is_err());
        // A bounded block keeps its extent, even where it runs past the data.
        s.execute("insert.chart", json!({"range": "A1:A20", "type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$A$1:$A$20"]);
        // A bounded block entirely below the data keeps its extent.
        s.execute("insert.chart", json!({"range": "C700000:C700010", "type": "line"})).unwrap();
        let d = s.doc().unwrap();
        let chart = d.wb.active().unwrap().charts.last().unwrap();
        let values: Vec<&str> = chart.series.iter().map(|x| x.values.as_str()).collect();
        assert_eq!(values, ["Sheet1!$C$700000:$C$700010"]);
    }

    #[test]
    fn chart_data_table_commands_undo_and_follow_live_values() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Quarter", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        s.execute("chart.addElement", json!({"element": "dataTable", "dataTableKeys": false})).unwrap();
        let get = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].clone();
        let table = get(&s).data_table.unwrap();
        assert!(!table.show_keys && table.horizontal_border && table.vertical_border && table.outline);
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(get(&s).data_table, None);
        s.execute("edit.redo", json!({})).unwrap();
        assert_eq!(get(&s).data_table, Some(table));
        s.execute("chart.set", json!({"dataTableKeys": true, "dataTableHorizontalBorder": false})).unwrap();
        assert!(get(&s).data_table.as_ref().unwrap().show_keys);
        assert!(!get(&s).data_table.as_ref().unwrap().horizontal_border);
        s.execute("cell.set", json!({"cell": "B2", "input": "=12*3"})).unwrap();
        let d = s.active().unwrap();
        assert_eq!(gridcraft_chart::resolve(&d.wb, 0, &get(&s)).series[0].values[0], Some(36.0));
        s.execute("chart.addElement", json!({"element": "dataTable", "on": false})).unwrap();
        assert_eq!(get(&s).data_table, None);
        // Old JSON documents have no table field.
        let mut json = serde_json::to_value(get(&s)).unwrap();
        json.as_object_mut().unwrap().remove("data_table");
        assert_eq!(serde_json::from_value::<Chart>(json).unwrap().data_table, None);
    }

    #[test]
    fn data_labels_take_the_positions_the_chart_type_offers() {
        use gridcraft_model::LabelPos;
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "column"})).unwrap();
        let get = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].clone();
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "outsideEnd"})).unwrap();
        assert!(get(&s).data_labels);
        assert_eq!(get(&s).label_position(), Some(LabelPos::OutsideEnd));
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "insideBase"})).unwrap();
        assert_eq!(get(&s).label_position(), Some(LabelPos::InsideBase));
        // Left is a line chart's, Best Fit a pie's.
        assert!(s.execute("chart.addElement", json!({"element": "dataLabels", "position": "left"})).is_err());
        assert!(s.execute("chart.addElement", json!({"element": "dataLabels", "position": "bestFit"})).is_err());
        assert!(s.execute("chart.addElement", json!({"element": "dataLabels", "position": "middle"})).is_err());
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "callout"})).unwrap();
        let c = get(&s);
        assert!(c.label_callout() && c.label_parts.category_name && c.label_parts.value);
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "none"})).unwrap();
        assert!(!get(&s).data_labels);
        // On a stacked column Outside End isn't offered; after a change of type a kept one falls back.
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "outsideEnd"})).unwrap();
        s.execute("chart.set", json!({"type": "column", "subtype": "stacked"})).unwrap();
        assert_eq!(get(&s).label_position(), None);
        assert!(s.execute("chart.addElement", json!({"element": "dataLabels", "position": "outsideEnd"})).is_err());
        s.execute("chart.set", json!({"type": "line"})).unwrap();
        s.execute("chart.addElement", json!({"element": "dataLabels", "position": "right"})).unwrap();
        assert_eq!(get(&s).label_position(), Some(LabelPos::Right));
        s.execute("edit.undo", json!({})).unwrap();
        assert_ne!(get(&s).label_position(), Some(LabelPos::Right));
    }

    #[test]
    fn chart_type_change_drops_series_kinds_it_does_not_draw() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "A", "B"], ["Q1", 10, 1], ["Q2", 20, 2]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:C3", "type": "combo"})).unwrap();
        let chart = |s: &Session| s.active().unwrap().wb.active().unwrap().charts[0].clone();
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        let active = wb.active_sheet();
        if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
            c.series[0].kind = Some(ChartKind::Area);
            c.series[1].kind = Some(ChartKind::LineMarkers);
        }
        // A new type applies to every series: neither the area nor the markers stay.
        s.execute("chart.set", json!({"type": "line"})).unwrap();
        let c = chart(&s);
        assert_eq!(c.series.iter().map(|x| x.kind).collect::<Vec<_>>(), vec![None, None]);
        assert_eq!((c.series_kind(0), c.series_kind(1)), (ChartKind::Line, ChartKind::Line));
        // Setting the type a chart already has keeps a series' own markers (a file's).
        let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
        if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
            c.series[1].kind = Some(ChartKind::LineMarkers);
        }
        s.execute("chart.set", json!({"type": "line", "subtype": ""})).unwrap();
        assert_eq!(chart(&s).series_kinds(), vec![ChartKind::Line, ChartKind::LineMarkers]);
        // Trendlines go by the kind each series is drawn as.
        s.execute("chart.set", json!({"type": "pie"})).unwrap();
        assert!(s.execute("chart.addElement", json!({"element": "trendline"})).is_err());
        s.execute("edit.undo", json!({})).unwrap();
        assert_eq!(chart(&s).series[1].kind, Some(ChartKind::LineMarkers));
    }

    /// Adding a trendline to every series of a combo chart works out the series' kinds in one
    /// pass, however many series it holds (a stored chart isn't held to the renderer's limit):
    /// eight times the series is about eight times the work, not sixty-four.
    #[test]
    fn trendlines_for_every_series_are_checked_in_linear_time() {
        let visits = |n: usize| {
            let mut s = Session::new();
            s.new_workbook();
            s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "A"], ["Q1", 10], ["Q2", 20]]})).unwrap();
            s.execute("insert.chart", json!({"range": "A1:B3", "type": "combo"})).unwrap();
            // Line series, then as many column series: asked one at a time, each column series
            // looks back past every line series for the first column series of its group.
            let wb = std::sync::Arc::make_mut(&mut s.active_mut().unwrap().wb);
            let active = wb.active_sheet();
            if let Some(c) = wb.sheet_mut(active).unwrap().charts.get_mut(0) {
                let one = c.series[0].clone();
                c.series = (0..2 * n)
                    .map(|i| {
                        let mut se = one.clone();
                        se.kind = Some(if i < n { ChartKind::Line } else { ChartKind::ColumnClustered });
                        se
                    })
                    .collect();
            }
            gridcraft_model::features::work::take_series_visits();
            s.execute("chart.addElement", json!({"element": "trendline"})).unwrap();
            let visits = gridcraft_model::features::work::take_series_visits();
            let c = s.active().unwrap().wb.active().unwrap().charts[0].clone();
            assert!(c.series.iter().all(|se| se.trendlines.len() == 1));
            visits
        };
        let (small, large) = (visits(200), visits(1_600));
        assert!(small >= 400, "every series' kind is worked out: {small}");
        assert!(large < 16 * small, "eight times the series took {large} visits against {small}");
    }

    #[test]
    fn chart_data_table_refuses_unsupported_types_without_changing_history() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Q", "Sales"], ["Q1", 10], ["Q2", 20]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:B3", "type": "pie"})).unwrap();
        let before = s.active().unwrap().wb.clone();
        let history = s.execute("history.list", json!({})).unwrap();
        for params in [json!({"dataTable": true}), json!({"dataTableKeys": true}), json!({"dataTable": "yes"})] {
            assert!(s.execute("chart.set", params).is_err());
            assert_eq!(s.active().unwrap().wb, before);
            assert_eq!(s.execute("history.list", json!({})).unwrap(), history);
        }
        assert!(s.execute("chart.addElement", json!({"element": "dataTable"})).is_err());
        s.execute("chart.set", json!({"type": "line", "dataTable": true})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_some());
        s.execute("chart.set", json!({"type": "scatter"})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_none());
        s.execute("edit.undo", json!({})).unwrap();
        assert!(s.active().unwrap().wb.active().unwrap().charts[0].data_table.is_some());
    }

    fn sales_chart(kind: &str) -> Session {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["Month", "Sales", "Rate"], ["Jan", 100, 0.1], ["Feb", 120, 0.2]]})).unwrap();
        s.execute("insert.chart", json!({"range": "A1:C3", "type": kind})).unwrap();
        s
    }

    fn first_chart(s: &Session) -> Chart {
        s.active().unwrap().wb.active().unwrap().charts[0].clone()
    }

    #[test]
    fn change_chart_type_combo_sets_each_series_type_and_axis() {
        let mut s = sales_chart("column");
        let combo = json!([{"type": "column"}, {"type": "line", "subtype": "markers", "secondary": true}]);
        s.execute("chart.changeType", json!({"type": "combo", "combo": combo})).unwrap();
        let c = first_chart(&s);
        assert_eq!(c.kind, ChartKind::Combo);
        let got: Vec<(Option<ChartKind>, bool)> = c.series.iter().map(|x| (x.kind, x.secondary)).collect();
        assert_eq!(got, [(Some(ChartKind::ColumnClustered), false), (Some(ChartKind::LineMarkers), true)]);
        // A row without a type keeps the series' type; only its axis changes.
        s.execute("chart.set", json!({"combo": [{}, {"secondary": false}]})).unwrap();
        assert_eq!(first_chart(&s).series[1].kind, Some(ChartKind::LineMarkers));
        assert!(!first_chart(&s).series[1].secondary);
        // Back to a plain chart: every series is drawn alike again.
        s.execute("chart.set", json!({"combo": [{}, {"secondary": true}]})).unwrap();
        s.execute("chart.set", json!({"type": "column"})).unwrap();
        assert!(first_chart(&s).series.iter().all(|x| x.kind.is_none() && !x.secondary));
        s.execute("edit.undo", json!({})).unwrap();
        assert!(first_chart(&s).series[1].secondary);
    }

    #[test]
    fn combo_rows_are_checked_before_anything_changes() {
        let mut s = sales_chart("column");
        let before = first_chart(&s);
        for combo in [json!([{"type": "pie"}]), json!([{}, {}, {}]), json!({"type": "line"}), json!([{"secondary": "yes"}])] {
            assert!(s.execute("chart.set", json!({"combo": combo})).is_err(), "{combo}");
            assert_eq!(first_chart(&s), before);
        }
    }

    #[test]
    fn format_selection_moves_a_series_to_the_secondary_axis_and_keeps_its_fill() {
        let mut s = sales_chart("line");
        s.execute("chart.formatSelection", json!({"series": 1, "color": "#FF0000"})).unwrap();
        s.execute("chart.formatSelection", json!({"series": 1, "secondary": true})).unwrap();
        let c = first_chart(&s);
        assert_eq!(c.kind, ChartKind::Combo);
        assert!(c.series[1].secondary && !c.series[0].secondary);
        assert_eq!(c.series.iter().map(|x| x.kind).collect::<Vec<_>>(), [Some(ChartKind::Line), Some(ChartKind::Line)]);
        assert!(c.series[1].color.is_some(), "moving to another axis keeps the fill");
        assert!(s.execute("chart.formatSelection", json!({"series": 5, "secondary": true})).is_err());
        let mut pie = sales_chart("pie");
        assert!(pie.execute("chart.formatSelection", json!({"series": 0, "secondary": true})).is_err());
    }

    #[test]
    fn alt_text_sets_reads_and_undoes_for_charts_and_pictures() {
        let mut s = sales_chart("column");
        let id = first_chart(&s).id;
        let r = s.execute("object.altText", json!({"kind": "chart", "id": id, "title": "Sales", "description": "Monthly sales"})).unwrap();
        assert_eq!(r, json!({"title": "Sales", "description": "Monthly sales", "decorative": false}));
        s.execute("object.altText", json!({"kind": "chart", "id": id, "decorative": true})).unwrap();
        let alt = first_chart(&s).alt_text;
        assert_eq!((alt.title.as_str(), alt.description.as_str(), alt.decorative), ("Sales", "Monthly sales", true));
        assert_eq!(s.execute("object.altText", json!({"kind": "chart", "id": id})).unwrap()["decorative"], json!(true));
        s.execute("edit.undo", json!({})).unwrap();
        assert!(!first_chart(&s).alt_text.decorative);
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGP4z8AAAAMBAQDJ/pLvAAAAAElFTkSuQmCC";
        let pic = s.execute("insert.picture", json!({"base64": png, "alt": "Logo"})).unwrap()["image"].as_u64().unwrap();
        s.execute("object.altText", json!({"kind": "image", "id": pic, "title": "Brand", "description": null})).unwrap();
        let img = s.active().unwrap().wb.active().unwrap().images[0].clone();
        assert_eq!((img.alt_title.as_str(), img.alt.as_str()), ("Brand", ""));
        assert!(s.execute("object.altText", json!({"kind": "image", "id": pic, "title": 3})).is_err());
        assert!(s.execute("object.altText", json!({"kind": "chart", "id": 999, "title": "x"})).is_err());
    }

    #[test]
    fn insert_submodules_are_compiled() {
        assert!(chart::compiled());
        assert!(cond_format::compiled());
        assert!(links::compiled());
        assert!(objects::compiled());
        assert!(table::compiled());
    }

    #[test]
    fn manage_rules_delete_then_move() {
        let mut s = Session::new();
        s.new_workbook();
        for v in ["1", "2"] {
            let rule = json!({"type": "cellIs", "operator": "greaterThan", "value": v, "preset": "lightRedFill"});
            s.execute("home.conditionalFormat", json!({"range": "A1:A3", "rule": rule})).unwrap();
        }
        // Deleting first left two rules' worth of indices for the move: it panicked.
        s.execute("home.manageRules", json!({"delete": 0, "moveUp": 1})).unwrap();
        s.execute("home.manageRules", json!({"delete": 0, "moveDown": 0})).unwrap();
        let rules = s.execute("home.manageRules", json!({})).unwrap();
        assert_eq!(rules["rules"].as_array().map(Vec::len), Some(0));
    }

    #[test]
    fn table_without_header_keeps_outside_references() {
        // #1030: the data moved down for the new header row, but formulas outside kept the old addresses.
        let mut s = Session::new();
        s.new_workbook();
        s.execute("home.insertSheet", json!({"name": "Two"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        s.execute("cell.set", json!({"cell": "A1", "input": "10"})).unwrap();
        s.execute("cell.set", json!({"cell": "A2", "input": "20"})).unwrap();
        s.execute("cell.set", json!({"cell": "B1", "input": "=SUM(A1:A2)"})).unwrap();
        s.execute("cell.set", json!({"cell": "C1", "input": "=A2"})).unwrap();
        s.execute("cell.set", json!({"sheet": "Two", "cell": "A1", "input": "=Sheet1!A2"})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2", "header": false})).unwrap();
        let get = |s: &mut Session, a: &str| s.execute("cell.get", json!({"cell": a})).unwrap();
        assert_eq!(get(&mut s, "A1")["value"], "Column1");
        assert_eq!(get(&mut s, "A2")["value"], json!(10.0));
        assert_eq!(get(&mut s, "B1")["formula"], "=SUM(A2:A3)");
        assert_eq!(get(&mut s, "B1")["value"], json!(30.0));
        assert_eq!(get(&mut s, "C1")["formula"], "=A3");
        assert_eq!(get(&mut s, "C1")["value"], json!(20.0));
        let other = s.execute("cell.get", json!({"sheet": "Two", "cell": "A1"})).unwrap();
        assert_eq!(other["formula"], "=Sheet1!A3");
        assert_eq!(other["value"], json!(20.0));
    }

    #[test]
    fn table_names_refuse_defined_names_and_r1c1() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1:A2", "values": [["h"], ["1"]]})).unwrap();
        s.execute("formulas.defineName", json!({"name": "Rate", "refersTo": "=0.2"})).unwrap();
        s.execute("insert.table", json!({"range": "A1:A2"})).unwrap();
        let e = s.execute("table.rename", json!({"table": "Table1", "name": "Rate"})).unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        let e = s.execute("table.rename", json!({"table": "Table1", "name": "rate"})).unwrap_err();
        assert!(e.to_string().contains("already exists"), "{e}");
        for n in ["R2C3", "c", "r", "RC", "C5"] {
            let e = s.execute("table.rename", json!({"table": "Table1", "name": n})).unwrap_err();
            assert!(e.to_string().contains("not valid"), "{n}: {e}");
            let e = s.execute("insert.table", json!({"range": "C1:C2", "name": n})).unwrap_err();
            assert!(e.to_string().contains("not valid"), "{n}: {e}");
        }
        s.execute("table.rename", json!({"table": "Table1", "name": "Table1"})).unwrap();
        s.execute("table.rename", json!({"table": "Table1", "name": "Rates"})).unwrap();
    }
}
