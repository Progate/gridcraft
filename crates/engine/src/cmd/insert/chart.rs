use super::{
    Anchor, CellRef, Chart, ChartKind, EngineError, Json, LegendPos, MAX_COLS, MAX_ROWS, RangeRef, Result, Series, Session, Sheet, Workbook,
    anchor_mode_param, bad, block, bool_param, cell_param_on, edit, f64_param, json, size_cap, split_sheet, str_param, target_range, target_ranges,
    target_sheet, u32_param, with,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

fn chart_areas(s: &Session, p: &Json) -> Result<Vec<RangeRef>> {
    let mut areas = if p.get("range").is_some() {
        target_ranges(s, p)?
    } else if s.doc()?.selection.ranges.len() > 1 {
        s.doc()?.selection.ranges.clone()
    } else {
        vec![block(s, p)?]
    };
    // Whole columns/rows span a million cells: clip their far edges to the cells in use, so only
    // a block that really is too large gets refused. Bounded areas keep their extent as given.
    let sheet = target_sheet(s, p)?;
    if let Some(used) = s.doc()?.wb.sheet(sheet).and_then(|sh| sh.used_range()) {
        // Areas that start outside the used range keep their extent as given.
        for r in &mut areas {
            let whole_cols = r.start.row == 0 && r.end.row >= MAX_ROWS - 1;
            let whole_rows = r.start.col == 0 && r.end.col >= MAX_COLS - 1;
            if whole_cols && r.start.row <= used.end.row {
                r.end.row = r.end.row.min(used.end.row);
            }
            if whole_rows && r.start.col <= used.end.col {
                r.end.col = r.end.col.min(used.end.col);
            }
        }
    }
    Ok(areas)
}

// ---------------------------------------------------------------- charts

pub fn chart_kind(t: &str, sub: &str) -> ChartKind {
    match (t, sub) {
        ("column", "stacked") => ChartKind::ColumnStacked,
        ("column", "stacked100") => ChartKind::ColumnStacked100,
        ("bar", "stacked") => ChartKind::BarStacked,
        ("bar", "stacked100") => ChartKind::BarStacked100,
        ("bar", _) => ChartKind::BarClustered,
        ("line", "markers") => ChartKind::LineMarkers,
        ("line", "stacked") => ChartKind::LineStacked,
        ("line", "stacked100") => ChartKind::LineStacked100,
        ("line", "stacked100Markers") => ChartKind::LineStacked100Markers,
        ("line", _) => ChartKind::Line,
        ("pie", _) => ChartKind::Pie,
        ("doughnut", _) => ChartKind::Doughnut,
        ("area", "stacked") => ChartKind::AreaStacked,
        ("area", "stacked100") => ChartKind::AreaStacked100,
        ("area", _) => ChartKind::Area,
        ("scatter", "lines") => ChartKind::ScatterLines,
        ("scatter", _) => ChartKind::Scatter,
        ("bubble", _) => ChartKind::Bubble,
        ("radar", _) => ChartKind::Radar,
        ("histogram", _) => ChartKind::Histogram,
        ("pareto", _) => ChartKind::Pareto,
        ("waterfall", _) => ChartKind::Waterfall,
        ("funnel", _) => ChartKind::Funnel,
        ("treemap", _) => ChartKind::Treemap,
        ("sunburst", _) => ChartKind::Sunburst,
        ("boxWhisker", _) => ChartKind::BoxWhisker,
        ("stock", _) => ChartKind::Stock,
        ("combo", _) => ChartKind::Combo,
        _ => ChartKind::ColumnClustered,
    }
}

/// Builds series from a block: first row/column as names/categories when they're text.
pub fn series_from_range(wb: &Workbook, sh: &Sheet, r: RangeRef, by_rows: bool) -> Vec<Series> {
    let rows: Vec<u32> = (r.start.row..=r.end.row).collect();
    let cols: Vec<u32> = (r.start.col..=r.end.col).collect();
    series_from_grid(wb, sh, &rows, &cols, by_rows).unwrap_or_default()
}

/// Series from the cells where `rows` cross `cols` (a block, or areas a multiple selection puts
/// together), by Excel's rules: the top line is the series names when it holds text (its first
/// cell aside); the first column is the category labels when it is text or dates, or when the
/// cell above it is blank under a header line (years, X values); the rest are values. `None` when
/// a series would have to span cells that are not next to each other.
fn series_from_grid(wb: &Workbook, sh: &Sheet, rows: &[u32], cols: &[u32], by_rows: bool) -> Option<Vec<Series>> {
    let (&top, &left) = (rows.first()?, cols.first()?);
    let q = gridcraft_formula::quote_sheet(&sh.name);
    let col = gridcraft_core::col_to_letters;
    let abs = |(r0, r1): (u32, u32), (c0, c1): (u32, u32)| format!("{q}!${}${}:${}${}", col(c0), r0 + 1, col(c1), r1 + 1);
    let abs1 = |row: u32, c: u32| format!("{q}!${}${}", col(c), row + 1);
    let is_text = |c: CellRef| sh.value(c).is_text() || sh.value(c).is_empty();
    // Dates down the first column (a month column beside sales) label the categories, as in Excel.
    let is_date = |c: CellRef| {
        sh.cell(c).is_some_and(|x| x.formula.is_none() && x.value.is_number() && crate::fill::is_date_format(wb.styles.get(x.style).num_fmt.as_str()))
    };
    let header_row = rows.len() > 1
        && cols.iter().any(|c| sh.value(CellRef::new(top, *c)).is_text())
        && cols.iter().skip(1).all(|c| is_text(CellRef::new(top, *c)));
    // A blank top-left cell above a header row marks the first column as the category labels even
    // when it holds numbers (years, X values), the usual spreadsheet convention, so it isn't
    // plotted as a series of its own (#287).
    let blank_corner = header_row && sh.value(CellRef::new(top, left)).is_empty();
    let data_rows = rows.get(usize::from(header_row)..).unwrap_or_default();
    let label_col =
        cols.len() > 1 && (blank_corner || data_rows.iter().all(|row| is_text(CellRef::new(*row, left)) || is_date(CellRef::new(*row, left))));
    let data_cols = cols.get(usize::from(label_col)..).unwrap_or_default();
    // The first and last of a run of consecutive indexes.
    let span = |idx: &[u32]| -> Option<(u32, u32)> {
        let (first, last) = (*idx.first()?, *idx.last()?);
        idx.windows(2).all(|w| w[1] == w[0].saturating_add(1)).then_some((first, last))
    };
    let series = |name: Option<String>, categories: Option<String>, values: String| Series { name, categories, values, ..Default::default() };
    let mut out = Vec::new();
    if !by_rows {
        let rs = span(data_rows)?;
        for c in data_cols {
            out.push(series(header_row.then(|| abs1(top, *c)), label_col.then(|| abs(rs, (left, left))), abs(rs, (*c, *c))));
        }
    } else {
        let cs = span(data_cols)?;
        for row in data_rows {
            out.push(series(label_col.then(|| abs1(*row, left)), header_row.then(|| abs((top, top), cs)), abs((*row, *row), cs)));
        }
    }
    Some(out)
}

/// Series from the areas of a selection. Several areas over the same columns (a header row and
/// rows of data further down) or the same rows (a label column and columns of data further
/// right) are read as one block, as Excel reads them.
pub(crate) fn series_from_areas(wb: &Workbook, sh: &Sheet, areas: &[RangeRef]) -> Result<(RangeRef, bool, Vec<Series>)> {
    let Some(first) = areas.first().copied() else { return Err(EngineError::Other("Select data for the chart first.".into())) };
    let bounds = areas.iter().skip(1).fold(first, |r, area| r.union(area));
    if areas.len() == 1 {
        let by_rows = first.width() > first.height() + 1;
        return Ok((bounds, by_rows, series_from_range(wb, sh, first, by_rows)));
    }
    let same_cols = areas.iter().all(|a| a.start.col == first.start.col && a.end.col == first.end.col);
    let same_rows = areas.iter().all(|a| a.start.row == first.start.row && a.end.row == first.end.row);
    let lines = |pick: &dyn Fn(&RangeRef) -> (u32, u32)| -> Vec<u32> {
        let mut v: Vec<u32> = areas
            .iter()
            .flat_map(|a| {
                let (lo, hi) = pick(a);
                lo..=hi
            })
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    };
    let (rows, cols, by_rows) = if same_cols {
        let rows = lines(&|a| (a.start.row, a.end.row));
        let by_rows = first.width() as usize > rows.len() + 1;
        (rows, (first.start.col..=first.end.col).collect::<Vec<u32>>(), by_rows)
    } else if same_rows {
        (((first.start.row..=first.end.row).collect()), lines(&|a| (a.start.col, a.end.col)), false)
    } else {
        return Err(bad("insert.chart", "the areas of a multiple selection must line up: the same columns, or the same rows"));
    };
    match series_from_grid(wb, sh, &rows, &cols, by_rows) {
        Some(series) if !series.is_empty() => Ok((bounds, by_rows, series)),
        _ => Err(bad("insert.chart", "each series must be in cells next to each other: select a header line and one block of data")),
    }
}

/// The title chart `c` on sheet `sheet` shows: its own text, or what its automatic title reads now
/// (the series name, or `placeholder`: Chart Title in the interface language). `None` without one.
pub fn shown_chart_title(wb: &gridcraft_model::Workbook, sheet: usize, c: &Chart, placeholder: &str) -> Option<String> {
    let mut data = gridcraft_chart::resolve(wb, sheet, c);
    data.placeholder_title = placeholder.to_string();
    gridcraft_chart::title_text(c, &data)
}

/// Whether the chart's series are rows of its data (Select Data ▸ Switch Row/Column): its own
/// setting when it was made from a range, else read from where its series sit (charts from files).
pub fn series_in_rows(c: &Chart) -> bool {
    if c.source.is_some() { c.by_rows } else { series_block(&c.series).is_some_and(|(_, rows)| rows) }
}

/// The kinds saved as Office 2016 chartex parts (histogram, box and whisker, waterfall, funnel,
/// treemap, sunburst), whose titles are written as text rather than Excel's automatic title.
pub fn is_chartex_kind(kind: ChartKind) -> bool {
    matches!(kind, ChartKind::Histogram | ChartKind::BoxWhisker | ChartKind::Waterfall | ChartKind::Funnel | ChartKind::Treemap | ChartKind::Sunburst)
}

/// A scatter plot of a block without category labels takes its first column (or row) as the X
/// values of the others, as Excel does: two plain columns make one series of points, not two (#428).
pub fn scatter_x_from_first(kind: ChartKind, series: &mut Vec<Series>) {
    if matches!(kind, ChartKind::Scatter | ChartKind::ScatterLines) && series.len() > 1 && series[0].categories.is_none() {
        let x = series.remove(0).values;
        for se in series.iter_mut() {
            se.categories = Some(x.clone());
        }
    }
}

/// A treemap or sunburst of label columns beside a value column (store, category, product,
/// sales) is one hierarchy, as Excel makes it: the text columns after the first join it as the
/// levels of the categories (`A2:C22`) and only the numeric columns stay series.
fn hierarchy_from_label_columns(sh: &Sheet, series: &mut Vec<Series>) {
    let range = |r: &str| RangeRef::parse(&gridcraft_core::split_sheet(r).1.replace('$', ""));
    let text = |s: &Series| {
        range(&s.values).is_some_and(|r| {
            r.width() == 1 && r.count() <= 100_000 && {
                let cells: Vec<CellRef> = (r.start.row..=r.end.row).map(|row| CellRef::new(row, r.start.col)).collect();
                cells.iter().any(|c| sh.value(*c).is_text()) && cells.iter().all(|c| sh.value(*c).is_text() || sh.value(*c).is_empty())
            }
        })
    };
    let labels = series.iter().take_while(|s| text(s)).count();
    let Some(cat) = series.first().and_then(|s| s.categories.clone()) else { return };
    if labels == 0 || labels == series.len() {
        return;
    }
    let (Some(first), Some(last)) = (range(&cat), series.get(labels - 1).and_then(|s| range(&s.values))) else { return };
    if last.start.row != first.start.row || last.end.row != first.end.row {
        return;
    }
    let col = gridcraft_core::col_to_letters;
    let q = gridcraft_formula::quote_sheet(&sh.name);
    let levels = format!("{q}!${}${}:${}${}", col(first.start.col), first.start.row + 1, col(last.end.col), first.end.row + 1);
    series.drain(..labels);
    for s in series.iter_mut() {
        s.categories = Some(levels.clone());
    }
}

/// Most cells a chart's source block may span (bounds the series it builds).
const MAX_CHART_CELLS: u64 = 1_000_000;

/// Chart types that suit the shape of the data, best first, as `(type, subtype, label)` for
/// `insert.chart`. Our own heuristic from the shape of the block (series count, points per
/// series, text categories, negative values), not a copy of Excel's ranking: two numeric columns
/// without labels → scatter; one short series → column, pie, bar; long series → line; several
/// series → clustered and stacked columns and bars, line.
pub fn recommend_charts(s: &Session, p: &Json) -> Result<Vec<(&'static str, &'static str, &'static str)>> {
    let areas = chart_areas(s, p)?;
    if areas.iter().fold(0_u64, |count, area| count.saturating_add(area.count())) > MAX_CHART_CELLS {
        return Err(bad("insert.chart", "range too large for a chart"));
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let (_, by_rows, series) = series_from_areas(&d.wb, sh, &areas)?;
    let ranges: Vec<RangeRef> = series
        .iter()
        .filter_map(|x| match gridcraft_formula::parse(&x.values) {
            Ok(gridcraft_formula::Expr::Ref(rf)) => Some(rf.range()),
            _ => None,
        })
        .collect();
    let points = ranges.first().map_or(0, RangeRef::count);
    let (mut any_number, mut non_negative) = (false, true);
    for n in ranges.iter().flat_map(|rr| rr.iter()).filter_map(|c| sh.value(c).as_f64()) {
        any_number = true;
        non_negative &= n >= 0.0;
    }
    if series.is_empty() || !any_number {
        return Err(EngineError::Other("Select data for the chart first.".into()));
    }
    let labelled = series.first().is_some_and(|x| x.categories.is_some());
    const COLUMN: (&str, &str, &str) = ("column", "", "Clustered Column");
    const BAR: (&str, &str, &str) = ("bar", "", "Clustered Bar");
    const LINE: (&str, &str, &str) = ("line", "", "Line");
    const LINE_MARKERS: (&str, &str, &str) = ("line", "markers", "Line with Markers");
    const PIE: (&str, &str, &str) = ("pie", "", "Pie");
    const DOUGHNUT: (&str, &str, &str) = ("doughnut", "", "Doughnut");
    const AREA: (&str, &str, &str) = ("area", "", "Area");
    const SCATTER: (&str, &str, &str) = ("scatter", "", "Scatter");
    const STACKED_COLUMN: (&str, &str, &str) = ("column", "stacked", "Stacked Column");
    const STACKED_BAR: (&str, &str, &str) = ("bar", "stacked", "Stacked Bar");
    let mut out = Vec::new();
    if series.len() == 2 && !labelled && !by_rows {
        out.extend([SCATTER, LINE_MARKERS, COLUMN]);
    } else if series.len() == 1 {
        if points > 12 {
            out.extend([LINE, COLUMN, AREA]);
        } else {
            out.extend([COLUMN, BAR]);
            if non_negative && points >= 2 {
                out.extend([PIE, DOUGHNUT]);
            }
            out.push(LINE_MARKERS);
        }
    } else if points > 12 {
        out.extend([LINE, COLUMN, AREA, STACKED_COLUMN]);
    } else {
        out.extend([COLUMN, BAR, STACKED_COLUMN, LINE_MARKERS, STACKED_BAR]);
    }
    Ok(out)
}

/// The chart `insert.chart` would insert for these params, without inserting it: the sheet it
/// goes on and the chart (previews in the Recommended Charts dialog).
pub fn build_chart(s: &Session, p: &Json) -> Result<(usize, Chart)> {
    let areas = chart_areas(s, p)?;
    if areas.iter().fold(0_u64, |count, area| count.saturating_add(area.count())) > MAX_CHART_CELLS {
        return Err(bad("insert.chart", "range too large for a chart"));
    }
    let mut t = str_param(p, "type").unwrap_or("column").to_string();
    let mut sub = str_param(p, "subtype").unwrap_or("").to_string();
    if t == "auto" {
        let first = recommend_charts(s, p)?.into_iter().next().unwrap_or(("column", "", ""));
        t = first.0.into();
        sub = first.1.into();
    }
    let sheet = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let kind = chart_kind(&t, &sub);
    let (bounds, by_rows, mut series) = series_from_areas(&d.wb, sh, &areas)?;
    if series.is_empty() {
        return Err(EngineError::Other("Select data for the chart first.".into()));
    }
    scatter_x_from_first(kind, &mut series);
    if matches!(kind, ChartKind::Treemap | ChartKind::Sunburst) && !by_rows {
        hierarchy_from_label_columns(sh, &mut series);
    }
    let id = d.wb.next_object_id();
    let at = cell_param_on(s, p, "at", sheet)?.unwrap_or_else(|| CellRef::new(bounds.start.row, bounds.end.col + 2));
    // Excel gives a new chart an automatic title: the series name while there is one series, else
    // Chart Title (グラフ タイトル), kept up to date as series come and go. The chartex kinds
    // (histogram, waterfall…) get that text as their title.
    let explicit = str_param(p, "title").map(str::to_string);
    let auto_title = explicit.is_none() && !is_chartex_kind(kind);
    let title = explicit.or_else(|| {
        if auto_title {
            None
        } else if series.len() == 1 {
            series[0].name.as_ref().map(|n| gridcraft_calc::evaluate(&d.wb, sheet, at, n).display())
        } else {
            Some(s.prefs.chart_title().into())
        }
    });
    // As in Excel, a chart of one series has no legend (its title names the series); a pie still
    // names its slices, and a waterfall its increases, decreases and totals. A Pareto chart has
    // none either.
    let legend = if matches!(kind, ChartKind::Pie | ChartKind::Doughnut) {
        LegendPos::Right
    } else if kind == ChartKind::Pareto
        || series.len() == 1 && !matches!(kind, ChartKind::Waterfall | ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Funnel)
    {
        LegendPos::None
    } else {
        LegendPos::Bottom
    };
    let mut chart = Chart {
        id,
        kind,
        anchor: Anchor {
            cell: at,
            dx: 0.0,
            dy: 0.0,
            width: f64_param(p, "width").unwrap_or(480.0) as f32,
            height: f64_param(p, "height").unwrap_or(288.0) as f32,
            mode: anchor_mode_param(p).unwrap_or_default(),
        },
        title,
        series,
        legend,
        data_labels: false,
        data_table: None,
        gridlines: !matches!(kind, ChartKind::Pie | ChartKind::Doughnut | ChartKind::Treemap | ChartKind::Sunburst | ChartKind::Funnel),
        style: 1,
        hole_size: 75,
        first_slice_angle: 0,
        x_title: None,
        y_title: None,
        source: (areas.len() == 1).then(|| format!("{}!{}", gridcraft_formula::quote_sheet(&sh.name), bounds.a1())),
        by_rows,
        pivot: None,
        alt_text: Default::default(),
        label_parts: Default::default(),
        auto_title,
        title_overlay: false,
        chart_style: None,
        y2_title: None,
        bins: None,
        pivot_buttons: Default::default(),
    };
    if let Some(rows) = p.get("combo") {
        apply_combo(&mut chart, rows)?;
    }
    Ok((sheet, chart))
}

pub(super) fn insert_chart(s: &mut Session, p: &Json) -> Result<Json> {
    // As in Excel, a chart inserted from a cell of a PivotTable report is a PivotChart of it.
    if let Some(cell) = pivot_report_cell(s, p)? {
        let t = str_param(p, "type").filter(|t| *t != "auto").unwrap_or("column");
        return crate::cmd::pivot::insert_pivot_chart(s, &with(&with(p, "pivot", json!(cell)), "type", json!(t)));
    }
    let (sheet, chart) = build_chart(s, p)?;
    let id = chart.id;
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.charts.push(chart);
        Ok(json!({"chart": id}))
    })
}

/// The cell of a PivotTable report a new chart is made from (the range's first cell, else the
/// active cell), when the chart type can be a PivotChart; `None` otherwise.
fn pivot_report_cell(s: &Session, p: &Json) -> Result<Option<String>> {
    let t = str_param(p, "type").unwrap_or("column");
    let kind = chart_kind(t, str_param(p, "subtype").unwrap_or(""));
    // Kinds a PivotChart can't be (X Y, bubble, stock and the 2016 kinds) make an ordinary chart.
    if (is_chartex_kind(kind) || matches!(kind, ChartKind::Scatter | ChartKind::ScatterLines | ChartKind::Bubble | ChartKind::Stock)) && t != "auto" {
        return Ok(None);
    }
    let d = s.doc()?;
    let si = target_sheet(s, p)?;
    if si != d.wb.active_sheet() {
        return Ok(None);
    }
    let cell = if p.get("range").is_some() { target_range(s, p)?.start } else { d.selection.active };
    let in_report = d.wb.sheet(si).is_some_and(|sh| sh.pivots.iter().any(|pt| pt.last_range.is_some_and(|r| r.contains(cell))));
    Ok(in_report.then(|| cell.a1()))
}

fn find_chart(s: &Session, p: &Json) -> Result<(usize, usize)> {
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let sh = d.wb.sheet(sheet).ok_or(EngineError::NoDocument)?;
    let idx = match u32_param(p, "chart") {
        Some(id) => sh.charts.iter().position(|c| c.id == id),
        None => sh.charts.len().checked_sub(1),
    };
    idx.map(|i| (sheet, i)).ok_or_else(|| bad("chart", "no such chart"))
}

pub(super) fn chart_set(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ci) = find_chart(s, p)?;
    let at = cell_param_on(s, p, "at", si)?;
    let quartiles = p
        .get("quartiles")
        .map(|v| match v.as_str() {
            Some("exclusive") => Ok(gridcraft_model::QuartileMethod::Exclusive),
            Some("inclusive") => Ok(gridcraft_model::QuartileMethod::Inclusive),
            _ => Err(bad("quartiles", "expected exclusive or inclusive")),
        })
        .transpose()?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(si)?;
        let Some(c) = sh.charts.get_mut(ci) else { return Ok(Json::Null) };
        if let Some(t) = str_param(p, "type") {
            let kind = chart_kind(t, str_param(p, "subtype").unwrap_or(""));
            // Another type has another Chart Styles gallery: Excel starts it at Style 1.
            if gridcraft_model::chart_style_family(kind) != gridcraft_model::chart_style_family(c.kind) {
                c.chart_style = None;
            }
            // A new type (other than a combo) applies to every series, as choosing it did before
            // series kept their own: their markers or lines from a file go with the old type, and
            // per-series axes belong to combo charts.
            if kind != c.kind && kind != ChartKind::Combo {
                for series in &mut c.series {
                    series.kind = None;
                    series.secondary = false;
                }
            }
            c.kind = kind;
        }
        if let Some(rows) = p.get("combo") {
            apply_combo(c, rows)?;
        }
        if (p.get("type").is_some() || p.get("combo").is_some()) && !c.supports_data_table() {
            c.data_table = None;
        }
        update_data_table(c, p, bool_param(p, "dataTable"))?;
        if let Some(method) = quartiles {
            for series in &mut c.series {
                series.quartiles = method;
            }
        }
        if let Some(t) = p.get("title") {
            // Typed text replaces the automatic title (it no longer follows the series).
            c.title = t.as_str().map(str::to_string);
            c.auto_title = false;
        }
        if bool_param(p, "autoTitle") == Some(true) {
            c.title = None;
            c.auto_title = true;
        }
        if let Some(l) = str_param(p, "legend") {
            c.legend = match l {
                "none" => LegendPos::None,
                "top" => LegendPos::Top,
                "left" => LegendPos::Left,
                "right" => LegendPos::Right,
                _ => LegendPos::Bottom,
            };
        }
        if let Some(v) = bool_param(p, "dataLabels") {
            c.data_labels = v;
        }
        if let Some(v) = bool_param(p, "gridlines") {
            c.gridlines = v;
        }
        if let Some(v) = p.get("style") {
            // Chart Design ▸ Chart Styles: Style n of the chart type's gallery.
            let (first, count) =
                gridcraft_model::chart_style_family(c.kind).ok_or_else(|| bad("chart.set", "this chart type has no Chart Styles gallery"))?;
            let n =
                v.as_u64().filter(|n| (1..=u64::from(count)).contains(n)).ok_or_else(|| bad("chart.set", format!("`style` must be 1 to {count}")))?;
            c.chart_style = Some(first + n as u32 - 1);
        }
        if let Some(pos) = str_param(p, "titlePosition") {
            c.title_overlay = match pos {
                "above" => false,
                "overlay" => true,
                _ => return Err(bad("chart.set", "`titlePosition` must be above or overlay")),
            };
        }
        if let Some(v) = u32_param(p, "holeSize") {
            c.hole_size = v.clamp(10, 90) as u8;
        }
        if let Some(v) = u32_param(p, "firstSliceAngle") {
            c.first_slice_angle = (v % 360) as u16;
        }
        if let Some(t) = p.get("xTitle") {
            c.x_title = t.as_str().map(str::to_string);
        }
        if let Some(t) = p.get("yTitle") {
            c.y_title = t.as_str().map(str::to_string);
        }
        if let Some(t) = p.get("y2Title") {
            c.y2_title = t.as_str().map(str::to_string);
        }
        apply_bins(c, p)?;
        if let Some(at) = at {
            c.anchor.cell = at;
        }
        if let Some(w) = f64_param(p, "width") {
            c.anchor.width = w.clamp(20.0, size_cap(c.anchor.width)) as f32;
        }
        if let Some(h) = f64_param(p, "height") {
            c.anchor.height = h.clamp(20.0, size_cap(c.anchor.height)) as f32;
        }
        if let Some(v) = f64_param(p, "dx") {
            c.anchor.dx = v as f32;
        }
        if let Some(v) = f64_param(p, "dy") {
            c.anchor.dy = v as f32;
        }
        Ok(Json::Null)
    })
}

/// Format Axis ▸ Bins of a histogram: `bins: "auto"` (automatic, no cut-offs), `binWidth` or
/// `binCount` (each replaces the other), `overflow` and `underflow` (a number, or null for none).
fn apply_bins(c: &mut Chart, p: &Json) -> Result<()> {
    const KEYS: [&str; 5] = ["bins", "binWidth", "binCount", "overflow", "underflow"];
    if !KEYS.iter().any(|k| p.get(*k).is_some()) {
        return Ok(());
    }
    if c.kind != ChartKind::Histogram {
        return Err(bad("chart.set", "bins belong to a histogram"));
    }
    let mut b = if str_param(p, "bins") == Some("auto") { Default::default() } else { c.bins.unwrap_or_default() };
    let num = |k: &str| -> Result<Option<Option<f64>>> {
        match p.get(k) {
            None => Ok(None),
            Some(Json::Null) => Ok(Some(None)),
            Some(v) => {
                v.as_f64().filter(|x| x.is_finite()).map(|x| Some(Some(x))).ok_or_else(|| bad("chart.set", format!("`{k}` must be a number or null")))
            }
        }
    };
    if let Some(w) = num("binWidth")? {
        if w.is_some_and(|w| w <= 0.0) {
            return Err(bad("chart.set", "`binWidth` must be more than 0"));
        }
        b.width = w;
        b.count = None;
    }
    if let Some(n) = num("binCount")? {
        b.count = match n {
            Some(n) if n >= 1.0 && n <= f64::from(gridcraft_model::HistogramBins::MAX_COUNT) => Some(n.round() as u32),
            Some(_) => return Err(bad("chart.set", "`binCount` must be 1 to 1000")),
            None => None,
        };
        b.width = None;
    }
    if let Some(v) = num("overflow")? {
        b.overflow = v;
    }
    if let Some(v) = num("underflow")? {
        b.underflow = v;
    }
    c.bins = (b != gridcraft_model::HistogramBins::default()).then_some(b);
    Ok(())
}

/// The chart type of one series of a combo chart: column, line and area, as Excel's Combo
/// rows offer for an ordinary chart. `None` for any other type.
pub fn combo_series_kind(t: &str, sub: &str) -> Option<ChartKind> {
    matches!(t, "column" | "line" | "area").then(|| chart_kind(t, sub))
}

/// Makes `c` a combo chart, each series keeping the type it is drawn as. Fails for a chart whose
/// series can't share an axis with a column, line or area (pie, scatter, histogram…).
pub(crate) fn make_combo(c: &mut Chart) -> Result<()> {
    if c.kind == ChartKind::Combo {
        return Ok(());
    }
    let kind = c.kind;
    let combinable = matches!(
        kind,
        ChartKind::ColumnClustered
            | ChartKind::ColumnStacked
            | ChartKind::ColumnStacked100
            | ChartKind::Line
            | ChartKind::LineMarkers
            | ChartKind::LineStacked
            | ChartKind::Area
            | ChartKind::AreaStacked
            | ChartKind::AreaStacked100
    );
    if !combinable {
        return Err(bad("chart", "a secondary axis or per-series chart type needs a column, line, area or combo chart"));
    }
    for series in &mut c.series {
        series.kind = Some(kind);
    }
    c.kind = ChartKind::Combo;
    Ok(())
}

/// Change Chart Type ▸ Combo: one `{type?, subtype?, secondary?}` row per series, in order (rows
/// left out keep what they have). Makes the chart a combo chart.
pub(crate) fn apply_combo(c: &mut Chart, rows: &Json) -> Result<()> {
    let rows = rows.as_array().ok_or_else(|| bad("chart", "`combo` must be a list of {type, subtype?, secondary?}"))?;
    if rows.len() > c.series.len() {
        return Err(bad("chart", "`combo` has more rows than the chart has series"));
    }
    let mut kinds = Vec::with_capacity(rows.len());
    for row in rows {
        let kind = match str_param(row, "type") {
            Some(t) => Some(
                combo_series_kind(t, str_param(row, "subtype").unwrap_or(""))
                    .ok_or_else(|| bad("chart", "a combo series type must be column, line or area"))?,
            ),
            None => None,
        };
        if row.get("secondary").is_some_and(|v| !v.is_boolean()) {
            return Err(bad("chart", "`secondary` must be a boolean"));
        }
        kinds.push((kind, bool_param(row, "secondary")));
    }
    if c.kind != ChartKind::Combo {
        if make_combo(c).is_err() {
            // Another type (pie, bar…) becomes Excel's default combination: a column, then lines.
            for (i, series) in c.series.iter_mut().enumerate() {
                series.kind = Some(if i == 0 { ChartKind::ColumnClustered } else { ChartKind::Line });
                series.secondary = false;
            }
            c.kind = ChartKind::Combo;
        }
    } else {
        // Spell out the kinds series without one are drawn as, so changing one row leaves the others as they look.
        let drawn: Vec<ChartKind> = c.series_kinds();
        for (series, kind) in c.series.iter_mut().zip(drawn) {
            series.kind = Some(kind);
        }
    }
    for (series, (kind, secondary)) in c.series.iter_mut().zip(kinds) {
        if let Some(k) = kind {
            series.kind = Some(k);
        }
        if let Some(v) = secondary {
            series.secondary = v;
        }
    }
    Ok(())
}

/// Shared by Chart Properties and Add Chart Element; no separate UI state.
pub(crate) fn update_data_table(c: &mut Chart, p: &Json, on: Option<bool>) -> Result<()> {
    if p.get("dataTable").is_some_and(|v| !v.is_boolean()) {
        return Err(bad("chart", "`dataTable` must be a boolean"));
    }
    if on == Some(false) {
        c.data_table = None;
        return Ok(());
    }
    let fields = ["dataTableKeys", "dataTableHorizontalBorder", "dataTableVerticalBorder", "dataTableOutline"];
    if on == Some(true) || fields.iter().any(|k| p.get(k).is_some()) {
        if !c.supports_data_table() {
            return Err(bad("chart", "data tables need a column, bar, line, area or compatible combo chart"));
        }
        let table = c.data_table.get_or_insert_with(Default::default);
        for (key, value) in
            fields.into_iter().zip([&mut table.show_keys, &mut table.horizontal_border, &mut table.vertical_border, &mut table.outline])
        {
            if let Some(v) = p.get(key) {
                *value = v.as_bool().ok_or_else(|| bad("chart", format!("`{key}` must be a boolean")))?;
            }
        }
    }
    Ok(())
}

pub(super) fn chart_switch(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ci) = find_chart(s, p)?;
    edit(s, |cx| {
        let Some(sh) = cx.wb.sheet(si) else { return Ok(Json::Null) };
        let Some(c) = sh.charts.get(ci) else { return Ok(Json::Null) };
        // Charts read from a file have no source range: take the block their series span.
        let Some((src, by_rows)) = c.source.clone().map(|s| (s, c.by_rows)).or_else(|| series_block(&c.series)) else { return Ok(Json::Null) };
        let (sheet_name, body) = split_sheet(&src);
        let src_sheet = sheet_name.and_then(|n| cx.wb.sheet_index(&n)).unwrap_or(si);
        let Some(mut r) = RangeRef::parse(body) else { return Ok(Json::Null) };
        let Some(ssh) = cx.wb.sheet(src_sheet) else { return Ok(Json::Null) };
        // Whole-column/row references (common in files) span a million cells: clip the block's
        // far edges to the cells in use, then refuse anything still too large to chart.
        if let Some(used) = ssh.used_range() {
            r.end.row = r.end.row.min(used.end.row).max(r.start.row);
            r.end.col = r.end.col.min(used.end.col).max(r.start.col);
        }
        if r.count() > MAX_CHART_CELLS {
            return Err(bad("chart.switchRowColumn", "range too large for a chart"));
        }
        let by_rows = !by_rows;
        let series = series_from_range(&cx.wb, ssh, r, by_rows);
        if let Some(c) = cx.sheet_mut(si)?.charts.get_mut(ci) {
            c.source.get_or_insert(src);
            c.by_rows = by_rows;
            c.series = series;
            scatter_x_from_first(c.kind, &mut c.series);
        }
        Ok(Json::Null)
    })
}

/// The block a chart's series come from, and whether each series is a row of it: the bounding
/// range of the series names, categories and values, when they're all references to one sheet.
pub(crate) fn series_block(series: &[Series]) -> Option<(String, bool)> {
    let mut sheet: Option<String> = None;
    let mut bounds: Option<RangeRef> = None;
    let mut rows = 0;
    for s in series {
        for (i, f) in [Some(&s.values), s.categories.as_ref(), s.name.as_ref()].into_iter().flatten().enumerate() {
            let Ok(gridcraft_formula::Expr::Ref(r)) = gridcraft_formula::parse(f) else { return None };
            let gridcraft_formula::SheetSel::Named(n) = &r.sheet else { return None };
            if !sheet.get_or_insert_with(|| n.clone()).eq_ignore_ascii_case(n) {
                return None;
            }
            let range = r.range();
            if i == 0 && range.height() == 1 && range.width() > 1 {
                rows += 1;
            }
            bounds = Some(bounds.map_or(range, |b| b.union(&range)));
        }
    }
    Some((format!("{}!{}", gridcraft_formula::quote_sheet(&sheet?), bounds?.a1()), rows > 0 && rows == series.len()))
}

pub(super) fn chart_delete(s: &mut Session, p: &Json) -> Result<Json> {
    let (si, ci) = find_chart(s, p)?;
    edit(s, |cx| {
        cx.sheet_mut(si)?.charts.remove(ci);
        Ok(Json::Null)
    })
}
