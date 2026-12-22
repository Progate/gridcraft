//! File ▸ Info ▸ Check for Issues ▸ Inspect Document: what the workbook still holds that its
//! author may not want to share, and Remove All for each kind, as Excel's Document Inspector.

use gridcraft_model::Visibility;
use serde_json::{Value as Json, json};

use super::{CommandSpec, EngineError, Result, Session, bad, cmd, edit, has_doc, str_param};

/// The inspected kinds, in the order Excel lists them.
pub const KINDS: [&str; 5] = ["comments", "properties", "headersFooters", "hiddenLines", "hiddenSheets"];

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            query "file.inspectDocument",
            "Inspect Document",
            [],
            None,
            "{} → [{kind: comments|properties|headersFooters|hiddenLines|hiddenSheets, count}]",
            has_doc,
            |s, _| Ok(Json::Array(KINDS.iter().map(|k| Ok(json!({"kind": k, "count": count(s, k)?}))).collect::<Result<Vec<_>>>()?))
        ),
        cmd!(
            "file.inspectRemove",
            "Remove All",
            [],
            None,
            "{kind: comments|properties|headersFooters|hiddenLines|hiddenSheets} → {removed}",
            has_doc,
            remove
        ),
    ]
}

/// Rows hidden by hand (a filter's rows are not hidden content) and hidden columns, 0-based.
fn hidden_lines(sh: &gridcraft_model::Sheet) -> (Vec<u32>, Vec<u32>) {
    let rows = sh.rows.iter().filter(|(r, l)| l.hidden && !sh.is_row_filtered(**r)).map(|(r, _)| *r).collect();
    let cols = sh.cols.iter().filter(|(_, l)| l.hidden).map(|(c, _)| *c).collect();
    (rows, cols)
}

/// How many items of `kind` the workbook holds.
fn count(s: &Session, kind: &str) -> Result<usize> {
    let wb = &s.doc()?.wb;
    Ok(match kind {
        "comments" => wb.sheets.iter().map(|sh| sh.comments.len()).sum(),
        "properties" => {
            let p = &wb.props;
            [&p.title, &p.subject, &p.author, &p.company, &p.keywords, &p.description].iter().filter(|v| !v.is_empty()).count()
        }
        "headersFooters" => wb
            .sheets
            .iter()
            .map(|sh| {
                let p = &sh.print;
                [&p.header, &p.footer, &p.first_header, &p.first_footer, &p.even_header, &p.even_footer].iter().filter(|v| !v.is_empty()).count()
            })
            .sum(),
        "hiddenLines" => wb
            .sheets
            .iter()
            .map(|sh| {
                let (rows, cols) = hidden_lines(sh);
                rows.len() + cols.len()
            })
            .sum(),
        "hiddenSheets" => wb.sheets.iter().filter(|sh| sh.visibility != Visibility::Visible).count(),
        k => return Err(bad("file.inspectRemove", format!("unknown kind `{k}`"))),
    })
}

fn remove(s: &mut Session, p: &Json) -> Result<Json> {
    let kind = str_param(p, "kind").ok_or_else(|| bad("file.inspectRemove", "missing `kind`"))?.to_string();
    let removed = count(s, &kind)?;
    match kind.as_str() {
        "hiddenLines" => {
            let lines: Vec<(usize, Vec<u32>, Vec<u32>)> = s
                .doc()?
                .wb
                .sheets
                .iter()
                .enumerate()
                .map(|(i, sh)| {
                    let (r, c) = hidden_lines(sh);
                    (i, r, c)
                })
                .collect();
            for (sheet, rows, cols) in lines {
                // From the end, so the lines still to delete keep their numbers.
                for r in rows.iter().rev() {
                    s.execute("home.deleteRows", json!({"rows": format!("{0}:{0}", r + 1), "sheet": sheet}))?;
                }
                for c in cols.iter().rev() {
                    s.execute("home.deleteColumns", json!({"cols": gridcraft_core::RangeRef::cols(*c, *c).a1(), "sheet": sheet}))?;
                }
            }
        }
        "hiddenSheets" => {
            let names: Vec<String> = s.doc()?.wb.sheets.iter().filter(|sh| sh.visibility != Visibility::Visible).map(|sh| sh.name.clone()).collect();
            for n in names {
                s.execute("home.deleteSheet", json!({"sheet": n}))?;
            }
        }
        _ => {
            edit(s, |cx| {
                if kind == "properties" {
                    cx.wb.props = Default::default();
                    cx.wb.remove_personal_info = true;
                }
                for i in 0..cx.wb.sheets.len() {
                    let sh = cx.sheet_mut(i)?;
                    if kind == "comments" {
                        sh.comments.clear();
                    } else if kind == "headersFooters" {
                        let p = &mut sh.print;
                        for v in [&mut p.header, &mut p.footer, &mut p.first_header, &mut p.first_footer, &mut p.even_header, &mut p.even_footer] {
                            v.clear();
                        }
                    }
                }
                Ok(Json::Null)
            })?;
        }
    }
    let left = count(s, &kind)?;
    if left > 0 {
        return Err(EngineError::Other("Some items could not be removed.".into()));
    }
    Ok(json!({"removed": removed}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_found_and_removed() {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("range.setValues", json!({"range": "A1", "values": [["a", "b", "c"], [1, 2, 3], [4, 5, 6], [7, 8, 9]]})).unwrap();
        s.execute("home.insertSheet", json!({"name": "Secret"})).unwrap();
        s.execute("sheet.activate", json!({"sheet": 1})).unwrap();
        s.execute("review.newComment", json!({"cell": "A1", "text": "c", "author": "Ann"})).unwrap();
        s.execute("file.properties", json!({"author": "Ann"})).unwrap();
        edit(&mut s, |cx| {
            cx.sheet_mut(0)?.visibility = Visibility::Hidden;
            let sh = cx.sheet_mut(1)?;
            sh.print.header = "&CDraft".into();
            sh.rows.entry(2).or_default().hidden = true;
            sh.cols.entry(1).or_default().hidden = true;
            Ok(Json::Null)
        })
        .unwrap();
        let found = s.execute("file.inspectDocument", json!({})).unwrap();
        for (i, n) in [1, 1, 1, 2, 1].into_iter().enumerate() {
            assert_eq!(found[i]["count"], n, "{found}");
        }
        for k in KINDS {
            s.execute("file.inspectRemove", json!({"kind": k})).unwrap();
        }
        let left = s.execute("file.inspectDocument", json!({})).unwrap();
        assert!(left.as_array().unwrap().iter().all(|x| x["count"] == 0), "{left}");
        assert_eq!(s.execute("sheet.read", json!({"range": "A1:B3"})).unwrap().to_string().matches('4').count(), 0, "row 3 is gone");
        assert_eq!(s.doc().unwrap().wb.sheets.len(), 1);
    }
}
