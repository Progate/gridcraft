//! Writing worksheet parts and the parts they own (tables, comments, drawings, charts).

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;

use gridcraft_core::{CellError, CellRef, MAX_COLS, MAX_ROWS, RangeRef, Value};
use gridcraft_model::{
    Cell, CfOperator, CfRule, CfValueKind, Color, CondFormat, ErrorStyle, FilterCriterion, Formula, LineInfo, NoteBox, NoteCorner, Orientation,
    PageOrder, Sheet, SparklineKind, Style, Table, TotalsFn, Validation, ValidationKind, Workbook, default_icon_thresholds, icon_count,
};

use crate::drawing::{Obj, image_content_type, image_ext};
use crate::fmla::{text_to_file, text_to_file_in};
use crate::styles::{color_attrs, dxf_id};
use crate::tables::{paper_id, px_to_col_width, px_to_pt};
use crate::write::{
    CT_CHART, CT_COMMENTS, CT_DRAWING, CT_TABLE, CT_THREADED_COMMENTS, NS_MAIN, NS_REL, NS_THREADED, Out, REL_THREADED_COMMENT, Rels, XML_DECL,
};
use crate::xml::{encode_xstring, esc, esc_attr, num, push_a1, push_u64};

mod parts;
mod rules;

pub(crate) use parts::password_attrs;
use parts::{autofilter_xml, comments_xml, protected_ranges_xml, table_columns, table_name, table_xml, thread_ids, threaded_xml, vml_xml};
use rules::{cf_rule_xml, solid_bar_id, validation_xml, x14_cfvo};

fn sqref(ranges: &[RangeRef]) -> String {
    ranges.iter().map(|r| r.a1()).collect::<Vec<_>>().join(" ")
}

/// 標準の列の幅の文字数：ファイルから読んだ文字数（`default_col_stored`）が今の幅と同じならそのまま
fn default_col_stored_width(sheet: &gridcraft_model::Sheet) -> f64 {
    match sheet.default_col_stored {
        Some(w) if crate::tables::col_width_to_px(w as f64) == sheet.default_col_width => w as f64,
        _ => px_to_col_width(sheet.default_col_width),
    }
}

pub fn write_sheet(wb: &Workbook, si: usize, selected: bool, out: &mut Out) -> (String, Rels) {
    let mut rels = Rels::default();
    let Some(sheet) = wb.sheet(si) else { return (String::new(), rels) };
    let nstyles = wb.styles.len() as u32;
    let sid = |s: gridcraft_model::StyleId| if s.0 < nstyles { s.0 } else { 0 };

    // A table's dropdown filter is kept in `sheet.autofilter`, not in `Table::filter` (the
    // engine's only live filter state, which the reader also fills). Where the two coincide,
    // fold the sheet filter's criteria into the table so they reach the file: the stored
    // `colId` offsets are relative to the range's first column, and both ranges start at the
    // same column, so they carry over verbatim. A filter that only partially covers a table
    // has nowhere valid to go, so it keeps being suppressed below.
    let folded: Vec<Table> = match &sheet.autofilter {
        Some(af) if !af.criteria.is_empty() => sheet
            .tables
            .iter()
            .cloned()
            .map(|mut t| {
                if t.header_row
                    && t.filter_button
                    && t.filter.is_empty()
                    && t.range.contains_range(&af.range)
                    && t.range.start.col == af.range.start.col
                {
                    t.filter = af.criteria.clone();
                }
                t
            })
            .collect(),
        _ => sheet.tables.clone(),
    };
    // Table header cells must hold the column names.
    let mut overrides: BTreeMap<CellRef, String> = BTreeMap::new();
    let tables: Vec<(&Table, Vec<String>)> = folded
        .iter()
        .filter(|t| t.range.height() > t.header_row as u32 + t.totals_row as u32 || (t.header_row && t.range.height() > t.totals_row as u32))
        .map(|t| (t, table_columns(t)))
        .collect();
    for (t, cols) in &tables {
        if t.header_row {
            for (i, name) in cols.iter().enumerate() {
                overrides.insert(CellRef::new(t.range.start.row, t.range.start.col + i as u32), name.clone());
            }
        }
    }
    // Dynamic-array spills: anchor → range, and the spilled values to cache.
    let dynamic: BTreeMap<CellRef, RangeRef> = sheet
        .spill_ranges
        .iter()
        .filter(|(a, r)| {
            !r.is_single() && sheet.cells.get(**a).is_some_and(|c| c.py.is_some() || c.formula.as_ref().is_some_and(|f| f.array.is_none()))
        })
        .map(|(a, r)| (*a, *r))
        .collect();
    let mut extra: BTreeMap<CellRef, Value> = BTreeMap::new();
    // Values inside spills and legacy array ranges.
    for (a, r) in sheet.spill_ranges.iter().filter(|(_, r)| !r.is_single()) {
        for c in r.iter().take(1_000_000) {
            if c != *a
                && let Some(v) = sheet.spill.get(&c)
                && sheet.cells.get(c).is_none_or(|x| x.formula.is_none() && x.value.is_empty())
            {
                extra.insert(c, v.clone());
            }
        }
    }

    let mut s = format!("{XML_DECL}<worksheet xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\">");
    // sheetPr
    let fit = sheet.print.fit_to.is_some();
    let summary = !sheet.summary_below || !sheet.summary_right;
    if sheet.tab_color.is_some() || fit || summary {
        s.push_str("<sheetPr>");
        if let Some(c) = &sheet.tab_color {
            let _ = write!(s, "<tabColor {}/>", color_attrs(c));
        }
        if summary {
            s.push_str("<outlinePr");
            for (key, on) in [("summaryBelow", sheet.summary_below), ("summaryRight", sheet.summary_right)] {
                if !on {
                    let _ = write!(s, " {key}=\"0\"");
                }
            }
            s.push_str("/>");
        }
        if fit {
            s.push_str("<pageSetUpPr fitToPage=\"1\"/>");
        }
        s.push_str("</sheetPr>");
    }
    let mut used = sheet.cells.used_range();
    for c in extra.keys().chain(overrides.keys()) {
        let r = RangeRef::cell(*c);
        used = Some(used.map_or(r, |u| u.union(&r)));
    }
    let _ = write!(s, "<dimension ref=\"{}\"/>", used.map(|u| u.a1()).unwrap_or_else(|| "A1".into()));

    write_sheet_views(&mut s, sheet, selected);

    // sheetFormatPr
    let max_row_outline = sheet.rows.values().map(|r| r.outline).max().unwrap_or(0);
    let max_col_outline = sheet.cols.values().map(|r| r.outline).max().unwrap_or(0);
    s.push_str("<sheetFormatPr");
    if (sheet.default_col_width - gridcraft_model::DEFAULT_COL_WIDTH).abs() > 0.01 {
        let _ = write!(s, " defaultColWidth=\"{}\"", num(default_col_stored_width(sheet)));
    }
    let _ = write!(s, " defaultRowHeight=\"{}\"", num(px_to_pt(sheet.default_row_height)));
    if (sheet.default_row_height - gridcraft_model::DEFAULT_ROW_HEIGHT).abs() > 0.01 {
        s.push_str(" customHeight=\"1\"");
    }
    if max_row_outline > 0 {
        let _ = write!(s, " outlineLevelRow=\"{max_row_outline}\"");
    }
    if max_col_outline > 0 {
        let _ = write!(s, " outlineLevelCol=\"{max_col_outline}\"");
    }
    s.push_str("/>");

    // cols: runs of identical settings.
    if !sheet.cols.is_empty() {
        s.push_str("<cols>");
        let mut run: Option<(u32, u32, LineInfo)> = None;
        let flush = |s: &mut String, r: (u32, u32, LineInfo)| {
            let (a, b, i) = r;
            // ファイルから読んだ文字数は、そのまま書き戻す（Excel と行き来しても幅が変わらない）
            let w = i.stored_width().unwrap_or_else(|| px_to_col_width(sheet.default_col_width));
            let _ = write!(s, "<col min=\"{}\" max=\"{}\" width=\"{}\"", a + 1, b + 1, num(w));
            if let Some(st) = i.style {
                let _ = write!(s, " style=\"{}\"", sid(st));
            }
            if i.hidden {
                s.push_str(" hidden=\"1\"");
            }
            // As Excel writes them: a width that AutoFit or a number format sized is bestFit too, so
            // it keeps widening when the file is opened again; one set by hand is customWidth only.
            if i.size.is_some() {
                s.push_str(if i.custom { " customWidth=\"1\"" } else { " bestFit=\"1\" customWidth=\"1\"" });
            }
            if i.outline > 0 {
                let _ = write!(s, " outlineLevel=\"{}\"", i.outline.min(7));
            }
            if i.collapsed {
                s.push_str(" collapsed=\"1\"");
            }
            s.push_str("/>");
        };
        for (&c, info) in &sheet.cols {
            if c >= gridcraft_core::MAX_COLS {
                continue;
            }
            run = match run {
                Some((a, b, i)) if b + 1 == c && i == *info => Some((a, c, i)),
                Some(r) => {
                    flush(&mut s, r);
                    Some((c, c, *info))
                }
                None => Some((c, c, *info)),
            };
        }
        if let Some(r) = run {
            flush(&mut s, r);
        }
        s.push_str("</cols>");
    }

    write_sheet_data(&mut s, SheetCellData { workbook: wb, index: si, sheet, overrides: &overrides, extra: &extra, dynamic: &dynamic }, &sid, out);

    let prio = write_sheet_rules(&mut s, sheet, &mut rels, out);
    let kept = write_sheet_printing(&mut s, sheet, &mut rels, out);

    // Table names and ids are settled first: slicer caches name their table by id.
    let mut used_names: HashSet<String> = HashSet::new();
    let table_ids: Vec<(String, u32)> = tables
        .iter()
        .map(|(t, _)| {
            out.table_id += 1;
            (table_name(&t.name, &mut used_names, out.table_id), out.table_id)
        })
        .collect();
    let slicer_tables: Vec<(&str, u32, &[String])> =
        tables.iter().zip(&table_ids).map(|((t, cols), (_, id))| (t.name.as_str(), *id, cols.as_slice())).collect();
    let slicers = crate::slicer::plan(&sheet.slicers, &slicer_tables, &mut out.slicer_names);
    let pivot_slicers = crate::slicer::plan_pivot(wb, &sheet.slicers, &mut out.slicer_names);
    let all_slicers: Vec<crate::slicer::Planned<'_>> = slicers.iter().chain(pivot_slicers.iter()).cloned().collect();

    write_sheet_drawing(&mut s, wb, si, sheet, &all_slicers, &mut rels, out);
    write_sheet_notes(&mut s, sheet, si, &kept, &mut rels, out);
    // Excel 2010's PivotTable slicer list comes before Excel 2013's table slicer list.
    let pivot_ext = write_sheet_pivot_slicers(&pivot_slicers, &mut rels, out);
    let slicer_ext = match (pivot_ext, write_sheet_slicers(&slicers, &mut rels, out)) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or_default() + &b.unwrap_or_default()),
    };
    // Tables.
    if !tables.is_empty() {
        let mut parts = String::new();
        for ((t, cols), (name, table_id)) in tables.iter().zip(&table_ids) {
            out.tables += 1;
            let n = out.tables;
            let xml = table_xml(t, cols, name, *table_id, out);
            out.part(&format!("xl/tables/table{n}.xml"), Some(CT_TABLE), xml.into_bytes());
            let rid = rels.add("table", &format!("../tables/table{n}.xml"));
            let _ = write!(parts, "<tablePart r:id=\"{rid}\"/>");
        }
        let _ = write!(s, "<tableParts count=\"{}\">{parts}</tableParts>", tables.len());
    }
    write_sheet_extensions(&mut s, sheet, &prio, slicer_ext.as_deref());
    s.push_str("</worksheet>");
    (s, rels)
}

struct CellWriteInput<'a> {
    reference: CellRef,
    cell: Option<&'a Cell>,
    picture: Option<&'a std::sync::Arc<gridcraft_model::CellPicture>>,
    header_override: Option<&'a String>,
    spill_value: Option<&'a Value>,
    dynamic_range: Option<&'a RangeRef>,
    /// The name of the table the cell is in, which its unnamed structured references refer to.
    table: Option<&'a str>,
    /// The data table whose body starts at this cell, saved there as `<f t="dataTable">`.
    what_if: Option<&'a gridcraft_model::WhatIfTable>,
}

/// The sheet's slicer part and one cache part per slicer; returns the worksheet extension that
/// names the slicer part.
fn write_sheet_slicers(slicers: &[crate::slicer::Planned<'_>], rels: &mut Rels, out: &mut Out) -> Option<String> {
    if slicers.is_empty() {
        return None;
    }
    out.slicers += 1;
    let n = out.slicers;
    out.part(&format!("xl/slicers/slicer{n}.xml"), Some(crate::slicer::CT_SLICER), crate::slicer::slicers_xml(slicers).into_bytes());
    let rid = rels.add_uri(crate::slicer::REL_SLICER, &format!("../slicers/slicer{n}.xml"));
    for p in slicers {
        let k = out.slicer_names.next_cache_part();
        out.part(
            &format!("xl/slicerCaches/slicerCache{k}.xml"),
            Some(crate::slicer::CT_SLICER_CACHE),
            crate::slicer::table_cache_xml(p).into_bytes(),
        );
        out.slicer_names.written.push((p.cache.clone(), format!("slicerCaches/slicerCache{k}.xml")));
    }
    Some(crate::slicer::sheet_ext(&rid))
}

/// The sheet's PivotTable slicer part; their cache parts are written after every sheet, when the
/// PivotTables' sheet ids and caches are known (`PivotWriter::write_slicer_caches`). Returns the
/// worksheet extension that names the slicer part.
fn write_sheet_pivot_slicers(slicers: &[crate::slicer::Planned<'_>], rels: &mut Rels, out: &mut Out) -> Option<String> {
    if slicers.is_empty() {
        return None;
    }
    out.slicers += 1;
    let n = out.slicers;
    out.part(&format!("xl/slicers/slicer{n}.xml"), Some(crate::slicer::CT_SLICER), crate::slicer::slicers_xml(slicers).into_bytes());
    let rid = rels.add_uri(crate::slicer::REL_SLICER, &format!("../slicers/slicer{n}.xml"));
    for p in slicers {
        let k = out.slicer_names.next_cache_part();
        out.slicer_names.pivot_written.push(crate::slicer::PivotCacheOut {
            name: p.cache.clone(),
            part: format!("slicerCaches/slicerCache{k}.xml"),
            pivot: p.pivot.unwrap_or(0),
            field: p.slicer.column.clone(),
        });
    }
    Some(crate::slicer::pivot_sheet_ext(&rid))
}

fn write_sheet_extensions(s: &mut String, sheet: &Sheet, prio: &[u32], slicers: Option<&str>) {
    // Excel 2010 extensions: solid data bars, then sparklines.
    let solid_bars: Vec<(&CondFormat, u32)> = sheet
        .cond_formats
        .iter()
        .enumerate()
        .filter(|(_, cf)| !cf.ranges.is_empty() && matches!(cf.rule, CfRule::DataBar { gradient: false, .. }))
        .map(|(i, cf)| (cf, prio.get(i).copied().unwrap_or(1)))
        .collect();
    let any = !solid_bars.is_empty() || !sheet.sparklines.is_empty() || slicers.is_some();
    if any {
        s.push_str("<extLst>");
    }
    if !solid_bars.is_empty() {
        let _ = write!(
            s,
            "<ext uri=\"{{78C0D931-6437-407d-A8A1-0F90B4350D7D}}\" xmlns:x14=\"{X14_NS}\" xmlns:xm=\"{XM_NS}\"><x14:conditionalFormattings>"
        );
        for (cf, p) in &solid_bars {
            if let CfRule::DataBar { min, max, .. } = &cf.rule {
                let (id, lo, hi) = (solid_bar_id(*p), x14_cfvo(min), x14_cfvo(max));
                let _ = write!(s, "<x14:conditionalFormatting><x14:cfRule type=\"dataBar\" id=\"{id}\"><x14:dataBar gradient=\"0\">{lo}{hi}");
                let _ = write!(s, "</x14:dataBar></x14:cfRule><xm:sqref>{}</xm:sqref></x14:conditionalFormatting>", sqref(&cf.ranges));
            }
        }
        s.push_str("</x14:conditionalFormattings></ext>");
    }
    if !sheet.sparklines.is_empty() {
        let _ = write!(s, "<ext uri=\"{{05C60535-1F16-4fd2-B633-F4F36F0B64E0}}\" xmlns:x14=\"{X14_NS}\"><x14:sparklineGroups xmlns:xm=\"{XM_NS}\">");
        // One `x14:sparklineGroup` per group, in the order its first sparkline comes, with that
        // sparkline's settings; a sparkline of group 0 is a group of its own.
        let mut members: std::collections::BTreeMap<u32, Vec<&gridcraft_model::Sparkline>> = Default::default();
        for sp in sheet.sparklines.iter().filter(|sp| sp.group != 0) {
            members.entry(sp.group).or_default().push(sp);
        }
        for sp in &sheet.sparklines {
            let group = if sp.group == 0 {
                vec![sp]
            } else {
                // The group goes out with its first sparkline; later ones find it gone.
                match members.remove(&sp.group) {
                    Some(g) => g,
                    None => continue,
                }
            };
            let ty = match sp.kind {
                SparklineKind::Line => "",
                SparklineKind::Column => " type=\"column\"",
                SparklineKind::WinLoss => " type=\"stacked\"",
            };
            let color = if sp.color == Color::Auto { "rgb=\"FF376092\"".to_string() } else { color_attrs(&sp.color) };
            let _ = write!(
                s,
                "<x14:sparklineGroup displayEmptyCellsAs=\"gap\"{ty}{}{}{}><x14:colorSeries {color}/>",
                if sp.markers { " markers=\"1\"" } else { "" },
                if sp.high { " high=\"1\"" } else { "" },
                if sp.low { " low=\"1\"" } else { "" },
            );
            // The marker, high and low point colours, in CT_SparklineGroup's order, as Excel
            // writes them for the points it shows: without them Excel draws those points black.
            if sp.markers {
                let _ = write!(s, "<x14:colorMarkers {color}/>");
            }
            if sp.high {
                let _ = write!(s, "<x14:colorHigh {}/>", color_attrs(&gridcraft_model::Sparkline::HIGH_COLOR));
            }
            if sp.low {
                let _ = write!(s, "<x14:colorLow {}/>", color_attrs(&gridcraft_model::Sparkline::LOW_COLOR));
            }
            s.push_str("<x14:sparklines>");
            for m in group {
                let src =
                    if m.source.contains('!') { m.source.clone() } else { format!("{}!{}", gridcraft_formula::quote_sheet(&sheet.name), m.source) };
                let _ = write!(s, "<x14:sparkline><xm:f>{}</xm:f><xm:sqref>{}</xm:sqref></x14:sparkline>", esc(&src), m.cell.a1());
            }
            s.push_str("</x14:sparklines></x14:sparklineGroup>");
        }
        s.push_str("</x14:sparklineGroups></ext>");
    }
    if let Some(ext) = slicers {
        s.push_str(ext);
    }
    if any {
        s.push_str("</extLst>");
    }
}

fn write_sheet_notes(s: &mut String, sheet: &Sheet, si: usize, kept: &crate::passthrough::SheetKept<'_>, rels: &mut Rels, out: &mut Out) {
    // Notes and form controls share one legacy VML drawing: notes need it for Excel to show them,
    // and controls carry their `x:ClientData` there. Shape ids come from 1024-id blocks listed in
    // the drawing's idmap (after the blocks kept header and footer drawings use), notes first, so
    // a control's `shapeId` names its VML shape. Threaded comments also get a legacy note (its
    // text with the replies as lines, for readers without threaded comments) linked by id.
    let mut controls = String::new();
    if !sheet.comments.is_empty() || !sheet.controls.is_empty() {
        let shapes = (sheet.comments.len() as u64).saturating_add(sheet.controls.len() as u64);
        let blocks = u32::try_from(shapes.saturating_add(1).div_ceil(1024)).unwrap_or(u32::MAX).max(1);
        let first = out.kept.notes_block(out.vml_block.saturating_add(1));
        out.vml_block = out.vml_block.saturating_add(blocks);
        let idmap = (first..first.saturating_add(blocks)).map(|b| b.to_string()).collect::<Vec<_>>().join(",");
        // With a kept drawing, our shapes join it in a block of their own.
        let base = kept.shape_base().unwrap_or(u64::from(first) * 1024);
        let notes = sheet.comments.len() as u64;
        let mut control_shapes = String::new();
        if !sheet.controls.is_empty() {
            let w = crate::controls::write(out, rels, sheet, |i| base + 1 + notes + i as u64);
            controls = w.entries;
            control_shapes = format!("{}{}", crate::controls::SHAPETYPE, w.vml);
        }
        if !sheet.comments.is_empty() {
            out.comments += 1;
            let n = out.comments;
            let ids = thread_ids(sheet, si);
            out.part(&format!("xl/comments{n}.xml"), Some(CT_COMMENTS), comments_xml(sheet, &ids).into_bytes());
            if !ids.is_empty() {
                let x = threaded_xml(sheet, &ids, &mut out.persons);
                out.part(&format!("xl/threadedComments/threadedComment{n}.xml"), Some(CT_THREADED_COMMENTS), x.into_bytes());
                rels.add_uri(REL_THREADED_COMMENT, &format!("../threadedComments/threadedComment{n}.xml"));
            }
            rels.add("comments", &format!("../comments{n}.xml"));
        }
        out.vmls += 1;
        let v = out.vmls;
        out.default_type("vml", "application/vnd.openxmlformats-officedocument.vmlDrawing");
        let vml_name = format!("xl/drawings/vmlDrawing{v}.vml");
        let vml = kept.notes_vml(vml_xml(sheet, &idmap, base, &control_shapes), &vml_name, out);
        out.part(&vml_name, None, vml.into_bytes());
        let rid = rels.add("vmlDrawing", &format!("../drawings/vmlDrawing{v}.vml"));
        let _ = write!(s, "<legacyDrawing r:id=\"{rid}\"/>");
    } else if let Some(rid) = kept.lone_vml(rels, out) {
        let _ = write!(s, "<legacyDrawing r:id=\"{rid}\"/>");
    }
    s.push_str(&kept.elements(&controls));
}

/// Writes chart `ch` of sheet `si` as a chart (or chartex) part with what it needs, related from
/// a drawing through `drels`; returns that relationship's id.
fn write_chart_part(wb: &Workbook, si: usize, ch: &gridcraft_model::Chart, drels: &mut Rels, out: &mut Out) -> String {
    out.charts += 1;
    if crate::chartex::is_chartex(ch.kind) {
        let n = out.charts;
        let xml = crate::chartex::write_chartex(wb, si, ch, &mut out.chart_names);
        out.part(&format!("xl/charts/chartEx{n}.xml"), Some(crate::chartex::CT_CHARTEX), xml.into_bytes());
        // Excel expects a chartex part's style and colour parts.
        out.part(&format!("xl/charts/style{n}.xml"), Some(crate::chartex::CT_STYLE), crate::chartex::style_xml().into_bytes());
        out.part(&format!("xl/charts/colors{n}.xml"), Some(crate::chartex::CT_COLORS), crate::chartex::colors_xml().into_bytes());
        let mut crels = Rels::default();
        crels.add_uri(crate::chartex::REL_STYLE, &format!("style{n}.xml"));
        crels.add_uri(crate::chartex::REL_COLORS, &format!("colors{n}.xml"));
        out.part(&format!("xl/charts/_rels/chartEx{n}.xml.rels"), None, crels.xml().into_bytes());
        drels.add_uri(crate::chartex::REL_CHARTEX, &format!("../charts/chartEx{n}.xml"))
    } else {
        let n = out.charts;
        let name = format!("xl/charts/chart{n}.xml");
        out.part(&name, Some(CT_CHART), crate::chart::write_chart(wb, si, ch, &out.book_name).into_bytes());
        // As Excel 2013 and later save every chart: a style part naming its Chart Styles gallery
        // style, and a colour part.
        if let Some(id) = ch.chart_style_id() {
            out.part(&format!("xl/charts/style{n}.xml"), Some(crate::chartex::CT_STYLE), crate::chartex::style_xml_with_id(id).into_bytes());
            out.part(&format!("xl/charts/colors{n}.xml"), Some(crate::chartex::CT_COLORS), crate::chartex::colors_xml().into_bytes());
            let mut crels = Rels::default();
            crels.add_uri(crate::chartex::REL_STYLE, &format!("style{n}.xml"));
            crels.add_uri(crate::chartex::REL_COLORS, &format!("colors{n}.xml"));
            out.part(&format!("xl/charts/_rels/chart{n}.xml.rels"), None, crels.xml().into_bytes());
        }
        drels.add("chart", &format!("../charts/chart{n}.xml"))
    }
}

/// Content type of a chart sheet part.
pub const CT_CHARTSHEET: &str = "application/vnd.openxmlformats-officedocument.spreadsheetml.chartsheet+xml";

/// A chart sheet (`xl/chartsheets/sheetN.xml`) and its relationships, as Excel writes one: the
/// view zoomed to fit the window and one drawing holding the chart.
pub fn write_chart_sheet(wb: &Workbook, si: usize, selected: bool, out: &mut Out) -> (String, Rels) {
    let mut rels = Rels::default();
    let mut s = format!("{XML_DECL}<chartsheet xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\"><sheetPr/><sheetViews><sheetView");
    let Some(sheet) = wb.sheet(si) else {
        s.push_str(" workbookViewId=\"0\"/></sheetViews></chartsheet>");
        return (s, rels);
    };
    if selected {
        s.push_str(" tabSelected=\"1\"");
    }
    s.push_str(" zoomToFit=\"1\" workbookViewId=\"0\"/></sheetViews><pageMargins left=\"0.7\" right=\"0.7\" top=\"0.75\" bottom=\"0.75\" header=\"0.3\" footer=\"0.3\"/>");
    if let Some(ch) = sheet.charts.first() {
        out.drawings += 1;
        let dn = out.drawings;
        let mut drels = Rels::default();
        let rid = write_chart_part(wb, si, ch, &mut drels, out);
        let xml = crate::drawing::write_chart_sheet_drawing(sheet, &wb.theme, &Obj::Chart(ch, rid));
        out.part(&format!("xl/drawings/drawing{dn}.xml"), Some(CT_DRAWING), xml.into_bytes());
        out.part(&format!("xl/drawings/_rels/drawing{dn}.xml.rels"), None, drels.xml().into_bytes());
        let rid = rels.add("drawing", &format!("../drawings/drawing{dn}.xml"));
        let _ = write!(s, "<drawing r:id=\"{rid}\"/>");
    }
    s.push_str("</chartsheet>");
    (s, rels)
}

fn write_sheet_drawing(
    s: &mut String,
    wb: &Workbook,
    si: usize,
    sheet: &Sheet,
    slicers: &[crate::slicer::Planned<'_>],
    rels: &mut Rels,
    out: &mut Out,
) {
    // Drawing: pictures, charts, shapes, slicers.
    if !sheet.images.is_empty() || !sheet.charts.is_empty() || !sheet.shapes.is_empty() || !slicers.is_empty() {
        out.drawings += 1;
        let dn = out.drawings;
        let mut drels = Rels::default();
        let mut objs: Vec<Obj<'_>> = vec![];
        for img in &sheet.images {
            if img.data.is_empty() {
                continue;
            }
            let ext = image_ext(&img.mime, &img.data);
            out.default_type(ext, image_content_type(ext));
            let file = out.image_part(ext, &img.data);
            let rid = drels.add("image", &format!("../media/{file}"));
            objs.push(Obj::Image(img, rid));
        }
        for ch in &sheet.charts {
            let rid = write_chart_part(wb, si, ch, &mut drels, out);
            objs.push(Obj::Chart(ch, rid));
        }
        for sh in &sheet.shapes {
            objs.push(Obj::Shape(sh));
        }
        for p in slicers {
            objs.push(Obj::Slicer(p.name.clone(), &p.slicer.anchor));
        }
        out.part(&format!("xl/drawings/drawing{dn}.xml"), Some(CT_DRAWING), crate::drawing::write_drawing(sheet, &wb.theme, &objs).into_bytes());
        if !drels.is_empty() {
            out.part(&format!("xl/drawings/_rels/drawing{dn}.xml.rels"), None, drels.xml().into_bytes());
        }
        let rid = rels.add("drawing", &format!("../drawings/drawing{dn}.xml"));
        let _ = write!(s, "<drawing r:id=\"{rid}\"/>");
    }
}

fn write_sheet_printing<'a>(s: &mut String, sheet: &'a Sheet, rels: &mut Rels, out: &mut Out) -> crate::passthrough::SheetKept<'a> {
    // Printing.
    let p = &sheet.print;
    if p.gridlines || p.headings || p.center_h || p.center_v {
        s.push_str("<printOptions");
        for (a, v) in [("horizontalCentered", p.center_h), ("verticalCentered", p.center_v), ("headings", p.headings), ("gridLines", p.gridlines)] {
            if v {
                let _ = write!(s, " {a}=\"1\"");
            }
        }
        s.push_str("/>");
    }
    // Unmodelled content kept from the source file (printer settings, controls, OLE objects…).
    let kept = crate::passthrough::SheetKept::write(sheet, rels, out);
    // Margins are kept as f32: widen each through its shortest decimal, so 0.3 is written as
    // `0.3`, as Excel writes it, and not as `0.30000001192092896` (#1609).
    let m = |i: usize| {
        let inches = p.margins.get(i).copied().unwrap_or(0.75);
        num(inches.to_string().parse::<f64>().unwrap_or(f64::from(inches)))
    };
    let _ =
        write!(s, "<pageMargins left=\"{}\" right=\"{}\" top=\"{}\" bottom=\"{}\" header=\"{}\" footer=\"{}\"/>", m(0), m(1), m(2), m(3), m(4), m(5));
    s.push_str("<pageSetup");
    if let Some(id) = paper_id(&p.paper)
        && id != 1
    {
        let _ = write!(s, " paperSize=\"{id}\"");
    }
    if p.scale != 100 && (10..=400).contains(&p.scale) {
        let _ = write!(s, " scale=\"{}\"", p.scale);
    }
    if let Some((w, h)) = p.fit_to {
        let _ = write!(s, " fitToWidth=\"{w}\" fitToHeight=\"{h}\"");
    }
    // Only "over, then down" is written, as Excel does: `downThenOver` is the schema default.
    if p.page_order != PageOrder::DownThenOver {
        let _ = write!(s, " pageOrder=\"{}\"", p.page_order.id());
    }
    let _ = write!(s, " orientation=\"{}\"", if p.orientation == Orientation::Landscape { "landscape" } else { "portrait" });
    if let Some(id) = kept.page_setup_id() {
        let _ = write!(s, " r:id=\"{id}\"");
    }
    s.push_str("/>");
    if p.has_header_footer() || p.different_first || p.different_odd_even || !p.hf_scale_with_doc || !p.hf_align_with_margins {
        s.push_str("<headerFooter");
        for (attr, on, default) in [
            ("differentOddEven", p.different_odd_even, false),
            ("differentFirst", p.different_first, false),
            ("scaleWithDoc", p.hf_scale_with_doc, true),
            ("alignWithMargins", p.hf_align_with_margins, true),
        ] {
            if on != default {
                let _ = write!(s, " {attr}=\"{}\"", u8::from(on));
            }
        }
        s.push('>');
        // CT_HeaderFooter's element order.
        for (tag, text) in [
            ("oddHeader", &p.header),
            ("oddFooter", &p.footer),
            ("evenHeader", &p.even_header),
            ("evenFooter", &p.even_footer),
            ("firstHeader", &p.first_header),
            ("firstFooter", &p.first_footer),
        ] {
            if !text.is_empty() {
                let _ = write!(s, "<{tag}>{}</{tag}>", esc(text));
            }
        }
        s.push_str("</headerFooter>");
    }
    for (tag, list, max) in [("rowBreaks", &p.row_breaks, 16383u32), ("colBreaks", &p.col_breaks, 1048575)] {
        let list: Vec<u32> = list.iter().copied().filter(|&b| b > 0).collect();
        if !list.is_empty() {
            let _ = write!(s, "<{tag} count=\"{0}\" manualBreakCount=\"{0}\">", list.len());
            for b in list {
                let _ = write!(s, "<brk id=\"{b}\" max=\"{max}\" man=\"1\"/>");
            }
            let _ = write!(s, "</{tag}>");
        }
    }
    // CT_Worksheet: customProperties, cellWatches, ignoredErrors, smartTags, drawing.
    if !sheet.cell_watches.is_empty() {
        s.push_str("<cellWatches>");
        for c in &sheet.cell_watches {
            let _ = write!(s, "<cellWatch r=\"{}\"/>", c.a1());
        }
        s.push_str("</cellWatches>");
    }
    let ignored: Vec<_> = sheet.ignored_errors.iter().filter(|ie| !ie.rules.is_empty() && !ie.ranges.is_empty()).collect();
    if !ignored.is_empty() {
        s.push_str("<ignoredErrors>");
        for ie in ignored {
            let _ = write!(s, "<ignoredError sqref=\"{}\"", sqref(&ie.ranges));
            for r in ie.rules.iter() {
                let _ = write!(s, " {}=\"1\"", r.attr());
            }
            s.push_str("/>");
        }
        s.push_str("</ignoredErrors>");
    }

    kept
}

fn write_sheet_rules(s: &mut String, sheet: &Sheet, rels: &mut Rels, out: &mut Out) -> Vec<u32> {
    // sheetProtection
    if let Some(p) = &sheet.protection {
        s.push_str("<sheetProtection sheet=\"1\"");
        // Objects and scenarios default to unprotected in the schema: Excel writes them when the
        // Edit objects / Edit scenarios boxes are clear.
        if !p.edit_objects {
            s.push_str(" objects=\"1\"");
        }
        if !p.edit_scenarios {
            s.push_str(" scenarios=\"1\"");
        }
        for (attr, allowed) in [
            ("formatCells", p.format_cells),
            ("formatColumns", p.format_columns),
            ("formatRows", p.format_rows),
            ("insertColumns", p.insert_columns),
            ("insertRows", p.insert_rows),
            ("insertHyperlinks", p.insert_hyperlinks),
            ("deleteColumns", p.delete_columns),
            ("deleteRows", p.delete_rows),
            ("sort", p.sort),
            ("autoFilter", p.autofilter),
            ("pivotTables", p.pivot_tables),
        ] {
            if allowed {
                let _ = write!(s, " {attr}=\"0\"");
            }
        }
        if !p.select_locked {
            s.push_str(" selectLockedCells=\"1\"");
        }
        if !p.select_unlocked {
            s.push_str(" selectUnlockedCells=\"1\"");
        }
        if let Some(h) = &p.password {
            s.push_str(&password_attrs(h, ""));
        }
        s.push_str("/>");
    }
    s.push_str(&protected_ranges_xml(sheet));
    s.push_str(&parts::scenarios_xml(sheet));
    // autoFilter (a sheet filter overlapping a table would be invalid).
    if let Some(af) = &sheet.autofilter
        && !sheet.tables.iter().any(|t| t.range.intersects(&af.range))
    {
        s.push_str(&autofilter_xml(af.range, &af.criteria, out));
    }
    if !sheet.merges.is_empty() {
        let merges: Vec<&RangeRef> = sheet.merges.iter().filter(|m| !m.is_single()).collect();
        let _ = write!(s, "<mergeCells count=\"{}\">", merges.len());
        for m in merges {
            let _ = write!(s, "<mergeCell ref=\"{}\"/>", m.a1());
        }
        s.push_str("</mergeCells>");
    }
    // Conditional formats, priorities renumbered 1..n in priority order.
    let mut order: Vec<usize> = (0..sheet.cond_formats.len()).collect();
    order.sort_by_key(|&i| sheet.cond_formats.get(i).map(|c| c.priority).unwrap_or(0));
    let mut prio = vec![0u32; sheet.cond_formats.len()];
    for (rank, &i) in order.iter().enumerate() {
        if let Some(p) = prio.get_mut(i) {
            *p = rank as u32 + 1;
        }
    }
    for (i, cf) in sheet.cond_formats.iter().enumerate() {
        if cf.ranges.is_empty() {
            continue;
        }
        let _ = write!(
            s,
            "<conditionalFormatting sqref=\"{}\">{}</conditionalFormatting>",
            sqref(&cf.ranges),
            cf_rule_xml(cf, prio.get(i).copied().unwrap_or(1), out)
        );
    }
    let vals: Vec<&Validation> = sheet.validations.iter().filter(|v| !v.ranges.is_empty()).collect();
    if !vals.is_empty() {
        let _ = write!(s, "<dataValidations count=\"{}\">", vals.len());
        for v in vals {
            s.push_str(&validation_xml(v));
        }
        s.push_str("</dataValidations>");
    }
    if !sheet.hyperlinks.is_empty() {
        s.push_str("<hyperlinks>");
        for (c, h) in &sheet.hyperlinks {
            let t = h.target.trim();
            if t.is_empty() {
                continue;
            }
            // `external` is what the file said, or what Insert › Link chose; the scheme test covers
            // links made before the flag existed.
            let external = h.external
                || t.contains("://")
                || t.to_ascii_lowercase().starts_with("mailto:")
                || t.starts_with("\\\\")
                || t.to_ascii_lowercase().starts_with("file:");
            let _ = write!(s, "<hyperlink ref=\"{}\"", c.a1());
            if external {
                let (url, loc) = match t.split_once('#') {
                    Some((u, l)) if !u.is_empty() => (u, Some(l)),
                    _ => (t, None),
                };
                let id = rels.add_external("hyperlink", url);
                let _ = write!(s, " r:id=\"{id}\"");
                if let Some(l) = loc {
                    let _ = write!(s, " location=\"{}\"", esc_attr(l));
                }
            } else {
                let _ = write!(s, " location=\"{}\" display=\"{}\"", esc_attr(t.trim_start_matches('#')), esc_attr(t.trim_start_matches('#')));
            }
            if let Some(tt) = &h.tooltip {
                let _ = write!(s, " tooltip=\"{}\"", esc_attr(tt));
            }
            s.push_str("/>");
        }
        s.push_str("</hyperlinks>");
    }
    prio
}

struct SheetCellData<'a> {
    workbook: &'a Workbook,
    index: usize,
    sheet: &'a Sheet,
    overrides: &'a BTreeMap<CellRef, String>,
    extra: &'a BTreeMap<CellRef, Value>,
    dynamic: &'a BTreeMap<CellRef, RangeRef>,
}

fn write_sheet_data(s: &mut String, data: SheetCellData<'_>, sid: &dyn Fn(gridcraft_model::StyleId) -> u32, out: &mut Out) {
    let SheetCellData { workbook, index, sheet, overrides, extra, dynamic } = data;
    // Cell storage is already row-major; sort only when extra cells need merging.
    let mut keys: Vec<(CellRef, Option<&Cell>)> = Vec::with_capacity(sheet.cells.len());
    keys.extend(sheet.cells.iter().map(|(c, cell)| (c, Some(cell))));
    if !sheet.cell_pictures.is_empty() || !extra.is_empty() || !overrides.is_empty() || !keys.is_sorted_by_key(|(c, _)| *c) {
        let mut all: BTreeSet<CellRef> = keys.iter().map(|(c, _)| *c).collect();
        all.extend(sheet.cell_pictures.keys().copied());
        all.extend(extra.keys().copied());
        all.extend(overrides.keys().copied());
        keys = all.into_iter().map(|c| (c, sheet.cells.get(c))).collect();
    }
    s.reserve(keys.len().saturating_mul(32));
    s.push_str("<sheetData>");
    let mut row_infos = sheet.rows.iter().peekable();
    let mut next = 0;
    loop {
        let cell_row = keys.get(next).map(|(cell, _)| cell.row);
        let info_row = row_infos.peek().map(|(row, _)| **row);
        let row = match (cell_row, info_row) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => break,
        };
        let info = match row_infos.next_if(|(entry_row, _)| **entry_row == row) {
            Some((_, info)) => *info,
            None => LineInfo::default(),
        };
        let first = next;
        while keys.get(next).is_some_and(|(cell, _)| cell.row == row) {
            next += 1;
        }
        let cells = keys.get(first..next).unwrap_or_default();
        if cells.is_empty() && info == LineInfo::default() {
            continue;
        }
        s.push_str("<row r=\"");
        push_u64(s, u64::from(row) + 1);
        s.push('"');
        if let Some(st) = info.style {
            let _ = write!(s, " s=\"{}\" customFormat=\"1\"", sid(st));
        }
        if let Some(h) = info.size {
            let _ = write!(s, " ht=\"{}\"{}", num(px_to_pt(h)), if info.custom { " customHeight=\"1\"" } else { "" });
        }
        if info.hidden {
            s.push_str(" hidden=\"1\"");
        }
        if info.outline > 0 {
            let _ = write!(s, " outlineLevel=\"{}\"", info.outline.min(7));
        }
        if info.collapsed {
            s.push_str(" collapsed=\"1\"");
        }
        if cells.is_empty() {
            s.push_str("/>");
            continue;
        }
        s.push('>');
        for &(cell_ref, mut cell) in cells {
            let ov = overrides.get(&cell_ref);
            let ex = extra.get(&cell_ref);
            let mut legacy_cell = None;
            let array = dynamic.get(&cell_ref).copied().or_else(|| {
                let f = cell?.formula.as_ref().filter(|f| f.array.is_none())?;
                if f.dynamic {
                    return Some(RangeRef::cell(cell_ref));
                }
                match crate::array_formula::export(workbook, index, cell_ref, f, out.functions, &mut out.names) {
                    crate::array_formula::Export::Unchanged => None,
                    crate::array_formula::Export::Dynamic => Some(RangeRef::cell(cell_ref)),
                    // Every `@` is one Excel implies in a legacy formula: write it without them.
                    crate::array_formula::Export::Legacy(e) => {
                        legacy_cell = cell.map(|x| Cell { formula: Some(std::sync::Arc::new(Formula::from_expr(e))), ..x.clone() });
                        None
                    }
                }
            });
            if legacy_cell.is_some() {
                cell = legacy_cell.as_ref();
            }
            write_cell(
                s,
                CellWriteInput {
                    reference: cell_ref,
                    cell,
                    picture: sheet.cell_pictures.get(&cell_ref),
                    header_override: ov,
                    spill_value: ex,
                    dynamic_range: array.as_ref(),
                    table: cell
                        .filter(|x| x.formula.is_some())
                        .and_then(|_| sheet.tables.iter().find(|t| t.range.contains(cell_ref)))
                        .map(|t| t.name.as_str()),
                    what_if: sheet.what_if_tables.iter().find(|t| t.body().start == cell_ref),
                },
                sid,
                out,
            );
        }
        s.push_str("</row>");
    }
    s.push_str("</sheetData>");
}

fn write_sheet_views(s: &mut String, sheet: &Sheet, selected: bool) {
    s.push_str("<sheetViews><sheetView");
    if selected {
        s.push_str(" tabSelected=\"1\"");
    }
    if !sheet.show_gridlines {
        s.push_str(" showGridLines=\"0\"");
    }
    if !sheet.show_headings {
        s.push_str(" showRowColHeaders=\"0\"");
    }
    if sheet.show_formulas {
        s.push_str(" showFormulas=\"1\"");
    }
    if !sheet.show_zeros {
        s.push_str(" showZeros=\"0\"");
    }
    if !sheet.show_outline_symbols {
        s.push_str(" showOutlineSymbols=\"0\"");
    }
    if sheet.right_to_left {
        s.push_str(" rightToLeft=\"1\"");
    }
    if sheet.view != gridcraft_model::SheetViewMode::Normal {
        let _ = write!(s, " view=\"{}\"", sheet.view.as_str());
    }
    if sheet.zoom != 100 && (10..=400).contains(&sheet.zoom) {
        let _ = write!(s, " zoomScale=\"{0}\" zoomScaleNormal=\"{0}\"", sheet.zoom);
    }
    if sheet.view_top_left != CellRef::default() && sheet.freeze.is_none() {
        let _ = write!(s, " topLeftCell=\"{}\"", sheet.view_top_left.a1());
    }
    s.push_str(" workbookViewId=\"0\">");
    let active = sheet.view_active.a1();
    match sheet.freeze {
        Some((rows, cols)) if sheet.split && (rows > 0 || cols > 0) => write_split_pane(s, sheet, rows, cols, &active),
        Some((rows, cols)) if rows > 0 || cols > 0 => {
            let pane = match (rows > 0, cols > 0) {
                (true, true) => "bottomRight",
                (true, false) => "bottomLeft",
                _ => "topRight",
            };
            s.push_str("<pane");
            if cols > 0 {
                let _ = write!(s, " xSplit=\"{cols}\"");
            }
            if rows > 0 {
                let _ = write!(s, " ySplit=\"{rows}\"");
            }
            let _ = write!(
                s,
                " topLeftCell=\"{}\" activePane=\"{pane}\" state=\"frozen\"/>",
                CellRef::new(
                    rows.max(sheet.view_top_left.row).min(gridcraft_core::MAX_ROWS - 1),
                    cols.max(sheet.view_top_left.col).min(gridcraft_core::MAX_COLS - 1)
                )
                .a1()
            );
            let _ = write!(s, "<selection pane=\"{pane}\" activeCell=\"{active}\" sqref=\"{active}\"/>");
        }
        _ => {
            let _ = write!(s, "<selection activeCell=\"{active}\" sqref=\"{active}\"/>");
        }
    }
    s.push_str("</sheetView></sheetViews>");
}

/// Width of the row headings and height of the column headings in twips (1/20 pt), which
/// Excel counts into a split pane's `xSplit`/`ySplit`: they measure from the window's corner.
pub(crate) const SPLIT_ROW_HEADER_TWIPS: f64 = 465.0;
pub(crate) const SPLIT_COL_HEADER_TWIPS: f64 = 390.0;

/// Twips per pixel at 96 dpi (a pixel is 3/4 pt).
const TWIPS_PER_PX: f64 = 15.0;

/// Where a split bar before column (or row) `n` sits, in twips from the window's corner, as
/// Excel's split `<pane>` stores it.
///
/// @param n the first column (row) right of (below) the bar
/// @param size the width (height) of a column (row) in pixels
/// @return xSplit (ySplit)
pub(crate) fn split_twips(n: u32, header: f64, size: impl Fn(u32) -> f32) -> f64 {
    header + (0..n).map(|i| size(i) as f64 * TWIPS_PER_PX).sum::<f64>()
}

/// The column (row) boundary nearest to a split position Excel stored in twips: Excel lets a
/// split bar sit inside a column, the model splits between columns.
///
/// @param twips xSplit (ySplit)
/// @param size the width (height) of a column (row) in pixels
/// @return the first column (row) after the bar; 0 when the bar is before the first one
pub(crate) fn split_cell(twips: f64, header: f64, max: u32, size: impl Fn(u32) -> f32) -> u32 {
    let target = twips - header;
    let mut edge = 0.0;
    for i in 0..max {
        let next = edge + size(i) as f64 * TWIPS_PER_PX;
        if target < (edge + next) / 2.0 {
            return i;
        }
        edge = next;
    }
    max
}

/// Excel's split `<pane>`: positions in twips, no `state` (it defaults to "split"), and a
/// selection for every pane.
fn write_split_pane(s: &mut String, sheet: &Sheet, rows: u32, cols: u32, active: &str) {
    let pane = match (rows > 0, cols > 0) {
        (true, true) => "bottomRight",
        (true, false) => "bottomLeft",
        _ => "topRight",
    };
    s.push_str("<pane");
    if cols > 0 {
        let _ = write!(s, " xSplit=\"{}\"", num(split_twips(cols, SPLIT_ROW_HEADER_TWIPS, |c| sheet.col_width(c)).round()));
    }
    if rows > 0 {
        let _ = write!(s, " ySplit=\"{}\"", num(split_twips(rows, SPLIT_COL_HEADER_TWIPS, |r| sheet.row_height(r)).round()));
    }
    let top_left = CellRef::new(rows.max(sheet.view_top_left.row).min(MAX_ROWS - 1), cols.max(sheet.view_top_left.col).min(MAX_COLS - 1));
    let _ = write!(s, " topLeftCell=\"{}\" activePane=\"{pane}\"/>", top_left.a1());
    let others: &[&str] = match pane {
        "bottomRight" => &["topRight", "bottomLeft"],
        _ => &[],
    };
    for p in others {
        let _ = write!(s, "<selection pane=\"{p}\"/>");
    }
    let _ = write!(s, "<selection pane=\"{pane}\" activeCell=\"{active}\" sqref=\"{active}\"/>");
}

fn write_cell(s: &mut String, input: CellWriteInput<'_>, sid: &dyn Fn(gridcraft_model::StyleId) -> u32, out: &mut Out) {
    let CellWriteInput { reference: c, cell, picture, header_override: ov, spill_value: extra, dynamic_range: dynamic, table, what_if } = input;
    let style = cell.map(|x| sid(x.style)).unwrap_or(0);
    s.push_str("<c r=\"");
    push_a1(s, c);
    s.push('"');
    if style != 0 {
        let _ = write!(s, " s=\"{style}\"");
    }
    if let Some(picture) = picture {
        let vm = out.cell_pictures.index(picture);
        let _ = write!(s, " t=\"e\" vm=\"{vm}\"><v>#VALUE!</v></c>");
        return;
    }
    let formula = if ov.is_some() { None } else { cell.and_then(|x| x.formula.as_ref()) };
    // A Python cell is saved as [MS-XLSX] 2.3.10 specifies, `_xlfn._xlws.PY(index,0|1)` with its
    // code as script `index` of the Python part, and with its cached value; an application without
    // Python shows the value (and #NAME? if it recalculates).
    let py_text = if ov.is_some() || formula.is_some() {
        None
    } else {
        cell.and_then(|x| x.py.as_ref()).map(|p| {
            out.python_scripts.push(p.code.clone());
            crate::python_part::file_formula(out.python_scripts.len().saturating_sub(1), p.object)
        })
    };
    let value: Value = match (ov, extra) {
        (Some(t), _) => Value::text(t.as_str()),
        (None, Some(v)) => v.clone(),
        _ => cell.map(|x| x.value.scalar()).unwrap_or(Value::Empty),
    };
    let value = match value {
        Value::Array(a) => a.get(0, 0).cloned().unwrap_or(Value::Empty),
        v => v,
    };
    let value = match value {
        Value::Error(CellError::Circ) => Value::Number(0.0),
        // #SPILL! and #CALC! are not error codes of the file format (Excel refuses a file that
        // caches them); Excel itself caches them as #VALUE!. The Python errors are the same kind.
        Value::Error(CellError::Spill | CellError::Calc | CellError::Python | CellError::Busy | CellError::Timeout | CellError::Blocked) => {
            Value::Error(CellError::Value)
        }
        v => v,
    };
    // A formula read with dynamic-array metadata keeps it, even where the shape analysis would
    // not need it: Excel decided the formula is evaluated as an array.
    let own = formula.filter(|f| f.dynamic && f.array.is_none()).map(|_| RangeRef::cell(c));
    let dynamic = dynamic.or(own.as_ref());
    // A non-spilling formula may still need array evaluation to avoid implicit intersection.
    if dynamic.is_some() && (formula.is_some_and(|f| f.array.is_none()) || py_text.is_some()) {
        s.push_str(" cm=\"1\"");
        out.dynamic_arrays = true;
    }
    let text = formula.map(|f| esc(&crate::fmla::to_file_in(f, table))).or_else(|| py_text.map(|t| esc(&t)));
    if let Some(text) = text {
        let t = match &value {
            Value::Text(_) => " t=\"str\"",
            Value::Bool(_) => " t=\"b\"",
            Value::Error(_) => " t=\"e\"",
            _ => "",
        };
        s.push_str(t);
        s.push('>');
        match (formula.and_then(|f| f.array), dynamic) {
            (Some(r), _) => {
                let _ = write!(s, "<f t=\"array\" ref=\"{}\">{text}</f>", r.a1());
            }
            (None, Some(r)) => {
                let _ = write!(s, "<f t=\"array\" ref=\"{}\">{text}</f>", r.a1());
            }
            _ => {
                let _ = write!(s, "<f>{text}</f>");
            }
        }
        match &value {
            Value::Number(n) => {
                let _ = write!(s, "<v>{}</v>", num(*n));
            }
            Value::Text(t) => {
                let _ = write!(s, "<v>{}</v>", esc(&encode_xstring(t)));
            }
            Value::Bool(b) => {
                let _ = write!(s, "<v>{}</v>", *b as u8);
            }
            Value::Error(e) => {
                let _ = write!(s, "<v>{}</v>", e.as_str());
            }
            _ => out.needs_calc = true,
        }
        s.push_str("</c>");
        return;
    }
    if let Some(t) = what_if.filter(|_| ov.is_none()) {
        write_what_if_cell(s, t, &value);
        return;
    }
    match &value {
        Value::Empty | Value::Array(_) => s.push_str("/>"),
        Value::Number(n) => {
            let _ = write!(s, "><v>{}</v></c>", num(*n));
        }
        Value::Text(t) => {
            let i = out.sst.index(t);
            let _ = write!(s, " t=\"s\"><v>{i}</v></c>");
        }
        Value::Bool(b) => {
            let _ = write!(s, " t=\"b\"><v>{}</v></c>", *b as u8);
        }
        Value::Error(e) => {
            let _ = write!(s, " t=\"e\"><v>{}</v></c>", e.as_str());
        }
    }
}

/// The first cell of a data table's body, as Excel saves it: `<f t="dataTable" ref dt2D dtr r1
/// r2/>` and the cell's cached value (`r1` is the row input of a two-variable table, else the one
/// input; `dtr` says that one input takes the top row's values).
fn write_what_if_cell(s: &mut String, t: &gridcraft_model::WhatIfTable, value: &Value) {
    let ty = match value {
        Value::Text(_) => " t=\"str\"",
        Value::Bool(_) => " t=\"b\"",
        Value::Error(_) => " t=\"e\"",
        _ => "",
    };
    let _ = write!(s, "{ty}><f t=\"dataTable\" ref=\"{}\"", t.body().a1());
    match (t.row_input, t.col_input) {
        (Some(r), Some(c)) => {
            let _ = write!(s, " dt2D=\"1\" dtr=\"1\" r1=\"{}\" r2=\"{}\"", r.a1(), c.a1());
        }
        (Some(r), None) => {
            let _ = write!(s, " dt2D=\"0\" dtr=\"1\" r1=\"{}\"", r.a1());
        }
        (None, Some(c)) => {
            let _ = write!(s, " dt2D=\"0\" dtr=\"0\" r1=\"{}\"", c.a1());
        }
        (None, None) => {}
    }
    s.push_str("/>");
    match value {
        Value::Number(n) => {
            let _ = write!(s, "<v>{}</v>", num(*n));
        }
        Value::Text(t) => {
            let _ = write!(s, "<v>{}</v>", esc(&encode_xstring(t)));
        }
        Value::Bool(b) => {
            let _ = write!(s, "<v>{}</v>", *b as u8);
        }
        Value::Error(e) => {
            let _ = write!(s, "<v>{}</v>", e.as_str());
        }
        _ => {}
    }
    s.push_str("</c>");
}

const X14_NS: &str = "http://schemas.microsoft.com/office/spreadsheetml/2009/9/main";
const XM_NS: &str = "http://schemas.microsoft.com/office/excel/2006/main";

/// The box a note made here gets: two columns right of its cell, four rows tall, 108 x 59.25 pt.
/// A box read from a file that equals it is kept as `None`, so a note's model survives a save.
pub(crate) const DEFAULT_NOTE_BOX: NoteBox = NoteBox {
    from: NoteCorner { col: 1, col_px: 15, row: 0, row_px: 2 },
    to: NoteCorner { col: 3, col_px: 15, row: 4, row_px: 16 },
    size_pt: Some(DEFAULT_NOTE_SIZE_PT),
};
const DEFAULT_NOTE_SIZE_PT: (f64, f64) = (108.0, 59.25);
