//! 自動保存（タイトル バーの［自動保存］）。Microsoft 365 で OneDrive のブックを開いたときと同じく、
//! 編集が止まって少したったら、開いているブックを今のパスへ上書きする。
//!
//! 書くのは、起動時に受け取ったブックと、その後に［名前を付けて保存］したブックだけである
//! （[`AutoSave::targets`]）。［開く］で開いた別のブックや名前の無い新しいブックは、M365 でローカルの
//! ファイルの自動保存がオフなのと同じく書かない。Ctrl+S（`file.save`）は自動保存のオン・オフに関わらず効く。

use std::collections::{HashMap, HashSet};

use super::{Json, SheetApp, json};

/// 最後の変更からこれだけたってから書く（ミリ秒）。入力のたびに書くと、数 MB の写真の入ったブックで
/// 打つたびに画面が止まる
const IDLE_MS: f64 = 2000.0;
/// 続けて書くときは、前に書いてからこれだけあける（ミリ秒）。編集と停止を繰り返す操作で、
/// 書き出しが画面の時間の大半を占めないように
const MIN_GAP_MS: f64 = 5000.0;

/// ファイルに書かれ、変わると保存が要る表示の状態：アクティブなシートと、シートごとの表示
/// （標準・改ページ プレビュー）・数式の表示・ウィンドウ枠の固定・分割。
///
/// 改ページ プレビューとアクティブなシートの切り替えはブックを「変更あり」にしない（Excel でも
/// 閉じるときに保存を聞かない）が、xlsx の `sheetView` と `activeTab` に書かれ、演習の判定はそれを読む。
/// 変更ありかどうか（`is_dirty`）だけを見ると、この変更が書かれないまま判定される。
#[derive(Clone, Debug, PartialEq, Eq)]
struct ViewKey {
    active_sheet: usize,
    sheets: Vec<SheetViewKey>,
}

/// シート 1 枚の表示：（表示モード, 数式の表示, ウィンドウ枠の固定, 分割）
type SheetViewKey = (gridcraft_engine::model::SheetViewMode, bool, Option<(u32, u32)>, bool);

impl ViewKey {
    fn of(d: &gridcraft_engine::DocState) -> ViewKey {
        ViewKey { active_sheet: d.wb.active_sheet(), sheets: d.wb.sheets.iter().map(|sh| (sh.view, sh.show_formulas, sh.freeze, sh.split)).collect() }
    }
}

/// ブック 1 冊ぶんの、自動保存の覚え書き
#[derive(Clone, Debug)]
struct Track {
    /// 最後に見た中身（`revision`・ブックのスナップショット・表示）。変わったら `changed_at` を進める
    seen: (u64, usize, ViewKey),
    /// 最後に変わった時刻（[`crate::monotonic_ms`]）
    changed_at: f64,
    /// ファイルに書いてある表示の状態
    written_view: ViewKey,
    /// ほかのプロセスがファイルを書き換えていたので、自動保存を止めている。Ctrl+S で上書きすると戻る
    conflict: bool,
}

/// ほかの窓（プロセス）がファイルを書き換えたので自動保存を止めたときの、状態欄と `flush_autosave` の文
pub const AUTOSAVE_CONFLICT: &str = "This file was changed in another window, so AutoSave stopped. Save (Ctrl+S) to overwrite it.";
/// 保存してはいけない最中に `flush_autosave` が返す文
pub const AUTOSAVE_BUSY_CELL: &str = "Finish editing the cell (press Enter), then try again.";
pub const AUTOSAVE_BUSY_TEXT_BOX: &str = "Click outside the text box to finish editing it, then try again.";
pub const AUTOSAVE_BUSY_DIALOG: &str = "Close the dialog, then try again.";

/// 自動保存の状態。設定（オン・オフ）は [`crate::UiState::autosave`] に、ここは実行中だけの状態を持つ
#[derive(Debug, Default)]
pub(crate) struct AutoSave {
    /// 自動保存してよいブック（[`gridcraft_engine::DocState::uid`]）
    targets: HashSet<u64>,
    /// 起動時に開いていたブックを `targets` に入れたか
    started: bool,
    /// 包む側（BrowserOS）が決めた既定のオン・オフ。学習者がスイッチで選んでいなければこちらを使う
    default_on: Option<bool>,
    tracks: HashMap<u64, Track>,
    /// 最後に自動保存で書いた時刻
    last_save: Option<f64>,
}

/// 自動保存がそのブックを書かない理由
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoSaveBlock {
    /// 起動時に受け取ったブックでも、名前を付けて保存したブックでもない（［開く］で開いた・新しいブック）
    NotTarget,
    /// 今のパスが Excel ブック（.xlsx・.xlsm・.xltx・.xltm）でない（CSV など）
    NotWorkbook,
    /// 最終版のまま（Excel では読み取り専用）
    Final,
    /// ほかの窓（プロセス）がファイルを書き換えた。上書きすると相手の変更が消えるので、Ctrl+S で
    /// 学習者が上書きするまで書かない（M365 の「別の場所で変更された」に当たる）
    Conflict,
}

impl SheetApp {
    /// 自動保存がオンか。学習者がスイッチで選んだ値があればそれ、無ければ包む側の既定
    /// （[`SheetApp::set_autosave_default`]）、どちらも無ければ保存してある設定（デスクトップ版は既定でオフ）。
    pub fn autosave_enabled(&self) -> bool {
        if self.ui.autosave_chosen { self.ui.autosave } else { self.autosave.default_on.unwrap_or(self.ui.autosave) }
    }

    /// BrowserOS での既定値（オン）を入れる。学習者がスイッチで選んだ値が保存されていれば、そちらを優先する。
    ///
    /// 設定（`ui.json`）を読む前でも後でも呼べるように、既定は設定とは別に持つ
    /// （設定を読むと [`crate::UiState`] がまるごと入れ替わるので、そこに書くと読む順で消える）。
    pub fn set_autosave_default(&mut self, on: bool) {
        self.autosave.default_on = Some(on);
    }

    /// 自動保存を切り替える（タイトル バーのスイッチ、オプション ▸ 保存）。選んだことも設定に残すので、
    /// 次に開いたときも包む側の既定より学習者の選択が勝つ。
    pub fn toggle_autosave(&mut self) {
        self.ui.autosave = !self.autosave_enabled();
        self.ui.autosave_chosen = true;
    }

    /// ブック `uid` を自動保存しない理由。書いてよいときは `None`。
    pub fn autosave_block(&self, uid: u64) -> Option<AutoSaveBlock> {
        let d = self.session.documents().iter().find(|d| d.uid == uid)?;
        if !self.autosave.targets.contains(&uid) {
            return Some(AutoSaveBlock::NotTarget);
        }
        // .xlsm・.xltx などもそれぞれのパッケージの種類で書かれる（`XlsxKind::from_path`）。CSV・JSON などは
        // ブックのすべてを持てないので、M365 と同じくそのファイルを開いている間は自動保存しない
        if d.path.as_deref().and_then(gridcraft_engine::io::FileKind::from_path) != Some(gridcraft_engine::io::FileKind::Xlsx) {
            return Some(AutoSaveBlock::NotWorkbook);
        }
        if d.is_final_as_saved() {
            return Some(AutoSaveBlock::Final);
        }
        if self.autosave.tracks.get(&uid).is_some_and(|t| t.conflict) {
            return Some(AutoSaveBlock::Conflict);
        }
        None
    }

    /// タイトル バーのスイッチに出す状態：自動保存がオンで、作業中のブックを書けるとき true
    pub fn autosave_on_for_active(&self) -> bool {
        self.autosave_enabled() && self.session.active().is_some_and(|d| self.autosave_block(d.uid).is_none())
    }

    /// 保存してはいけない最中か。そのときは学習者に見せる理由を返す。
    ///
    /// ダイアログ（パスワード、区切り位置、名前を付けて保存など）は OK を押すまで中身がブックに
    /// 入っていない。セルの編集中も、打った文字はまだセルに入っていない。
    fn autosave_busy(&self) -> Option<String> {
        let reason = if self.editor.is_some() {
            AUTOSAVE_BUSY_CELL
        } else if self.text_box_editor.is_some() {
            AUTOSAVE_BUSY_TEXT_BOX
        } else if self.dialog.is_some() || self.validation_alert.is_some() {
            AUTOSAVE_BUSY_DIALOG
        } else {
            return None;
        };
        Some(self.ui.language.tr(reason).to_string())
    }

    /// 自動保存の対象で、ファイルに書いていない変更があるブック
    fn autosave_pending(&self) -> Vec<u64> {
        self.session
            .documents()
            .iter()
            .filter(|d| self.autosave_block(d.uid).is_none())
            .filter(|d| d.is_dirty() || self.autosave.tracks.get(&d.uid).is_some_and(|t| t.written_view != ViewKey::of(d)))
            .map(|d| d.uid)
            .collect()
    }

    /// 起動時のブックを対象に入れ、ブックごとに最後に変わった時刻を更新する
    fn autosave_observe(&mut self, now: f64) {
        if !self.autosave.started {
            // 包む側は起動の引数のブックを、窓を動かす（最初の `logic`）前に開く。ここで開いているものが
            // 「起動時に受け取ったブック」で、これより後に［開く］で開いたものは対象にしない
            self.autosave.started = true;
            let opened: Vec<u64> = self.session.documents().iter().filter(|d| d.path.is_some()).map(|d| d.uid).collect();
            self.autosave.targets.extend(opened);
        }
        let open: HashSet<u64> = self.session.documents().iter().map(|d| d.uid).collect();
        self.autosave.targets.retain(|uid| open.contains(uid));
        self.autosave.tracks.retain(|uid, _| open.contains(uid));
        for d in self.session.documents() {
            let view = ViewKey::of(d);
            let seen = (d.revision, std::sync::Arc::as_ptr(&d.wb) as usize, view.clone());
            match self.autosave.tracks.get_mut(&d.uid) {
                Some(t) if t.seen == seen => {}
                Some(t) => {
                    t.seen = seen;
                    t.changed_at = now;
                }
                // 初めて見たブックは、ファイルと同じ表示で開いたものとする。ファイルの印は、ここではなく、読む前に
                // 開いたファイルから取ってブックが持つ（`DocState::file_stamp`）：ここで取ると、読んでから
                // ここまでの間に別の窓が保存した版の印が、古い中身に付く
                None => {
                    self.autosave.tracks.insert(d.uid, Track { seen, changed_at: now, written_view: view, conflict: false });
                }
            }
        }
    }

    /// ブック `uid` を今のパスへ書き、書いた表示の状態を覚える
    fn autosave_write(&mut self, uid: u64, now: f64) -> Result<(), String> {
        if self.session.active().is_some_and(|d| d.uid == uid) {
            // 作業中のブックはスクロール位置とアクティブなセルも書く（Ctrl+S と同じ）
            self.store_view_state();
        }
        self.autosave.last_save = Some(now);
        // 同じファイルを別の窓（別のプロセス）でも開いていると、どちらも自分の変更だけを書くので、後から書いた
        // ほうが相手の変更を消す。エンジンが、ブックを組み立てて一時ファイルに書いたあと、置き換える直前に
        // 読んだ・書いたときの印と比べ、変わっていたら置き換えない。そのときは自動保存を止める
        match self.session.save_document_unless_changed(uid) {
            Ok(_) => {
                self.autosave_note_written(uid);
                Ok(())
            }
            Err(e) if e.to_string().contains(gridcraft_engine::io::FILE_CHANGED) => {
                if let Some(t) = self.autosave.tracks.get_mut(&uid) {
                    t.conflict = true;
                }
                Err(self.ui.language.tr(AUTOSAVE_CONFLICT).to_string())
            }
            Err(e) => Err(crate::clean_error(&e.to_string())),
        }
    }

    /// ブック `uid` の今の表示の状態がファイルに書かれたと覚える
    fn autosave_note_written(&mut self, uid: u64) {
        let Some(d) = self.session.documents().iter().find(|d| d.uid == uid) else { return };
        let view = ViewKey::of(d);
        // 書いたファイルの印はエンジンが書いたファイルから取り直している（`DocState::file_stamp`）ので、
        // 自分の書き込みはほかのプロセスの変更に数えない
        if let Some(t) = self.autosave.tracks.get_mut(&uid) {
            t.written_view = view;
            t.conflict = false;
        }
    }

    /// 毎フレームの自動保存。`logic` から呼ぶので、窓が隠れていても書く。
    pub(super) fn autosave(&mut self, ctx: &egui::Context) {
        let now = crate::monotonic_ms();
        if let Some(wait) = self.autosave_tick(now) {
            // 入力が来なくても、待ち終わったら書けるように起こしてもらう
            ctx.request_repaint_after(std::time::Duration::from_millis(wait.max(50.0) as u64));
        }
    }

    /// `now` の時点で書くべきものを書く。まだ待つものがあれば、あと何ミリ秒待つかを返す。
    pub(crate) fn autosave_tick(&mut self, now: f64) -> Option<f64> {
        self.autosave_observe(now);
        if !self.autosave_enabled() || self.autosave_busy().is_some() {
            return None;
        }
        let mut wait: Option<f64> = None;
        for uid in self.autosave_pending() {
            let changed_at = self.autosave.tracks.get(&uid).map_or(now, |t| t.changed_at);
            // 1 フレームに書くのは 1 冊まで：書いたら `last_save` が進み、残りは MIN_GAP_MS の後になる
            let since_save = self.autosave.last_save.map_or(f64::INFINITY, |t| now - t);
            let left = (IDLE_MS - (now - changed_at)).max(MIN_GAP_MS - since_save);
            if left > 0.0 {
                wait = Some(wait.map_or(left, |w| w.min(left)));
                continue;
            }
            if let Err(e) = self.autosave_write(uid, now) {
                // 書けなかったことは知らせるが、ダイアログは出さない（数秒ごとに出て編集を妨げる）。
                // 次に試すのは MIN_GAP_MS の後
                log::warn!("autosave: {e}");
                self.toast = Some((format!("{}: {e}", self.ui.language.tr("AutoSave")), crate::now_ms()));
                wait = Some(MIN_GAP_MS);
            }
        }
        wait
    }

    /// テスト用：最後の変更と最後の保存を `ms` だけ前にずらす（`logic` は本物の時計を読むので）
    #[cfg(test)]
    pub(crate) fn autosave_backdate(&mut self, ms: f64) {
        for t in self.autosave.tracks.values_mut() {
            t.changed_at -= ms;
        }
        if let Some(t) = self.autosave.last_save.as_mut() {
            *t -= ms;
        }
    }

    /// 待っている自動保存を、今すぐ書く（R1：［できた！］の判定の前に、演習画面が windowserver を通して頼む）。
    ///
    /// 書き終えてから戻る。待っているものが無ければ何もせず Ok。自動保存がオフのときも Ok（何も書かない）。
    /// ダイアログが開いている間とセルの編集中は、書かずに Err（学習者に見せる理由）を返す。
    ///
    /// セルの編集中は M365 のように確定してから書くこともできるが、確定は入力規則の警告や数式の誤りの
    /// メッセージを出すことがあり、［できた！］を押した学習者には何が起きたか分からない。打ちかけの
    /// 文字を勝手にセルに入れることもしたくないので、Enter で確定してから押し直してもらう。
    pub fn flush_autosave(&mut self) -> Result<(), String> {
        let now = crate::monotonic_ms();
        self.autosave_observe(now);
        if !self.autosave_enabled() {
            return Ok(());
        }
        let any_target = self.session.documents().iter().any(|d| self.autosave_block(d.uid).is_none());
        if any_target && let Some(reason) = self.autosave_busy() {
            return Err(reason);
        }
        // ほかの窓の変更で自動保存を止めたブックに、書いていない変更が残っている：書かずに Ok を返すと、
        // 判定は学習者の変更の無いファイルを読む
        let stopped = self.session.documents().iter().any(|d| {
            self.autosave_block(d.uid) == Some(AutoSaveBlock::Conflict)
                && (d.is_dirty() || self.autosave.tracks.get(&d.uid).is_some_and(|t| t.written_view != ViewKey::of(d)))
        });
        if stopped {
            return Err(self.ui.language.tr(AUTOSAVE_CONFLICT).to_string());
        }
        for uid in self.autosave_pending() {
            self.autosave_write(uid, now)?;
        }
        Ok(())
    }

    /// `file.save`・`file.saveAs` の前に呼ぶ。別のパスへの保存（名前を付けて保存）なら、
    /// パスを切り替える前に、待っている分を元のファイルへ書く。
    ///
    /// 自動保存がオンのときは、名前を付けて保存より前に直した分は元のファイルにも入る（M365 と同じ）。
    pub(super) fn autosave_before_save(&mut self, id: &str, params: &Json) {
        if !matches!(id, "file.save" | "file.saveAs") || !self.autosave_enabled() {
            return;
        }
        let Some(d) = self.session.active() else { return };
        let uid = d.uid;
        let to = params.get("path").and_then(Json::as_str).filter(|p| !p.is_empty());
        if to.is_none() || to == d.path.as_deref() {
            return;
        }
        self.autosave_observe(crate::monotonic_ms());
        if self.autosave_pending().contains(&uid)
            && let Err(e) = self.autosave_write(uid, crate::monotonic_ms())
        {
            log::warn!("autosave before Save As: {e}");
        }
    }

    /// `file.save`・`file.saveAs` が成功した後に呼ぶ。
    ///
    /// 名前を付けて保存でパスが切り替わったブックは、それからは新しいパスにだけ書く。自動保存は書くときに
    /// その時のパスを読み、待っている変更はブックごとに持つ（パスに結びついた予約は無い）ので、遅れて動いた
    /// 保存が新しい中身を古いパスに書くことはない。
    pub(super) fn autosave_after_save(&mut self, id: &str, params: &Json, before: Option<(u64, Option<String>)>) {
        if !matches!(id, "file.save" | "file.saveAs") {
            return;
        }
        let Some((uid, old_path)) = before else { return };
        let Some(d) = self.session.documents().iter().find(|d| d.uid == uid) else { return };
        let named = params.get("path").and_then(Json::as_str).is_some_and(|p| !p.is_empty() && Some(p) == d.path.as_deref());
        if named && d.path != old_path {
            self.autosave.targets.insert(uid);
        }
        // Ctrl+S・名前を付けて保存でブック自身のファイルを書いたら、学習者が上書きを選んだので、印を取り直して
        // 自動保存を続ける（ほかの窓の変更で止めていても戻る）
        let target = params.get("path").and_then(Json::as_str).filter(|p| !p.is_empty()).map(str::to_string).or(old_path);
        if !d.is_dirty() && target.is_some() && target == d.path {
            self.autosave_note_written(uid);
        }
    }

    /// 最終版にしたら、ブックが読み取り専用になる前に、最終版の印をファイルへ書く
    /// （Excel も［最終版にする］で保存する）。書かないと、最終版になったブックは自動保存しないので、
    /// 印がファイルに届かない。
    pub(super) fn autosave_after_mark_final(&mut self, id: &str, r: &Result<Json, String>) {
        if id != "file.markAsFinal" || !self.autosave_enabled() || r.as_ref().ok().and_then(|r| r.get("on")) != Some(&json!(true)) {
            return;
        }
        let Some(uid) = self.session.active().map(|d| d.uid) else { return };
        self.autosave_observe(crate::monotonic_ms());
        if self.autosave_pending().contains(&uid)
            && let Err(e) = self.autosave_write(uid, crate::monotonic_ms())
        {
            self.message = Some((crate::app_name().into(), e));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use gridcraft_engine::Session;
    use gridcraft_engine::core::{CellRef, Value};
    use gridcraft_engine::model::{SheetViewMode, Workbook};

    use super::{AutoSaveBlock, IDLE_MS, MIN_GAP_MS};
    use crate::{Services, SheetApp, json};

    /// テストごとの空のフォルダ。テストが終わると消える
    struct Folder(PathBuf);

    impl Folder {
        fn join(&self, name: &str) -> PathBuf {
            self.0.join(name)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(name: &str) -> Folder {
        let dir = std::env::temp_dir().join(format!("gridcraft-autosave-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Folder(dir)
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    /// `path` に、A1 が 1 のブックを書く。`more` でほかの状態も足せる
    fn write_book(path: &Path, more: impl FnOnce(&mut Session)) {
        let mut s = Session::new();
        s.new_workbook();
        s.execute("cell.set", json!({"cell": "A1", "input": "1"})).unwrap();
        more(&mut s);
        s.execute("file.save", json!({"path": text(path)})).unwrap();
    }

    fn read(path: &Path) -> Workbook {
        let bytes = std::fs::read(path).unwrap();
        gridcraft_engine::io::open_bytes(&text(path), &bytes).unwrap().0
    }

    fn a1(path: &Path) -> Value {
        read(path).sheets[0].value(CellRef::new(0, 0))
    }

    /// 包む側（packages の browser-sheet）と同じ順で起こす：ブックを開き、既定をオンにし、最初の `logic` が来る
    fn started(paths: &[&Path]) -> SheetApp {
        let mut session = Session::new();
        session.new_workbook();
        let mut app = SheetApp::new(session, Services::default());
        for p in paths {
            app.open_path(&text(p));
        }
        app.set_autosave_default(true);
        assert_eq!(app.autosave_tick(0.0), None, "開いたばかりのブックには書くものが無い");
        app
    }

    /// `at` に変更に気づき、編集が止まったまま時間がたったところまで進める
    fn idle(app: &mut SheetApp, at: f64) {
        app.autosave_tick(at);
        app.autosave_tick(at + IDLE_MS + MIN_GAP_MS);
    }

    fn set(app: &mut SheetApp, cell: &str, input: &str) {
        app.run("cell.set", json!({"cell": cell, "input": input})).unwrap();
    }

    fn uid(app: &SheetApp) -> u64 {
        app.session.active().unwrap().uid
    }

    #[test]
    fn writes_the_startup_workbook_once_editing_has_paused() {
        let dir = folder("idle");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        set(&mut app, "A1", "2");
        let wait = app.autosave_tick(1000.0);
        assert!(wait.is_some_and(|w| w > 0.0), "編集の直後は書かずに待つ");
        assert_eq!(a1(&book), Value::Number(1.0));
        assert_eq!(app.autosave_tick(1000.0 + IDLE_MS), None, "止まって数秒たったら書く");
        assert_eq!(a1(&book), Value::Number(2.0));
        assert!(!app.session.active().unwrap().is_dirty());

        set(&mut app, "A1", "3");
        assert!(app.autosave_tick(1000.0 + IDLE_MS * 2.0).is_some(), "続けて書くときは前の保存から間をあける");
        assert_eq!(a1(&book), Value::Number(2.0));
        assert_eq!(app.autosave_tick(1000.0 + IDLE_MS + MIN_GAP_MS), None);
        assert_eq!(a1(&book), Value::Number(3.0));
    }

    #[test]
    fn only_the_startup_workbook_and_save_as_targets_are_written() {
        let dir = folder("targets");
        let (book, other, renamed) = (dir.join("課題.xlsx"), dir.join("別.xlsx"), dir.join("名前.xlsx"));
        write_book(&book, |_| {});
        write_book(&other, |_| {});
        let mut app = started(&[&book]);
        let startup = uid(&app);
        assert_eq!(app.autosave_block(startup), None);

        // ［開く］で開いたブックは自動保存しない
        app.open_path(&text(&other));
        assert_eq!(app.autosave_block(uid(&app)), Some(AutoSaveBlock::NotTarget));
        set(&mut app, "A1", "5");
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&other), Value::Number(1.0));
        assert!(!app.autosave_on_for_active(), "タイトル バーのスイッチはオフに見える");

        // 名前の無い新しいブックも書かない
        app.run("file.new", json!({})).unwrap();
        assert_eq!(app.autosave_block(uid(&app)), Some(AutoSaveBlock::NotTarget));

        // 名前を付けて保存すると、そのブックは新しいパスに自動保存される
        app.run("file.save", json!({"path": text(&renamed)})).unwrap();
        assert_eq!(app.autosave_block(uid(&app)), None);
        set(&mut app, "A1", "7");
        idle(&mut app, 200_000.0);
        assert_eq!(a1(&renamed), Value::Number(7.0));

        // 裏にある起動時のブックの変更も、作業中のブックを切り替えずに書く
        let i = app.session.document_index(startup).unwrap();
        app.session.set_active(i);
        set(&mut app, "A1", "9");
        app.run("file.new", json!({})).unwrap();
        idle(&mut app, 300_000.0);
        assert_eq!(a1(&book), Value::Number(9.0));
        assert_eq!(a1(&other), Value::Number(1.0), "［開く］で開いたブックは最後まで書かない");
    }

    #[test]
    fn save_as_writes_pending_changes_to_the_original_then_only_to_the_new_path() {
        let dir = folder("save-as");
        let (book, copy) = (dir.join("課題.xlsx"), dir.join("見本.xlsx"));
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        set(&mut app, "A1", "2");
        app.run("file.save", json!({"path": text(&copy)})).unwrap();
        assert_eq!(a1(&book), Value::Number(2.0), "名前を付けて保存の前の変更は元のファイルにも入る");
        assert_eq!(a1(&copy), Value::Number(2.0));

        set(&mut app, "A1", "3");
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&copy), Value::Number(3.0), "切り替えたあとは新しいパスに書く");
        assert_eq!(a1(&book), Value::Number(2.0), "古いパスには書かない");
    }

    #[test]
    fn a_csv_is_a_copy_and_an_open_csv_is_not_saved_automatically() {
        let dir = folder("csv");
        let (book, csv, data) = (dir.join("課題.xlsx"), dir.join("書き出し.csv"), dir.join("データ.csv"));
        write_book(&book, |_| {});
        std::fs::write(&data, "1,2\n").unwrap();
        let mut app = started(&[&book, &data]);

        // 起動時に受け取っても、CSV は Excel ブックでないので書かない
        assert_eq!(app.autosave_block(uid(&app)), Some(AutoSaveBlock::NotWorkbook));
        set(&mut app, "A1", "8");
        idle(&mut app, 100_000.0);
        assert_eq!(std::fs::read_to_string(&data).unwrap(), "1,2\n");

        // CSV に書き出しても、ブックは元の .xlsx のまま、そこへ xlsx で書く
        let i = app.session.documents().iter().position(|d| d.path.as_deref() == Some(text(&book).as_str())).unwrap();
        app.session.set_active(i);
        set(&mut app, "A1", "4");
        app.run("file.save", json!({"path": text(&csv)})).unwrap();
        assert!(app.session.active().unwrap().path.as_deref().is_some_and(|p| p.ends_with(".xlsx")));
        idle(&mut app, 200_000.0);
        assert_eq!(a1(&book), Value::Number(4.0));
    }

    #[test]
    fn a_template_stays_a_template() {
        let dir = folder("template");
        let template = dir.join("請求書.xltx");
        write_book(&template, |_| {});
        let mut app = started(&[&template]);
        assert_eq!(app.autosave_block(uid(&app)), None);
        set(&mut app, "A1", "6");
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&template), Value::Number(6.0));
        assert!(app.session.active().unwrap().path.as_deref().is_some_and(|p| p.ends_with(".xltx")));
    }

    #[test]
    fn protection_and_the_modify_password_survive_an_autosave() {
        let dir = folder("protect");
        let book = dir.join("課題.xlsx");
        write_book(&book, |s| {
            s.execute("review.protectSheet", json!({"password": "sheet"})).unwrap();
            s.execute("review.protectWorkbook", json!({"password": "book"})).unwrap();
            s.execute("file.generalOptions", json!({"modifyPassword": "edit"})).unwrap();
        });
        let mut app = started(&[&book]);
        app.run("view.freezePanes", json!({"cell": "B2"})).unwrap();
        idle(&mut app, 100_000.0);
        let wb = read(&book);
        assert_eq!(wb.sheets[0].freeze, Some((1, 1)), "書かれている");
        assert!(wb.sheets[0].is_protected(), "シートの保護");
        assert!(wb.protected_structure && wb.structure_password.is_some(), "ブックの保護");
        assert!(wb.modify_password.as_ref().is_some_and(|h| h.verify("edit") == Ok(true)), "書き込みパスワード");
    }

    #[test]
    fn a_final_workbook_is_written_once_with_its_mark_and_then_left_alone() {
        let dir = folder("final");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        set(&mut app, "A1", "2");
        app.run("file.markAsFinal", json!({"on": true})).unwrap();
        assert!(gridcraft_xlsx::is_marked_final(&read(&book)), "最終版にしたら、読み取り専用になる前に印をファイルへ書く");
        assert_eq!(a1(&book), Value::Number(2.0));
        assert_eq!(app.autosave_block(uid(&app)), Some(AutoSaveBlock::Final));

        set(&mut app, "A1", "3");
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&book), Value::Number(2.0), "最終版のままのブックは自動保存しない");
        assert!(app.flush_autosave().is_ok());
        assert_eq!(a1(&book), Value::Number(2.0));

        // 開いたときから最終版のブックも同じ
        let mut again = started(&[&book]);
        assert_eq!(again.autosave_block(uid(&again)), Some(AutoSaveBlock::Final));
        // 最終版を解除すれば、また書く
        again.run("file.markAsFinal", json!({"on": false})).unwrap();
        idle(&mut again, 100_000.0);
        assert!(!gridcraft_xlsx::is_marked_final(&read(&book)));
    }

    #[test]
    fn nothing_is_written_while_a_cell_is_being_edited_or_a_dialog_is_open() {
        let dir = folder("busy");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        app.ui.language = crate::i18n::Language::Ja;
        set(&mut app, "A1", "2");
        app.begin_edit(Some("12".into()), false);
        assert!(app.editor.is_some());
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&book), Value::Number(1.0), "セルの編集中は書かない");
        let err = app.flush_autosave().unwrap_err();
        assert!(err.contains("確定"), "{err}");
        assert_eq!(a1(&book), Value::Number(1.0));

        app.editor = None;
        app.open_dialog("columnWidth", json!({}));
        assert!(app.dialog.is_some());
        assert!(app.flush_autosave().unwrap_err().contains("ダイアログを閉じて"));
        app.dialog = None;
        idle(&mut app, 200_000.0);
        assert_eq!(a1(&book), Value::Number(2.0), "終わったら書く");
    }

    #[test]
    fn view_changes_that_go_into_the_file_are_saved() {
        let dir = folder("view");
        let book = dir.join("課題.xlsx");
        write_book(&book, |s| {
            s.execute("home.insertSheet", json!({})).unwrap();
            s.execute("sheet.activate", json!({"sheet": 0})).unwrap();
        });
        let mut app = started(&[&book]);
        app.run("view.pageBreakPreview", json!({})).unwrap();
        assert!(!app.session.active().unwrap().is_dirty(), "改ページ プレビューはブックを変更ありにしない");
        idle(&mut app, 100_000.0);
        assert_eq!(read(&book).sheets[0].view, SheetViewMode::PageBreakPreview);

        app.run("formulas.showFormulas", json!({"on": true})).unwrap();
        idle(&mut app, 200_000.0);
        assert!(read(&book).sheets[0].show_formulas);

        app.run("sheet.activate", json!({"sheet": 1})).unwrap();
        idle(&mut app, 300_000.0);
        assert_eq!(read(&book).active_sheet(), 1, "アクティブなシートも書く");
        assert_eq!(app.autosave_tick(400_000.0), None, "書いたあとは何も待たない");
    }

    #[test]
    fn undo_and_redo_still_work_after_an_autosave() {
        let dir = folder("undo");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        set(&mut app, "A1", "2");
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&book), Value::Number(2.0));
        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(1.0));
        idle(&mut app, 200_000.0);
        assert_eq!(a1(&book), Value::Number(1.0), "元に戻した状態も書く");
        app.run("edit.redo", json!({})).unwrap();
        assert_eq!(app.session.active().unwrap().wb.sheets[0].value(CellRef::new(0, 0)), Value::Number(2.0));
    }

    #[test]
    fn flush_writes_at_once_and_does_nothing_when_off_or_idle() {
        let dir = folder("flush");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        assert!(app.flush_autosave().is_ok(), "待っているものが無ければ Ok");
        set(&mut app, "A1", "2");
        app.flush_autosave().unwrap();
        assert_eq!(a1(&book), Value::Number(2.0), "編集の直後でも、待たずに書く");

        app.toggle_autosave();
        assert!(!app.autosave_enabled());
        set(&mut app, "A1", "3");
        app.begin_edit(Some("4".into()), false);
        assert!(app.flush_autosave().is_ok(), "オフのときは何も書かずに Ok");
        app.editor = None;
        idle(&mut app, 100_000.0);
        assert_eq!(a1(&book), Value::Number(2.0));
        // Ctrl+S はオフでも効く
        app.run("file.save", json!({})).unwrap();
        assert_eq!(a1(&book), Value::Number(3.0));
    }

    /// 同じファイルを 2 つの窓（別のプロセス）で開いたとき：あとから書く側は、相手の変更を消さずに自動保存を止める
    #[test]
    fn a_file_changed_by_another_window_is_not_overwritten() {
        let dir = folder("conflict");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut first = started(&[&book]);
        let mut second = started(&[&book]);
        first.ui.language = crate::i18n::Language::Ja;
        second.ui.language = crate::i18n::Language::Ja;

        set(&mut first, "A1", "2");
        first.flush_autosave().unwrap();
        set(&mut second, "B1", "5");
        let err = second.flush_autosave().unwrap_err();
        assert!(err.contains("別の窓で変更"), "{err}");
        assert_eq!(a1(&book), Value::Number(2.0), "先に書いた窓の変更が残る");
        assert_eq!(second.autosave_block(uid(&second)), Some(AutoSaveBlock::Conflict));
        assert!(!second.autosave_on_for_active(), "タイトル バーのスイッチもオフに見える");
        idle(&mut second, 100_000.0);
        assert_eq!(a1(&book), Value::Number(2.0), "止めている間は書かない");
        assert!(second.flush_autosave().is_err(), "書いていない変更が残るうちは Ok を返さない");

        // 学習者が Ctrl+S で上書きを選んだら書き、印を取り直して自動保存を続ける
        second.run("file.save", serde_json::json!({})).unwrap();
        assert_eq!(read(&book).sheets[0].value(CellRef::new(0, 1)), Value::Number(5.0));
        assert_eq!(second.autosave_block(uid(&second)), None);
        set(&mut second, "C1", "7");
        second.flush_autosave().unwrap();
        assert_eq!(read(&book).sheets[0].value(CellRef::new(0, 2)), Value::Number(7.0));
        // 自分の書き込みで変わった印は数えない：続けて書ける
        set(&mut second, "C1", "8");
        second.flush_autosave().unwrap();
        assert_eq!(read(&book).sheets[0].value(CellRef::new(0, 2)), Value::Number(8.0));
    }

    /// 開いて読んだあと、最初に自動保存の状態を見るまでの間に別の窓が保存した：その版を上書きしない
    /// （以前は最初に見たときにパスから印を取ったので、古い中身に新しい版の印が付いて上書きしていた）
    #[test]
    fn a_file_saved_elsewhere_right_after_it_was_opened_is_not_overwritten() {
        let dir = folder("opened");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = SheetApp::new(Session::new(), Services::default());
        app.open_path(&text(&book));
        write_book(&book, |s| {
            s.execute("cell.set", json!({"cell": "B1", "input": "the other window"})).unwrap();
        });
        app.set_autosave_default(true);
        app.autosave_tick(0.0);
        set(&mut app, "A1", "2");
        assert!(app.flush_autosave().is_err());
        assert_eq!(app.autosave_block(uid(&app)), Some(AutoSaveBlock::Conflict));
        assert_eq!(read(&book).sheets[0].value(CellRef::new(0, 1)), Value::text("the other window"));
        assert_eq!(a1(&book), Value::Number(1.0));
    }

    /// 書き込みに失敗したまま変更が残っているときは、何度呼んでも Ok を返さない
    #[cfg(unix)]
    #[test]
    fn a_failed_write_keeps_flush_failing_until_it_is_written() {
        use std::os::unix::fs::PermissionsExt;
        let dir = folder("failed-write");
        let book = dir.join("課題.xlsx");
        write_book(&book, |_| {});
        let mut app = started(&[&book]);
        set(&mut app, "A1", "2");
        // フォルダーに書けないと、保存の一時ファイルが作れない
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o555)).unwrap();
        let writable = std::fs::write(dir.join("probe"), b"").is_ok();
        if !writable {
            assert!(app.flush_autosave().is_err());
            idle(&mut app, 100_000.0);
            assert!(app.flush_autosave().is_err(), "自動保存で書けなかったあとも Ok にならない");
        }
        std::fs::set_permissions(&dir.0, std::fs::Permissions::from_mode(0o755)).unwrap();
        app.flush_autosave().unwrap();
        assert_eq!(a1(&book), Value::Number(2.0));
    }

    #[test]
    fn the_learners_choice_outranks_the_hosts_default() {
        let mut app = SheetApp::new(Session::new(), Services::default());
        assert!(!app.autosave_enabled(), "デスクトップ版は既定でオフ");
        app.set_autosave_default(true);
        assert!(app.autosave_enabled(), "BrowserOS は既定でオン");
        app.toggle_autosave();
        assert!(!app.autosave_enabled());

        // 設定（ui.json）に残った選択は、次に起動して既定を入れても勝つ。読む順はどちらでもよい
        let saved: crate::UiState = serde_json::from_str(&serde_json::to_string(&app.ui).unwrap()).unwrap();
        let mut next = SheetApp::new(Session::new(), Services::default());
        next.set_autosave_default(true);
        next.ui = saved.clone();
        assert!(!next.autosave_enabled());
        let mut other_order = SheetApp::new(Session::new(), Services::default());
        other_order.ui = saved;
        other_order.set_autosave_default(true);
        assert!(!other_order.autosave_enabled());
    }
}
