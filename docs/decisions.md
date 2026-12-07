# Decisions

## Bound repeated XLSX column expansion (#1022)

Limit each worksheet to 1,000,000 nondefault column assignments across all `<cols>` blocks.
This allows more than 60 full-grid passes while bounding repeated work on overlapping spans;
counting only the final map size would not limit that work. Charge each clipped span before
inserting it, after the existing default-record skip. Exceeding the limit returns the existing
`IoError::TooLarge`, which aborts the import instead of silently dropping a partially read sheet.
Keep the current last-wins semantics rather than introduce interval storage or normalization.

## Formula localization uses the existing interface preference

PR #98 builds on the persisted `UiState.language` introduced by #31 and extended by #104.
Español selects the Spanish function table and list/decimal separators; there is no competing
locale setting. Formula syntax without a supplied translation table falls back to English.
The editor translates to canonical English before engine commands, and translates back only
for display. API, clipboard and XLSX syntax remain stable. Existing names override aliases.

The revision is based directly on main after #31/#104 and Portuguese interface support (#82)
merged. Those locales retain their existing formula fallback; this change adds only Spanish.

## Preserve array evaluation when exporting formulas (#64)

GridCraft evaluates ordinary formulas with array semantics even when the final result occupies one cell. XLSX export marks actual spills and formulas whose results may differ under legacy implicit intersection as dynamic, using the spill range or a single-cell array reference. Legacy CSE array ranges keep their existing representation.

The exporter inspects the parsed formula without evaluating it. It distinguishes range-taking functions such as `SUM` from scalar arguments and operators: `SUM(A1:A3)` and `A1*2` stay ordinary, while `SUM(A1:A3*B1:B3)` and `SQRT(A1:A3)` retain array evaluation. Legacy array-aware contexts such as `SUMPRODUCT` do not need an extra marker. Explicit `@` scalarizes its result without hiding array-sensitive operations inside it.

Names are resolved using workbook/sheet scope, and structured references distinguish one table-row cell from a column. Literal `INDIRECT` and `INDEX` arguments permit tighter classification; unresolved reference dimensions are conservatively treated as potentially multiple cells. Name/AST traversal is bounded. A formula whose array behaviour the analysis doesn't know (a user-defined or unknown function, an uncertain parameter, a recursive name) is saved with `cm`, unless it has an explicit `@` (below). One without an explicit `@` that the analysis cannot finish, but whose parts are all known, is saved as read, without `cm`. One with an explicit `@` that the analysis cannot finish or doesn't know is saved as the legacy text the reader turns back into it (the formula without its `@`, or without a whole-formula `@`) when there is one, and with `cm` otherwise. This is an export classifier, not a claim of exact Excel metadata parity for every function or user-defined function. It stays within the format crate's existing dependencies.

The reader applies the same classification in reverse: a formula without dynamic-array metadata (`cm`) and not entered as a CSE array is a legacy formula, and gets the `@` Excel implies where a range meets a single-value parameter, an operator or the cell result. Inside SUMPRODUCT and other array-evaluating parameters, IF's condition and IFERROR's and IFNA's arguments are still intersected, as legacy Excel does without Ctrl+Shift+Enter; IF's results are not. The writer drops an `@` that legacy Excel would imply (also when an edit has shrunk its range to one cell) and saves that formula without `cm`; an `@` of a single value stays `_xlfn.SINGLE` in that legacy formula, as Excel writes it; any other `@` makes the formula a dynamic-array one. A legacy formula too large to analyse, or using functions whose legacy argument semantics are unknown (the array arguments of dynamic-array functions, LAMBDA), is read as it is with only a whole-formula `@` when its result may be several values, so it never spills, and is saved as it was read, without `cm`. Which names are built-in functions and which parameters take a single value comes from the function library, which the format crate may not depend on: the caller passes a `gridcraft_xlsx::FunctionInfo` (`read_xlsx_with`, `write_xlsx_with`; the engine supplies the library's answers), and `read_xlsx`/`write_xlsx`/`write_xlsx_as` use the crate's own table alone. See Microsoft's [Formula vs. Formula2 documentation](https://learn.microsoft.com/en-us/office/vba/excel/concepts/cells-and-ranges/range-formula-vs-formula2).

## Static cell pictures

Store immutable picture payloads in `Sheet::cell_pictures`, a sparse map keyed by `CellRef`,
shared through `Arc`. Ordinary cells keep their original size. Content replacement removes the
map entry; copy, fill, sort and structural edits explicitly transport it, and undo shares bytes.
Serialize the map as address/payload pairs so JSON does not require struct-valued object keys.
Keep the scalar `#VALUE!` fallback used by XLSX consumers that cannot interpret rich images.
This first implementation does not extend formula evaluation to rich values or implement
`IMAGE()`; references and text-only exports use the fallback.

Write picture value metadata and existing dynamic-array cell metadata into the same workbook
metadata part, with independent index tables. Resolve input parts through their relationships.
Support embedded PNG/JPEG files without fetching external resources. See
[cell pictures](cell-pictures.md) for the supported user workflow and current limits.

Picture metadata is optional during XLSX import: part-size limits, record limits and relationship
read errors produce warnings and retain scalar cell fallbacks. The generic package size limits
remain unchanged. Rebased on main before revision; ODS/XLSB import PRs are still unmerged, and
`Package::read_limited` uses the same implementation as the incoming XLSB PR #101 to avoid
duplicate helpers when that work lands.

The UI cache uses a 64 MiB texture budget with at most 4,096 sparse entries. Images used in the
current or preceding frame are protected from eviction. If the visible set exceeds the budget,
new images show the existing placeholder until capacity is available; header-based admission
avoids repeatedly decoding overflow images. More than 128 small visible pictures now keep stable
texture handles instead of cycling through the cache every frame.

## Ctrl+wheel zoom steps along its own ladder, not Excel's 15-point steps

A Ctrl+wheel notch moves the zoom to the next step on `grid::WHEEL_ZOOM_LADDER`: 10, 12, 15, 18,
21, 25, 30, 35, 42, 50, 60, 70, 85, 100, 120, 140, 170, 200, 240, 280, 340, 400 (four steps per
doubling, 17–25% apart). A step less than 5% away is skipped, except 100% and the 10% / 400%
limits, which are never skipped: 121% out goes to 100%, and 99% or 101% towards 100% goes to 100%.
The wheel's turning is counted in notches (egui eases each notch in over several frames, and
fine-grained wheels send parts of one); a notch steps once 60% of it has turned. With animations
on, the zoom then glides to the step over about a tenth of a second (as egui eases a scroll notch),
and a notch turned during a glide steps on from the step it's going to. With View › Animations off
it goes to the step at once. Whether the zoom glide should have a setting of its own is left to the
maintainers.

Before, each frame multiplied the whole-number zoom by egui's eased factor and rounded, so a notch
out never undid a notch in (100 → 122 → 101 → 123 → 102). Keeping the zoom unrounded fixed that
for a wheel with exact notches, but not for one that sends uneven parts of a notch.

Excel (observed: Microsoft 365, Windows) steps 15 points a notch: 100 → 115 → 130, and from 112%
to 115% or 100%. That's a large relative step at low zoom and a small one near 400%; equal
relative steps keep each notch feeling the same, and the doublings land on 25, 50, 100, 200 and
400%. The status bar's Zoom In / Zoom Out buttons and Ctrl+Alt+= / Ctrl+Alt+- keep their 10%
steps, so the wheel and the buttons now step differently. Whether they should share one ladder
(this one, Excel's, or another) is left to the maintainers.

## Equations are laid out by RaTeX, behind a guard

GridCraft lays equations out with RaTeX (`ratex-parser`, `ratex-layout`, `ratex-types`,
`ratex-font`, MIT), pinned exactly at 0.1.14. The gate that chose it, rather than an in-house
LaTeX subset:

- **Source scan.** The five crates hold about 31,700 lines. Outside tests and the bundled
  command-line tools there are 95 sites that can panic (`unwrap`, `expect`, `panic!`,
  `unreachable!`), 87 of them in the parser. Most take an argument the parser has already
  counted (`args.into_iter().next().unwrap()`) or compile a fixed regular expression. There is
  no `unsafe`, no clock (`Instant::now`, `SystemTime`), no threads, and no file or environment
  access. Indexing is not counted; the fuzz run covers it.
- **Fuzzing.** 70,000 random token strings and 50,000 mutations of valid equations: no panic,
  no input slower than 5 ms. Self-referencing and exponential macros stop at the parser's
  1,000-expansion limit, which counts expansions and not their size: a definition whose
  argument doubles on every call never reaches it. The wrapper therefore refuses macro
  definitions (`\def`, `\newcommand`, `\let` and the like) before RaTeX sees the source, and
  caps the padded size of matrices at 2,500 cells. Nesting deeper than 32 is refused ("Recursion limit exceeded"), and
  the deepest accepted input needs under 256 KB of stack in a release build, well inside the
  smallest main-thread stack we run on (1 MB on Windows). Absurd sizes (`\rule{1e308em}{1em}`)
  lay out with huge dimensions, so the wrapper caps them.
- **wasm.** The crates build for `wasm32-unknown-unknown`.
- **Regular expressions.** `ratex-parser` pulls in `fancy-regex` (with `bit-set` 0.8 and a
  second `bit-vec`) for one module, its port of mhchem: 62 anchored patterns in
  `src/mhchem/data/patterns_regex.json` and a dozen in `src/mhchem/patterns.rs` tokenise the
  argument of `\ce{…}` and `\pu{…}`, and need lookahead, which the linear-time `regex` crate
  does not have (`regex` and `regex-lite` serve the parser's other, fixed patterns). Every
  pattern is compiled with `fancy-regex`'s default backtrack limit of 1,000,000 steps per
  match; past it the match is reported as no match, so the macro fails instead of hanging.
  The limit is not reachable from outside the crate. `gate.rs` times 38 sources of exactly
  4,096 bytes shaped to stress the parser and those patterns (nesting at the depth cap, runs of
  backslashes and braces, `(a+)+b`, wide and tall environments, chemistry such as `\ce{+-+-…}`,
  `\ce{111…}` and `\pu{kJ//…}`): the slowest takes 0.8 s in a debug build, with a 10 s bound
  per source.
- **Syntax.** Fractions, roots, scripts, big operators and limits, `\left`/`\middle`/`\right`,
  matrices (`matrix`, `pmatrix`, `bmatrix`, `vmatrix`, `cases`, `aligned`, `array`), accents,
  braces, arrows, `\mathbb`/`\mathcal`/`\mathfrak`, `\text`, colours and mhchem all lay out.

Because a stray panic is still possible, RaTeX runs only inside `gridcraft-math`, under
`catch_unwind`, with input capped at 4 KB and depth 32. Its output is converted to plain data and
cached on the shape; painting (egui and PDF) reads only that cache, so nothing in a paint path
can reach RaTeX. On the web build (`wasm32-unknown-unknown`) a panic aborts instead of unwinding,
so there the caps and the fuzzed input space are the protection. `crates/math/tests/gate.rs` re-runs a smaller, deterministic version of the
gate on every test run, so a version bump has to pass it. RaTeX positions glyphs with KaTeX
font metrics; GridCraft never bundles the KaTeX fonts, so glyphs are drawn with system fonts
and a glyph no font has is drawn as a `[?]` box.

## 列の幅は文字数で持ち、画面の書体の数字の幅で px にする

Excel の列の幅は、ブックの標準のスタイルの書体の数字 0〜9 の最大の幅（MDW）を単位にした文字数で、
画面の px はその書体の MDW から求める（ECMA-376 Part 1 §18.3.1.13 の `col@width`：
px = Truncate(((256 × width + Truncate(128 / MDW)) / 256) × MDW)）。既定の列は 8 文字（`baseColWidth`）に
余白を足して 8px の倍数に切り上げた幅で、Calibri 11pt（MDW 7px）で 64px、日本語の Excel の游ゴシック 11pt
（MDW 8px）で 72px になる。

GridCraft は列の幅を Calibri の 7px で換算した px で持ち、そのまま画面に使っていた。セルを描く書体が
Calibri より広い（Calibri が無い環境で日本語の UI が Noto Sans JP で描くと数字は 9.3px）と、Excel では
収まる日付が #### になっていた（Excel コースの演習 excel-cell-input の 2026/11/9）。また、日本語の Excel が
書いた 8.625 文字は 7px の px では 60px になり、書き戻すと 8.5625 文字に変わっていた。

- 列の幅は、ファイルに書かれた文字数（`LineInfo::width`・`Sheet::default_col_stored`）も持ち、そのまま書き戻す。
  `LineInfo::size`（7px の px）はいままでどおり持ち、文字数はそれと同じ幅を表すときだけ使う。
- 画面の幅（`Sheet::col_width`・`col_left`・`col_index`）は、UI がセルを描く書体で測った MDW
  （`Sheet::set_digit_width`）で換算する。標準のスタイルの書体が無い環境では、代わりに描く書体の幅になる。
  GridCraft は端数のある送り幅で描くので、MDW は数字の送り幅の最大を切り上げた整数にする。四捨五入だと、
  9.34px の数字が 9px 扱いになり、既定の 8 文字の列に数字 8 個が収まらない。
- 列の境界のドラッグ・AutoFit・［列の幅］の px は画面の px なので、MDW で文字数にして持つ。［列の幅］
  ダイアログと CELL("width") の文字数は、画面の px を MDW で割った値（Excel と同じ）。
- UI の無いエンジン（CLI）は MDW を Excel の既定の書体の 7px とし、幅はいままでと同じ px になる。
- MDW は表示のための値で、ファイルにも Undo にも入らず、ブックを変更ありにしない。

日付が既定の幅に収まらないときに #### になるのは Excel の仕様なので、そのままにする。

## 表示形式と値の入力で、手で幅を決めていない列を広げる（#1077）

Excel は、手で幅を決めていない列に入った数値が、付いた表示形式のせいで収まらないとき、`####` にせず
収まる幅まで列を広げる。上流の #1077（f3a7c72b・f30c206a）が Excel 16.0（build 17932、Windows）で観察した
決まりを取り込み、値を入れたときにも同じ仕組みで広げる。広げる幅は AutoFit と同じ測り方（UI があれば
セルを描く書体、無ければ見積もり）で、上の「列の幅は文字数で持つ」と同じく画面の書体の数字の幅で文字数にする。

- 手で決めた幅：［列の幅］と境界のドラッグ。既定と同じ幅でも手で決めた幅で、広げず `####` のまま。
  AutoFit と、ここで広げた幅は自動の幅で、あとでまた広がる。`LineInfo::custom` がこの印で、xlsx では
  Excel と同じく `customWidth` だけが手で決めた幅、`bestFit` も付いた幅は自動の幅として読み書きする。
  `.xls` は COLINFO の fUserSet で読む（craft-xls が fBestFit を出さないので、AutoFit した幅も手で決めた幅になる）。
- 広げる：リボンの表示形式（小数点以下の表示桁数、桁区切り、通貨、パーセント、表示形式の一覧）と、
  ［セルの書式設定］の表示形式。
- 広げる：打ち込みの確定（Enter・Tab・矢印・数式バー、`cell.set`）、Ctrl+Enter（`range.fill`）、
  文字列を打ち込みとして読む `range.setValues` で、入ったのが日付・時刻のとき、または打ち込みで新しく
  表示形式が付いた数値（標準のセルに打った通貨・パーセント・桁区切り）のとき。
- 広げない：すでに表示形式の付いたセルに打った、日付でない数値（上流の観察：`Value` で入れた値は広げない）。
  標準の数値（丸め・指数で収める）、文字列（隣へはみ出す）、数式の結果、結合セル、縮小して全体を表示する
  セル、非表示の列。`range.setValues` に数値のまま渡した値（打ち込みではなく、形式も付かない）。
- 広げない：貼り付けとオートフィル。Excel は貼り付けで列の幅を変えない（元の列の幅を使うのは
  ［元の列幅を保持］を選んだときだけ）。オートフィルは元のセルの表示形式を写すだけで、打ち込みではない。
  この 2 つは今回 Excel で観察し直してはいない。観察して違えば、ここを直す。
- 狭めはしない。広げた幅は、その入力と同じ Undo の 1 手で戻る。

日付の打ち込みで広げるのは、学習者が演習（excel-cell-input の B3 に 2026/11/10）で打った値が `####` に
なって混乱しないためでもある。数字の幅の直しだけでは、日付は 8 文字の既定の列にちょうど収まるかどうかで、
2026/11/10 のように 1 桁増えると収まらない。
