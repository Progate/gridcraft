//! What-If Analysis ▸ Data Table: a range whose body Excel fills by substituting each row or
//! column header into an input cell and recalculating (`{=TABLE(row input, column input)}`).

use gridcraft_core::{CellRef, RangeRef};
use serde::{Deserialize, Serialize};

/// A data table on a sheet. `range` is the whole selection given to the Data Table dialog: the
/// top row and left column hold the substituted values and the formulas, the rest is the body
/// that the table fills. The input cells are on the same sheet (Excel refuses others).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatIfTable {
    pub range: RangeRef,
    /// Row input cell: the values across the top row go here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub row_input: Option<CellRef>,
    /// Column input cell: the values down the left column go here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col_input: Option<CellRef>,
}

impl WhatIfTable {
    /// The cells the table fills: `range` without its top row and left column.
    pub fn body(&self) -> RangeRef {
        RangeRef::new(CellRef::new(self.range.start.row + 1, self.range.start.col + 1), self.range.end)
    }

    /// What the formula bar shows for a body cell, as Excel does: `{=TABLE(B4,)}`, `{=TABLE(,B4)}`
    /// or `{=TABLE(B3,B4)}`.
    pub fn bar_text(&self) -> String {
        let a1 = |c: Option<CellRef>| c.map(|c| c.a1()).unwrap_or_default();
        format!("{{=TABLE({},{})}}", a1(self.row_input), a1(self.col_input))
    }
}
