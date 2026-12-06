//! Fill: copy, AutoFill series (numbers, dates, weekdays, months, text with numbers, custom
//! lists), Series dialog and Flash Fill.

use std::sync::Arc;

use gridcraft_core::date::{MONTHS, WEEKDAYS, datetime_from_serial, days_in_month, serial_from_ymd};
use gridcraft_core::{CellRef, RangeRef, Value};
use gridcraft_model::{Cell, Formula, Workbook};
use gridcraft_numfmt::{FormatKind, NumberFormat};

use crate::Result;
use crate::cmd::Ctx;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMode {
    Series,
    /// The Ctrl+drag fill: the opposite of a plain drag. A lone number fills a
    /// series stepping by 1; anything a plain drag would extend is copied.
    Alternate,
    Copy,
    Formats,
    /// Fill Without Formatting: extends like a plain drag, the targets keep their formats.
    ValuesOnly,
    /// Fill Series from the right-drag menu: extends like a plain drag, and a lone number counts up.
    Extend,
    /// Fill Days, Fill Weekdays, Fill Months or Fill Years: a source of dates steps by that unit.
    /// A lone date steps by one unit; two or more step by the difference between the first two,
    /// counted in that unit (one unit when they fall in the same one). A source that isn't dates
    /// extends like a plain drag.
    Dates(DateUnit),
    /// Linear Trend: the targets continue the least-squares line (y = mx + b) through the source's
    /// numbers. The source keeps its values.
    LinearTrend,
    /// Growth Trend: the targets continue the exponential curve (y = b·m^x) fitted to the source's
    /// numbers. The source keeps its values.
    GrowthTrend,
}

/// The step of a [`FillMode::Dates`] fill.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DateUnit {
    Day,
    /// Monday to Friday: Saturday and Sunday are skipped.
    Weekday,
    Month,
    Year,
}

impl FillMode {
    /// The modes that continue the source's series rather than copy it.
    fn extends_series(self) -> bool {
        matches!(self, FillMode::Series | FillMode::Extend | FillMode::ValuesOnly | FillMode::Dates(_))
    }
}

/// Whether a fill from `src` to `target` runs down or up the sheet rather than across it.
fn fills_vertically(src: RangeRef, target: RangeRef) -> bool {
    target.height() != src.height() || target.width() == src.width()
}

/// The numbers in each lane of `src` that a fill to `target` continues, or `None` when a source
/// cell is empty or holds text, a logical value, an error, a formula or Python code.
fn numeric_lanes(wb: &Workbook, sheet: usize, src: RangeRef, target: RangeRef) -> Option<Vec<Vec<f64>>> {
    let sh = wb.sheet(sheet)?;
    lane_cells(src, target).map(|lane| lane.map(|c| trend_number(sh, c)).collect()).collect()
}

/// The cells of each lane of `src` that a fill to `target` continues: each column when the fill
/// runs down or up the sheet, each row when it runs across.
fn lane_cells(src: RangeRef, target: RangeRef) -> impl Iterator<Item = impl Iterator<Item = CellRef>> {
    let vertical = fills_vertically(src, target);
    let (lanes, len) = if vertical { (src.start.col..=src.end.col, src.height()) } else { (src.start.row..=src.end.row, src.width()) };
    lanes.map(move |lane| (0..len).map(move |i| if vertical { CellRef::new(src.start.row + i, lane) } else { CellRef::new(lane, src.start.col + i) }))
}

/// The sign Growth Trend fits a lane's numbers by: 1 when they are all above zero, -1 when they
/// are all below zero, and `None` otherwise.
fn growth_sign(nums: impl IntoIterator<Item = f64>) -> Option<f64> {
    let (mut above, mut below) = (true, true);
    for y in nums {
        above &= y > 0.0;
        below &= y < 0.0;
    }
    if above {
        Some(1.0)
    } else if below {
        Some(-1.0)
    } else {
        None
    }
}

/// The number a trend fill reads from source cell `c`, or `None` when it is empty or holds text, a
/// logical value, an error, a formula or Python code.
fn trend_number(sh: &gridcraft_model::Sheet, c: CellRef) -> Option<f64> {
    let cell = sh.cell(c)?;
    if cell.formula.is_some() || cell.py.is_some() || !cell.value.is_number() {
        return None;
    }
    cell.value.as_f64()
}

/// Whether the fill menu offers Linear Trend (`growth` false) or Growth Trend (`growth` true) for a
/// fill from `src` to `target`: every source cell holds a number, and for Growth Trend the numbers
/// of each lane are all above zero or all below zero. A source or target larger than
/// [`MAX_FILL_CELLS`], or a target that doesn't hold the source in a corner, is refused by
/// `edit.autoFill`, so neither trend applies to it and no source cell is read.
pub fn trend_applies(wb: &Workbook, sheet: usize, src: RangeRef, target: RangeRef, growth: bool) -> bool {
    let (linear, growth_fits) = trends_that_apply(wb, sheet, src, target);
    if growth { growth_fits } else { linear }
}

/// [`trend_applies`] for both trends from one read of the source: (Linear Trend, Growth Trend). It
/// checks each cell's number and sign and fits nothing, so the menu does not wait on a fit.
pub fn trends_that_apply(wb: &Workbook, sheet: usize, src: RangeRef, target: RangeRef) -> (bool, bool) {
    if src.count() > MAX_FILL_CELLS || target.count() > MAX_FILL_CELLS || !holds_source_in_corner(src, target) {
        return (false, false);
    }
    let Some(sh) = wb.sheet(sheet) else { return (false, false) };
    let mut growth = true;
    // The lanes and the sign rule are the ones the fill uses (`numeric_lanes`, `Pattern::growth`).
    for lane in lane_cells(src, target) {
        let mut missing = false;
        let sign = growth_sign(lane.map_while(|c| {
            let y = trend_number(sh, c);
            missing |= y.is_none();
            y
        }));
        if missing {
            return (false, false);
        }
        growth &= sign.is_some();
    }
    (true, growth)
}

/// Whether a number format shows a calendar date (`YYYY-MM-DD` and `m/d/yyyy h:mm` do; `0 "days"`
/// and `h:mm` don't).
pub(crate) fn is_date_format(fmt: &str) -> bool {
    NumberFormat::parse(fmt).kind() == FormatKind::Date
}

/// Whether the first cell of `src` holds a date, so a fill from it can step by days, weekdays,
/// months or years: a number (not a formula) shown in a date format.
pub fn starts_with_date(wb: &Workbook, sheet: usize, src: RangeRef) -> bool {
    let Some(cell) = wb.sheet(sheet).and_then(|sh| sh.cell(src.start)) else { return false };
    cell.formula.is_none() && cell.value.is_number() && is_date_format(wb.styles.get(cell.style).num_fmt.as_str())
}

/// Built-in custom lists: Excel's own (English and Japanese weekdays and months, quarters, the
/// twelve branches and ten stems) and `Q1`..`Q4`. Japanese numbered entries come with ASCII and
/// full-width digits, each its own list, so a fill keeps the digits it starts from.
fn lists() -> Vec<Vec<String>> {
    let short_days: Vec<String> = WEEKDAYS.iter().map(|d| d.get(..3).unwrap_or(d).to_string()).collect();
    let short_months: Vec<String> = MONTHS.iter().map(|m| m.get(..3).unwrap_or(m).to_string()).collect();
    let words = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
    let wide = |n: u32| n.to_string().chars().map(|c| char::from_u32(c as u32 - '0' as u32 + '０' as u32).unwrap_or(c)).collect::<String>();
    let ja_days = words("日 月 火 水 木 金 土");
    vec![
        short_days,
        WEEKDAYS.iter().map(|s| s.to_string()).collect(),
        short_months,
        MONTHS.iter().map(|s| s.to_string()).collect(),
        vec!["Q1".into(), "Q2".into(), "Q3".into(), "Q4".into()],
        ja_days.iter().map(|d| format!("{d}曜日")).collect(),
        ja_days,
        (1..=12).map(|m| format!("{m}月")).collect(),
        (1..=12).map(|m| format!("{}月", wide(m))).collect(),
        words("一月 二月 三月 四月 五月 六月 七月 八月 九月 十月 十一月 十二月"),
        words("睦月 如月 弥生 卯月 皐月 水無月 文月 葉月 長月 神無月 霜月 師走"),
        (1..=4).map(|q| format!("第{q}四半期")).collect(),
        (1..=4).map(|q| format!("第{}四半期", wide(q))).collect(),
        words("子 丑 寅 卯 辰 巳 午 未 申 酉 戌 亥"),
        words("甲 乙 丙 丁 戊 己 庚 辛 壬 癸"),
    ]
}

/// The most cells one fill may write: the size cap the fill commands put on their ranges.
pub const MAX_FILL_CELLS: u64 = 5_000_000;

/// Whether `target` is a shape Excel's AutoFill accepts for `src`: it contains the source and the
/// source sits in one of its corners. Excel refuses a target that doesn't contain the source
/// (`2:3` into `A:A`, `H4:H9` into `D:F`) or holds it away from every corner (`H4:H9` into `H:H`).
pub fn holds_source_in_corner(src: RangeRef, target: RangeRef) -> bool {
    target.contains_range(&src)
        && (target.start.row == src.start.row || target.end.row == src.end.row)
        && (target.start.col == src.start.col || target.end.col == src.end.col)
}

/// Fills `target` (which contains `src` at one edge) from the pattern in `src`.
pub fn fill(cx: &mut Ctx, sheet: usize, src: RangeRef, target: RangeRef, mode: FillMode) -> Result<()> {
    fill_except(cx, sheet, src, target, mode, &std::collections::BTreeSet::new())
}

/// [`fill`], leaving the rows in `skip_rows` untouched (Fill Down over a filtered range).
pub fn fill_except(
    cx: &mut Ctx,
    sheet: usize,
    src: RangeRef,
    target: RangeRef,
    mode: FillMode,
    skip_rows: &std::collections::BTreeSet<u32>,
) -> Result<()> {
    let custom = cx.wb.custom_lists.clone();
    let Some(sh) = cx.wb.sheet(sheet) else { return Ok(()) };
    // Direction: down/up if target extends rows, else right/left.
    let vertical = fills_vertically(src, target);
    let forward = if vertical {
        target.end.row > src.end.row || target.start.row == src.start.row
    } else {
        target.end.col > src.end.col || target.start.col == src.start.col
    };
    // Every source lane writes one cell per step past the source: bound that product, not the
    // source and target separately (whole rows into whole columns was ~17 billion writes).
    let (lane_count, steps) = if vertical {
        let steps = if forward { target.end.row.saturating_sub(src.end.row) } else { src.start.row.saturating_sub(target.start.row) };
        (src.width(), steps)
    } else {
        let steps = if forward { target.end.col.saturating_sub(src.end.col) } else { src.start.col.saturating_sub(target.start.col) };
        (src.height(), steps)
    };
    if u64::from(lane_count).saturating_mul(u64::from(steps)) > MAX_FILL_CELLS {
        return Err(crate::EngineError::Other("The fill is too large.".into()));
    }
    // Linear Trend and Growth Trend fit each lane's numbers.
    let trends: Vec<Pattern> = match mode {
        FillMode::LinearTrend | FillMode::GrowthTrend => {
            let Some(lanes) = numeric_lanes(&cx.wb, sheet, src, target) else {
                return Err(crate::EngineError::Other("Linear Trend and Growth Trend need a number in every source cell.".into()));
            };
            let fit = |nums: &Vec<f64>| if mode == FillMode::GrowthTrend { Pattern::growth(nums) } else { Some(Pattern::linear(nums)) };
            let Some(trends) = lanes.iter().map(fit).collect() else {
                return Err(crate::EngineError::Other("Growth Trend needs numbers that are all above zero or all below zero.".into()));
            };
            trends
        }
        _ => Vec::new(),
    };
    let lanes: Vec<u32> = if vertical { (src.start.col..=src.end.col).collect() } else { (src.start.row..=src.end.row).collect() };
    let src_len = if vertical { src.height() } else { src.width() };
    let mut writes: Vec<(CellRef, Option<Cell>)> = Vec::new();
    let mut pictures = Vec::new();
    for (lane_i, lane) in lanes.into_iter().enumerate() {
        let src_cells: Vec<(CellRef, Option<Cell>)> = (0..src_len)
            .map(|i| {
                let c = if vertical { CellRef::new(src.start.row + i, lane) } else { CellRef::new(lane, src.start.col + i) };
                (c, sh.cell(c).cloned())
            })
            .collect();
        let mut targets: Vec<CellRef> = if vertical {
            let rows: Vec<u32> =
                if forward { (src.end.row + 1..=target.end.row).collect() } else { (target.start.row..src.start.row).rev().collect() };
            rows.into_iter().map(|r| CellRef::new(r, lane)).collect()
        } else {
            let cols: Vec<u32> =
                if forward { (src.end.col + 1..=target.end.col).collect() } else { (target.start.col..src.start.col).rev().collect() };
            cols.into_iter().map(|c| CellRef::new(lane, c)).collect()
        };
        targets.retain(|t| !skip_rows.contains(&t.row));
        let fmt = |c: &(CellRef, Option<Cell>)| cx.wb.styles.get(c.1.as_ref().map(|c| c.style).unwrap_or_default()).num_fmt.as_str();
        let pattern = if let Some(trend) = trends.get(lane_i) {
            trend.clone()
        } else if mode.extends_series() || mode == FillMode::Alternate {
            let first_fmt = src_cells.first().map(fmt).unwrap_or_default();
            let dates = match mode {
                FillMode::Dates(unit) => Pattern::dates(&src_cells, unit, cx.wb.date_system, first_fmt),
                _ => None,
            };
            let detected = dates.unwrap_or_else(|| Pattern::detect(&src_cells, &custom, cx.wb.date_system, first_fmt));
            match (mode, detected) {
                (FillMode::Alternate, p) | (FillMode::Extend, p @ Pattern::Copy) => p.alternate(&src_cells),
                (_, p) => p,
            }
        } else {
            Pattern::Copy
        };
        // A source with no common pattern (`Product 1`, `On backorder`): each cell continues its
        // own series, one step per repeat of the source.
        let per_cell: Vec<Pattern> = if mode.extends_series() && matches!(pattern, Pattern::Copy) && src_cells.len() > 1 {
            src_cells.iter().map(|c| Pattern::detect(std::slice::from_ref(c), &custom, cx.wb.date_system, fmt(c))).collect()
        } else {
            Vec::new()
        };
        for (k, t) in targets.iter().enumerate() {
            let step = k as i64 + 1;
            let idx = k % src_cells.len().max(1);
            let src_i = if forward { idx } else { src_cells.len() - 1 - idx };
            let (sc, scell) = src_cells.get(src_i).cloned().unwrap_or((src.start, None));
            let mut cell = scell.clone().unwrap_or_default();
            match mode {
                FillMode::Formats => {
                    let mut existing = sh.cell(*t).cloned().unwrap_or_default();
                    existing.style = cell.style;
                    writes.push((*t, Some(existing)));
                    continue;
                }
                FillMode::ValuesOnly
                | FillMode::Series
                | FillMode::Alternate
                | FillMode::Copy
                | FillMode::Extend
                | FillMode::Dates(_)
                | FillMode::LinearTrend
                | FillMode::GrowthTrend => {
                    let style = if mode == FillMode::ValuesOnly { sh.cell(*t).map(|c| c.style).unwrap_or_default() } else { cell.style };
                    if let Some(f) = &cell.formula {
                        if let Some(e) = f.expr() {
                            let shifted = gridcraft_formula::adjust::shift_relative(e, t.row as i64 - sc.row as i64, t.col as i64 - sc.col as i64);
                            cell.formula = Some(Arc::new(Formula::from_expr(shifted)));
                            cell.value = Value::Empty;
                        }
                    } else if cell.py.is_none()
                        && let Some(v) = match per_cell.get(src_i) {
                            Some(p) => p.value(k as i64 / src_cells.len() as i64 + 1, forward, 1),
                            None => pattern.value(step, forward, src_cells.len()),
                        }
                    {
                        cell.value = v;
                    }
                    cell.style = style;
                }
            }
            if let Some(picture) = sh.cell_pictures.get(&sc) {
                pictures.push((*t, picture.clone()));
            }
            writes.push((*t, if cell.is_blank() { None } else { Some(cell) }));
        }
    }
    let sh = cx.sheet_mut(sheet)?;
    for (c, cell) in &writes {
        match cell {
            Some(x) if mode == FillMode::Formats => sh.cells.set(*c, x.clone()),
            Some(x) => sh.set_cell(*c, x.clone()),
            None => {
                sh.remove_cell(*c);
            }
        }
    }
    sh.cell_pictures.extend(pictures);
    for (c, _) in writes {
        cx.touch(sheet, c);
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum Pattern {
    Copy,
    /// Linear numeric series: last value and step.
    Linear {
        last: f64,
        first: f64,
        step: f64,
    },
    /// Text with a trailing (or leading) number: `Item 1`, `Q1`.
    TextNum {
        prefix: String,
        suffix: String,
        last: i64,
        first: i64,
        step: i64,
        width: usize,
    },
    /// A position in a list (days, months, custom).
    List {
        list: Vec<String>,
        last: usize,
        first: usize,
        step: i64,
        upper: bool,
        lower: bool,
    },
    /// Dates stepping by months (same day each month) or years.
    Months {
        last: f64,
        first: f64,
        months: i64,
        sys: gridcraft_core::DateSystem,
    },
    /// Dates stepping by weekdays, skipping Saturday and Sunday.
    Weekdays {
        last: f64,
        first: f64,
        step: i64,
        sys: gridcraft_core::DateSystem,
    },
    /// Growth Trend, kept as logarithms so that a value the curve reaches is not lost to an
    /// overflow or underflow on the way: the logarithms of the fitted magnitudes at the source's
    /// last and first cells, the logarithm of the factor between neighboring cells, and the sign
    /// of every value (1 or -1).
    Growth {
        last: f64,
        first: f64,
        step: f64,
        sign: f64,
    },
}

impl Pattern {
    /// Linear Trend: the least-squares line through `nums`. A lone number is copied unchanged.
    fn linear(nums: &[f64]) -> Pattern {
        if nums.len() == 1 {
            return Pattern::Copy;
        }
        let (first, last, step) = least_squares(nums);
        Pattern::Linear { last, first, step }
    }

    /// The exponential curve y = b·m^x fitted to `nums` at positions 0, 1, 2… by least squares on
    /// the logarithms, as the GROWTH function fits positive numbers. Numbers below zero are fitted
    /// by their magnitudes and keep their sign. `None` when the numbers are not all above zero or
    /// all below zero. A lone number, or the same number repeated, is copied unchanged.
    fn growth(nums: &[f64]) -> Option<Pattern> {
        let sign = growth_sign(nums.iter().copied())?;
        if nums.windows(2).all(|w| w.first() == w.last()) {
            return Some(Pattern::Copy);
        }
        let logs: Vec<f64> = nums.iter().map(|y| (y * sign).ln()).collect();
        let (first, last, step) = least_squares(&logs);
        Some(Pattern::Growth { last, first, step, sign })
    }

    /// The pattern of Fill Days, Fill Weekdays, Fill Months or Fill Years, or `None` when the
    /// source isn't all dates (numbers, not formulas, under a date format in its first cell).
    fn dates(cells: &[(CellRef, Option<Cell>)], unit: DateUnit, sys: gridcraft_core::DateSystem, fmt: &str) -> Option<Pattern> {
        if !is_date_format(fmt) {
            return None;
        }
        let mut nums = Vec::with_capacity(cells.len());
        for (_, cell) in cells {
            let cell = cell.as_ref()?;
            if cell.formula.is_some() || !cell.value.is_number() {
                return None;
            }
            nums.push(cell.value.as_f64()?);
        }
        let first = *nums.first()?;
        let last = *nums.last()?;
        let second = nums.get(1).copied();
        // The difference between the first two dates in the unit, and one unit when they fall in
        // the same one.
        let at_least_one = |n: i64| if n == 0 { 1 } else { n };
        Some(match unit {
            DateUnit::Day => {
                let days = second.map_or(1.0, |b| b.floor() - first.floor());
                Pattern::Linear { last, first, step: if days == 0.0 { 1.0 } else { days } }
            }
            DateUnit::Weekday => {
                let step = match second {
                    Some(b) => at_least_one(weekdays_between(sys, first, b)?),
                    None => 1,
                };
                Pattern::Weekdays { last, first, step, sys }
            }
            DateUnit::Month | DateUnit::Year => {
                let months = match second {
                    Some(b) => {
                        let (a, b) = (datetime_from_serial(sys, first)?, datetime_from_serial(sys, b)?);
                        let years = b.year as i64 - a.year as i64;
                        if unit == DateUnit::Year { at_least_one(years) * 12 } else { at_least_one(years * 12 + b.month as i64 - a.month as i64) }
                    }
                    None if unit == DateUnit::Year => 12,
                    None => 1,
                };
                Pattern::Months { last, first, months, sys }
            }
        })
    }

    fn detect(cells: &[(CellRef, Option<Cell>)], custom: &[Vec<String>], sys: gridcraft_core::DateSystem, fmt: &str) -> Pattern {
        let vals: Vec<Value> = cells.iter().map(|(_, c)| c.as_ref().map(|c| c.value.clone()).unwrap_or_default()).collect();
        // Formulas and Python cells copy.
        if cells.iter().any(|(_, c)| c.as_ref().is_some_and(|c| c.formula.is_some() || c.py.is_some())) {
            return Pattern::Copy;
        }
        // Numbers.
        if !vals.is_empty() && vals.iter().all(|v| v.is_number()) {
            let nums: Vec<f64> = vals.iter().filter_map(Value::as_f64).collect();
            let first = nums.first().copied().unwrap_or(0.0);
            let last = nums.last().copied().unwrap_or(0.0);
            let is_date = fmt.contains('d') || fmt.contains('y') || (fmt.contains('m') && !fmt.contains('h'));
            if nums.len() == 1 {
                // A single number copies; a single date increments by a day, a single time by an hour.
                return if is_date {
                    Pattern::Linear { last, first, step: 1.0 }
                } else if NumberFormat::parse(fmt).kind() == FormatKind::Time {
                    Pattern::Linear { last, first, step: 1.0 / 24.0 }
                } else {
                    Pattern::Copy
                };
            }
            // Dates that differ by whole months.
            if is_date && nums.len() >= 2 {
                let d0 = datetime_from_serial(sys, first);
                let d1 = datetime_from_serial(sys, nums.get(1).copied().unwrap_or(first));
                if let (Some(a), Some(b)) = (d0, d1)
                    && a.day == b.day
                    && (a.month != b.month || a.year != b.year)
                {
                    let months = (b.year as i64 - a.year as i64) * 12 + b.month as i64 - a.month as i64;
                    return Pattern::Months { last, first, months, sys };
                }
            }
            // Least-squares step for 2+ values (Excel uses a linear trend).
            return Pattern::linear(&nums);
        }
        // Text.
        if !vals.is_empty() && vals.iter().all(|v| v.is_text()) {
            let texts: Vec<String> = vals.iter().filter_map(|v| v.as_text().map(str::to_string)).collect();
            let all_lists: Vec<Vec<String>> = custom.iter().cloned().chain(lists()).collect();
            for list in &all_lists {
                let idx: Vec<Option<usize>> = texts.iter().map(|t| list.iter().position(|l| l.eq_ignore_ascii_case(t))).collect();
                if idx.iter().all(Option::is_some) {
                    let idx: Vec<usize> = idx.into_iter().flatten().collect();
                    let first = idx.first().copied().unwrap_or(0);
                    let last = idx.last().copied().unwrap_or(0);
                    let step = if idx.len() >= 2 { idx[1] as i64 - idx[0] as i64 } else { 1 };
                    let t0 = texts.first().cloned().unwrap_or_default();
                    let upper = t0.chars().all(|c| !c.is_lowercase()) && t0.chars().any(char::is_alphabetic) && t0.len() > 1;
                    let lower = t0.chars().all(|c| !c.is_uppercase());
                    return Pattern::List { list: list.clone(), last, first, step, upper, lower };
                }
            }
            // Text with a number at the end (or start).
            let split: Vec<Option<(String, i64, String, usize)>> = texts.iter().map(|t| split_num(t)).collect();
            if split.iter().all(Option::is_some) {
                let parts: Vec<(String, i64, String, usize)> = split.into_iter().flatten().collect();
                if parts.iter().all(|p| p.0 == parts[0].0 && p.2 == parts[0].2) {
                    let first = parts.first().map(|p| p.1).unwrap_or(0);
                    let last = parts.last().map(|p| p.1).unwrap_or(0);
                    let step = if parts.len() >= 2 { parts[1].1 - parts[0].1 } else { 1 };
                    return Pattern::TextNum { prefix: parts[0].0.clone(), suffix: parts[0].2.clone(), last, first, step, width: parts[0].3 };
                }
            }
        }
        Pattern::Copy
    }

    /// The pattern of a Ctrl+drag, which swaps copying and extending: a single
    /// number (which a plain drag copies) counts up by 1, and every series a
    /// plain drag would extend (numbers, dates, lists, `Item 1`) is copied.
    fn alternate(self, cells: &[(CellRef, Option<Cell>)]) -> Pattern {
        match (self, cells) {
            (Pattern::Copy, [(_, Some(cell))]) if cell.formula.is_none() => match cell.value.as_f64() {
                Some(n) if cell.value.is_number() => Pattern::Linear { last: n, first: n, step: 1.0 },
                _ => Pattern::Copy,
            },
            _ => Pattern::Copy,
        }
    }

    /// The value `k` steps beyond the source (forward) or before it (backward).
    fn value(&self, k: i64, forward: bool, _len: usize) -> Option<Value> {
        let sign = if forward { 1 } else { -1 };
        match self {
            Pattern::Copy => None,
            Pattern::Linear { last, first, step } => {
                let base = if forward { *last } else { *first };
                Some(Value::number(round15(base + step * (k * sign) as f64)))
            }
            Pattern::TextNum { prefix, suffix, last, first, step, width } => {
                let base = if forward { *last } else { *first };
                // Text numbers come from input and can sit near i64::MAX (`X 9223372036854775807`):
                // an overflowing series yields nothing — the cell keeps its source value — rather
                // than wrapping in release or panicking in debug.
                let n = step.checked_mul(k)?.checked_mul(sign)?.checked_add(base)?;
                // `Qtr3`, `Quarter 3` wrap after 4 like `Q3`.
                let quarter = suffix.is_empty()
                    && (1..=4).contains(&base)
                    && ["q", "qtr", "quarter"].contains(&prefix.trim_end().to_ascii_lowercase().as_str());
                let n = if quarter { n.checked_sub(1)?.rem_euclid(4) + 1 } else { n.checked_abs()? };
                Some(Value::text(format!("{prefix}{n:0width$}{}", ordinal_suffix(n, suffix), width = *width)))
            }
            Pattern::List { list, last, first, step, upper, lower } => {
                let len = list.len() as i64;
                if len == 0 {
                    return None;
                }
                let base = if forward { *last } else { *first } as i64;
                let i = (base + step * k * sign).rem_euclid(len) as usize;
                let s = list.get(i)?.clone();
                Some(Value::text(if *upper {
                    s.to_uppercase()
                } else if *lower && !s.chars().next().is_some_and(char::is_uppercase) {
                    s.to_lowercase()
                } else {
                    s
                }))
            }
            Pattern::Months { last, first, months, sys } => {
                let base = if forward { *last } else { *first };
                let s = add_months_clamped(*sys, base, months.checked_mul(k * sign)?)?;
                Some(Value::number(s))
            }
            Pattern::Weekdays { last, first, step, sys } => {
                let base = if forward { *last } else { *first };
                Some(Value::number(add_weekdays(*sys, base, step.checked_mul(k)?.checked_mul(sign)?)?))
            }
            Pattern::Growth { last, first, step, sign: growth_sign } => {
                let base = if forward { *last } else { *first };
                Some(Value::number(round15(growth_sign * (base + step * (k * sign) as f64).exp())))
            }
        }
    }
}

/// 2^600 and 2^-600, both exact.
const TWO_POW_600: f64 = f64::from_bits((1023 + 600) << 52);
const TWO_POW_MINUS_600: f64 = f64::from_bits((1023 - 600) << 52);

/// The least-squares line through `nums` at positions 0, 1, 2…: its values at the first and last
/// positions, and its step. A lone number gives a step of zero. When a number is larger than 2^600,
/// the fit runs on the numbers multiplied by 2^-600 and its results are multiplied by 2^600, so the
/// sums stay finite for numbers up to the largest double. When every number is smaller than 2^-600,
/// the fit runs on the numbers multiplied by 2^600 and its results are multiplied by 2^-600, so
/// subnormal numbers keep their step instead of rounding it to zero.
fn least_squares(nums: &[f64]) -> (f64, f64, f64) {
    let (down, up) = if nums.iter().any(|y| y.abs() > TWO_POW_600) {
        (TWO_POW_MINUS_600, TWO_POW_600)
    } else if nums.iter().all(|y| y.abs() < TWO_POW_MINUS_600) {
        (TWO_POW_600, TWO_POW_MINUS_600)
    } else {
        (1.0, 1.0)
    };
    let n = nums.len() as f64;
    let mean_x = (n - 1.0) / 2.0;
    let mean_y = nums.iter().map(|y| y * down).sum::<f64>() / n;
    let mut num = 0.0;
    let mut den = 0.0;
    for (i, y) in nums.iter().enumerate() {
        num += (i as f64 - mean_x) * (y * down - mean_y);
        den += (i as f64 - mean_x).powi(2);
    }
    let step = if den == 0.0 { 0.0 } else { num / den };
    ((mean_y - step * mean_x) * up, (mean_y + step * (n - 1.0 - mean_x)) * up, step * up)
}

/// Whether `serial` falls on Monday to Friday; `None` outside the supported date range.
fn is_weekday(sys: gridcraft_core::DateSystem, serial: f64) -> Option<bool> {
    datetime_from_serial(sys, serial).map(|d| d.weekday != 0 && d.weekday != 6)
}

/// `serial` moved by `n` weekdays (back when `n` is negative), keeping its time of day. A start on
/// a Saturday or Sunday moves to the next (or previous) weekday for the first step.
fn add_weekdays(sys: gridcraft_core::DateSystem, serial: f64, n: i64) -> Option<f64> {
    if n == 0 {
        return Some(serial);
    }
    let dir = n.signum() as f64;
    let mut d = serial;
    let next_weekday = |d: &mut f64| -> Option<()> {
        loop {
            *d += dir;
            if is_weekday(sys, *d)? {
                return Some(());
            }
        }
    };
    next_weekday(&mut d)?;
    // From a weekday, every seven days hold five weekdays.
    let rest = n.unsigned_abs() - 1;
    d += dir * (rest / 5 * 7) as f64;
    for _ in 0..rest % 5 {
        next_weekday(&mut d)?;
    }
    datetime_from_serial(sys, d)?;
    Some(d)
}

/// How many weekdays lie after `a` up to and including `b` (negative when `b` comes first),
/// counting whole days; `None` outside the supported date range.
fn weekdays_between(sys: gridcraft_core::DateSystem, a: f64, b: f64) -> Option<i64> {
    let (lo, hi, sign) = if b >= a { (a.floor(), b.floor(), 1) } else { (b.floor(), a.floor(), -1) };
    let days = (hi - lo) as i64;
    let mut count = days / 7 * 5;
    let mut d = lo + (days / 7 * 7) as f64;
    for _ in 0..days % 7 {
        d += 1.0;
        if is_weekday(sys, d)? {
            count += 1;
        }
    }
    Some(count * sign)
}

/// `serial` shifted by `months` calendar months, keeping the day of month but clamping it to the
/// target month's last day (Jan 31 + 1 month = Feb 28/29). Always measured from the original date,
/// so a series does not drift: Jan 31, Feb 28, Mar 31, Apr 30. The time of day is kept.
fn add_months_clamped(sys: gridcraft_core::DateSystem, serial: f64, months: i64) -> Option<f64> {
    let d = datetime_from_serial(sys, serial)?;
    let total = (d.year as i64).checked_mul(12)?.checked_add(d.month as i64 - 1)?.checked_add(months)?;
    let year = total.div_euclid(12);
    let month = total.rem_euclid(12) + 1;
    let last = days_in_month(i32::try_from(year).ok()?, month as u32);
    serial_from_ymd(sys, year, month, (d.day as i64).min(last as i64)).map(|day| day + serial - serial.floor())
}

/// `x` rounded to 15 significant digits through its exact decimal expansion, so a number that
/// already has 15 or fewer digits comes back unchanged at any size. A number near the largest
/// double whose rounding would pass it keeps its value. A whole number below 10^15 is returned
/// as it is, and other numbers are written to a buffer on the stack, so a fill does not allocate
/// for each cell.
fn round15(x: f64) -> f64 {
    use std::io::Write;
    if x == 0.0 || !x.is_finite() || (x.fract() == 0.0 && x.abs() < 1e15) {
        return x;
    }
    // "-1.23456789012345e-308" is the longest expansion: 22 bytes.
    let mut buf = [0u8; 32];
    let mut out = &mut buf[..];
    if write!(out, "{x:.14e}").is_err() {
        return x;
    }
    let len = 32 - out.len();
    match buf.get(..len).and_then(|b| std::str::from_utf8(b).ok()).and_then(|s| s.parse::<f64>().ok()) {
        Some(r) if r.is_finite() => r,
        _ => x,
    }
}

/// `1st Period` → `2nd Period`: an English ordinal ending is rewritten to suit the new number.
fn ordinal_suffix(n: i64, suffix: &str) -> String {
    let (Some(end), Some(rest)) = (suffix.get(..2), suffix.get(2..)) else { return suffix.to_string() };
    if !["st", "nd", "rd", "th"].contains(&end.to_ascii_lowercase().as_str()) || rest.starts_with(char::is_alphanumeric) {
        return suffix.to_string();
    }
    let new = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    let new = if end.chars().all(|c| c.is_ascii_uppercase()) { new.to_ascii_uppercase() } else { new.to_string() };
    format!("{new}{rest}")
}

/// `Item 007` → ("Item ", 7, "", 3); `3rd` style leading numbers → ("", 3, "rd", 1).
fn split_num(t: &str) -> Option<(String, i64, String, usize)> {
    let chars: Vec<char> = t.chars().collect();
    let end = chars.iter().rposition(char::is_ascii_digit)?;
    let mut start = end;
    while start > 0 && chars.get(start - 1).is_some_and(char::is_ascii_digit) {
        start -= 1;
    }
    let digits: String = chars.get(start..=end)?.iter().collect();
    let n: i64 = digits.parse().ok()?;
    let prefix: String = chars.get(..start)?.iter().collect();
    let suffix: String = chars.get(end + 1..)?.iter().collect();
    let width = if digits.starts_with('0') && digits.len() > 1 { digits.len() } else { 1 };
    Some((prefix, n, suffix, width))
}

/// Options for filling a numeric or date series.
pub struct SeriesOptions<'a> {
    pub range: RangeRef,
    pub rows: bool,
    pub kind: &'a str,
    pub step: f64,
    pub stop: Option<f64>,
    pub unit: &'a str,
}

/// Home › Fill › Series.
pub fn series(cx: &mut Ctx, sheet: usize, options: SeriesOptions<'_>) -> Result<()> {
    let SeriesOptions { range: r, rows, kind, step, stop, unit } = options;
    let sys = cx.wb.date_system;
    let Some(sh) = cx.wb.sheet(sheet) else { return Ok(()) };
    let lanes: Vec<u32> = if rows { (r.start.row..=r.end.row).collect() } else { (r.start.col..=r.end.col).collect() };
    let mut len = if rows { r.width() } else { r.height() };
    // A lone start cell with a stop value runs on until the stop value, as in Excel, within the
    // sheet and the fill size cap.
    let extend = len == 1 && stop.is_some();
    if extend {
        let room = if rows { gridcraft_core::MAX_COLS.saturating_sub(r.start.col) } else { gridcraft_core::MAX_ROWS.saturating_sub(r.start.row) };
        let cap = MAX_FILL_CELLS / (lanes.len().max(1) as u64);
        len = room.min(u32::try_from(cap).unwrap_or(u32::MAX));
    }
    let mut writes = Vec::new();
    for lane in lanes {
        let first_cell = if rows { CellRef::new(lane, r.start.col) } else { CellRef::new(r.start.row, lane) };
        let Some(start) = sh.value(first_cell).as_f64() else { continue };
        let style = sh.style_id(first_cell);
        let mut v = start;
        for i in 1..len {
            let prev = v;
            v = match kind {
                "growth" => v * step,
                "date" => {
                    let d = datetime_from_serial(sys, v);
                    match (unit, d) {
                        ("month", Some(_)) => (step as i64).checked_mul(i as i64).and_then(|m| add_months_clamped(sys, start, m)).unwrap_or(v),
                        ("year", Some(_)) => (step as i64).checked_mul(i as i64 * 12).and_then(|m| add_months_clamped(sys, start, m)).unwrap_or(v),
                        // Whole weeks at a time: a huge step costs no more than a small one.
                        ("weekday", Some(_)) => add_weekdays(sys, v, step as i64)
                            .ok_or_else(|| crate::EngineError::Other("The weekday series runs past the supported date range.".into()))?,
                        _ => v + step,
                    }
                }
                _ => v + step,
            };
            // A series that doesn't move (step 0, growth by 1) never reaches the stop value.
            if extend && round15(v) == round15(prev) {
                break;
            }
            // The stop value bounds the series in the direction it runs (a growth by 0.5 falls).
            if let Some(s) = stop
                && ((v >= prev && round15(v) > s) || (v < prev && round15(v) < s))
            {
                break;
            }
            let c = if rows { CellRef::new(lane, r.start.col + i) } else { CellRef::new(r.start.row + i, lane) };
            writes.push((c, Cell { value: Value::number(round15(v)), formula: None, style, py: None }));
        }
    }
    let sh = cx.sheet_mut(sheet)?;
    for (c, cell) in &writes {
        sh.set_cell(*c, cell.clone());
    }
    for (c, _) in writes {
        cx.touch(sheet, c);
    }
    Ok(())
}

/// The most source columns Flash Fill reads to the left of the target column.
const FLASH_MAX_SOURCE_COLS: u32 = 16;

/// Flash Fill: learns a transformation from the examples typed in the column of `at` (rows of the
/// data region with values) from the columns to its left, and fills the remaining rows.
/// Supported transformations: tokens (words, or runs of digits) of any source column by index,
/// concatenations of tokens with literal separators, upper/lower/proper case and initials.
///
/// A header row is not an example: the first row of the region is skipped when it is a table's
/// header row, when the examples below it agree on a transformation it doesn't fit (`氏名` over
/// `姓`), or when its target is empty and its source is formatted unlike the row below.
pub fn flash_fill(cx: &mut Ctx, sheet: usize, at: CellRef) -> Result<usize> {
    let Some(sh) = cx.wb.sheet(sheet) else { return Ok(0) };
    if at.col == 0 {
        return Ok(0);
    }
    let src_col = at.col - 1;
    // Rows of the data region in the source column.
    let mut top = at.row;
    while top > 0 && !sh.value(CellRef::new(top - 1, src_col)).is_empty() {
        top -= 1;
    }
    let mut bottom = at.row;
    while bottom + 1 < gridcraft_core::MAX_ROWS && !sh.value(CellRef::new(bottom + 1, src_col)).is_empty() && bottom - top < 1_000_000 {
        bottom += 1;
    }
    // The source columns: the adjacent column and every column left of it holding data in the
    // region (first and last names in A and B for an email address in C).
    let mut first_col = src_col;
    while first_col > 0
        && src_col - first_col + 1 < FLASH_MAX_SOURCE_COLS
        && (top..=bottom).any(|r| !sh.value(CellRef::new(r, first_col - 1)).is_empty())
    {
        first_col -= 1;
    }
    // Flash Fill works on the text cells show (a date as formatted, not its serial number).
    let sources = |r: u32| -> Vec<String> { (first_col..=src_col).map(|c| crate::display::cell_text(&cx.wb, sh, CellRef::new(r, c))).collect() };
    let mut examples = Vec::new();
    let mut todo = Vec::new();
    for r in top..=bottom {
        let target = CellRef::new(r, at.col);
        if sh.value(target).is_empty() {
            todo.push((r, sources(r)));
        } else {
            examples.push((r, sources(r), crate::display::cell_text(&cx.wb, sh, target)));
        }
    }
    let table_header = sh.tables.iter().any(|t| t.header_row && t.range.start.row == top && t.range.contains(CellRef::new(top, at.col)));
    let first_is_top = examples.first().is_some_and(|e| e.0 == top);
    let mut program = None;
    if table_header || (first_is_top && examples.len() > 1) {
        // Learn from the rows below the header first: a header that fits the pattern is
        // indistinguishable from an example and is learnt as one below.
        let rest: Vec<_> = examples.iter().filter(|e| e.0 != top).map(|e| (e.1.clone(), e.2.clone())).collect();
        program = learn(&rest);
    }
    if program.is_none() && !table_header {
        program = learn(&examples.iter().map(|e| (e.1.clone(), e.2.clone())).collect::<Vec<_>>());
    }
    let Some(program) = program else { return Ok(0) };
    // An empty target under a header (`氏名` with no `姓` typed yet) stays empty.
    let header_like = table_header || (first_is_top && program.apply(&sources(top)).as_deref() != examples.first().map(|e| e.2.as_str())) || {
        let style = |r: u32| cx.wb.styles.get(sh.style_id(CellRef::new(r, src_col)));
        let (h, below) = (style(top), style(top + 1));
        top < bottom && (h.font.bold != below.font.bold || h.fill != below.fill || h.borders != below.borders)
    };
    // Examples typed as numbers (digits pulled out of a code) fill numbers.
    let numeric = examples.iter().filter(|e| e.0 != top || !header_like).all(|e| sh.value(CellRef::new(e.0, at.col)).is_number());
    let example_style = examples.iter().find(|e| e.0 != top || !header_like).map(|e| sh.style_id(CellRef::new(e.0, at.col)));
    let mut writes = Vec::new();
    for (r, src) in todo {
        if r == top && header_like {
            continue;
        }
        if let Some(out) = program.apply(&src) {
            let c = CellRef::new(r, at.col);
            let style = sh.cell(c).map(|c| c.style).or(example_style).unwrap_or_default();
            let value = match out.parse::<f64>() {
                Ok(n) if numeric && n.is_finite() && (!out.starts_with('0') || out == "0") => Value::number(n),
                _ => Value::text(out.as_str()),
            };
            writes.push((c, Cell { value, formula: None, style, py: None }));
        }
    }
    let n = writes.len();
    let sh = cx.sheet_mut(sheet)?;
    for (c, cell) in &writes {
        sh.set_cell(*c, cell.clone());
    }
    for (c, _) in writes {
        cx.touch(sheet, c);
    }
    Ok(n)
}

#[derive(Clone, Debug, PartialEq)]
enum Piece {
    Lit(String),
    /// Token of a source column, by index (negative from the end), with a case transform.
    Tok(usize, i32, Case),
    /// First character of a token.
    Initial(usize, i32, Case),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    Same,
    Upper,
    Lower,
    Proper,
}

/// How a source is cut into tokens.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Split {
    /// Words: runs of letters and digits.
    Words,
    /// Words, also cut where digits meet other characters (`ABC123` → `ABC`, `123`).
    Digits,
}

#[derive(Clone, Debug)]
struct Program(Split, Vec<Piece>);

fn tokens(s: &str, split: Split) -> Vec<String> {
    let mut out = Vec::new();
    for w in s.split(|c: char| !c.is_alphanumeric() && c != '\'').filter(|t| !t.is_empty()) {
        if split == Split::Words {
            out.push(w.to_string());
            continue;
        }
        let mut cur = String::new();
        let mut digit = None;
        for ch in w.chars() {
            let d = ch.is_ascii_digit();
            if digit.is_some_and(|p| p != d) {
                out.push(std::mem::take(&mut cur));
            }
            digit = Some(d);
            cur.push(ch);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

fn apply_case(s: &str, c: Case) -> String {
    match c {
        Case::Same => s.to_string(),
        Case::Upper => s.to_uppercase(),
        Case::Lower => s.to_lowercase(),
        Case::Proper => {
            let mut out = String::new();
            for (i, ch) in s.chars().enumerate() {
                if i == 0 {
                    out.extend(ch.to_uppercase());
                } else {
                    out.extend(ch.to_lowercase());
                }
            }
            out
        }
    }
}

impl Program {
    fn apply(&self, src: &[String]) -> Option<String> {
        let toks: Vec<Vec<String>> = src.iter().map(|s| tokens(s, self.0)).collect();
        let get = |col: usize, i: i32| -> Option<&String> {
            let toks = toks.get(col)?;
            if i >= 0 { toks.get(i as usize) } else { toks.len().checked_sub(i.unsigned_abs() as usize).and_then(|j| toks.get(j)) }
        };
        let mut out = String::new();
        for p in &self.1 {
            match p {
                Piece::Lit(l) => out.push_str(l),
                Piece::Tok(col, i, c) => out.push_str(&apply_case(get(*col, *i)?, *c)),
                Piece::Initial(col, i, c) => out.push_str(&apply_case(&get(*col, *i)?.chars().next()?.to_string(), *c)),
            }
        }
        Some(out)
    }
}

/// Finds a program consistent with every example (the source columns of a row and its output).
fn learn(examples: &[(Vec<String>, String)]) -> Option<Program> {
    let (src, dst) = examples.first()?;
    [Split::Words, Split::Digits]
        .into_iter()
        .flat_map(|split| synthesize(src, dst, split))
        // A program of literals alone copies one text everywhere: no pattern was found.
        .filter(|p| p.1.iter().any(|piece| !matches!(piece, Piece::Lit(_))))
        .find(|p| examples.iter().all(|(s, d)| p.apply(s).as_deref() == Some(d.as_str())))
}

/// Candidate programs for one example, by greedy segmentation of the output into token matches
/// and literals (tries several index conventions).
fn synthesize(src: &[String], dst: &str, split: Split) -> Vec<Program> {
    let toks: Vec<Vec<String>> = src.iter().map(|s| tokens(s, split)).collect();
    let mut out = Vec::new();
    for prefer_neg in [false, true] {
        let index = |col: usize, i: usize| -> i32 {
            let n = toks.get(col).map_or(0, Vec::len) as i32;
            if prefer_neg { i as i32 - n } else { i as i32 }
        };
        let mut pieces = Vec::new();
        let mut rest = dst;
        let mut guard = 0;
        while !rest.is_empty() && guard < 64 {
            guard += 1;
            // Longest token (with any case) that prefixes `rest`, nearest column first.
            let mut best: Option<(usize, Piece)> = None;
            for (col, ts) in toks.iter().enumerate().rev() {
                for (i, t) in ts.iter().enumerate() {
                    for c in [Case::Same, Case::Upper, Case::Lower, Case::Proper] {
                        let cand = apply_case(t, c);
                        if !cand.is_empty() && rest.starts_with(&cand) && best.as_ref().is_none_or(|(l, _)| cand.len() > *l) {
                            best = Some((cand.len(), Piece::Tok(col, index(col, i), c)));
                        }
                    }
                }
            }
            if best.as_ref().is_none_or(|(l, _)| *l <= 1) {
                // Initial letters (e.g. "J. Smith").
                for (col, ts) in toks.iter().enumerate().rev() {
                    for (i, t) in ts.iter().enumerate() {
                        if let Some(ch) = t.chars().next() {
                            for c in [Case::Same, Case::Upper, Case::Lower] {
                                let cand = apply_case(&ch.to_string(), c);
                                if rest.starts_with(&cand) && best.is_none() {
                                    best = Some((cand.len(), Piece::Initial(col, index(col, i), c)));
                                }
                            }
                        }
                    }
                }
            }
            match best {
                Some((len, piece)) => {
                    pieces.push(piece);
                    rest = rest.get(len..).unwrap_or("");
                }
                None => {
                    let ch = rest.chars().next().unwrap_or(' ');
                    match pieces.last_mut() {
                        Some(Piece::Lit(l)) => l.push(ch),
                        _ => pieces.push(Piece::Lit(ch.to_string())),
                    }
                    rest = rest.get(ch.len_utf8()..).unwrap_or("");
                }
            }
        }
        out.push(Program(split, pieces));
    }
    out
}

/// A copy of sparkline `sp` in cell `to`, its data range moved as far as the cell moved, as
/// Excel copies and fills a sparkline (the range is relative). `None` when the range would leave
/// the sheet or isn't a range.
pub(crate) fn sparkline_at(sp: &gridcraft_model::Sparkline, to: CellRef) -> Option<gridcraft_model::Sparkline> {
    let dr = i64::from(to.row) - i64::from(sp.cell.row);
    let dc = i64::from(to.col) - i64::from(sp.cell.col);
    let (sheet, body) = gridcraft_core::split_sheet(sp.source.trim());
    let r = RangeRef::parse(body)?;
    let moved = RangeRef::new(r.start.offset(dr, dc)?, r.end.offset(dr, dc)?);
    let prefix = sheet.map(|n| format!("{}!", gridcraft_core::quote_sheet(&n))).unwrap_or_default();
    Some(gridcraft_model::Sparkline { cell: to, source: format!("{prefix}{}", moved.a1()), ..sp.clone() })
}

/// Fill carries the sparklines of `src` across `target`, as Excel's fill handle does: each
/// target cell takes the sparkline of the source cell it repeats, its data range moved along,
/// in that sparkline's group (a lone sparkline and its copies become a group).
pub(crate) fn fill_sparklines(cx: &mut Ctx, sheet: usize, src: RangeRef, target: RangeRef) -> Result<()> {
    let sh = cx.sheet_mut(sheet)?;
    let sources: Vec<usize> = sh.sparklines.iter().enumerate().filter(|(_, x)| src.contains(x.cell)).map(|(i, _)| i).collect();
    if sources.is_empty() || target.count() > MAX_FILL_CELLS {
        return Ok(());
    }
    let mut next_group = sh.sparklines.iter().map(|x| x.group).max().unwrap_or(0);
    for &i in &sources {
        if let Some(sp) = sh.sparklines.get_mut(i)
            && sp.group == 0
        {
            next_group = next_group.saturating_add(1);
            sp.group = next_group;
        }
    }
    let by_cell: std::collections::HashMap<CellRef, gridcraft_model::Sparkline> =
        sources.iter().filter_map(|&i| sh.sparklines.get(i)).map(|x| (x.cell, x.clone())).collect();
    let (h, w) = (i64::from(src.height()), i64::from(src.width()));
    let mut added = vec![];
    for t in target.iter().filter(|t| !src.contains(*t)) {
        let sr = i64::from(src.start.row) + (i64::from(t.row) - i64::from(src.start.row)).rem_euclid(h);
        let sc = i64::from(src.start.col) + (i64::from(t.col) - i64::from(src.start.col)).rem_euclid(w);
        let (Ok(sr), Ok(sc)) = (u32::try_from(sr), u32::try_from(sc)) else { continue };
        if let Some(sp) = by_cell.get(&CellRef::new(sr, sc)).and_then(|sp| sparkline_at(sp, t)) {
            added.push(sp);
        }
    }
    sh.sparklines.retain(|x| src.contains(x.cell) || !target.contains(x.cell));
    sh.sparklines.extend(added);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flash_fill_reads_shown_text() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let values = serde_json::json!([["2024-01-15", "15/01/2024"], ["2023-12-03", null]]);
        s.execute("range.setValues", serde_json::json!({"range": "A1", "values": values})).unwrap();
        s.execute("selection.set", serde_json::json!({"cell": "B2"})).unwrap();
        s.execute("data.flashFill", serde_json::json!({})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::new(1, 1)), Value::from("03/12/2023"));
    }

    fn texts(s: &crate::Session, range: &str) -> Vec<String> {
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        RangeRef::parse(range).unwrap().iter().map(|c| crate::display::cell_text(&d.wb, sh, c)).collect()
    }

    #[test]
    fn flash_fill_skips_a_header_row() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let values =
            serde_json::json!([["氏名", "姓", "名"], ["山田 太郎", "山田", null], ["佐藤 花子", null, null], ["鈴木\u{3000}一郎", null, null]]);
        s.execute("range.setValues", serde_json::json!({"range": "A1", "values": values})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "B3"})).unwrap();
        assert_eq!(texts(&s, "B1:B4"), ["姓", "山田", "佐藤", "鈴木"]);
        // No example typed under the header: the header alone is not a pattern.
        assert!(s.execute("edit.flashFill", serde_json::json!({"range": "C2"})).is_err());
        s.execute("cell.set", serde_json::json!({"cell": "C2", "input": "太郎"})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "C2"})).unwrap();
        assert_eq!(texts(&s, "C1:C4"), ["名", "太郎", "花子", "一郎"]);
    }

    #[test]
    fn flash_fill_reads_every_source_column_and_pulls_out_numbers() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let values = serde_json::json!([
            ["First", "Last", "Email"],
            ["Taro", "Yamada", "taro.yamada@example.com"],
            ["Hanako", "Sato", null],
            ["Ichiro", "Suzuki", null]
        ]);
        s.execute("range.setValues", serde_json::json!({"range": "A1", "values": values})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "C3"})).unwrap();
        assert_eq!(texts(&s, "C3:C4"), ["hanako.sato@example.com", "ichiro.suzuki@example.com"]);

        let values = serde_json::json!([["商品コード", "番号"], ["ABC123", 123], ["XY45", null], ["Q-0789", null]]);
        s.execute("range.setValues", serde_json::json!({"range": "E1", "values": values})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "F3"})).unwrap();
        assert_eq!(texts(&s, "F3:F4"), ["45", "0789"]);
        let sh = s.doc().unwrap().wb.active().unwrap();
        assert_eq!(sh.value(CellRef::parse("F3").unwrap()), Value::number(45.0));
        assert_eq!(sh.value(CellRef::parse("F4").unwrap()), Value::text("0789"));
    }

    #[test]
    fn flash_fill_skips_a_bold_header_with_an_empty_target_and_table_headers() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let values = serde_json::json!([["Full Name", null], ["Ada Lovelace", "Ada"], ["Alan Turing", null]]);
        s.execute("range.setValues", serde_json::json!({"range": "A1", "values": values})).unwrap();
        s.execute("home.bold", serde_json::json!({"range": "A1"})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "B2"})).unwrap();
        assert_eq!(texts(&s, "B1:B3"), ["", "Ada", "Alan"]);

        let values = serde_json::json!([["Name", "Code"], ["Ada Lovelace", "AL"], ["Alan Turing", null]]);
        s.execute("range.setValues", serde_json::json!({"range": "D1", "values": values})).unwrap();
        s.execute("insert.table", serde_json::json!({"range": "D1:E3"})).unwrap();
        s.execute("edit.flashFill", serde_json::json!({"range": "E3"})).unwrap();
        assert_eq!(texts(&s, "E1:E3"), ["Code", "AL", "AT"]);
    }

    #[test]
    fn autofill_continues_excel_built_in_lists() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let mut fill = |start: &str, target: &str| {
            s.execute("cell.set", serde_json::json!({"cell": "C2", "input": start})).unwrap();
            s.execute("edit.autoFill", serde_json::json!({"source": "C2", "target": target})).unwrap();
            let out = texts(&s, target);
            s.execute("edit.clearAll", serde_json::json!({"range": "C1:C20"})).unwrap();
            out
        };
        assert_eq!(fill("月", "C2:C8"), ["月", "火", "水", "木", "金", "土", "日"]);
        assert_eq!(fill("月曜日", "C2:C4"), ["月曜日", "火曜日", "水曜日"]);
        assert_eq!(fill("11月", "C2:C4"), ["11月", "12月", "1月"]);
        assert_eq!(fill("１１月", "C2:C4"), ["１１月", "１２月", "１月"]);
        assert_eq!(fill("十一月", "C2:C4"), ["十一月", "十二月", "一月"]);
        assert_eq!(fill("霜月", "C2:C4"), ["霜月", "師走", "睦月"]);
        assert_eq!(fill("第3四半期", "C2:C4"), ["第3四半期", "第4四半期", "第1四半期"]);
        assert_eq!(fill("第１四半期", "C2:C3"), ["第１四半期", "第２四半期"]);
        assert_eq!(fill("亥", "C2:C3"), ["亥", "子"]);
        assert_eq!(fill("壬", "C2:C4"), ["壬", "癸", "甲"]);
        assert_eq!(fill("Sat", "C2:C3"), ["Sat", "Sun"]);
        assert_eq!(fill("December", "C2:C3"), ["December", "January"]);
        assert_eq!(fill("第1回", "C2:C4"), ["第1回", "第2回", "第3回"]);
        // Up the sheet the list runs backwards.
        assert_eq!(fill("月", "C1:C2"), ["日", "月"]);
        // Ctrl+drag copies.
        s.execute("cell.set", serde_json::json!({"cell": "C2", "input": "月"})).unwrap();
        s.execute("edit.autoFill", serde_json::json!({"source": "C2", "target": "C2:C4", "mode": "alternate"})).unwrap();
        assert_eq!(texts(&s, "C2:C4"), ["月", "月", "月"]);
    }

    #[test]
    fn series_from_one_cell_runs_to_its_stop_value() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "A1", "direction": "columns", "type": "linear", "step": 2, "stop": 9})).unwrap();
        assert_eq!(texts(&s, "A1:A6"), ["1", "3", "5", "7", "9", ""]);
        s.execute("cell.set", serde_json::json!({"cell": "C1", "input": "10"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "C1", "direction": "rows", "step": -5, "stop": 0})).unwrap();
        assert_eq!(texts(&s, "C1:F1"), ["10", "5", "0", ""]);
        // A step that never reaches the stop value writes nothing.
        s.execute("cell.set", serde_json::json!({"cell": "H1", "input": "4"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "H1", "type": "growth", "step": 1, "stop": 100})).unwrap();
        assert_eq!(texts(&s, "H1:H2"), ["4", ""]);
    }

    #[test]
    fn series_of_dates_stops_at_a_typed_date() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", serde_json::json!({"cell": "A1", "input": "2026/11/27"})).unwrap();
        let date = |s: &mut crate::Session, unit: &str, stop: &str| {
            s.execute("edit.fillSeries", serde_json::json!({"range": "A1", "type": "date", "dateUnit": unit, "step": 1, "stop": stop})).unwrap();
            let d = s.doc().unwrap();
            let sh = d.wb.active().unwrap();
            let out: Vec<f64> = (0..8).map_while(|r| sh.value(CellRef::new(r, 0)).as_f64()).collect();
            s.execute("edit.clearAll", serde_json::json!({"range": "A2:A20"})).unwrap();
            out
        };
        let start = gridcraft_core::date::serial_from_ymd(gridcraft_core::DateSystem::default(), 2026, 11, 27).unwrap();
        assert_eq!(date(&mut s, "day", "2026/11/30"), [start, start + 1.0, start + 2.0, start + 3.0]);
        // Friday 27th, then Monday 30th and Tuesday 1st.
        assert_eq!(date(&mut s, "weekday", "2026/12/1"), [start, start + 3.0, start + 4.0]);
        assert_eq!(date(&mut s, "month", "2027/2/28").len(), 4);
        assert_eq!(date(&mut s, "year", "2029/11/27").len(), 4);
        assert!(s.execute("edit.fillSeries", serde_json::json!({"range": "A1", "type": "date", "stop": "soon"})).is_err());
    }

    #[test]
    fn round15_matches_the_decimal_expansion_without_allocating() {
        let by_string = |x: f64| match format!("{x:.14e}").parse::<f64>() {
            Ok(r) if r.is_finite() => r,
            _ => x,
        };
        let tiny = f64::from_bits(1);
        let whole = [1.0, -7.0, 999_999_999_999_999.0, 1e15, 1e15 + 1.0, 123_456_789_012_345_680.0];
        let other = [0.1 + 0.2, -1.0 / 3.0, tiny, -tiny, 1e-308, f64::MAX, -f64::MAX, 1.7976931348623e308];
        for x in whole.into_iter().chain(other) {
            assert_eq!(round15(x).to_bits(), by_string(x).to_bits(), "{x:e}");
        }
        assert_eq!(round15(-0.0).to_bits(), (-0.0f64).to_bits());
    }

    #[test]
    fn series_keeps_value_equal_to_stop_after_float_drift() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", serde_json::json!({"cell": "A1", "input": "1"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "A1:A6", "type": "linear", "step": 0.1, "stop": 1.3})).unwrap();
        s.execute("cell.set", serde_json::json!({"cell": "B1", "input": "0.1"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "B1:B4", "type": "growth", "step": 3, "stop": 0.3})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        let col = |c: u32, n: u32| (0..n).map(|r| sh.value(CellRef::new(r, c))).collect::<Vec<_>>();
        let n = Value::number;
        assert_eq!(col(0, 6), vec![n(1.0), n(1.1), n(1.2), n(1.3), Value::Empty, Value::Empty]);
        assert_eq!(col(1, 4), vec![n(0.1), n(0.3), Value::Empty, Value::Empty]);
    }

    #[test]
    fn flash_programs() {
        let one = |s: &str| vec![s.to_string()];
        let p = learn(&[(one("John Smith"), "Smith, John".into())]).unwrap();
        assert_eq!(p.apply(&one("Ada Lovelace")).as_deref(), Some("Lovelace, Ada"));
        let p = learn(&[(one("jane doe"), "JD".into())]).unwrap();
        assert_eq!(p.apply(&one("alan turing")).as_deref(), Some("AT"));
        let p = learn(&[(one("alice@example.com"), "alice".into())]).unwrap();
        assert_eq!(p.apply(&one("bob@example.com")).as_deref(), Some("bob"));
    }

    #[test]
    fn split_numbers() {
        assert_eq!(split_num("Item 7"), Some(("Item ".into(), 7, "".into(), 1)));
        assert_eq!(split_num("Q003x"), Some(("Q".into(), 3, "x".into(), 3)));
        assert_eq!(split_num("abc"), None);
    }

    #[test]
    fn times_quarters_ordinals_and_mixed_sources() {
        let mut s = crate::Session::new();
        s.new_workbook();
        let mut fill = |values: serde_json::Value, source: &str, target: &str| {
            s.execute("range.setValues", serde_json::json!({"range": source.get(..2).unwrap(), "values": values})).unwrap();
            s.execute("edit.autoFill", serde_json::json!({"source": source, "target": target})).unwrap();
            let sh = s.doc().unwrap().wb.active().unwrap();
            let r = RangeRef::parse(target).unwrap();
            r.iter().map(|c| crate::display::cell_text(&s.doc().unwrap().wb, sh, c)).collect::<Vec<_>>()
        };
        assert_eq!(fill(serde_json::json!([["9:00"]]), "A1", "A1:A3"), ["9:00", "10:00", "11:00"]);
        assert_eq!(fill(serde_json::json!([["Qtr3"]]), "B1", "B1:B3"), ["Qtr3", "Qtr4", "Qtr1"]);
        assert_eq!(fill(serde_json::json!([["Quarter 4"]]), "C1", "C1:C2"), ["Quarter 4", "Quarter 1"]);
        assert_eq!(fill(serde_json::json!([["1st Period"]]), "D1", "D1:D4"), ["1st Period", "2nd Period", "3rd Period", "4th Period"]);
        assert_eq!(
            fill(serde_json::json!([["Product 1"], ["On backorder"]]), "E1:E2", "E1:E6"),
            ["Product 1", "On backorder", "Product 2", "On backorder", "Product 3", "On backorder"]
        );
    }

    #[test]
    fn falling_growth_series_stops_at_its_stop_value() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", serde_json::json!({"cell": "A1", "input": "5"})).unwrap();
        s.execute("edit.fillSeries", serde_json::json!({"range": "A1:A6", "type": "growth", "step": 0.5, "stop": 1})).unwrap();
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        let growth: Vec<String> = (1..6).map(|r| crate::display::cell_text(&d.wb, sh, CellRef::new(r, 0))).collect();
        assert_eq!(growth, ["2.5", "1.25", "", "", ""]);
    }

    #[test]
    fn text_series_near_i64_max_neither_wraps_nor_panics() {
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("cell.set", serde_json::json!({"cell": "A1", "input": "X 0"})).unwrap();
        s.execute("cell.set", serde_json::json!({"cell": "A2", "input": "X 9223372036854775807"})).unwrap();
        // The detected step is i64::MAX, so the next value overflows i64. The cell keeps its
        // source value instead of panicking in debug or wrapping in release.
        s.execute("edit.autoFill", serde_json::json!({"source": "A1:A2", "target": "A1:A3"})).unwrap();
        let d = s.doc().unwrap();
        let sh = d.wb.active().unwrap();
        assert_eq!(crate::display::cell_text(&d.wb, sh, CellRef::new(2, 0)), "X 0");
    }

    #[test]
    fn autofill_refuses_targets_that_do_not_extend_the_source() {
        // Whole rows into whole columns once filled every source column down the whole sheet
        // (~17 billion writes) and aborted the process on a 24-51 GB allocation (fuzz seeds 1064,
        // 1114, 1775). Excel refuses every one of these shapes.
        let mut s = crate::Session::new();
        s.new_workbook();
        s.execute("range.setValues", serde_json::json!({"range": "A2", "values": [[1, "Item 1"], [2, "Item 2"]]})).unwrap();
        s.execute("range.setValues", serde_json::json!({"range": "H4", "values": [[10], [20]]})).unwrap();
        let before = s.doc().unwrap().wb.active().unwrap().cells.len();
        for (mode, source, target) in [
            ("series", "2:3", "A:A"),
            ("alternate", "2:3", "A:A"),
            ("series", "8:10", "C:E"),
            ("copy", "24:24", "B:D"),
            ("values", "H4:H9", "D:F"),
            ("series", "H4:H9", "H:H"),
            ("series", "A2:A3", "A1:A5"),
            ("series", "A2:A6", "A2:A4"),
            ("series", "B2:B3", "A2:A3"),
        ] {
            let r = s.execute("edit.autoFill", serde_json::json!({"mode": mode, "source": source, "target": target}));
            assert!(r.is_err(), "{source} -> {target} should be refused");
        }
        assert_eq!(s.doc().unwrap().wb.active().unwrap().cells.len(), before, "a refused fill writes nothing");
        // Targets holding the source in a corner still fill, whole rows and diagonal drags included.
        s.execute("edit.autoFill", serde_json::json!({"source": "2:3", "target": "2:6"})).unwrap();
        s.execute("edit.autoFill", serde_json::json!({"source": "A2:A3", "target": "A1:A3"})).unwrap();
        let sh = s.doc().unwrap().wb.active().unwrap();
        let text = |a: &str| crate::display::cell_text(&s.doc().unwrap().wb, sh, CellRef::parse(a).unwrap());
        assert_eq!([text("A1"), text("A6"), text("B6")], ["0", "5", "Item 5"]);
        assert!(holds_source_in_corner(RangeRef::parse("B5").unwrap(), RangeRef::parse("B3:B5").unwrap()));
        assert!(holds_source_in_corner(RangeRef::parse("A:A").unwrap(), RangeRef::parse("A:C").unwrap()));
        assert!(holds_source_in_corner(RangeRef::parse("B5:C9").unwrap(), RangeRef::parse("B5:D13").unwrap()));
        assert!(holds_source_in_corner(RangeRef::parse("B1:B2").unwrap(), RangeRef::parse("A1:B4").unwrap()));
        assert!(!holds_source_in_corner(RangeRef::parse("A:A").unwrap(), RangeRef::parse("1:1").unwrap()));
    }
}
