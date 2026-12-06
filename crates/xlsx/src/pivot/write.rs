use super::*;

#[derive(Default)]
struct Stats {
    blank: bool,
    text: bool,
    number: bool,
    non_int: bool,
    boolean: bool,
    error: bool,
    long: bool,
    min: f64,
    max: f64,
}

impl Stats {
    fn add(&mut self, v: &Value) {
        match v {
            Value::Empty => self.blank = true,
            Value::Number(n) => {
                if !self.number {
                    self.min = *n;
                    self.max = *n;
                }
                self.number = true;
                self.min = self.min.min(*n);
                self.max = self.max.max(*n);
                if n.fract() != 0.0 {
                    self.non_int = true;
                }
            }
            Value::Text(t) => {
                self.text = true;
                if t.chars().count() > 255 {
                    self.long = true;
                }
            }
            Value::Bool(_) => self.boolean = true,
            Value::Error(_) => self.error = true,
            Value::Array(_) => self.add(&v.scalar()),
        }
    }
    /// Excel counts booleans and errors as strings in the cache field flags.
    fn strings(&self) -> bool {
        self.text || self.boolean || self.error
    }
    /// Kinds for `containsMixedTypes`: strings (text, booleans, errors) and numbers.
    fn kinds(&self) -> usize {
        usize::from(self.strings()) + usize::from(self.number)
    }
}

/// Date or numeric range grouping of a cache field.
struct Group {
    by: PivotDateGroup,
    /// Numeric range grouping (then `by` is `None`): the dialog's settings and the resolved ranges.
    range: Option<(PivotRangeGroup, RangeBins)>,
    /// The database field the grouping applies to.
    base: usize,
    /// The next (coarser) grouping field of the same base.
    par: Option<usize>,
    start: f64,
    end: f64,
    /// Starting at / Ending at were typed (`autoStart="0"` / `autoEnd="0"`).
    auto_start: bool,
    auto_end: bool,
    /// Number of days (Days grouping), written as `groupInterval` when above 1.
    interval: u32,
    /// Group item captions, including the `<start` and `>end` items.
    items: Vec<String>,
}

struct CField {
    name: String,
    /// Column offset in the source (database fields only).
    col: Option<u32>,
    stats: Stats,
    /// Shared items (written when `itemized`).
    items: Vec<Value>,
    index: HashMap<Key, u32>,
    itemized: bool,
    group: Option<Group>,
    /// A calculated field's formula (without `=`); such fields aren't database fields.
    formula: Option<String>,
}

impl CField {
    fn is_date_group(&self) -> bool {
        self.group.as_ref().is_some_and(|g| g.range.is_none())
    }
    /// Item captions the PivotTable's `<item x>` indices refer to.
    fn item_labels(&self) -> Vec<String> {
        match &self.group {
            Some(g) => g.items.clone(),
            None => self.items.iter().map(label).collect(),
        }
    }
}

/// A cache built from a PivotTable's source.
struct Cache {
    fields: Vec<CField>,
    /// Pivot field → cache field, by the pivot field's position in rows, then columns.
    axis_map: Vec<Option<usize>>,
    source_xml: String,
    records: Option<(u64, String)>,
}

/// PivotTables being written; the tables themselves are finished after the styles part (their
/// value number formats need style number-format ids).
#[derive(Default)]
pub struct PivotWriter {
    /// (cache id, workbook-relative part name).
    caches: Vec<(u32, String)>,
    pending: Vec<Pending>,
    tables: u32,
    /// Model sheet index → the `sheetId` written, which a PivotTable slicer cache names its
    /// PivotTable's sheet by.
    sheet_ids: HashMap<usize, u32>,
    /// Cache ids taken by kept pivot caches (PivotTables on another workbook).
    reserved: Vec<u32>,
    /// `<pivotCache>` entries of the kept caches.
    kept_entries: String,
    next_id: u32,
}

struct Pending {
    part: String,
    sheet: usize,
    idx: usize,
    cache_id: u32,
    cache: Cache,
}

impl PivotWriter {
    /// A writer whose caches don't reuse the kept caches' ids; `kept_entries` (their
    /// `<pivotCache>` elements) are listed with the written ones.
    pub fn new(reserved: Vec<u32>, kept_entries: String) -> PivotWriter {
        PivotWriter { reserved, kept_entries, ..PivotWriter::default() }
    }

    fn next_cache_id(&mut self) -> u32 {
        loop {
            self.next_id = self.next_id.saturating_add(1);
            if !self.reserved.contains(&self.next_id) || self.next_id == u32::MAX {
                return self.next_id;
            }
        }
    }

    /// Writes the caches of a sheet's PivotTables and adds the sheet's relationships to its
    /// PivotTable parts. Pivots whose source can't be resolved are not written.
    pub fn add_sheet(&mut self, wb: &Workbook, si: usize, out: &mut Out, rels: &mut Rels) {
        let Some(sheet) = wb.sheet(si) else { return };
        for (idx, pt) in sheet.pivots.iter().enumerate() {
            let Some(cache) = build_cache(wb, pt, si) else { continue };
            let n = self.caches.len() as u32 + 1;
            let cache_id = self.next_cache_id();
            let cache_part = format!("xl/pivotCache/pivotCacheDefinition{n}.xml");
            let rec_rid = if let Some((count, xml)) = &cache.records {
                let mut r = Rels::default();
                let rid = r.add("pivotCacheRecords", &format!("pivotCacheRecords{n}.xml"));
                out.part(&format!("xl/pivotCache/_rels/pivotCacheDefinition{n}.xml.rels"), None, r.xml().into_bytes());
                let s = format!("{XML_DECL}<pivotCacheRecords xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\" count=\"{count}\">{xml}</pivotCacheRecords>");
                out.part(&format!("xl/pivotCache/pivotCacheRecords{n}.xml"), Some(CT_PIVOT_CACHE_REC), s.into_bytes());
                Some(rid)
            } else {
                None
            };
            // A refresh on open would recompute a Distinct Count field as Count (the file format has
            // no distinct count), so such a PivotTable opens showing the values on the sheet.
            let refresh_on_load = !pt.values.iter().any(|v| v.func == PivotFunc::DistinctCount);
            // A slicer finds the cache it filters by this id (`x14:pivotCacheDefinition`).
            let slicer_id = has_slicer(wb, pt.id).then_some(cache_id);
            let xml = cache_xml(&cache, rec_rid.as_deref(), wb.date_system, refresh_on_load, slicer_id);
            out.part(&cache_part, Some(CT_PIVOT_CACHE_DEF), xml.into_bytes());
            self.caches.push((cache_id, format!("pivotCache/pivotCacheDefinition{n}.xml")));
            self.tables += 1;
            let t = self.tables;
            rels.add("pivotTable", &format!("../pivotTables/pivotTable{t}.xml"));
            let mut tr = Rels::default();
            tr.add("pivotCacheDefinition", &format!("../pivotCache/pivotCacheDefinition{n}.xml"));
            out.part(&format!("xl/pivotTables/_rels/pivotTable{t}.xml.rels"), None, tr.xml().into_bytes());
            self.pending.push(Pending { part: format!("xl/pivotTables/pivotTable{t}.xml"), sheet: si, idx, cache_id, cache });
        }
    }

    /// Records the `sheetId` written for model sheet `si`.
    pub fn note_sheet_id(&mut self, si: usize, id: u32) {
        self.sheet_ids.insert(si, id);
    }

    /// Writes the PivotTable slicer caches the sheets planned (`out.slicer_names.pivot_written`)
    /// and adds their workbook relationships; returns the relationship ids for the workbook's
    /// `x14:slicerCaches` extension. A cache whose PivotTable wasn't written is left out.
    pub fn write_slicer_caches(&self, wb: &Workbook, out: &mut Out, wb_rels: &mut Rels) -> Vec<String> {
        let planned = std::mem::take(&mut out.slicer_names.pivot_written);
        let mut rids = Vec::new();
        for pc in &planned {
            let found = self.pending.iter().find_map(|p| {
                let pt = wb.sheet(p.sheet)?.pivots.get(p.idx)?;
                (pt.id == pc.pivot).then_some((p, pt))
            });
            let Some((p, pt)) = found else { continue };
            let Some(tab) = self.sheet_ids.get(&p.sheet) else { continue };
            let Some(field) = p.cache.fields.iter().find(|f| f.col.is_some() && same(&f.name, &pc.field)) else { continue };
            let selected = pt.filters.iter().find(|f| same(&f.source_col, &pc.field)).and_then(|f| f.selected.as_ref());
            let items: Vec<(usize, bool)> =
                field.item_labels().iter().enumerate().map(|(x, l)| (x, selected.is_none_or(|sel| sel.iter().any(|v| same(v, l))))).collect();
            let name = if pt.name.trim().is_empty() { format!("PivotTable{}", p.idx + 1) } else { pt.name.clone() };
            let xml = crate::slicer::pivot_cache_xml(&pc.name, &field.name, *tab, &name, p.cache_id, &items);
            out.part(&format!("xl/{}", pc.part), Some(crate::slicer::CT_SLICER_CACHE), xml.into_bytes());
            rids.push(wb_rels.add_uri(crate::slicer::REL_SLICER_CACHE, &pc.part));
        }
        out.slicer_names.pivot_written = planned;
        rids
    }

    /// Adds the workbook relationships to the caches; returns the `<pivotCaches>` element (empty
    /// when there are none).
    pub fn workbook_xml(&self, wb_rels: &mut Rels) -> String {
        if self.caches.is_empty() && self.kept_entries.is_empty() {
            return String::new();
        }
        let mut s = String::from("<pivotCaches>");
        s.push_str(&self.kept_entries);
        for (id, target) in &self.caches {
            let rid = wb_rels.add("pivotCacheDefinition", target);
            let _ = write!(s, "<pivotCache cacheId=\"{id}\" r:id=\"{rid}\"/>");
        }
        s.push_str("</pivotCaches>");
        s
    }

    /// Number formats used by value fields (to be registered in the styles part).
    pub fn number_formats(&self, wb: &Workbook) -> Vec<String> {
        let mut v = Vec::new();
        for p in &self.pending {
            if let Some(pt) = wb.sheet(p.sheet).and_then(|s| s.pivots.get(p.idx)) {
                let fields = pt.rows.iter().chain(pt.columns.iter()).filter_map(|f| f.number_format.as_ref());
                for f in pt.values.iter().filter_map(|v| v.number_format.as_ref()).chain(fields) {
                    if !v.contains(f) {
                        v.push(f.clone());
                    }
                }
            }
        }
        v
    }

    /// Writes the PivotTable parts. `fmt_id` maps a number format code to its styles id.
    pub fn finish(self, wb: &Workbook, out: &mut Out, fmt_id: &dyn Fn(&str) -> Option<u32>) {
        for p in self.pending {
            let Some(pt) = wb.sheet(p.sheet).and_then(|s| s.pivots.get(p.idx)) else { continue };
            // Japanese Excel captions the Σ Values field 値.
            let data_caption = if wb.region.is_japanese() { "値" } else { "Values" };
            let xml = table_xml(pt, p.idx, p.cache_id, &p.cache, fmt_id, data_caption);
            out.part(&p.part, Some(CT_PIVOT_TABLE), xml.into_bytes());
        }
    }
}

/// Resolves a pivot source to (sheet, range including the header row, worksheetSource XML).
fn resolve_source(wb: &Workbook, text: &str, default_sheet: usize, depth: u32) -> Option<(usize, RangeRef, String)> {
    let t = text.trim().trim_start_matches('=').trim();
    if t.is_empty() || depth > 4 {
        return None;
    }
    if let Some((si, ti)) = wb.table(t)
        && let Some(sh) = wb.sheet(si)
        && let Some(tb) = sh.tables.get(ti)
    {
        if !tb.header_row {
            return None;
        }
        let end_row = tb.range.end.row.saturating_sub(tb.totals_row as u32).max(tb.range.start.row);
        let r = RangeRef::new(tb.range.start, CellRef::new(end_row, tb.range.end.col));
        // Table names are sanitized when written; refer by range when this one would change.
        let valid = !tb.name.is_empty()
            && tb.name.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '.')
            && tb.name.starts_with(|c: char| c.is_alphabetic() || c == '_')
            && CellRef::parse(&tb.name).is_none();
        let xml = if valid { format!("<worksheetSource name=\"{}\"/>", esc_attr(&tb.name)) } else { range_source_xml(&sh.name, r) };
        return Some((si, r, xml));
    }
    let (sheet, body) = gridcraft_core::split_sheet(t);
    if let Some(r) = RangeRef::parse(body) {
        let si = match &sheet {
            Some(n) => wb.sheet_index(n)?,
            None => default_sheet,
        };
        let sh = wb.sheet(si)?;
        let r = if r.is_full_cols() || r.is_full_rows() { r.intersection(&sh.used_range()?)? } else { r };
        return Some((si, r, range_source_xml(&sh.name, r)));
    }
    if sheet.is_none()
        && let Some(n) = wb.name(t, default_sheet)
    {
        let (si, r, _) = resolve_source(wb, &n.formula.clone(), default_sheet, depth + 1)?;
        let xml = if n.scope.is_none() {
            format!("<worksheetSource name=\"{}\"/>", esc_attr(&n.name))
        } else {
            wb.sheet(si).map(|s| range_source_xml(&s.name, r))?
        };
        return Some((si, r, xml));
    }
    None
}

fn range_source_xml(sheet: &str, r: RangeRef) -> String {
    let name: String = sheet.chars().take(31).collect();
    format!("<worksheetSource ref=\"{}\" sheet=\"{}\"/>", r.a1(), esc_attr(&name))
}

fn header_text(v: &Value) -> String {
    match v {
        Value::Empty => String::new(),
        v => label(v).trim().to_string(),
    }
}

fn cache_fields(sh: &gridcraft_model::Sheet, r: RangeRef) -> Vec<CField> {
    let mut fields: Vec<CField> = Vec::new();
    // Lower-case names taken, and the next suffix for each header (linear for repeated headers).
    let mut taken = std::collections::HashSet::new();
    let mut next_suffix: HashMap<String, usize> = HashMap::new();
    for (k, c) in (r.start.col..=r.end.col).enumerate() {
        let mut h = header_text(&sh.value(CellRef::new(r.start.row, c)).scalar());
        if h.is_empty() {
            h = format!("Column{}", k + 1);
        }
        let mut n = h.clone();
        let mut i = next_suffix.get(&h.to_lowercase()).copied().unwrap_or(2);
        while taken.contains(&n.to_lowercase()) {
            n = format!("{h}{i}");
            i += 1;
        }
        next_suffix.insert(h.to_lowercase(), i);
        taken.insert(n.to_lowercase());
        fields.push(CField {
            name: n,
            col: Some(k as u32),
            stats: Stats::default(),
            items: vec![],
            index: HashMap::new(),
            itemized: false,
            group: None,
            formula: None,
        });
    }
    fields
}

fn group_cache_fields(fields: &mut Vec<CField>, axis: &[&PivotField], date_system: DateSystem, ja: bool) {
    let find = |fields: &[CField], name: &str| fields.iter().position(|f| f.col.is_some() && same(&f.name, name));
    let groupable = |f: &CField| {
        let s = &f.stats;
        s.number
            && !s.text
            && !s.boolean
            && !s.error
            && datetime_from_serial(date_system, s.min).is_some()
            && datetime_from_serial(date_system, s.max).is_some()
    };
    // Numeric ranges replace the base field's items in place (one level, no extra fields).
    for pf in axis {
        let Some(g) = pf.range_group else { continue };
        let Some(b) = find(fields, &pf.source_col) else { continue };
        let Some(f) = fields.get_mut(b) else { continue };
        let s = &f.stats;
        if f.group.is_some() || !s.number || s.text || s.boolean || s.error {
            continue;
        }
        if let Some(bins) = g.bins(s.min, s.max, !s.non_int) {
            f.group = Some(Group {
                by: PivotDateGroup::None,
                range: Some((g, bins)),
                base: b,
                par: None,
                start: bins.start,
                end: bins.end,
                auto_start: g.auto_start,
                auto_end: g.auto_end,
                interval: 0,
                items: bins.labels(),
            });
        }
    }
    // (base column field, its levels' first axis field, groupings fine → coarse)
    let mut groupings: Vec<(usize, &PivotField, Vec<PivotDateGroup>)> = Vec::new();
    for pf in axis {
        let Some(b) = find(fields, &pf.source_col) else { continue };
        if pf.date_group == PivotDateGroup::None || pf.range_group.is_some() || !fields.get(b).is_some_and(groupable) {
            continue;
        }
        match groupings.iter_mut().find(|(x, _, _)| *x == b) {
            Some((_, _, v)) => {
                if !v.contains(&pf.date_group) {
                    v.push(pf.date_group);
                }
            }
            None => groupings.push((b, pf, vec![pf.date_group])),
        }
    }
    for (b, pf, list) in groupings.iter_mut() {
        list.sort_by_key(|g| std::cmp::Reverse(g.rank()));
        let (min, max) = fields.get(*b).map(|f| (f.stats.min, f.stats.max)).unwrap_or((0.0, 0.0));
        // Excel saves day-based ranges as whole days, the end as the day after the last date.
        let whole = list.first().is_some_and(|g| g.rank() <= PivotDateGroup::Days.rank());
        let start = pf.date_start.map(|s| if whole { s.floor() } else { s }).unwrap_or(min.floor());
        let end = match pf.date_end {
            Some(e) if whole => e.floor() + 1.0,
            Some(e) => e,
            None => max.floor() + 1.0,
        };
        let interval = if list.as_slice() == [PivotDateGroup::Days] { pf.date_days } else { 0 };
        let make = |by: PivotDateGroup| Group {
            by,
            range: None,
            base: *b,
            par: None,
            start,
            end,
            auto_start: pf.date_start.is_none(),
            auto_end: pf.date_end.is_none(),
            interval: if by == PivotDateGroup::Days { interval } else { 0 },
            items: date_group_items(date_system, by, ja, start, end, if by == PivotDateGroup::Days { interval } else { 0 }),
        };
        let mut prev = *b;
        for (k, by) in list.iter().enumerate() {
            if k == 0 {
                if let Some(f) = fields.get_mut(*b) {
                    f.group = Some(make(*by));
                }
                continue;
            }
            let new = fields.len();
            let caption = by.caption(ja);
            let mut n = caption.to_string();
            let mut i = 2;
            while fields.iter().any(|f| same(&f.name, &n)) {
                n = format!("{caption}{i}");
                i += 1;
            }
            if let Some(g) = fields.get_mut(prev).and_then(|f| f.group.as_mut()) {
                g.par = Some(new);
            }
            fields.push(CField {
                name: n,
                col: None,
                stats: Stats::default(),
                items: vec![],
                index: HashMap::new(),
                itemized: false,
                group: Some(make(*by)),
                formula: None,
            });
            prev = new;
        }
    }
}

/// Whether a slicer of the workbook filters the PivotTable with id `id`.
fn has_slicer(wb: &Workbook, id: u32) -> bool {
    wb.sheets.iter().any(|sh| sh.slicers.iter().any(|s| s.pivot == Some(id)))
}

fn build_cache(wb: &Workbook, pt: &PivotTable, pivot_sheet: usize) -> Option<Cache> {
    let (si, r, source_xml) = resolve_source(wb, &pt.source, pivot_sheet, 0)?;
    if r.count() > MAX_SOURCE_CELLS {
        return None;
    }
    let sh = wb.sheet(si)?;
    let mut fields = cache_fields(sh, r);
    let find = |fields: &[CField], name: &str| fields.iter().position(|f| f.col.is_some() && same(&f.name, name));

    // Records (rows that aren't entirely blank), read once.
    let mut rows: Vec<u32> = Vec::new();
    if r.end.row > r.start.row {
        for row in r.start.row + 1..=r.end.row {
            let blank = (r.start.col..=r.end.col).all(|c| sh.value(CellRef::new(row, c)).scalar().is_empty());
            if !blank {
                rows.push(row);
            }
        }
    }
    for &row in &rows {
        for f in fields.iter_mut() {
            let c = r.start.col + f.col.unwrap_or(0);
            f.stats.add(&sh.value(CellRef::new(row, c)).scalar());
        }
    }

    // Which fields are on an axis, and how dates are grouped: per base column, the base field
    // takes the finest grouping and coarser ones become extra (non-database) fields chained
    // through `par`, as Excel lays them out.
    let axis: Vec<&PivotField> = pt.rows.iter().chain(pt.columns.iter()).collect();
    group_cache_fields(&mut fields, &axis, wb.date_system, is_ja(wb, pt));
    let mut axis_map: Vec<Option<usize>> = Vec::with_capacity(axis.len());
    for pf in &axis {
        let Some(b) = find(&fields, &pf.source_col) else {
            axis_map.push(None);
            continue;
        };
        let grouped = fields.iter().position(|f| {
            f.group.as_ref().is_some_and(|g| g.base == b && if pf.range_group.is_some() { g.range.is_some() } else { g.by == pf.date_group })
        });
        match grouped {
            Some(i) if pf.date_group != PivotDateGroup::None || pf.range_group.is_some() => axis_map.push(Some(i)),
            _ => {
                if let Some(f) = fields.get_mut(b)
                    && f.group.is_none()
                {
                    f.itemized = true;
                }
                axis_map.push(Some(b));
            }
        }
    }
    // Page fields (filters not on an axis) need items too.
    for f in &pt.filters {
        let on_axis = axis.iter().any(|a| same(&a.source_col, &f.source_col));
        if !on_axis
            && let Some(i) = find(&fields, &f.source_col)
            && let Some(cf) = fields.get_mut(i)
        {
            cf.itemized = true;
        }
    }
    // A slicer's field lists its items in the slicer cache by their shared item index.
    for sl in wb.sheets.iter().flat_map(|sh| sh.slicers.iter()).filter(|sl| sl.pivot == Some(pt.id)) {
        if let Some(i) = find(&fields, &sl.column)
            && let Some(cf) = fields.get_mut(i)
            && cf.group.is_none()
        {
            cf.itemized = true;
        }
    }
    for f in fields.iter_mut() {
        if f.group.is_some() {
            f.itemized = false;
        } else if f.col.is_some() && (f.stats.text || f.stats.boolean || f.stats.error) {
            f.itemized = true;
        }
    }
    // Shared items, in order of first appearance.
    for &row in &rows {
        for f in fields.iter_mut().filter(|f| f.itemized) {
            let c = r.start.col + f.col.unwrap_or(0);
            let v = sh.value(CellRef::new(row, c)).scalar();
            let k = key(&v);
            if !f.index.contains_key(&k) && f.items.len() < MAX_ITEMS {
                f.index.insert(k, f.items.len() as u32);
                f.items.push(v);
            }
        }
    }
    // Records snapshot.
    let db_fields = fields.iter().filter(|f| f.col.is_some()).count() as u64;
    let records = if (rows.len() as u64).saturating_mul(db_fields) <= MAX_RECORD_CELLS {
        let mut s = String::new();
        for &row in &rows {
            s.push_str("<r>");
            for f in fields.iter().filter(|f| f.col.is_some()) {
                let c = r.start.col + f.col.unwrap_or(0);
                let v = sh.value(CellRef::new(row, c)).scalar();
                if f.itemized {
                    match f.index.get(&key(&v)) {
                        Some(i) => {
                            let _ = write!(s, "<x v=\"{i}\"/>");
                        }
                        None => s.push_str(&item_xml(&v, wb.date_system, false)),
                    }
                } else {
                    s.push_str(&item_xml(&v, wb.date_system, f.is_date_group()));
                }
            }
            s.push_str("</r>");
        }
        Some((rows.len() as u64, s))
    } else {
        None
    };
    // Calculated fields come after the database and grouping fields.
    for cf in &pt.calculated_fields {
        let f = cf.formula.trim();
        let f = f.strip_prefix('=').unwrap_or(f).trim();
        if cf.name.trim().is_empty() || f.is_empty() || fields.iter().any(|x| same(&x.name, &cf.name)) {
            continue;
        }
        fields.push(CField {
            name: cf.name.clone(),
            col: None,
            stats: Stats::default(),
            items: vec![],
            index: HashMap::new(),
            itemized: false,
            group: None,
            formula: Some(f.to_string()),
        });
    }
    Some(Cache { fields, axis_map, source_xml, records })
}

/// A cache value element (`<n>`, `<s>`, `<m>`…); `date` writes numbers as `<d>`.
fn item_xml(v: &Value, sys: DateSystem, date: bool) -> String {
    match v {
        Value::Empty => "<m/>".into(),
        Value::Number(n) => {
            if date && let Some(d) = iso(sys, *n) {
                return format!("<d v=\"{d}\"/>");
            }
            format!("<n v=\"{}\"/>", crate::xml::num(*n))
        }
        Value::Text(t) => format!("<s v=\"{}\"/>", esc_attr(t)),
        Value::Bool(b) => format!("<b v=\"{}\"/>", u8::from(*b)),
        Value::Error(e) => format!("<e v=\"{}\"/>", esc_attr(e.as_str())),
        Value::Array(_) => item_xml(&v.scalar(), sys, date),
    }
}

fn cache_xml(c: &Cache, records_rid: Option<&str>, sys: DateSystem, refresh_on_load: bool, slicer_id: Option<u32>) -> String {
    let mut s = format!("{XML_DECL}<pivotCacheDefinition xmlns=\"{NS_MAIN}\" xmlns:r=\"{NS_REL}\"");
    match (records_rid, &c.records) {
        (Some(rid), Some((count, _))) => {
            let _ = write!(s, " r:id=\"{rid}\" recordCount=\"{count}\"");
        }
        _ => s.push_str(" saveData=\"0\""),
    }
    if refresh_on_load {
        s.push_str(" refreshOnLoad=\"1\"");
    }
    s.push_str(" refreshedBy=\"GridCraft\" createdVersion=\"6\" refreshedVersion=\"6\" minRefreshableVersion=\"3\">");
    let _ = write!(s, "<cacheSource type=\"worksheet\">{}</cacheSource>", c.source_xml);
    let _ = write!(s, "<cacheFields count=\"{}\">", c.fields.len());
    for f in &c.fields {
        // Excel gives the date field its date format; the extra level fields (Years…) have none.
        let fmt = if f.is_date_group() && f.col.is_some() { 14 } else { 0 };
        let _ = write!(s, "<cacheField name=\"{}\" numFmtId=\"{fmt}\"", esc_attr(&f.name));
        if let Some(formula) = &f.formula {
            let _ = write!(s, " formula=\"{}\"", esc_attr(formula));
        }
        if f.col.is_none() {
            s.push_str(" databaseField=\"0\"");
        }
        s.push('>');
        let st = &f.stats;
        if f.col.is_some() {
            s.push_str("<sharedItems");
            if f.is_date_group() {
                s.push_str(" containsSemiMixedTypes=\"0\" containsNonDate=\"0\" containsDate=\"1\" containsString=\"0\"");
                if st.blank {
                    s.push_str(" containsBlank=\"1\"");
                }
                if let (Some(a), Some(b)) = (iso(sys, st.min), iso(sys, st.max)) {
                    let _ = write!(s, " minDate=\"{a}\" maxDate=\"{b}\"");
                }
            } else {
                if !st.strings() && !st.blank {
                    s.push_str(" containsSemiMixedTypes=\"0\"");
                }
                if !st.strings() {
                    s.push_str(" containsString=\"0\"");
                }
                if st.blank {
                    s.push_str(" containsBlank=\"1\"");
                }
                if st.kinds() > 1 {
                    s.push_str(" containsMixedTypes=\"1\"");
                }
                if st.number {
                    s.push_str(" containsNumber=\"1\"");
                    if !st.non_int {
                        s.push_str(" containsInteger=\"1\"");
                    }
                    let _ = write!(s, " minValue=\"{}\" maxValue=\"{}\"", crate::xml::num(st.min), crate::xml::num(st.max));
                }
                if st.long {
                    s.push_str(" longText=\"1\"");
                }
            }
            if f.itemized {
                let _ = write!(s, " count=\"{}\">", f.items.len());
                for v in &f.items {
                    s.push_str(&item_xml(v, sys, false));
                }
                s.push_str("</sharedItems>");
            } else {
                s.push_str("/>");
            }
        }
        if let Some(g) = &f.group {
            s.push_str("<fieldGroup");
            if let Some(p) = g.par {
                let _ = write!(s, " par=\"{p}\"");
            }
            let _ = write!(s, " base=\"{}\">", g.base);
            s.push_str("<rangePr");
            if !g.auto_start {
                s.push_str(" autoStart=\"0\"");
            }
            if !g.auto_end {
                s.push_str(" autoEnd=\"0\"");
            }
            if let Some((_, bins)) = &g.range {
                // `groupBy` defaults to `range`.
                let num = crate::xml::num;
                let _ = write!(s, " startNum=\"{}\" endNum=\"{}\" groupInterval=\"{}\"", num(bins.start), num(bins.end), num(bins.interval));
            } else {
                let _ = write!(s, " groupBy=\"{}\"", g.by.name());
                if let (Some(a), Some(b)) = (iso(sys, g.start), iso(sys, g.end)) {
                    let _ = write!(s, " startDate=\"{a}\" endDate=\"{b}\"");
                }
            }
            if g.interval > 1 {
                let _ = write!(s, " groupInterval=\"{}\"", g.interval);
            }
            let _ = write!(s, "/><groupItems count=\"{}\">", g.items.len());
            for it in &g.items {
                let _ = write!(s, "<s v=\"{}\"/>", esc_attr(it));
            }
            s.push_str("</groupItems></fieldGroup>");
        }
        s.push_str("</cacheField>");
    }
    s.push_str("</cacheFields>");
    if let Some(id) = slicer_id {
        let _ = write!(
            s,
            "<extLst><ext uri=\"{{725AE2AE-9491-48be-B2B4-4EB974FC3084}}\" xmlns:x14=\"{NS_X14}\"><x14:pivotCacheDefinition pivotCacheId=\"{id}\"/></ext></extLst>"
        );
    }
    s.push_str("</pivotCacheDefinition>");
    s
}

/// A field's `<items>` order (cache item indexes): its manual order when it isn't auto-sorted
/// (unlisted items after), else cache order.
fn written_order(labels: &[String], af: Option<&PivotField>) -> Vec<usize> {
    let mut order: Vec<usize> = (0..labels.len()).collect();
    if let Some(af) = af.filter(|f| f.sort == PivotSort::None && !f.item_order.is_empty()) {
        let mut rank: HashMap<String, usize> = HashMap::with_capacity(af.item_order.len());
        for (r, o) in af.item_order.iter().enumerate() {
            rank.entry(o.to_lowercase()).or_insert(r);
        }
        order.sort_by_cached_key(|x| labels.get(*x).and_then(|l| rank.get(&l.to_lowercase()).copied()).unwrap_or(usize::MAX));
    }
    order
}

struct PivotTableLayout<'a> {
    row_fields: Vec<usize>,
    column_fields: Vec<usize>,
    hidden_fields: HashMap<usize, &'a PivotFilter>,
    page_fields: Vec<(usize, &'a PivotFilter)>,
    values: Vec<(usize, &'a PivotValue)>,
}

fn table_xml(pt: &PivotTable, idx: usize, cache_id: u32, c: &Cache, fmt_id: &dyn Fn(&str) -> Option<u32>, data_caption: &str) -> String {
    let find_db = |name: &str| c.fields.iter().position(|f| f.col.is_some() && same(&f.name, name));
    let row_fields: Vec<usize> = c.axis_map.iter().take(pt.rows.len()).filter_map(|x| *x).collect();
    let column_fields: Vec<usize> = c.axis_map.iter().skip(pt.rows.len()).filter_map(|x| *x).collect();
    // Filters: on an axis field → hidden items there; otherwise a page field.
    let mut hidden: HashMap<usize, &PivotFilter> = HashMap::new();
    let mut pages: Vec<(usize, &PivotFilter)> = Vec::new();
    for f in &pt.filters {
        // A field on several date levels keeps its hidden items on the finest (its own) level.
        let axis_pos = pt
            .rows
            .iter()
            .chain(pt.columns.iter())
            .enumerate()
            .filter(|(_, a)| same(&a.source_col, &f.source_col))
            .max_by_key(|(_, a)| if a.date_group == PivotDateGroup::None { 0 } else { a.date_group.rank() + 1 })
            .map(|(p, _)| p);
        match axis_pos {
            Some(p) => {
                if let Some(Some(i)) = c.axis_map.get(p) {
                    hidden.insert(*i, f);
                }
            }
            None => {
                if let Some(i) = find_db(&f.source_col) {
                    // A slicer's field in no area hides items without being a page field.
                    if !f.hidden_only && !pages.iter().any(|(j, _)| *j == i) {
                        pages.push((i, f));
                    }
                    hidden.entry(i).or_insert(f);
                }
            }
        }
    }
    let find_calc = |name: &str| c.fields.iter().position(|f| f.formula.is_some() && same(&f.name, name));
    let values: Vec<(usize, &PivotValue)> =
        pt.values.iter().filter_map(|v| find_db(&v.source_col).or_else(|| find_calc(&v.source_col)).map(|i| (i, v))).collect();
    let layout = PivotTableLayout { row_fields, column_fields, hidden_fields: hidden, page_fields: pages, values };

    let compact = pt.layout == PivotLayout::Compact;
    let name = if pt.name.trim().is_empty() { format!("PivotTable{}", idx + 1) } else { pt.name.clone() };
    let mut s = format!(
        "{XML_DECL}<pivotTableDefinition xmlns=\"{NS_MAIN}\" name=\"{}\" cacheId=\"{cache_id}\" applyNumberFormats=\"0\" applyBorderFormats=\"0\" applyFontFormats=\"0\" applyPatternFormats=\"0\" applyAlignmentFormats=\"0\" applyWidthHeightFormats=\"1\" dataCaption=\"{}\"",
        esc_attr(&name),
        esc_attr(pt.data_caption.as_deref().unwrap_or(data_caption))
    );
    if let Some(c) = &pt.grand_total_caption {
        let _ = write!(s, " grandTotalCaption=\"{}\"", esc_attr(c));
    }
    if let Some(c) = &pt.empty_caption {
        let _ = write!(s, " missingCaption=\"{}\"", esc_attr(c));
    }
    s.push_str(" updatedVersion=\"6\" minRefreshableVersion=\"3\" useAutoFormatting=\"1\" itemPrintTitles=\"1\" createdVersion=\"6\" indent=\"0\"");
    match pt.layout {
        PivotLayout::Compact => s.push_str(" outline=\"1\" outlineData=\"1\""),
        PivotLayout::Outline => s.push_str(" compact=\"0\" compactData=\"0\" outline=\"1\" outlineData=\"1\""),
        PivotLayout::Tabular => s.push_str(" compact=\"0\" compactData=\"0\""),
    }
    if pt.values_on_rows {
        s.push_str(" dataOnRows=\"1\"");
    }
    if !pt.show_headers {
        s.push_str(" showHeaders=\"0\"");
    }
    if !pt.enable_show_details {
        s.push_str(" enableDrill=\"0\"");
    }
    if !pt.show_expand_buttons {
        s.push_str(" showDrill=\"0\"");
    }
    // `rowGrandTotals` is the grand total row below the report (Excel's "On for Columns"),
    // `colGrandTotals` the grand total column at its right ("On for Rows").
    if !pt.grand_totals_cols {
        s.push_str(" rowGrandTotals=\"0\"");
    }
    if !pt.grand_totals_rows {
        s.push_str(" colGrandTotals=\"0\"");
    }
    s.push_str(" multipleFieldFilters=\"0\"");
    if pt.classic_layout {
        s.push_str(" gridDropZones=\"1\"");
    }
    if let Some(c) = &pt.row_header_caption {
        let _ = write!(s, " rowHeaderCaption=\"{}\"", esc_attr(c));
    }
    if let Some(c) = &pt.col_header_caption {
        let _ = write!(s, " colHeaderCaption=\"{}\"", esc_attr(c));
    }
    s.push('>');

    // Location: the body (report filters sit above it).
    let a = pt.anchor;
    let end = pt.last_range.map(|r| r.end).unwrap_or(a);
    let loc = RangeRef::new(a, CellRef::new(end.row.max(a.row), end.col.max(a.col)));
    let k = layout.values.len();
    // Σ Values (two or more value fields): its index among the written fields of its axis.
    let (row_map, _) = c.axis_map.split_at(pt.rows.len().min(c.axis_map.len()));
    let values_at = |map: &[Option<usize>], n: usize| pt.values_position.map_or(n, |p| map.iter().take(p).filter(|x| x.is_some()).count());
    let row_values = (k > 1 && pt.values_on_rows).then(|| values_at(row_map, layout.row_fields.len()));
    // In Columns Σ Values comes after the last field: the column layout doesn't place it elsewhere.
    let col_values = (k > 1 && !pt.values_on_rows).then_some(layout.column_fields.len());
    // The engine shows the Values row and the classic caption row only with field headers on.
    let values_row = layout.column_fields.is_empty()
        && !compact
        && pt.show_headers
        && ((col_values.is_some() && pt.show_values_row) || (k == 1 && pt.classic_layout));
    let first_data_row = if layout.column_fields.is_empty() {
        1 + usize::from(values_row)
    } else {
        1 + layout.column_fields.len() + usize::from(col_values.is_some())
    };
    let row_levels = layout.row_fields.len() + usize::from(row_values.is_some());
    let first_data_col = if row_levels == 0 && layout.column_fields.is_empty() {
        0
    } else if compact {
        1
    } else {
        row_levels.max(1)
    };
    // Two or more value fields in Columns alone: Excel 365 adds a `Values` caption row
    // when field headers are shown. Page-filter layouts retain their classic header row
    // unless the table explicitly hides the Values row.
    let hide_values_row =
        col_values.is_some() && layout.column_fields.is_empty() && (layout.page_fields.is_empty() || !pt.show_values_row) && pt.show_headers;
    let first_header_row = usize::from(!hide_values_row);
    let _ = write!(
        s,
        "<location ref=\"{}\" firstHeaderRow=\"{first_header_row}\" firstDataRow=\"{first_data_row}\" firstDataCol=\"{first_data_col}\"",
        loc.a1()
    );
    if !layout.page_fields.is_empty() {
        let _ = write!(s, " rowPageCount=\"{}\" colPageCount=\"1\"", layout.page_fields.len());
    }
    s.push_str("/>");

    write_pivot_fields(&mut s, pt, c, &layout, fmt_id);
    axis_fields_xml(&mut s, "rowFields", &layout.row_fields, row_values);
    axis_fields_xml(&mut s, "colFields", &layout.column_fields, col_values);
    write_page_fields(&mut s, c, &layout);
    write_data_fields(&mut s, c, &layout, fmt_id);
    s.push_str("<pivotTableStyleInfo");
    if !pt.style.is_empty() {
        let _ = write!(s, " name=\"{}\"", esc_attr(&pt.style));
    }
    s.push_str(" showRowHeaders=\"1\" showColHeaders=\"1\" showRowStripes=\"0\" showColStripes=\"0\" showLastColumn=\"1\"/>");
    write_filters(&mut s, pt, c, &layout);
    let overridden = pt.rows.iter().chain(&pt.columns).any(|f| f.subtotal.is_some_and(|own| own != pt.subtotals));
    if !pt.show_values_row || overridden {
        s.push_str("<extLst>");
        if !pt.show_values_row {
            let _ = write!(s, "<ext uri=\"{EXT_X14_TABLE}\" xmlns:x14=\"{NS_X14}\"><x14:pivotTableDefinition hideValuesRow=\"1\"/></ext>");
        }
        if overridden {
            let _ = write!(
                s,
                "<ext uri=\"{EXT_XPDL_TABLE}\" xmlns:xpdl=\"{NS_XPDL}\"><xpdl:pivotTableDefinition16 EnabledSubtotalsDefault=\"{}\"/></ext>",
                u8::from(pt.subtotals)
            );
        }
        s.push_str("</extLst>");
    }
    s.push_str("</pivotTableDefinition>");
    s
}

fn axis_field<'a>(pt: &'a PivotTable, c: &Cache, i: usize) -> Option<&'a PivotField> {
    let p = c.axis_map.iter().position(|x| *x == Some(i))?;
    pt.rows.iter().chain(pt.columns.iter()).nth(p)
}

#[allow(clippy::cognitive_complexity)] // One pass over the fields, each written with its items and extensions in schema order.
fn write_pivot_fields(s: &mut String, pt: &PivotTable, c: &Cache, layout: &PivotTableLayout<'_>, fmt_id: &dyn Fn(&str) -> Option<u32>) {
    let vals = &layout.values;
    let _ = write!(s, "<pivotFields count=\"{}\">", c.fields.len());
    for (i, f) in c.fields.iter().enumerate() {
        s.push_str("<pivotField");
        let axis = if layout.row_fields.contains(&i) {
            Some("axisRow")
        } else if layout.column_fields.contains(&i) {
            Some("axisCol")
        } else if layout.page_fields.iter().any(|(j, _)| *j == i) {
            Some("axisPage")
        } else {
            None
        };
        if let Some(ax) = axis {
            let _ = write!(s, " axis=\"{ax}\"");
        }
        if layout.values.iter().any(|(j, _)| *j == i) {
            s.push_str(" dataField=\"1\"");
        }
        if f.formula.is_some() {
            s.push_str(" dragToRow=\"0\" dragToCol=\"0\" dragToPage=\"0\"");
        }
        match pt.layout {
            PivotLayout::Compact => {}
            PivotLayout::Outline => s.push_str(" compact=\"0\""),
            PivotLayout::Tabular => s.push_str(" compact=\"0\" outline=\"0\""),
        }
        if f.is_date_group() && f.col.is_some() {
            s.push_str(" numFmtId=\"14\"");
        } else if let Some(id) = axis_field(pt, c, i).and_then(|f| f.number_format.as_deref()).and_then(fmt_id) {
            let _ = write!(s, " numFmtId=\"{id}\"");
        }
        let filter = layout.hidden_fields.get(&i).copied();
        let labels = f.item_labels();
        let is_page = axis == Some("axisPage");
        // Hidden items; never hide every item (a field needs one visible item).
        let mut hide: Vec<bool> = match filter.and_then(|f| f.selected.as_ref()) {
            Some(sel) if !(is_page && sel.len() == 1) => labels.iter().map(|l| !sel.iter().any(|x| same(x, l))).collect(),
            _ => vec![false; labels.len()],
        };
        if !hide.is_empty() && hide.iter().all(|h| *h) {
            hide.iter_mut().for_each(|h| *h = false);
        }
        if is_page && hide.iter().any(|h| *h) {
            s.push_str(" multipleItemSelectionAllowed=\"1\"");
        }
        s.push_str(" showAll=\"0\"");
        let af = axis_field(pt, c, i);
        if let Some(af) = af {
            match af.sort {
                PivotSort::Asc => s.push_str(" sortType=\"ascending\""),
                PivotSort::Desc => s.push_str(" sortType=\"descending\""),
                PivotSort::None => {}
            }
            if let Some(c) = &af.caption {
                let _ = write!(s, " name=\"{}\"", esc_attr(c));
            }
        }
        let subtotals = af.and_then(|f| f.subtotal).unwrap_or(pt.subtotals);
        if !subtotals {
            s.push_str(" defaultSubtotal=\"0\"");
        }
        if !pt.subtotals_top {
            s.push_str(" subtotalTop=\"0\"");
        }
        let row_axis = axis == Some("axisRow");
        if pt.blank_rows && row_axis {
            s.push_str(" insertBlankRow=\"1\"");
        }
        if axis.is_none() && filter.is_some_and(|f| f.hidden_only) && !labels.is_empty() {
            // A field in no area that a slicer filters: its items, the unselected ones hidden.
            let _ = write!(s, "><items count=\"{}\">", labels.len() + 1);
            for (x, _) in labels.iter().enumerate() {
                let _ = write!(s, "<item x=\"{x}\"{}/>", if hide.get(x).copied().unwrap_or(false) { " h=\"1\"" } else { "" });
            }
            s.push_str("<item t=\"default\"/></items></pivotField>");
        } else if axis.is_some() {
            let collapsed: &[String] = af.map(|f| f.collapsed_items.as_slice()).unwrap_or(&[]);
            let captions: &[(String, String)] = af.map(|f| f.item_captions.as_slice()).unwrap_or(&[]);
            // Items in display order: the manual order (unlisted items after), else cache order.
            let order = written_order(&labels, af);
            let count = labels.len() + usize::from(subtotals);
            let _ = write!(s, "><items count=\"{count}\">");
            for x in order {
                let Some(l) = labels.get(x) else { continue };
                let _ = write!(s, "<item");
                if let Some((_, n)) = captions.iter().find(|(il, _)| same(il, l)) {
                    let _ = write!(s, " n=\"{}\"", esc_attr(n));
                }
                let _ = write!(s, " x=\"{x}\"");
                if hide.get(x).copied().unwrap_or(false) {
                    s.push_str(" h=\"1\"");
                }
                if collapsed.iter().any(|cl| same(cl, l)) {
                    s.push_str(" sd=\"0\"");
                }
                s.push_str("/>");
            }
            if subtotals {
                s.push_str("<item t=\"default\"/>");
            }
            s.push_str("</items>");
            // Sort by a value field: the scope references the Values field's data item, then
            // the other axis's items it takes the values from (index into their `<items>`), as
            // the engine resolves them: outer field first, up to the first field it doesn't
            // name; none when it names an item that isn't there (the grand total).
            write_auto_sort_scope(s, pt, c, vals, af);
            // Repeat All Item Labels (the table's) or the field's own Repeat Item Labels.
            if (pt.repeat_labels && axis != Some("axisPage")) || af.is_some_and(|f| f.repeat_labels) {
                let _ =
                    write!(s, "<extLst><ext uri=\"{EXT_X14_FIELD}\" xmlns:x14=\"{NS_X14}\"><x14:pivotField fillDownLabels=\"1\"/></ext></extLst>");
            }
            s.push_str("</pivotField>");
        } else {
            s.push_str("/>");
        }
    }
    s.push_str("</pivotFields>");
}

fn write_auto_sort_scope(s: &mut String, pt: &PivotTable, c: &Cache, vals: &[(usize, &PivotValue)], af: Option<&PivotField>) {
    let Some(d) =
        af.filter(|f| f.sort != PivotSort::None).and_then(|f| f.sort_by.as_deref()).and_then(|n| vals.iter().position(|(_, v)| same(&v.name, n)))
    else {
        return;
    };
    let mut refs = vec![(VALUES_FIELD.to_string(), d)];
    if let Some(af) = af {
        let on_rows = pt.rows.iter().any(|r| std::ptr::eq(r, af));
        let (others, base) = if on_rows { (&pt.columns, pt.rows.len()) } else { (&pt.rows, 0) };
        for (q, o) in others.iter().enumerate() {
            // A field without a source column isn't on the axis (the engine skips it too).
            let Some(j) = c.axis_map.get(base + q).copied().flatten() else { continue };
            let Some(e) = af.sort_scope.iter().find(|e| e.is_of(o)) else { break };
            let labels = c.fields.get(j).map(CField::item_labels).unwrap_or_default();
            match written_order(&labels, Some(o)).iter().position(|x| labels.get(*x).is_some_and(|l| same(l, &e.item))) {
                Some(pos) => refs.push((j.to_string(), pos)),
                None => {
                    refs.truncate(1);
                    break;
                }
            }
        }
    }
    let _ = write!(s, "<autoSortScope><pivotArea dataOnly=\"0\" outline=\"0\" fieldPosition=\"0\"><references count=\"{}\">", refs.len());
    for (field, x) in &refs {
        let _ = write!(s, "<reference field=\"{field}\" count=\"1\" selected=\"0\"><x v=\"{x}\"/></reference>");
    }
    s.push_str("</references></pivotArea></autoSortScope>");
}

fn write_page_fields(s: &mut String, c: &Cache, layout: &PivotTableLayout<'_>) {
    if layout.page_fields.is_empty() {
        return;
    }
    let _ = write!(s, "<pageFields count=\"{}\">", layout.page_fields.len());
    for (i, filter) in &layout.page_fields {
        let _ = write!(s, "<pageField fld=\"{i}\"");
        if let Some(selected) = &filter.selected
            && selected.len() == 1
            && let Some(one) = selected.first()
            && let Some(x) = c.fields.get(*i).and_then(|field| field.item_labels().iter().position(|label| same(label, one)))
        {
            let _ = write!(s, " item=\"{x}\"");
        }
        s.push_str(" hier=\"-1\"/>");
    }
    s.push_str("</pageFields>");
}

fn write_data_fields(s: &mut String, c: &Cache, layout: &PivotTableLayout<'_>, fmt_id: &dyn Fn(&str) -> Option<u32>) {
    if layout.values.is_empty() {
        return;
    }
    let _ = write!(s, "<dataFields count=\"{}\">", layout.values.len());
    let mut used: Vec<String> = Vec::new();
    for (i, value) in &layout.values {
        let base = if value.name.trim().is_empty() {
            format!("{} of {}", func_caption(value.func), c.fields.get(*i).map(|f| f.name.as_str()).unwrap_or(""))
        } else {
            value.name.clone()
        };
        let mut name = base.clone();
        let mut suffix = 2;
        while used.iter().any(|existing| same(existing, &name)) {
            name = format!("{base}{suffix}");
            suffix += 1;
        }
        used.push(name.clone());
        let _ = write!(s, "<dataField name=\"{}\" fld=\"{i}\"", esc_attr(&name));
        if value.func != PivotFunc::Sum {
            let _ = write!(s, " subtotal=\"{}\"", func_name(value.func));
        }
        let base_field = layout.row_fields.first().or(layout.column_fields.first()).copied().unwrap_or(0);
        match value.show_as {
            PivotShowAs::Normal => s.push_str(" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfGrandTotal => s.push_str(" showDataAs=\"percentOfTotal\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfColumnTotal => s.push_str(" showDataAs=\"percentOfCol\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::PercentOfRowTotal => s.push_str(" showDataAs=\"percentOfRow\" baseField=\"0\" baseItem=\"0\""),
            PivotShowAs::RunningTotal => {
                let _ = write!(s, " showDataAs=\"runTotal\" baseField=\"{base_field}\" baseItem=\"0\"");
            }
            PivotShowAs::Index => s.push_str(" showDataAs=\"index\" baseField=\"0\" baseItem=\"0\""),
            // Excel 2010's additions keep `showDataAs` normal and name the calculation in the
            // `x14:dataField` extension below; the ones that run along a field name it in `baseField`.
            PivotShowAs::Rank | PivotShowAs::RankAscending | PivotShowAs::PercentOfRunningTotal => {
                let _ = write!(s, " baseField=\"{base_field}\" baseItem=\"0\"");
            }
            PivotShowAs::PercentOfParentRowTotal | PivotShowAs::PercentOfParentColumnTotal => s.push_str(" baseField=\"0\" baseItem=\"0\""),
        }
        if let Some(id) = value.number_format.as_deref().and_then(fmt_id) {
            let _ = write!(s, " numFmtId=\"{id}\"");
        }
        let mut ext = String::new();
        let x14 = match value.show_as {
            PivotShowAs::Rank => Some("rankDescending"),
            PivotShowAs::RankAscending => Some("rankAscending"),
            PivotShowAs::PercentOfParentRowTotal => Some("percentOfParentRow"),
            PivotShowAs::PercentOfParentColumnTotal => Some("percentOfParentCol"),
            PivotShowAs::PercentOfRunningTotal => Some("percentOfRunningTotal"),
            _ => None,
        };
        if let Some(x14) = x14 {
            let _ = write!(ext, "<ext uri=\"{EXT_X14_DATA_FIELD}\" xmlns:x14=\"{NS_X14}\"><x14:dataField pivotShowAs=\"{x14}\"/></ext>");
        }
        if value.func == PivotFunc::DistinctCount {
            let _ = write!(ext, "<ext uri=\"{EXT_GC_DATA_FIELD}\" xmlns:gc=\"{NS_GC}\"><gc:summary func=\"distinctCount\"/></ext>");
        }
        if ext.is_empty() {
            s.push_str("/>");
        } else {
            let _ = write!(s, "><extLst>{ext}</extLst></dataField>");
        }
    }
    s.push_str("</dataFields>");
}

/// `<rowFields>`/`<colFields>`: the axis's cache field indices, with Σ Values (`-2`) at `values_at`.
fn axis_fields_xml(s: &mut String, tag: &str, idx: &[usize], values_at: Option<usize>) {
    let n = idx.len() + usize::from(values_at.is_some());
    if n == 0 {
        return;
    }
    let _ = write!(s, "<{tag} count=\"{n}\">");
    for (j, i) in idx.iter().enumerate() {
        if values_at == Some(j) {
            s.push_str("<field x=\"-2\"/>");
        }
        let _ = write!(s, "<field x=\"{i}\"/>");
    }
    if values_at.is_some_and(|p| p >= idx.len()) {
        s.push_str("<field x=\"-2\"/>");
    }
    let _ = write!(s, "</{tag}>");
}

/// The `filter type` of a Label Filter (`captionBeginsWith`).
pub(super) fn label_filter_type(op: PivotLabelOp) -> String {
    let n = op.name();
    let mut c = n.chars();
    let first = c.next().map(|x| x.to_ascii_uppercase().to_string()).unwrap_or_default();
    format!("caption{first}{}", c.as_str())
}

/// The `filter type` of a Value Filter (`valueGreaterThan`; Top 10 is `count`, `percent` or `sum`).
pub(super) fn value_filter_type(f: &PivotValueFilter) -> String {
    if f.op == PivotValueOp::Top10 {
        return match f.top_by {
            PivotTopBy::Items => "count",
            PivotTopBy::Percent => "percent",
            PivotTopBy::Sum => "sum",
        }
        .into();
    }
    let n = f.op.name();
    let mut c = n.chars();
    let first = c.next().map(|x| x.to_ascii_uppercase().to_string()).unwrap_or_default();
    format!("value{first}{}", c.as_str())
}

/// A custom filter condition as an AutoFilter writes it (`operator` left out for equal).
fn custom_filter(op: &str, val: &str) -> String {
    if op.is_empty() {
        format!("<customFilter val=\"{}\"/>", esc_attr(val))
    } else {
        format!("<customFilter operator=\"{op}\" val=\"{}\"/>", esc_attr(val))
    }
}

/// The `<filterColumn>` content of a Label Filter: its condition as AutoFilter custom filters,
/// with `*` wildcards for Begins With, Ends With and Contains.
fn label_filter_column(f: &PivotLabelFilter) -> String {
    let (a, b) = (f.value.as_str(), f.value2.as_str());
    let one = |op: &str, v: String| format!("<customFilters>{}</customFilters>", custom_filter(op, &v));
    match f.op {
        PivotLabelOp::Equal => one("", a.into()),
        PivotLabelOp::NotEqual => one("notEqual", a.into()),
        PivotLabelOp::BeginsWith => one("", format!("{a}*")),
        PivotLabelOp::NotBeginsWith => one("notEqual", format!("{a}*")),
        PivotLabelOp::EndsWith => one("", format!("*{a}")),
        PivotLabelOp::NotEndsWith => one("notEqual", format!("*{a}")),
        PivotLabelOp::Contains => one("", format!("*{a}*")),
        PivotLabelOp::NotContains => one("notEqual", format!("*{a}*")),
        PivotLabelOp::GreaterThan => one("greaterThan", a.into()),
        PivotLabelOp::GreaterThanOrEqual => one("greaterThanOrEqual", a.into()),
        PivotLabelOp::LessThan => one("lessThan", a.into()),
        PivotLabelOp::LessThanOrEqual => one("lessThanOrEqual", a.into()),
        PivotLabelOp::Between => {
            format!("<customFilters and=\"1\">{}{}</customFilters>", custom_filter("greaterThanOrEqual", a), custom_filter("lessThanOrEqual", b))
        }
        PivotLabelOp::NotBetween => format!("<customFilters>{}{}</customFilters>", custom_filter("lessThan", a), custom_filter("greaterThan", b)),
    }
}

fn value_filter_column(f: &PivotValueFilter) -> String {
    let num = |v: f64| gridcraft_core::number_to_text(v);
    let one = |op: &str, v: f64| format!("<customFilters>{}</customFilters>", custom_filter(op, &num(v)));
    match f.op {
        PivotValueOp::Equal => one("", f.value),
        PivotValueOp::NotEqual => one("notEqual", f.value),
        PivotValueOp::GreaterThan => one("greaterThan", f.value),
        PivotValueOp::GreaterThanOrEqual => one("greaterThanOrEqual", f.value),
        PivotValueOp::LessThan => one("lessThan", f.value),
        PivotValueOp::LessThanOrEqual => one("lessThanOrEqual", f.value),
        PivotValueOp::Between => format!(
            "<customFilters and=\"1\">{}{}</customFilters>",
            custom_filter("greaterThanOrEqual", &num(f.value)),
            custom_filter("lessThanOrEqual", &num(f.value2))
        ),
        PivotValueOp::NotBetween => {
            format!("<customFilters>{}{}</customFilters>", custom_filter("lessThan", &num(f.value)), custom_filter("greaterThan", &num(f.value2)))
        }
        PivotValueOp::Top10 => format!(
            "<top10{}{} val=\"{}\" filterVal=\"{}\"/>",
            if f.bottom { " top=\"0\"" } else { "" },
            if f.top_by == PivotTopBy::Percent { " percent=\"1\"" } else { "" },
            num(f.value),
            num(f.value)
        ),
    }
}

/// The Label and Value Filters of the axis fields (`<filters>`, after the style info).
fn write_filters(s: &mut String, pt: &PivotTable, c: &Cache, layout: &PivotTableLayout<'_>) {
    let mut body = String::new();
    let mut n = 0u32;
    for (p, af) in pt.rows.iter().chain(pt.columns.iter()).enumerate() {
        let Some(Some(fld)) = c.axis_map.get(p) else { continue };
        if let Some(lf) = &af.label_filter {
            n += 1;
            let _ = write!(
                body,
                "<filter fld=\"{fld}\" type=\"{}\" evalOrder=\"-1\" id=\"{n}\" stringValue1=\"{}\"",
                label_filter_type(lf.op),
                esc_attr(&lf.value)
            );
            if lf.op.two_values() {
                let _ = write!(body, " stringValue2=\"{}\"", esc_attr(&lf.value2));
            }
            let _ =
                write!(body, "><autoFilter ref=\"A1\"><filterColumn colId=\"0\">{}</filterColumn></autoFilter></filter>", label_filter_column(lf));
        }
        if let Some(vf) = &af.value_filter {
            // The value field by its place among the data fields.
            let Some(measure) = layout.values.iter().position(|(_, v)| same(&v.name, &vf.value_field)) else { continue };
            n += 1;
            let _ = write!(
                body,
                "<filter fld=\"{fld}\" type=\"{}\" evalOrder=\"-1\" id=\"{n}\" iMeasureFld=\"{measure}\"><autoFilter ref=\"A1\"><filterColumn colId=\"0\">{}</filterColumn></autoFilter></filter>",
                value_filter_type(vf),
                value_filter_column(vf)
            );
        }
    }
    if n > 0 {
        let _ = write!(s, "<filters count=\"{n}\">{body}</filters>");
    }
}
