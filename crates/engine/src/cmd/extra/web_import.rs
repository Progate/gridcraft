//! Data ▸ From Web: the tables of a web page, as the Navigator lists them, and Load of one of
//! them. The page is fetched by the host; the engine only reads its HTML.

use super::{EngineError, Json, Result, Session, bad, json, str_param};

/// One `<table>` of a page.
struct WebTable {
    name: String,
    rows: Vec<Vec<String>>,
}

/// Decodes the character references a table's text uses.
fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').filter(|e| *e <= 10);
        let c = end.and_then(|e| {
            let name = &rest[1..e];
            match name {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                "yen" => Some('¥'),
                _ => name
                    .strip_prefix("#x")
                    .or_else(|| name.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| name.strip_prefix('#').and_then(|n| n.parse().ok()))
                    .and_then(char::from_u32),
            }
        });
        match (c, end) {
            (Some(c), Some(e)) => {
                out.push(c);
                rest = &rest[e + 1..];
            }
            _ => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The value of `name` in a start tag.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!(" {name}="))? + name.len() + 2;
    let v = tag.get(at..)?;
    let v = match v.chars().next()? {
        q @ ('"' | '\'') => v[1..].split(q).next()?,
        _ => v.split([' ', '/', '>']).next()?,
    };
    Some(v.to_string())
}

/// The tables of `html` in page order. A table inside a cell is left to its outer table's text.
fn tables(html: &str) -> Vec<WebTable> {
    let mut out: Vec<WebTable> = Vec::new();
    let (mut depth, mut cell, mut caption, mut skip) = (0usize, None::<(String, usize)>, None::<String>, None::<&str>);
    let mut table = WebTable { name: String::new(), rows: Vec::new() };
    let mut rest = html;
    fn close(cell: &mut Option<(String, usize)>, table: &mut WebTable) {
        if let Some((text, span)) = cell.take()
            && let Some(row) = table.rows.last_mut()
        {
            row.push(unescape(&text));
            row.extend(std::iter::repeat_n(String::new(), span.saturating_sub(1)));
        }
    }
    while !rest.is_empty() {
        let lt = rest.find('<').unwrap_or(rest.len());
        let text = &rest[..lt];
        if skip.is_none() {
            if let Some(c) = &mut caption {
                c.push_str(text);
            } else if let Some((c, _)) = &mut cell {
                c.push_str(text);
            }
        }
        rest = &rest[lt..];
        if rest.is_empty() {
            break;
        }
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(gt) = rest.find('>') else { break };
        let tag = &rest[1..gt];
        rest = &rest[gt + 1..];
        let name = tag.split([' ', '\n', '\t', '\r']).next().unwrap_or_default().trim_end_matches('/').to_ascii_lowercase();
        if let Some(s) = skip {
            if name.strip_prefix('/') == Some(s) {
                skip = None;
            }
            continue;
        }
        match name.as_str() {
            "script" => skip = Some("script"),
            "style" => skip = Some("style"),
            "table" => {
                depth += 1;
                if depth == 1 {
                    table = WebTable { name: String::new(), rows: Vec::new() };
                }
            }
            "/table" => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    close(&mut cell, &mut table);
                    table.rows.retain(|r| !r.is_empty());
                    if !table.rows.is_empty() {
                        if table.name.is_empty() {
                            table.name = format!("Table {}", out.len());
                        }
                        out.push(std::mem::replace(&mut table, WebTable { name: String::new(), rows: Vec::new() }));
                    }
                }
            }
            "caption" if depth == 1 => caption = Some(String::new()),
            "/caption" => {
                if let Some(c) = caption.take() {
                    table.name = unescape(&c);
                }
            }
            "tr" if depth == 1 => {
                close(&mut cell, &mut table);
                table.rows.push(Vec::new());
            }
            "td" | "th" if depth == 1 => {
                close(&mut cell, &mut table);
                if table.rows.is_empty() {
                    table.rows.push(Vec::new());
                }
                let span = attr(tag, "colspan").and_then(|n| n.parse().ok()).unwrap_or(1usize).clamp(1, 1000);
                cell = Some((String::new(), span));
            }
            "/td" | "/th" | "/tr" if depth == 1 => close(&mut cell, &mut table),
            "br" => {
                if let Some((c, _)) = &mut cell {
                    c.push(' ');
                }
            }
            _ => {}
        }
    }
    out
}

pub(super) fn web_tables(_: &mut Session, p: &Json) -> Result<Json> {
    let html = str_param(p, "html").ok_or_else(|| bad("data.webTables", "missing `html`"))?;
    Ok(Json::Array(tables(html).into_iter().map(|t| json!({"name": t.name, "rows": t.rows})).collect()))
}

pub(super) fn from_web(s: &mut Session, p: &Json) -> Result<Json> {
    const C: &str = "data.fromWeb";
    let Some(html) = str_param(p, "html") else {
        s.ui_requests.push(crate::UiRequest::Dialog("fromWeb".into(), json!({"url": str_param(p, "url").unwrap_or_default()})));
        return Ok(Json::Null);
    };
    let index = p.get("table").and_then(Json::as_u64).unwrap_or(0) as usize;
    let table = tables(html).into_iter().nth(index).ok_or_else(|| bad(C, "the page has no such table"))?;
    let text = table
        .rows
        .iter()
        .map(|r| r.iter().map(|c| format!("\"{}\"", c.replace('"', "\"\""))).collect::<Vec<_>>().join(","))
        .collect::<Vec<_>>()
        .join("\n");
    if text.is_empty() {
        return Err(EngineError::Other("Nothing to import.".into()));
    }
    s.execute("data.fromTextCsv", json!({"text": text, "delimiter": "comma", "sheet": table.name, "table": table.name.replace(' ', "_")}))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: &str = "<html><style>table{a:b}</style><table><caption>価格表</caption><thead><tr><th>品名<th>価格</tr></thead>\
        <tr><td>りんご &amp; 梨</td><td>1,200</td></tr><!-- <tr><td>x</td></tr> --></table><table><tr><td colspan=\"2\">a</td><td>b</td></tr></table></html>";

    #[test]
    fn the_navigator_lists_captions_and_numbers_the_rest() {
        let t = tables(PAGE);
        assert_eq!(t.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["価格表", "Table 1"]);
        assert_eq!(t[0].rows, [["品名", "価格"], ["りんご & 梨", "1,200"]]);
        assert_eq!(t[1].rows, [["a", "", "b"]]);
    }

    #[test]
    fn load_puts_the_table_on_a_new_sheet() {
        let mut s = Session::new();
        s.new_workbook();
        let r = s.execute("data.fromWeb", json!({"html": PAGE, "table": 0})).unwrap();
        assert_eq!(r["sheet"], "価格表");
        let v = s.execute("sheet.read", json!({"range": "B2"})).unwrap().to_string();
        assert!(v.contains("1200"), "{v}");
    }
}
