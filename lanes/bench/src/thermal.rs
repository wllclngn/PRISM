//! The package's temperature, from montauk's live snapshot.

use prism_core::child::Spawn;

/// montauk, as PATH finds it.
pub const MONTAUK: &str = "montauk";

/// The package's hottest reading in degrees C: None when montauk does not
/// answer or names none. A thread that finds PRISM exiting halts.
pub fn cpu_max_c() -> Option<f64> {
    let out = Spawn::new([MONTAUK, "--json"]).answer().ok()?;
    if out.ended.code != Some(0) {
        return None;
    }
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    doc.get("thermal")?.get("cpu_max_c")?.as_f64()
}
