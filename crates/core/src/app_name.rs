//! 画面・エラー・ファイルの作成アプリの名前に出す、アプリの名前。
//!
//! 包む側が製品の名前を変えて出すために、プロセス全体で 1 つ持つ（BrowserOS の Office 演習では「シート」として見せ、
//! 上流の名前を学習者に見せない）。既定は上流の名前で、デスクトップ版と上流のテストはこれまでどおり。

use std::sync::OnceLock;

/// 上流の名前。[`set_app_name`] が呼ばれなければこれを使う
pub const UPSTREAM_APP_NAME: &str = "GridCraft";

static APP_NAME: OnceLock<&'static str> = OnceLock::new();

/// 画面・エラー・状態欄・ファイルの作成アプリの名前に出すアプリの名前。既定は上流の名前（[`UPSTREAM_APP_NAME`]）
pub fn app_name() -> &'static str {
    APP_NAME.get().copied().unwrap_or(UPSTREAM_APP_NAME)
}

/// 包む側（BrowserOS では Progate/packages の `packages/browser-sheet/native/src/main.rs`）が、起動の最初に 1 度だけ入れる。
/// 2 度目からは何もしない（画面の途中で名前が変わらないように）
pub fn set_app_name(name: &'static str) {
    let _ = APP_NAME.set(name);
}

/// `text` の `{app}` を [`app_name`] にする。訳の表は名前を `{app}` で持つ
pub fn with_app_name(text: &str) -> String {
    text.replace("{app}", app_name())
}
