use super::{
    Anchor, CellPicture, CellRef, Color, EngineError, Image, Json, MAX_OBJECT_OFFSET, ObjKind, ObjRef, PROTECTED, RangeRef, Result, Session, Shape,
    ShapeKind, Sheet, Sparkline, SparklineKind, anchor_mode_name, anchor_mode_param, bad, bool_param, cell_param, edit, f64_param, json,
    locked_cell_error, ok, size_cap, str_param, target_ranges, target_sheet, u32_param,
};

#[cfg(test)]
pub(super) fn compiled() -> bool {
    true
}

pub(super) fn insert_sparkline(s: &mut Session, p: &Json) -> Result<Json> {
    let src = str_param(p, "range").ok_or_else(|| bad("insert.sparkline", "missing `range`"))?.trim().to_string();
    let loc_text = str_param(p, "location").ok_or_else(|| bad("insert.sparkline", "missing `location`"))?;
    let sheet = s.doc()?.wb.active_sheet();
    let (loc_sheet, loc_body) = gridcraft_core::split_sheet(loc_text.trim());
    if let Some(n) = loc_sheet
        && s.doc()?.wb.sheet_index(&n) != Some(sheet)
    {
        return Err(bad("insert.sparkline", "the location range must be on the active sheet"));
    }
    let loc = RangeRef::parse(loc_body).ok_or_else(|| bad("insert.sparkline", format!("invalid location range `{loc_text}`")))?;
    let kind = match str_param(p, "type") {
        Some("column") => SparklineKind::Column,
        Some("winLoss") => SparklineKind::WinLoss,
        _ => SparklineKind::Line,
    };
    let markers = bool_param(p, "markers").unwrap_or(false);
    let sources = sparkline_sources(&src, loc)?;
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        // As Excel's Create Sparklines over a location range: one sparkline per cell, all in one group.
        let group = if sources.len() > 1 { sh.sparklines.iter().map(|x| x.group).max().unwrap_or(0).saturating_add(1) } else { 0 };
        sh.sparklines.retain(|x| !loc.contains(x.cell));
        for (cell, source) in &sources {
            sh.sparklines.push(Sparkline {
                cell: *cell,
                source: source.clone(),
                kind,
                color: Color::Theme(4, 0),
                markers,
                high: false,
                low: false,
                group,
            });
        }
        Ok(json!({"count": sources.len()}))
    })
}

/// The Sparkline tab: the type and the points shown of the sparkline groups in the range (a
/// sparkline's whole group changes, as in Excel).
pub(super) fn sparkline_set(s: &mut Session, p: &Json) -> Result<Json> {
    let sheet = target_sheet(s, p)?;
    let ranges = target_ranges(s, p)?;
    let kind = match str_param(p, "type") {
        None => None,
        Some("line") => Some(SparklineKind::Line),
        Some("column") => Some(SparklineKind::Column),
        Some("winLoss") => Some(SparklineKind::WinLoss),
        Some(other) => return Err(bad("sparkline.set", format!("`type` must be line, column or winLoss, not `{other}`"))),
    };
    let flag = |k: &str| match p.get(k) {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or_else(|| bad("sparkline.set", format!("`{k}` must be a boolean"))),
    };
    let (markers, high, low) = (flag("markers")?, flag("high")?, flag("low")?);
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        let picked: Vec<(CellRef, u32)> =
            sh.sparklines.iter().filter(|sp| ranges.iter().any(|r| r.contains(sp.cell))).map(|sp| (sp.cell, sp.group)).collect();
        if picked.is_empty() {
            return Err(bad("sparkline.set", "no sparkline in the range"));
        }
        let mut changed = 0;
        for sp in &mut sh.sparklines {
            if !picked.iter().any(|(cell, group)| *cell == sp.cell || (*group != 0 && *group == sp.group)) {
                continue;
            }
            if let Some(k) = kind {
                sp.kind = k;
            }
            if let Some(v) = markers {
                sp.markers = v;
            }
            if let Some(v) = high {
                sp.high = v;
            }
            if let Some(v) = low {
                sp.low = v;
            }
            changed += 1;
        }
        Ok(json!({"count": changed}))
    })
}

/// Most sparklines one Create Sparklines makes.
const MAX_SPARKLINES: u32 = 100_000;

/// The (cell, data) of each sparkline Create Sparklines makes for data range `src` and
/// location range `loc`: one cell takes the whole range; a row or column of `n` cells takes the
/// data range's `n` rows (or, failing that, its `n` columns) in turn, as in Excel.
fn sparkline_sources(src: &str, loc: RangeRef) -> Result<Vec<(CellRef, String)>> {
    let one = loc.width() == 1 && loc.height() == 1;
    if one {
        return Ok(vec![(loc.start, src.to_string())]);
    }
    if loc.width() != 1 && loc.height() != 1 {
        return Err(bad("insert.sparkline", "the location range must be a single row or column"));
    }
    let n = loc.width().max(loc.height());
    if n > MAX_SPARKLINES {
        return Err(bad("insert.sparkline", "the location range is too large"));
    }
    let (data_sheet, body) = gridcraft_core::split_sheet(src);
    let data = RangeRef::parse(body).ok_or_else(|| bad("insert.sparkline", format!("invalid data range `{src}`")))?;
    let by_rows = if data.height() == n {
        true
    } else if data.width() == n {
        false
    } else {
        return Err(bad("insert.sparkline", "the data range must have one row or column for each cell of the location range"));
    };
    let prefix = data_sheet.map(|n| format!("{}!", gridcraft_core::quote_sheet(&n))).unwrap_or_default();
    let cells = (0..n)
        .map(|k| if loc.width() == 1 { CellRef::new(loc.start.row + k, loc.start.col) } else { CellRef::new(loc.start.row, loc.start.col + k) });
    Ok(cells
        .enumerate()
        .map(|(k, cell)| {
            let k = k as u32;
            let part = if by_rows {
                RangeRef::new(CellRef::new(data.start.row + k, data.start.col), CellRef::new(data.start.row + k, data.end.col))
            } else {
                RangeRef::new(CellRef::new(data.start.row, data.start.col + k), CellRef::new(data.end.row, data.start.col + k))
            };
            (cell, format!("{prefix}{}", part.a1()))
        })
        .collect())
}

pub(super) fn insert_picture(s: &mut Session, p: &Json) -> Result<Json> {
    let placement = str_param(p, "placement").unwrap_or("overCells");
    if !matches!(placement, "cell" | "overCells") {
        return Err(bad("insert.picture", "placement must be cell or overCells"));
    }
    let data = if let Some(b) = str_param(p, "base64") {
        crate::io::base64_decode(b).ok_or_else(|| bad("insert.picture", "invalid base64"))?
    } else if let Some(path) = str_param(p, "path") {
        crate::io::read_file(path)?
    } else {
        s.ui_requests.push(crate::UiRequest::Dialog("insertPicture".into(), json!({"placement": placement})));
        return ok();
    };
    if placement == "cell" {
        let mime = validate_cell_picture(&data)?;
        let d = s.doc()?;
        let sheet = d.wb.active_sheet();
        let sh = d.wb.active().ok_or(EngineError::NoDocument)?;
        let at = match str_param(p, "at") {
            Some(a) => CellRef::parse(a).ok_or_else(|| bad("insert.picture", "invalid cell address"))?,
            None => d.selection.active,
        };
        let at = sh.merge_at(at).map(|r| r.start).unwrap_or(at);
        let style = sh.style_id(at);
        if sh.is_protected() && d.wb.styles.get(style).protection.locked && locked_cell_error(sh, at, &d.unlocked_ranges).is_some() {
            return Err(EngineError::Other("The cell you're trying to change is on a protected sheet.".into()));
        }
        let picture = CellPicture { data, mime: mime.into(), alt: str_param(p, "alt").unwrap_or("").into() };
        return edit(s, |cx| {
            cx.sheet_mut(sheet)?.set_picture(at, std::sync::Arc::new(picture));
            cx.touch(sheet, at);
            Ok(json!({"cell": at.a1(), "placement": "cell"}))
        });
    }
    if data.len() > 64 * 1024 * 1024 {
        return Err(bad("insert.picture", "image larger than 64 MB"));
    }
    let mime = str_param(p, "mime")
        .map(str::to_string)
        .unwrap_or_else(|| if data.starts_with(&[0x89, b'P', b'N', b'G']) { "image/png".into() } else { "image/jpeg".into() });
    let (w, h) = crate::io::image_size(&data).unwrap_or((320, 240));
    let d = s.doc()?;
    // Sheet protection locks drawing objects, as for a text box's text.
    if d.wb.active().is_some_and(|sh| sh.is_protected()) {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    let id = d.wb.next_object_id();
    let at = cell_param(s, p, "at")?.unwrap_or(d.selection.active);
    let scale = (640.0 / w.max(1) as f32).min(1.0);
    let img = Image {
        id,
        anchor: Anchor {
            cell: at,
            dx: 0.0,
            dy: 0.0,
            width: f64_param(p, "width").map(|v| v as f32).unwrap_or(w as f32 * scale),
            height: f64_param(p, "height").map(|v| v as f32).unwrap_or(h as f32 * scale),
            // Excel inserts pictures as "Move but don't size with cells" (`editAs="oneCell"`).
            mode: anchor_mode_param(p).unwrap_or(gridcraft_model::AnchorMode::MoveOnly),
        },
        data: data.into(),
        mime,
        alt: str_param(p, "alt").unwrap_or("").into(),
        alt_title: String::new(),
        decorative: false,
    };
    let sheet = d.wb.active_sheet();
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.images.push(img);
        Ok(json!({"image": id}))
    })
}

/// Validate before mutating the workbook; header dimensions alone do not prove the pixels decode.
fn validate_cell_picture(data: &[u8]) -> Result<&'static str> {
    if data.len() > 16 * 1024 * 1024 {
        return Err(bad("insert.picture", "cell pictures must be at most 16 MiB"));
    }
    let format = image::guess_format(data).map_err(|_| bad("insert.picture", "choose a valid PNG or JPEG picture"))?;
    let mime = match format {
        image::ImageFormat::Png => "image/png",
        image::ImageFormat::Jpeg => "image/jpeg",
        _ => return Err(bad("insert.picture", "cell pictures support PNG and JPEG")),
    };
    let (width, height) = image::ImageReader::with_format(std::io::Cursor::new(data), format)
        .into_dimensions()
        .map_err(|_| bad("insert.picture", "invalid image dimensions"))?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 || u64::from(width) * u64::from(height) > 16_000_000 {
        return Err(bad("insert.picture", "cell pictures are limited to 8192 pixels per side and 16 million pixels"));
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(data), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| bad("insert.picture", "picture cannot be decoded within the 64 MiB limit"))?;
    Ok(mime)
}

pub(super) fn insert_shape(s: &mut Session, p: &Json) -> Result<Json> {
    let kind = match str_param(p, "kind").unwrap_or("rectangle") {
        "roundedRectangle" => ShapeKind::RoundedRectangle,
        "ellipse" | "oval" => ShapeKind::Ellipse,
        "triangle" => ShapeKind::Triangle,
        "line" => ShapeKind::Line,
        "arrow" => ShapeKind::Arrow,
        "textBox" => ShapeKind::TextBox,
        _ => ShapeKind::Rectangle,
    };
    let d = s.doc()?;
    let id = d.wb.next_object_id();
    let at = cell_param(s, p, "at")?.unwrap_or(d.selection.active);
    let fill = crate::cmd::format::color_param(p.get("fill")).unwrap_or(if kind == ShapeKind::TextBox {
        Color::rgb(255, 255, 255)
    } else {
        Color::Theme(4, 0)
    });
    let line = crate::cmd::format::color_param(p.get("line")).unwrap_or(if kind == ShapeKind::TextBox {
        Color::rgb(0x80, 0x80, 0x80)
    } else {
        Color::Theme(4, -250)
    });
    let shape = Shape {
        id,
        kind,
        anchor: Anchor {
            cell: at,
            dx: 0.0,
            dy: 0.0,
            width: f64_param(p, "width").unwrap_or(144.0) as f32,
            height: f64_param(p, "height").unwrap_or(if kind == ShapeKind::Line { 0.0 } else { 96.0 }) as f32,
            mode: anchor_mode_param(p).unwrap_or_default(),
        },
        fill,
        line,
        text: str_param(p, "text").unwrap_or("").into(),
        format: Default::default(),
        rotation: 0.0,
        math: Default::default(),
    };
    let sheet = d.wb.active_sheet();
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.shapes.push(shape);
        Ok(json!({"shape": id}))
    })
}

/// A text box holds at most as many characters as a cell.
const SHAPE_TEXT_MAX_CHARS: usize = 32_767;

pub(super) fn shape_set_text(s: &mut Session, p: &Json) -> Result<Json> {
    let id =
        p.get("id").and_then(Json::as_u64).and_then(|id| u32::try_from(id).ok()).ok_or_else(|| bad("shape.setText", "`id` must be a text box id"))?;
    let text = str_param(p, "text").ok_or_else(|| bad("shape.setText", "`text` must be a string"))?;
    if text.chars().nth(SHAPE_TEXT_MAX_CHARS).is_some() {
        return Err(bad("shape.setText", "`text` is longer than 32,767 characters"));
    }
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let sh = d.wb.active().ok_or_else(|| bad("shape.setText", "no such text box"))?;
    let shape = sh.shapes.iter().find(|shape| shape.id == id).ok_or_else(|| bad("shape.setText", "no such text box"))?;
    if !matches!(shape.kind, ShapeKind::TextBox | ShapeKind::WordArt) {
        return Err(bad("shape.setText", "the shape is not a text box"));
    }
    if shape.kind == ShapeKind::WordArt && text.is_empty() {
        return Err(bad("shape.setText", "WordArt text must not be empty"));
    }
    if shape.kind == ShapeKind::WordArt && text.chars().nth(crate::cmd::wordart::MAX_CHARS).is_some() {
        return Err(bad("shape.setText", format!("`text` is longer than {} characters", crate::cmd::wordart::MAX_CHARS)));
    }
    // Sheet protection locks drawing objects (there is no "edit objects" allowance yet).
    if sh.is_protected() {
        return Err(EngineError::Other(PROTECTED.into()));
    }
    if shape.text == text {
        return ok();
    }
    edit(s, |cx| {
        let shape = cx.sheet_mut(sheet)?.shapes.iter_mut().find(|shape| shape.id == id).ok_or_else(|| bad("shape.setText", "no such text box"))?;
        shape.text = text.into();
        Ok(Json::Null)
    })
}

/// The floating object a `{kind, id}` command names on the active sheet. Unknown kinds and
/// objects are errors, so a stale id never succeeds silently.
fn object_param(s: &Session, p: &Json, cmd: &str) -> Result<(usize, ObjRef)> {
    let id = u32_param(p, "id").ok_or_else(|| bad(cmd, "missing `id`"))?;
    let kind =
        str_param(p, "kind").and_then(ObjKind::parse).ok_or_else(|| bad(cmd, "kind must be chart, image, shape, slicer, equation or control"))?;
    let d = s.doc()?;
    let sheet = d.wb.active_sheet();
    let o = ObjRef::new(kind, id);
    if !d.wb.sheet(sheet).is_some_and(|sh| sh.has_object(o)) {
        return Err(bad(cmd, "no such object"));
    }
    // A locked form control on a protected sheet stays as it is.
    crate::cmd::controls::check_objects_unlocked(s, sheet, kind, &[id])?;
    Ok((sheet, o))
}

pub(super) fn delete_object(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.delete")?;
    edit(s, |cx| {
        cx.sheet_mut(sheet)?.remove_object(o);
        Ok(json!({"deleted": o}))
    })
}

pub(super) fn move_object(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.move")?;
    let at = cell_param(s, p, "at")?;
    let rotation = f64_param(p, "rotation").filter(|v| v.is_finite());
    if rotation.is_some() {
        let ink = s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.shapes.iter().any(|x| x.id == o.id && x.kind == ShapeKind::Ink));
        if o.kind != ObjKind::Shape || ink {
            return Err(bad("object.move", "only shapes other than ink rotate"));
        }
        if s.doc()?.wb.sheet(sheet).is_some_and(|sh| sh.is_protected()) {
            return Err(EngineError::Other(PROTECTED.into()));
        }
    }
    edit(s, |cx| {
        let Some(a) = cx.sheet_mut(sheet)?.object_anchor_mut(o) else { return Err(bad("object.move", "no such object")) };
        if let Some(at) = at {
            a.cell = at;
        }
        if let Some(v) = f64_param(p, "dx") {
            a.dx = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
        }
        if let Some(v) = f64_param(p, "dy") {
            a.dy = v.clamp(-MAX_OBJECT_OFFSET, MAX_OBJECT_OFFSET) as f32;
        }
        if let Some(v) = f64_param(p, "width") {
            a.width = v.clamp(1.0, size_cap(a.width)) as f32;
        }
        if let Some(v) = f64_param(p, "height") {
            a.height = v.clamp(0.0, size_cap(a.height)) as f32;
        }
        if let Some(r) = rotation
            && let Some(shape) = cx.sheet_mut(sheet)?.shapes.iter_mut().find(|x| x.id == o.id)
        {
            shape.rotation = r.rem_euclid(360.0) as f32;
        }
        Ok(Json::Null)
    })
}

/// Sets an object's anchor mode (Excel's "Move and size with cells" / "Move but don't size with
/// cells" / "Don't move or size with cells"), so it follows — or ignores — its rows and columns
/// when the sheet is sorted or edited structurally.
pub(super) fn set_anchor_mode(s: &mut Session, p: &Json) -> Result<Json> {
    let (sheet, o) = object_param(s, p, "object.setAnchorMode")?;
    let mode = anchor_mode_param(p).ok_or_else(|| bad("object.setAnchorMode", "mode must be moveAndSize, moveOnly or absolute"))?;
    edit(s, |cx| {
        let Some(a) = cx.sheet_mut(sheet)?.object_anchor_mut(o) else { return Err(bad("object.setAnchorMode", "no such object")) };
        a.mode = mode;
        Ok(json!({"mode": anchor_mode_name(mode)}))
    })
}

/// Alt Text of a chart or picture (Excel's Alt Text pane): title, description and Mark as
/// decorative, saved on the object's `xdr:cNvPr`.
pub(super) fn alt_text(s: &mut Session, p: &Json) -> Result<Json> {
    const CMD: &str = "object.altText";
    let (sheet, o) = object_param(s, p, CMD)?;
    if !matches!(o.kind, ObjKind::Chart | ObjKind::Image) {
        return Err(bad(CMD, "alt text is for charts and pictures"));
    }
    let text = |key: &str| -> Result<Option<String>> {
        match p.get(key) {
            None => Ok(None),
            Some(Json::Null) => Ok(Some(String::new())),
            Some(Json::String(t)) if t.chars().count() <= gridcraft_model::AltText::MAX_LEN => Ok(Some(t.clone())),
            Some(Json::String(_)) => Err(bad(CMD, format!("`{key}` is longer than {} characters", gridcraft_model::AltText::MAX_LEN))),
            Some(_) => Err(bad(CMD, format!("`{key}` must be text"))),
        }
    };
    let (title, description) = (text("title")?, text("description")?);
    if p.get("decorative").is_some_and(|v| !v.is_boolean()) {
        return Err(bad(CMD, "`decorative` must be a boolean"));
    }
    let decorative = bool_param(p, "decorative");
    let read = |sh: &Sheet| -> Option<gridcraft_model::AltText> {
        match o.kind {
            ObjKind::Chart => sh.charts.iter().find(|c| c.id == o.id).map(|c| c.alt_text.clone()),
            _ => sh.images.iter().find(|i| i.id == o.id).map(|i| gridcraft_model::AltText {
                title: i.alt_title.clone(),
                description: i.alt.clone(),
                decorative: i.decorative,
            }),
        }
    };
    let out = |a: &gridcraft_model::AltText| json!({"title": a.title, "description": a.description, "decorative": a.decorative});
    if title.is_none() && description.is_none() && decorative.is_none() {
        let d = s.doc()?;
        let a = d.wb.sheet(sheet).and_then(read).ok_or_else(|| bad(CMD, "no such object"))?;
        return Ok(out(&a));
    }
    edit(s, |cx| {
        let sh = cx.sheet_mut(sheet)?;
        let mut a = read(sh).ok_or_else(|| bad(CMD, "no such object"))?;
        if let Some(t) = &title {
            a.title = t.clone();
        }
        if let Some(t) = &description {
            a.description = t.clone();
        }
        if let Some(v) = decorative {
            a.decorative = v;
        }
        match o.kind {
            ObjKind::Chart => {
                if let Some(c) = sh.charts.iter_mut().find(|c| c.id == o.id) {
                    c.alt_text = a.clone();
                }
            }
            _ => {
                if let Some(i) = sh.images.iter_mut().find(|i| i.id == o.id) {
                    i.alt_title = a.title.clone();
                    i.alt = a.description.clone();
                    i.decorative = a.decorative;
                }
            }
        }
        Ok(out(&a))
    })
}
