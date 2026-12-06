//! Fixed lookup tables: built-in number formats, the legacy indexed colour palette, paper sizes,
//! functions that need the `_xlfn.` prefix in files, and unit conversions.

/// Built-in number format codes (en-US) by id. Ids not listed (23–36 are East Asian
/// locale formats) read as General.
const BUILTIN_FORMATS: [(u32, &str); 36] = [
    (0, "General"),
    (1, "0"),
    (2, "0.00"),
    (3, "#,##0"),
    (4, "#,##0.00"),
    (5, "\"$\"#,##0_);\\(\"$\"#,##0\\)"),
    (6, "\"$\"#,##0_);[Red]\\(\"$\"#,##0\\)"),
    (7, "\"$\"#,##0.00_);\\(\"$\"#,##0.00\\)"),
    (8, "\"$\"#,##0.00_);[Red]\\(\"$\"#,##0.00\\)"),
    (9, "0%"),
    (10, "0.00%"),
    (11, "0.00E+00"),
    (12, "# ?/?"),
    (13, "# ??/??"),
    (14, "m/d/yyyy"),
    (15, "d-mmm-yy"),
    (16, "d-mmm"),
    (17, "mmm-yy"),
    (18, "h:mm AM/PM"),
    (19, "h:mm:ss AM/PM"),
    (20, "h:mm"),
    (21, "h:mm:ss"),
    (22, "m/d/yyyy h:mm"),
    (37, "#,##0 ;(#,##0)"),
    (38, "#,##0 ;[Red](#,##0)"),
    (39, "#,##0.00;(#,##0.00)"),
    (40, "#,##0.00;[Red](#,##0.00)"),
    (41, "_(* #,##0_);_(* \\(#,##0\\);_(* \"-\"_);_(@_)"),
    (42, "_(\"$\"* #,##0_);_(\"$\"* \\(#,##0\\);_(\"$\"* \"-\"_);_(@_)"),
    (43, "_(* #,##0.00_);_(* \\(#,##0.00\\);_(* \"-\"??_);_(@_)"),
    (44, "_(\"$\"* #,##0.00_);_(\"$\"* \\(#,##0.00\\);_(\"$\"* \"-\"??_);_(@_)"),
    (45, "mm:ss"),
    (46, "[h]:mm:ss"),
    (47, "mmss.0"),
    (48, "##0.0E+0"),
    (49, "@"),
];

/// The East Asian built-in date and time formats (27–36, 50–58) as Japanese Excel defines them.
/// Japanese Excel writes these ids with no `numFmt` element (`11/10` typed is 56, `m"月"d"日"`),
/// so a file from Japan reads them as dates rather than General. The first id for each code is
/// the one written ([`builtin_id_ja`]): the ones Japanese Excel gives typed entries.
const BUILTIN_FORMATS_JA: [(u32, &str); 19] = [
    (31, "yyyy\"年\"m\"月\"d\"日\""),
    (56, "m\"月\"d\"日\""),
    (55, "yyyy\"年\"m\"月\""),
    (57, "[$-411]ge.m.d"),
    (58, "[$-411]ggge\"年\"m\"月\"d\"日\""),
    (32, "h\"時\"mm\"分\""),
    (33, "h\"時\"mm\"分\"ss\"秒\""),
    (27, "[$-411]ge.m.d"),
    (28, "[$-411]ggge\"年\"m\"月\"d\"日\""),
    (29, "[$-411]ggge\"年\"m\"月\"d\"日\""),
    (30, "m/d/yy"),
    (34, "yyyy\"年\"m\"月\""),
    (35, "m\"月\"d\"日\""),
    (36, "[$-411]ge.m.d"),
    (50, "[$-411]ge.m.d"),
    (51, "[$-411]ggge\"年\"m\"月\"d\"日\""),
    (52, "yyyy\"年\"m\"月\""),
    (53, "m\"月\"d\"日\""),
    (54, "[$-411]ggge\"年\"m\"月\"d\"日\""),
];

/// Japanese Excel's own currency (5–8) and accounting (41–44) built-ins, in yen. Japanese Excel
/// writes them under these ids with a `numFmt` element holding the code, since a reader in
/// another locale has its own codes for the ids.
const BUILTIN_CURRENCY_JA: [(u32, &str); 8] = [
    (5, "\"¥\"#,##0;\"¥\"\\-#,##0"),
    (6, "\"¥\"#,##0;[Red]\"¥\"\\-#,##0"),
    (7, "\"¥\"#,##0.00;\"¥\"\\-#,##0.00"),
    (8, "\"¥\"#,##0.00;[Red]\"¥\"\\-#,##0.00"),
    (41, "_ * #,##0_ ;_ * \\-#,##0_ ;_ * \"-\"_ ;_ @_ "),
    (42, "_ \"¥\"* #,##0_ ;_ \"¥\"* \\-#,##0_ ;_ \"¥\"* \"-\"_ ;_ @_ "),
    (43, "_ * #,##0.00_ ;_ * \\-#,##0.00_ ;_ * \"-\"??_ ;_ @_ "),
    (44, "_ \"¥\"* #,##0.00_ ;_ \"¥\"* \\-#,##0.00_ ;_ \"¥\"* \"-\"??_ ;_ @_ "),
];

/// Id Japanese Excel writes (with its `numFmt` element) for one of its yen currency or
/// accounting built-ins.
pub fn builtin_currency_id_ja(code: &str) -> Option<u32> {
    BUILTIN_CURRENCY_JA.iter().find(|(_, c)| *c == code).map(|(i, _)| *i)
}

/// Whether `code` is one of Excel's built-in number formats (en-US or Japanese), which Format
/// Cells' Custom list always offers and can't delete.
pub fn is_builtin_number_format(code: &str) -> bool {
    BUILTIN_FORMATS.iter().chain(&BUILTIN_FORMATS_JA).chain(&BUILTIN_CURRENCY_JA).any(|(_, c)| *c == code)
}

pub fn builtin_format(id: u32) -> Option<&'static str> {
    BUILTIN_FORMATS.iter().find(|(i, _)| *i == id).map(|(_, c)| *c)
}

/// A built-in format as read from a file: the en-US table, then the Japanese date formats
/// 27–36 and 50–58.
pub fn builtin_format_read(id: u32) -> Option<&'static str> {
    builtin_format(id).or_else(|| BUILTIN_FORMATS_JA.iter().find(|(i, _)| *i == id).map(|(_, c)| *c))
}

/// Id Japanese Excel writes for one of its built-in date and time codes, with no `numFmt`
/// element. Only used when the workbook is in the Japanese region: elsewhere these codes are
/// written as custom formats, which every reader understands.
pub fn builtin_id_ja(code: &str) -> Option<u32> {
    BUILTIN_FORMATS_JA.iter().find(|(_, c)| *c == code).map(|(i, _)| *i)
}

/// Id to write for a format code when it is a locale-independent built-in. The currency formats
/// 5–8 and the accounting formats with a currency, 42 and 44, are written as custom formats because
/// their meaning depends on the reader's locale.
pub fn builtin_id(code: &str) -> Option<u32> {
    BUILTIN_FORMATS.iter().find(|(i, c)| *c == code && !matches!(i, 5..=8 | 42 | 44)).map(|(i, _)| *i)
}

pub use gridcraft_core::color::INDEXED;

/// Paper sizes (`pageSetup paperSize`) we name. ID 12/13 are the JIS B4/B5 that
/// `pageLayout.pageSetup` calls `B4`/`B5`; 42 is ISO B4, and 43–88 are the Japanese postcards,
/// envelopes and B6. Their sizes are in `gridcraft_model::paper`, under the same names. 34 is
/// ECMA-376's "B5 envelope (176 mm by 250 mm)": the ISO B5 size, so it reads as `B5 (ISO)`.
const PAPERS: [(u32, &str); 24] = [
    (1, "Letter"),
    (3, "Tabloid"),
    (4, "Ledger"),
    (5, "Legal"),
    (6, "Statement"),
    (7, "Executive"),
    (8, "A3"),
    (9, "A4"),
    (11, "A5"),
    (12, "B4"),
    (13, "B5"),
    (20, "Envelope #10"),
    (27, "Envelope DL"),
    (34, "B5 (ISO)"),
    (42, "B4 (ISO)"),
    (66, "A2"),
    (43, "Japanese Postcard"),
    (69, "Japanese Double Postcard"),
    (70, "A6"),
    (71, "Japanese Envelope Kaku #2"),
    (72, "Japanese Envelope Kaku #3"),
    (73, "Japanese Envelope #3"),
    (74, "Japanese Envelope #4"),
    (88, "B6"),
];

pub fn paper_name(id: u32) -> Option<&'static str> {
    PAPERS.iter().find(|(i, _)| *i == id).map(|(_, n)| *n)
}

/// The file ID for a paper name, spelled any way [`gridcraft_model::paper::canonical`] takes.
pub fn paper_id(name: &str) -> Option<u32> {
    let name = gridcraft_model::paper::canonical(name)?;
    PAPERS.iter().find(|(_, n)| *n == name).map(|(i, _)| *i)
}

/// SpreadsheetML paper dimensions carry an explicit unit. Return points for known units.
pub fn paper_dimension_pt(value: &str) -> Option<f32> {
    let value = value.trim();
    let split = value.find(|c: char| c.is_ascii_alphabetic())?;
    let n: f32 = value.get(..split)?.trim().parse().ok()?;
    let factor = match value.get(split..)?.trim() {
        "mm" => 72.0 / 25.4,
        "cm" => 72.0 / 2.54,
        "in" => 72.0,
        "pt" => 1.0,
        "pc" | "pi" => 12.0,
        _ => return None,
    };
    (n.is_finite() && n > 0.0).then_some(n * factor)
}

/// Functions introduced after Excel 2007 that files store with the `_xlfn.` prefix. Entries with
/// `_xlws.` get `_xlfn._xlws.`.
/// NETWORKDAYS.INTL and WORKDAY.INTL are in the file format's own function list, so they're saved without `_xlfn.` (#3517).
const FUTURE_FUNCTIONS: &[&str] = &[
    "ACOT",
    "ACOTH",
    "AGGREGATE",
    "ARABIC",
    "ARRAYTOTEXT",
    "BASE",
    "BETA.DIST",
    "BETA.INV",
    "BINOM.DIST",
    "BINOM.DIST.RANGE",
    "BINOM.INV",
    "BITAND",
    "BITLSHIFT",
    "BITOR",
    "BITRSHIFT",
    "BITXOR",
    "BYCOL",
    "BYROW",
    "CEILING.MATH",
    "CEILING.PRECISE",
    "CHISQ.DIST",
    "CHISQ.DIST.RT",
    "CHISQ.INV",
    "CHISQ.INV.RT",
    "CHISQ.TEST",
    "CHOOSECOLS",
    "CHOOSEROWS",
    "COMBINA",
    "CONCAT",
    "CONFIDENCE.NORM",
    "CONFIDENCE.T",
    "COT",
    "COTH",
    "COVARIANCE.P",
    "COVARIANCE.S",
    "CSC",
    "CSCH",
    "DAYS",
    "DECIMAL",
    "DETECTLANGUAGE",
    "DROP",
    "ENCODEURL",
    "ERF.PRECISE",
    "ERFC.PRECISE",
    "EXPAND",
    "EXPON.DIST",
    "F.DIST",
    "F.DIST.RT",
    "F.INV",
    "F.INV.RT",
    "F.TEST",
    "FIELDVALUE",
    "FILTERXML",
    "FLOOR.MATH",
    "FLOOR.PRECISE",
    "FORECAST.ETS",
    "FORECAST.ETS.CONFINT",
    "FORECAST.ETS.SEASONALITY",
    "FORECAST.ETS.STAT",
    "FORECAST.LINEAR",
    "FORMULATEXT",
    "GAMMA",
    "GAMMA.DIST",
    "GAMMA.INV",
    "GAMMALN.PRECISE",
    "GAUSS",
    "GROUPBY",
    "HSTACK",
    "HYPGEOM.DIST",
    "IFNA",
    "IFS",
    "IMAGE",
    "IMCOSH",
    "IMCOT",
    "IMCSC",
    "IMCSCH",
    "IMSEC",
    "IMSECH",
    "IMSINH",
    "IMTAN",
    "ISFORMULA",
    "ISOMITTED",
    "ISOWEEKNUM",
    "LAMBDA",
    "LET",
    "LOGNORM.DIST",
    "LOGNORM.INV",
    "MAKEARRAY",
    "MAP",
    "MAXIFS",
    "MINIFS",
    "MODE.MULT",
    "MODE.SNGL",
    "MUNIT",
    "NEGBINOM.DIST",
    "NORM.DIST",
    "NORM.INV",
    "NORM.S.DIST",
    "NORM.S.INV",
    "NUMBERVALUE",
    "PDURATION",
    "PERCENTILE.EXC",
    "PERCENTILE.INC",
    "PERCENTOF",
    "PERCENTRANK.EXC",
    "PERCENTRANK.INC",
    "PERMUTATIONA",
    "PHI",
    "PIVOTBY",
    "POISSON.DIST",
    "QUARTILE.EXC",
    "QUARTILE.INC",
    "RANDARRAY",
    "RANK.AVG",
    "RANK.EQ",
    "REDUCE",
    "REGEXEXTRACT",
    "REGEXREPLACE",
    "REGEXTEST",
    "RRI",
    "SCAN",
    "SEC",
    "SECH",
    "SEQUENCE",
    "SHEET",
    "SHEETS",
    "SINGLE",
    "SKEW.P",
    "SORTBY",
    "STDEV.P",
    "STDEV.S",
    "STOCKHISTORY",
    "SWITCH",
    "T.DIST",
    "T.DIST.2T",
    "T.DIST.RT",
    "T.INV",
    "T.INV.2T",
    "T.TEST",
    "TAKE",
    "TEXTAFTER",
    "TEXTBEFORE",
    "TEXTJOIN",
    "TEXTSPLIT",
    "TOCOL",
    "TOROW",
    "TRANSLATE",
    "TRIMRANGE",
    "UNICHAR",
    "UNICODE",
    "UNIQUE",
    "VALUETOTEXT",
    "VAR.P",
    "VAR.S",
    "VSTACK",
    "WEBSERVICE",
    "WEIBULL.DIST",
    "WRAPCOLS",
    "WRAPROWS",
    "XLOOKUP",
    "XMATCH",
    "XOR",
    "Z.TEST",
    "_xlws.FILTER",
    "_xlws.SORT",
];

/// The name to write for a function (`XLOOKUP` → `_xlfn.XLOOKUP`, `FILTER` → `_xlfn._xlws.FILTER`).
pub fn file_function_name(name: &str) -> Option<String> {
    let u = name.to_ascii_uppercase();
    for f in FUTURE_FUNCTIONS {
        if let Some(ws) = f.strip_prefix("_xlws.") {
            if ws == u {
                return Some(format!("_xlfn._xlws.{u}"));
            }
        } else if *f == u {
            return Some(format!("_xlfn.{u}"));
        }
    }
    None
}

// ---------------------------------------------------------------- units

/// Column width as stored in a file (characters including padding) → model width (px).
pub fn col_width_to_px(w: f64) -> f32 {
    if !w.is_finite() || w <= 0.0 {
        return 0.0;
    }
    let w = w.min(255.0);
    (((256.0 * w + (128.0f64 / 7.0).trunc()) / 256.0) * 7.0).trunc() as f32
}

/// Model width (px) → stored column width.
pub fn px_to_col_width(px: f32) -> f64 {
    let px = (px.max(0.0) as f64).round().min(1790.0);
    let back = |w: f64| col_width_to_px(w) as f64;
    let chars = if px > 12.0 { ((px - 5.0) / 7.0 * 100.0 + 0.5).trunc() / 100.0 } else { px / 12.0 };
    let w = ((chars * 7.0 + 5.0) / 7.0 * 256.0).trunc() / 256.0;
    if back(w) == px {
        return w;
    }
    // Smallest stored width that reads back as `px`.
    let s = (px * 256.0 / 7.0 - 18.0).ceil().max(0.0);
    s / 256.0
}

/// Row height in typographic points → model px.
pub fn pt_to_px(pt: f64) -> f32 {
    if !pt.is_finite() || pt <= 0.0 { 0.0 } else { (pt.min(409.5) * 4.0 / 3.0) as f32 }
}

pub fn px_to_pt(px: f32) -> f64 {
    ((px.max(0.0) as f64) * 0.75 * 100.0).round() / 100.0
}

/// EMU per px at 96 dpi.
pub const EMU_PER_PX: f64 = 9525.0;

#[cfg(test)]
mod tests {
    use super::*;

    /// Papers without an XLSX id are written with custom paper dimensions.
    #[test]
    fn every_shared_paper_has_an_xlsx_id() {
        for (name, _, _) in gridcraft_model::paper::PAPERS {
            let id = paper_id(name);
            if matches!(name, "B6 (ISO)" | "A0" | "A1") {
                assert_eq!(id, None);
                let (w, h) = gridcraft_model::paper::size_pt(name).unwrap();
                assert_eq!(gridcraft_model::paper::for_size(w, h), Some(name));
            } else {
                assert_eq!(id.and_then(paper_name), Some(name), "{name}");
            }
        }
    }

    #[test]
    fn widths() {
        assert_eq!(col_width_to_px(9.140625), 64.0);
        assert_eq!(px_to_col_width(64.0), 9.140625);
        for px in 0..400 {
            assert_eq!(col_width_to_px(px_to_col_width(px as f32)), px as f32, "px {px}");
        }
        assert_eq!(pt_to_px(15.0), 20.0);
        assert_eq!(px_to_pt(20.0), 15.0);
    }

    #[test]
    fn builtin_format_ids() {
        // The one table of built-in formats (gridcraft-numfmt has none: file formats do not depend on it).
        assert_eq!((0..=60).filter(|&id| builtin_format(id).is_some()).count(), 36);
        assert_eq!(builtin_format(0), Some("General"));
        assert_eq!(builtin_format(22), Some("m/d/yyyy h:mm"));
        assert_eq!(builtin_format(49), Some("@"));
        // 23-36 are locale formats, above 49 is custom.
        assert_eq!((23..=36).find_map(builtin_format), None);
        assert_eq!(builtin_format(50), None);
        // Writing: an exact (case-sensitive) code gives its id, except the locale-dependent currency and accounting formats 5-8, 42 and 44.
        assert_eq!(builtin_id("General"), Some(0));
        assert_eq!(builtin_id("GENERAL"), None);
        assert_eq!(builtin_id("[H]:MM:SS"), None);
        assert_eq!(builtin_id("[h]:mm:ss"), Some(46));
        assert_eq!(builtin_id("#,##0.00_);(#,##0.00)"), None);
        // Japanese: read every East Asian date id, write the ones Japanese Excel gives typed entries.
        assert!((27..=36).chain(50..=58).all(|id| builtin_format_read(id).is_some()));
        assert_eq!(builtin_format_read(14), Some("m/d/yyyy"));
        assert_eq!(builtin_format_read(56), Some("m\"月\"d\"日\""));
        assert_eq!(builtin_id_ja("m\"月\"d\"日\""), Some(56));
        assert_eq!(builtin_id_ja("yyyy\"年\"m\"月\"d\"日\""), Some(31));
        assert_eq!(builtin_id_ja("[$-411]ggge\"年\"m\"月\"d\"日\""), Some(58));
        assert_eq!(builtin_id_ja("m/d/yyyy"), None);
        for id in 0..=60 {
            let Some(code) = builtin_format(id) else { continue };
            let expected = if matches!(id, 5..=8 | 42 | 44) { None } else { Some(id) };
            assert_eq!(builtin_id(code), expected, "id {id}");
        }
    }

    #[test]
    fn functions() {
        assert_eq!(file_function_name("xlookup").as_deref(), Some("_xlfn.XLOOKUP"));
        assert_eq!(file_function_name("forecast.ets.confint").as_deref(), Some("_xlfn.FORECAST.ETS.CONFINT"));
        assert_eq!(file_function_name("FILTER").as_deref(), Some("_xlfn._xlws.FILTER"));
        assert_eq!(file_function_name("PERCENTOF").as_deref(), Some("_xlfn.PERCENTOF"));
        assert_eq!(file_function_name("TRIMRANGE").as_deref(), Some("_xlfn.TRIMRANGE"));
        assert_eq!(file_function_name("stockhistory").as_deref(), Some("_xlfn.STOCKHISTORY"));
        assert_eq!(file_function_name("TRANSLATE").as_deref(), Some("_xlfn.TRANSLATE"));
        assert_eq!(file_function_name("DETECTLANGUAGE").as_deref(), Some("_xlfn.DETECTLANGUAGE"));
        assert_eq!(file_function_name("NETWORKDAYS.INTL"), None);
        assert_eq!(file_function_name("WORKDAY.INTL"), None);
        // Excel 16.0 build 20527 saves COPILOT as plain `COPILOT(...)` (it does not know the name yet).
        assert_eq!(file_function_name("COPILOT"), None);
        assert_eq!(file_function_name("SUM"), None);
        assert_eq!(builtin_format(14), Some("m/d/yyyy"));
        assert_eq!(builtin_id("0.00%"), Some(10));
        assert_eq!(builtin_id(builtin_format(5).unwrap()), None);
        assert_eq!(paper_name(9), Some("A4"));
        assert_eq!(paper_id("a4"), Some(9));
        // 12/13 are the JIS B4/B5 Japanese Excel uses; 42 is ISO B4.
        assert_eq!(paper_name(12), Some("B4"));
        assert_eq!(paper_id("b5"), Some(13));
        assert_eq!(paper_id("B5 (JIS)"), Some(13));
        assert_eq!(paper_id("B4 (ISO)"), Some(42));
        assert_eq!(paper_id("A2"), Some(66));
        assert_eq!(paper_name(66), Some("A2"));
        // The Japanese papers page setup names.
        assert_eq!(paper_name(43), Some("Japanese Postcard"));
        assert_eq!(paper_name(88), Some("B6"));
        for (name, id) in [
            ("Japanese Postcard", 43),
            ("japanese double postcard", 69),
            ("A6", 70),
            ("Japanese Envelope Kaku #2", 71),
            ("kaku #3", 72),
            ("Japanese Envelope #3", 73),
            ("chou #4", 74),
            ("B6 (JIS)", 88),
        ] {
            assert_eq!(paper_id(name), Some(id), "{name}");
        }
        assert_eq!(paper_id("Napkin"), None);
    }
}
