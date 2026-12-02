use super::{
    Cell, CellRef, EngineError, HashMap, Json, RangeRef, Result, Session, StyleId, Value, bad, bool_param, edit, json, parse_range, str_param,
};

// ---------------------------------------------------------------- consolidate

#[derive(Clone, Copy, Debug, Default)]
struct Agg {
    count: u64,
    nums: u64,
    sum: f64,
    product: f64,
    min: f64,
    max: f64,
    /// Running mean and sum of squared deviations of the numbers (Welford), for the deviations
    /// and variances: summing squares instead loses every digit on large, close values.
    mean: f64,
    m2: f64,
}

impl Agg {
    fn add(&mut self, v: &Value) {
        if v.is_empty() {
            return;
        }
        self.count += 1;
        if let Value::Number(n) = v {
            if self.nums == 0 {
                self.min = *n;
                self.max = *n;
                self.product = 1.0;
            }
            self.nums += 1;
            self.sum += n;
            self.product *= n;
            self.min = self.min.min(*n);
            self.max = self.max.max(*n);
            let d = n - self.mean;
            self.mean += d / self.nums as f64;
            self.m2 += d * (n - self.mean);
        }
    }
    fn result(&self, func: &str) -> Value {
        match func {
            "count" => Value::number(self.count as f64),
            "countNums" => Value::number(self.nums as f64),
            "average" => {
                if self.nums == 0 {
                    Value::Error(gridcraft_core::CellError::Div0)
                } else {
                    Value::number(self.sum / self.nums as f64)
                }
            }
            "max" => Value::number(if self.nums == 0 { 0.0 } else { self.max }),
            "min" => Value::number(if self.nums == 0 { 0.0 } else { self.min }),
            "product" => Value::number(if self.nums == 0 { 0.0 } else { self.product }),
            // The sample statistics need two numbers and the population ones one, as STDEV and
            // STDEVP do; fewer is #DIV/0!.
            "stdDev" | "var" if self.nums < 2 => Value::Error(gridcraft_core::CellError::Div0),
            "stdDevP" | "varP" if self.nums == 0 => Value::Error(gridcraft_core::CellError::Div0),
            "stdDev" => Value::number((self.m2 / (self.nums - 1) as f64).sqrt()),
            "stdDevP" => Value::number((self.m2 / self.nums as f64).sqrt()),
            "var" => Value::number(self.m2 / (self.nums - 1) as f64),
            "varP" => Value::number(self.m2 / self.nums as f64),
            _ => Value::number(self.sum),
        }
    }
}

/// A row/column key: a position or a label (matched case-insensitively).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Key {
    Pos(u32),
    Label(String),
}

/// The functions Consolidate summarizes with, in the order of Excel's Function list: `function`
/// takes one of these names.
const FUNCTIONS: [&str; 11] = ["sum", "count", "average", "max", "min", "product", "countNums", "stdDev", "stdDevP", "var", "varP"];

const MAX_CONSOLIDATE_CELLS: u64 = 5_000_000;

/// The cells a consolidated table writes: every row key meets every column key, plus a label for
/// each key on the sides that have labels.
/// With links: what each source puts in each (row key, column key), as (sheet index in the sources, sheet, cell).
type Linked = HashMap<(usize, usize), Vec<(usize, usize, CellRef)>>;

fn output_cells(rows: usize, cols: usize, top: bool, left: bool) -> u64 {
    let (r, c) = (rows as u64, cols as u64);
    r.saturating_mul(c).saturating_add(if top { c } else { 0 }).saturating_add(if left { r } else { 0 })
}

#[cfg(test)]
#[test]
fn the_output_limit_counts_label_cells() {
    // A million row keys and four column keys are 4 million cells, 5 million with the row labels.
    assert_eq!(output_cells(1_000_000, 4, false, false), 4_000_000);
    assert_eq!(output_cells(1_000_000, 4, false, true), 5_000_000);
    assert!(output_cells(1_000_000, 5, false, true) > MAX_CONSOLIDATE_CELLS);
    assert_eq!(output_cells(3, 2, true, true), 6 + 2 + 3);
    assert_eq!(output_cells(usize::MAX, usize::MAX, true, true), u64::MAX);
}

pub(super) fn consolidate(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "data.consolidate";
    let given = str_param(p, "function").unwrap_or("sum");
    // Names match in any case (`countnums`, `StdDev`), as Excel's own function names do.
    let Some(func) = FUNCTIONS.iter().find(|f| f.eq_ignore_ascii_case(given)).map(|f| f.to_string()) else {
        return Err(bad(CMD, format!("unknown function `{given}`")));
    };
    let top = bool_param(p, "topRow").unwrap_or(false);
    let left = bool_param(p, "leftColumn").unwrap_or(false);
    let links = bool_param(p, "links").unwrap_or(false);
    let d = s.doc()?;
    let srcs: Vec<String> = p
        .get("sources")
        .and_then(Json::as_array)
        .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
        .or_else(|| str_param(p, "sources").map(|t| t.split(';').map(str::to_string).collect()))
        .unwrap_or_default();
    if srcs.is_empty() {
        return Err(bad(CMD, "give at least one source range in `sources`"));
    }
    if srcs.len() > 255 {
        return Err(bad(CMD, "too many sources (255 max)"));
    }
    let (dsi, dest) = match str_param(p, "destination") {
        Some(t) => {
            let (si, r) = parse_range(&d.wb, t, CMD)?;
            (si, r.start)
        }
        None => (d.wb.active_sheet(), d.selection.active),
    };
    // Keys in first-seen order, each with its index: a lookup is one probe, not a scan.
    let mut row_keys: Vec<Key> = Vec::new();
    let mut col_keys: Vec<Key> = Vec::new();
    let mut row_index: HashMap<Key, usize> = HashMap::new();
    let mut col_index: HashMap<Key, usize> = HashMap::new();
    let mut row_label: HashMap<Key, String> = HashMap::new();
    let mut col_label: HashMap<Key, String> = HashMap::new();
    let mut aggs: HashMap<(usize, usize), Agg> = HashMap::new();
    // With links: what each source puts in each row key, as (column key, sheet, cell).
    let mut linked: Linked = HashMap::new();
    let mut total: u64 = 0;
    let index_of = |keys: &mut Vec<Key>, index: &mut HashMap<Key, usize>, k: Key| -> usize {
        *index.entry(k).or_insert_with_key(|k| {
            keys.push(k.clone());
            keys.len() - 1
        })
    };
    for (src, t) in srcs.iter().enumerate() {
        let (si, r) = parse_range(&d.wb, t, CMD)?;
        // Excel's rule: a linked formula on the destination sheet would read the table it is in.
        if links && si == dsi {
            return Err(EngineError::Other(SAME_SHEET_LINKS.into()));
        }
        total = total.saturating_add(r.count());
        if total > MAX_CONSOLIDATE_CELLS {
            return Err(bad(CMD, "the sources are too large"));
        }
        let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
        let r0 = r.start.row + top as u32;
        let c0 = r.start.col + left as u32;
        if r0 > r.end.row || c0 > r.end.col {
            continue;
        }
        let label = |c: CellRef| crate::display::cell_text(&d.wb, sh, c).trim().to_string();
        // Column keys of this source.
        let mut cols: Vec<(u32, usize)> = Vec::new();
        for col in c0..=r.end.col {
            let k = if top {
                let l = label(CellRef::new(r.start.row, col));
                if l.is_empty() {
                    continue;
                }
                let k = Key::Label(l.to_lowercase());
                col_label.entry(k.clone()).or_insert(l);
                k
            } else {
                Key::Pos(col - c0)
            };
            cols.push((col, index_of(&mut col_keys, &mut col_index, k)));
        }
        for row in r0..=r.end.row {
            let k = if left {
                let l = label(CellRef::new(row, r.start.col));
                if l.is_empty() {
                    continue;
                }
                let k = Key::Label(l.to_lowercase());
                row_label.entry(k.clone()).or_insert(l);
                k
            } else {
                Key::Pos(row - r0)
            };
            let ri = index_of(&mut row_keys, &mut row_index, k);
            for (col, ci) in &cols {
                aggs.entry((ri, *ci)).or_default().add(&sh.value(CellRef::new(row, *col)));
                if links {
                    linked.entry((ri, src)).or_default().push((*ci, si, CellRef::new(row, *col)));
                }
            }
        }
    }
    if links {
        let book = d.display_title();
        let book = book.rsplit_once('.').map_or(book.as_str(), |(stem, _)| stem).to_string();
        let names: Vec<String> = d.wb.sheets.iter().map(|sh| gridcraft_core::quote_sheet(&sh.name)).collect();
        let plan = LinkPlan { dsi, dest, top, left, func: &func, book, names };
        return write_links(s, plan, &row_keys, &col_keys, &row_label, &col_label, srcs.len(), &linked);
    }
    let (out_r0, out_c0) = (dest.row + top as u32, dest.col + left as u32);
    if out_r0 as u64 + row_keys.len() as u64 > gridcraft_core::MAX_ROWS as u64
        || out_c0 as u64 + col_keys.len() as u64 > gridcraft_core::MAX_COLS as u64
    {
        return Err(EngineError::Other("The consolidated data doesn't fit below and right of the destination.".into()));
    }
    if output_cells(row_keys.len(), col_keys.len(), top, left) > MAX_CONSOLIDATE_CELLS {
        return Err(bad(CMD, "the consolidated table would be too large"));
    }
    let mut cells: Vec<(CellRef, Value)> = Vec::new();
    if top {
        for (ci, k) in col_keys.iter().enumerate() {
            cells.push((CellRef::new(dest.row, out_c0 + ci as u32), Value::text(col_label.get(k).cloned().unwrap_or_default())));
        }
    }
    if left {
        for (ri, k) in row_keys.iter().enumerate() {
            cells.push((CellRef::new(out_r0 + ri as u32, dest.col), Value::text(row_label.get(k).cloned().unwrap_or_default())));
        }
    }
    for ri in 0..row_keys.len() {
        for ci in 0..col_keys.len() {
            let v = aggs.get(&(ri, ci)).map(|a| if a.count == 0 { Value::Empty } else { a.result(&func) }).unwrap_or_default();
            cells.push((CellRef::new(out_r0 + ri as u32, out_c0 + ci as u32), v));
        }
    }
    let end = CellRef::new(
        (out_r0 + row_keys.len() as u32).saturating_sub(1).max(dest.row),
        (out_c0 + col_keys.len() as u32).saturating_sub(1).max(dest.col),
    );
    edit(s, |cx| {
        for (c, v) in cells {
            let sh = cx.sheet_mut(dsi)?;
            let style = sh.style_id(c);
            if v.is_empty() && style == StyleId::DEFAULT {
                sh.remove_cell(c);
            } else {
                sh.set_cell(c, Cell { value: v, formula: None, style, py: None });
            }
            cx.touch(dsi, c);
        }
        Ok(())
    })?;
    Ok(json!({"range": RangeRef::new(dest, end).a1(), "rows": row_keys.len(), "columns": col_keys.len()}))
}

/// Why Create links to source data refuses a source on the destination sheet.
pub(crate) const SAME_SHEET_LINKS: &str = "Links can't be created to source data on the same sheet as the consolidated data.";

/// Where and how a linked consolidation is written.
struct LinkPlan<'a> {
    dsi: usize,
    dest: CellRef,
    top: bool,
    left: bool,
    func: &'a str,
    /// The workbook's name, written beside each source's detail row as Excel does.
    book: String,
    /// Each sheet's name as a reference writes it.
    names: Vec<String>,
}

/// Create links to source data, as Excel writes it: under each row key, one detail row per source
/// that has the key, each cell a link (`=East!$B$2`) to the source cell, then the key's summary
/// row with the function over those detail rows (`=SUM(C2:C3)`). The detail rows are an outline
/// group, collapsed so only the summaries show. With labels in the left column, the column after
/// them holds the workbook's name on each detail row and the values start one column further on.
#[allow(clippy::too_many_arguments)]
fn write_links(
    s: &mut Session,
    plan: LinkPlan,
    row_keys: &[Key],
    col_keys: &[Key],
    row_label: &HashMap<Key, String>,
    col_label: &HashMap<Key, String>,
    sources: usize,
    linked: &Linked,
) -> Result<Json> {
    const CMD: &str = "data.consolidate";
    let LinkPlan { dsi, dest, top, left, func, book, names } = plan;
    let name = match func {
        "count" => "COUNTA",
        "countNums" => "COUNT",
        "stdDev" => "STDEV",
        "stdDevP" => "STDEVP",
        "var" => "VAR",
        "varP" => "VARP",
        "average" => "AVERAGE",
        "max" => "MAX",
        "min" => "MIN",
        "product" => "PRODUCT",
        _ => "SUM",
    };
    let out_c0 = dest.col + if left { 2 } else { 0 };
    let first_row = dest.row + top as u32;
    let details: Vec<Vec<usize>> = (0..row_keys.len()).map(|ri| (0..sources).filter(|src| linked.contains_key(&(ri, *src))).collect()).collect();
    let rows: u64 = details.iter().map(|d| d.len() as u64 + 1).sum();
    if first_row as u64 + rows > gridcraft_core::MAX_ROWS as u64 || out_c0 as u64 + col_keys.len() as u64 > gridcraft_core::MAX_COLS as u64 {
        return Err(EngineError::Other("The consolidated data doesn't fit below and right of the destination.".into()));
    }
    if rows.saturating_mul(col_keys.len() as u64 + 2) > MAX_CONSOLIDATE_CELLS {
        return Err(bad(CMD, "the consolidated table would be too large"));
    }
    // The summary rows sit below their detail, so the outline must read summaries below.
    if !s.doc()?.wb.sheet(dsi).ok_or(EngineError::NoDocument)?.summary_below {
        s.execute("data.outlineSettings", json!({"sheet": dsi, "summaryBelow": true}))?;
    }
    let formula = |text: String| Cell {
        value: Value::Empty,
        formula: Some(std::sync::Arc::new(gridcraft_model::Formula::new(&text))),
        style: StyleId::DEFAULT,
        py: None,
    };
    let mut cells: Vec<(CellRef, Cell)> = Vec::new();
    let mut groups: Vec<(u32, u32)> = Vec::new();
    if top {
        for (ci, k) in col_keys.iter().enumerate() {
            let text = Value::text(col_label.get(k).cloned().unwrap_or_default());
            cells.push((CellRef::new(dest.row, out_c0 + ci as u32), Cell { value: text, ..Cell::default() }));
        }
    }
    let mut row = first_row;
    for (ri, srcs) in details.iter().enumerate() {
        let start = row;
        for src in srcs {
            if left {
                cells.push((CellRef::new(row, dest.col + 1), Cell { value: Value::text(book.clone()), ..Cell::default() }));
            }
            for (ci, si, at) in &linked[&(ri, *src)] {
                let target = format!("={}!${}${}", names[*si], gridcraft_core::col_to_letters(at.col), at.row + 1);
                cells.push((CellRef::new(row, out_c0 + *ci as u32), formula(target)));
            }
            row += 1;
        }
        if left {
            let text = Value::text(row_label.get(&row_keys[ri]).cloned().unwrap_or_default());
            cells.push((CellRef::new(row, dest.col), Cell { value: text, ..Cell::default() }));
        }
        if row > start {
            for ci in 0..col_keys.len() {
                let col = gridcraft_core::col_to_letters(out_c0 + ci as u32);
                cells.push((CellRef::new(row, out_c0 + ci as u32), formula(format!("={name}({col}{}:{col}{})", start + 1, row))));
            }
            groups.push((start, row - 1));
        }
        row += 1;
    }
    let end = CellRef::new(row.saturating_sub(1).max(dest.row), (out_c0 + col_keys.len() as u32).saturating_sub(1).max(dest.col));
    edit(s, |cx| {
        let sh = cx.sheet_mut(dsi)?;
        for (c, mut cell) in cells.iter().cloned() {
            cell.style = sh.style_id(c);
            sh.set_cell(c, cell);
        }
        for (a, b) in &groups {
            for i in *a..=*b {
                let e = sh.rows.entry(i).or_default();
                e.outline = (e.outline + 1).min(crate::outline::MAX_LEVEL);
                e.hidden = true;
            }
            sh.rows.entry(b + 1).or_default().collapsed = true;
        }
        for (c, _) in &cells {
            cx.touch(dsi, *c);
        }
        cx.structural = true;
        Ok(())
    })?;
    Ok(json!({"range": RangeRef::new(dest, end).a1(), "rows": row_keys.len(), "columns": col_keys.len(), "links": true}))
}
