use super::{SheetApp, theme};
use crate::fonts;

impl SheetApp {
    /// Test-harness setup: mark a deterministic font set (see
    /// [`theme::pinned_font_definitions`]) as already installed, so the first `logic` pass neither
    /// starts the host font scan nor replaces the harness's pinned set. Production uses
    /// [`Self::setup_context`] instead.
    #[doc(hidden)]
    pub fn use_prepared_fonts(&mut self) {
        self.prepared_fonts = true;
        self.fonts_ready = true;
        self.fonts_set = true;
        self.fonts_rebind = false;
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        self.fonts_bound = self.used_fonts();
        self.fonts_seen = self.fonts_key();
        // 固定の書体（Ubuntu-Light、数字 8.3px）はブックの書体の代わりではないので、列の幅は Excel の
        // 既定の書体（数字 7px）のまま測る。画面の座標を前提にしたテストが、書体の幅で動かないように。
        // 描く書体の幅で換算するところを確かめるテストは `measure_digit_width` を true に戻す
        self.measure_digit_width = false;
    }

    /// The font names the open workbooks use: every style's font plus the theme's heading/body
    /// fonts. These are the families [`fonts`] binds an installed file for. Every workbook's, as
    /// each may be showing in a window of its own.
    pub fn used_fonts(&self) -> Vec<String> {
        let mut names: Vec<String> = Vec::new();
        for d in self.session.documents() {
            names.extend(d.wb.styles.iter().map(|(_, s)| s.font.name.clone()));
            names.push(d.wb.theme.major_font.clone());
            names.push(d.wb.theme.minor_font.clone());
            // Text boxes and shapes name their own typefaces.
            names.extend(d.wb.sheets.iter().flat_map(|sh| sh.shapes.iter().filter_map(|s| s.format.font.clone())));
        }
        names
    }

    /// The open workbooks' (uid, revision), folded: [`Self::used_fonts`] changes only with it.
    fn fonts_key(&self) -> (u64, u64) {
        self.session
            .documents()
            .iter()
            .fold((0u64, 0u64), |(uid, rev), d| (uid.wrapping_mul(31).wrapping_add(d.uid), rev.wrapping_mul(31).wrapping_add(d.revision)))
    }

    /// Installs the text-width closure (and the font-file lookup PDF export uses) once, on the
    /// first frame.
    pub(super) fn ensure_text_width(&mut self, ctx: &egui::Context) {
        if self.session.text_width.is_some() {
            return;
        }
        let ctx = ctx.clone();
        self.session.text_width = Some(std::sync::Arc::new(move |text, font, exact| theme::cell_text_width(&ctx, text, font, exact)));
        // PDF export embeds a cell's own font when the catalog has it.
        self.session.font_files = Some(std::sync::Arc::new(crate::fonts::files_for));
    }

    /// 開いているブックのシートに、画面の書体の数字の最大の幅（MDW）を入れる。列の幅は Excel と同じく
    /// 文字数で持ち、画面の px にはこの幅で換算する（`Sheet::col_width`）。
    ///
    /// Excel の MDW は、ブックの標準のスタイルの書体の数字 0〜9 の最大の送り幅である。GridCraft は
    /// その書体が無ければ別の書体（日本語の UI では Noto Sans JP など）で描くので、描く書体で測る。
    /// Calibri の 7px を前提にした px のままだと、Excel で収まる日付が、幅の広い書体では #### になる。
    /// 書体が入る前（`fonts_ready` でない間）に測ると、仮の見積もりの幅になるので入れない。
    pub(super) fn apply_digit_width(&mut self, ctx: &egui::Context) {
        // 画面を一度も描いていない（`logic` だけが回った）間は、egui に書体がまだ無く、測ると止まる
        if !self.measure_digit_width || !self.fonts_ready || self.fonts_rebind || ctx.cumulative_pass_nr() == 0 {
            return;
        }
        let mut changed = false;
        for d in self.session.documents() {
            let font = &d.wb.styles.get(gridcraft_engine::model::StyleId::DEFAULT).font;
            let mdw = ('0'..='9').map(|c| theme::cell_text_width(ctx, &c.to_string(), font, true)).fold(0.0f32, f32::max);
            // Excel の MDW は整数の px で、N 文字の幅には数字が N 個収まる。GridCraft は端数のある送り幅で
            // 描くので、切り上げた幅にする（`round` だと 9.34px の数字が 9px 扱いになり、既定の 8 文字の列に
            // 数字 8 個が収まらない）
            let mdw = mdw.ceil().max(1.0);
            for sh in &d.wb.sheets {
                changed |= (sh.digit_width() - f64::from(mdw)).abs() > f64::EPSILON;
                sh.set_digit_width(mdw);
            }
        }
        // 数字の幅はシートを複製せずに変わり、`grid.lines` の弱い参照では気づけないので、ここで捨てる
        // 捨てないと、文字と罫線が古い列の位置に、見出しが新しい幅に描かれてずれる
        if changed {
            self.grid.lines = None;
        }
    }

    /// Applies the font gates: a language Han-order change, startup/prepared fonts and workbook
    /// font binding. Every branch keeps its one-frame paint gate.
    pub(super) fn apply_font_state(&mut self, ctx: &egui::Context) {
        // A pending synthetic step owns the next real `ui` pass: `ui` returns at the font gate
        // before it handles input, so a font change requested now would consume the step without
        // applying it. Delay the change one frame; the hidden-paint request keeps it coming.
        let defer_font_change = self.synthetic_pending || !self.synthetic.is_empty();
        if !defer_font_change && self.fonts_han.is_some_and(|han| han != theme::HanOrder::of(self.ui.language)) {
            self.fonts_ready = false;
            self.fonts_set = false;
        }
        if !self.fonts_ready {
            self.start_font_setup(ctx);
        } else if self.fonts_rebind {
            // A font-set change made last frame is active now.
            self.fonts_rebind = false;
        } else if !defer_font_change && !self.prepared_fonts && fonts::scan_done() {
            self.rebind_workbook_fonts(ctx);
        }
    }

    /// Applies the pending font set. New fonts apply from the next frame on: paint nothing until
    /// then. Startup always proceeds: without it a queued step would be re-offered forever.
    fn start_font_setup(&mut self, ctx: &egui::Context) {
        if self.fonts_set {
            self.fonts_ready = true;
            return;
        }
        if self.prepared_fonts {
            ctx.set_fonts(theme::pinned_font_definitions());
            theme::apply(ctx, self.ui.dark);
        } else {
            SheetApp::setup_context_for_language(ctx, self.ui.dark, self.ui.language);
        }
        self.fonts_set = true;
        // The rebuilt set has no workbook fonts yet: bind them again once it is active.
        self.fonts_bound.clear();
        self.fonts_seen = (0, 0);
        self.fonts_han = Some(theme::HanOrder::of(self.ui.language));
        ctx.request_repaint();
    }

    /// Binds the workbook's installed fonts once the background scan has finished. Adding fonts
    /// re-applies the font set, which egui activates at the next pass, so skip this frame's paint
    /// (same one-frame cost as startup). Only when an open workbook changed.
    fn rebind_workbook_fonts(&mut self, ctx: &egui::Context) {
        let seen = self.fonts_key();
        if seen == self.fonts_seen {
            return;
        }
        let used = self.used_fonts();
        self.fonts_seen = seen;
        if used == self.fonts_bound {
            return;
        }
        ctx.set_fonts(theme::font_definitions_with(self.ui.language, &used));
        self.fonts_bound = used;
        self.fonts_rebind = true;
        ctx.request_repaint();
    }
}
