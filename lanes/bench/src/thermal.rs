//! The package's temperature, from montauk's live snapshot.

use std::ffi::OsStr;

use prism_core::montauk::Words;
use prism_core::tools::MONTAUK;

/// The package's hottest reading in degrees C: None when montauk does not
/// answer or names none. A thread that finds PRISM exiting halts.
pub fn cpu_max_c() -> Option<f64> {
    let out = Words::snapshot(OsStr::new(MONTAUK)).json().answer(&[]).ok()?;
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    doc.get("thermal")?.get("cpu_max_c")?.as_f64()
}
