//! 包む側が `set_app_name` でアプリの名前を変えたとき（BrowserOS では「シート」）、学習者の目に上流の名前
//! （GridCraft・ArtCraft・Storyteller）が入らないこと。
//!
//! `set_app_name` はプロセスに 1 度しか入らないので、ほかのテストと分けた 1 つのテストの実行ファイルにする。

use std::path::{Path, PathBuf};

use gridcraft_engine::Session;
use gridcraft_ui_egui::i18n::Language;
use serde_json::json;

const UPSTREAM: [&str; 3] = ["GridCraft", "ArtCraft", "Storyteller"];

/// 上流の名前が残ってよい文字列：学習者の目に入らないもの、または BrowserOS では出さないもの
const ALLOWED: &[(&str, &str, &str)] = &[
    // 包む側が外へのリンクを出すとき（`Chrome::community_links`）だけ出す。BrowserOS は出さない
    ("ui-egui/src/dialogs/about.rs", "ArtCraft", "community links only"),
    ("ui-egui/src/i18n/", "Join the ArtCraft Discord", "community links only"),
    // フォントの方針の検査（開発者向けのエラー）
    ("ui-egui/src/craft_fonts_policy.rs", "GridCraft only permits", "developer check"),
    // 上流の名前を持つ定数そのもの
    ("core/src/app_name.rs", "UPSTREAM_APP_NAME", "the upstream default"),
    ("core/src/app_name.rs", "\"GridCraft\"", "the upstream default"),
];

/// xlsx（zip）の中の 1 つの部品を文字列で読む。圧縮は Stored と Deflate のどちらでもよいよう、
/// gridcraft-xlsx の読み込みを使わず、エンジンで開き直さずに確かめる
fn unzip_part(bytes: &[u8], name: &str) -> String {
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
    let mut part = zip.by_name(name).unwrap();
    let mut text = String::new();
    std::io::Read::read_to_string(&mut part, &mut text).unwrap();
    text
}

fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if path.is_dir() {
            if name != "tests" {
                rust_files(&path, out);
            }
        } else if name.ends_with(".rs") && name != "tests.rs" && !name.ends_with("_tests.rs") {
            out.push(path);
        }
    }
}

/// 1 行の中の文字列リテラル（"…"）
fn string_literals(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != b'"' {
                i += if bytes[i] == b'\\' { 2 } else { 1 };
            }
            if let Some(s) = line.get(start..i.min(line.len())) {
                out.push(s);
            }
        } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            break;
        }
        i += 1;
    }
    out
}

/// 画面・エラー・ファイルに出る文字列（UI と、その文を作る crate）に、上流の名前を直接書いていない
#[test]
fn no_upstream_name_is_written_into_text_the_learner_sees() {
    let root = crates_dir();
    let mut files = Vec::new();
    for krate in
        ["ui-egui/src", "engine/src", "xlsx/src", "model/src", "functions/src", "calc/src", "formula/src", "pdf/src", "sandbox/src", "core/src"]
    {
        rust_files(&root.join(krate), &mut files);
    }
    assert!(files.len() > 100, "the sources were found: {}", files.len());
    let mut found = Vec::new();
    for path in &files {
        let rel = path.strip_prefix(&root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        let Ok(text) = std::fs::read_to_string(path) else { continue };
        // テストのモジュール（ファイルの終わりの `#[cfg(test)] mod …`）は見ない
        let body = text.split("\n#[cfg(test)]\nmod ").next().unwrap_or(&text);
        for (n, line) in body.lines().enumerate() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("//") {
                continue;
            }
            for lit in string_literals(line) {
                if UPSTREAM.iter().any(|name| lit.contains(name))
                    && !ALLOWED.iter().any(|(file, what, _)| rel.contains(file) && (lit.contains(what) || line.contains(what)))
                {
                    found.push(format!("{rel}:{}: {lit}", n + 1));
                }
            }
        }
    }
    assert!(found.is_empty(), "the app name should come from app_name():\n{}", found.join("\n"));
}

/// 名前を変えると、訳の表（全言語）・エンジンのエラー・ブックに書く文字に、その名前が入る
#[test]
fn the_name_set_by_the_host_is_what_the_learner_sees() {
    gridcraft_ui_egui::set_app_name("テスト名");
    assert_eq!(gridcraft_ui_egui::app_name(), "テスト名");
    for language in Language::for_picker() {
        for key in ["About {app}", "About\n{app}", "{app} is fully drivable by agents. Every menu item, button and gesture is a command:"] {
            let shown = language.tr(key);
            assert!(!shown.contains("{app}") && UPSTREAM.iter().all(|n| !shown.contains(n)), "{language:?}: {shown}");
        }
    }
    assert_eq!(Language::Ja.tr("About {app}"), "テスト名 について");

    let mut s = Session::new();
    s.new_workbook();
    s.execute("cell.set", json!({"cell": "XFD1", "input": "x"})).unwrap();
    let e = s.execute("home.insertColumns", json!({"cols": "A:A"})).unwrap_err().to_string();
    assert!(e.contains("テスト名") && !e.contains("GridCraft"), "{e}");
    let osversion = s.execute("cell.set", json!({"cell": "A1", "input": "=INFO(\"osversion\")"})).unwrap();
    assert_eq!(osversion["value"], "テスト名");
    // 保存したブックの作成アプリ（docProps/app.xml の Application）も、その名前
    let bytes = gridcraft_engine::io::save_bytes(&s.doc().unwrap().wb, "Book.xlsx").unwrap();
    let app_xml = unzip_part(&bytes, "docProps/app.xml");
    assert!(app_xml.contains("<Application>テスト名</Application>"), "{app_xml}");
}
