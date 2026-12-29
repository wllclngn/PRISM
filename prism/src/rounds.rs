//! A pass in rounds read from its folder: At the pass's own end, once it is
//! stopped and whenever prism compare --rounds is asked for it.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use prism_bench as pb;
use prism_bench::rounds::{MANIFEST, Manifest};
use prism_capture as pc;
use prism_capture::compare::{Ask, Pairs};
use prism_core::log;
use prism_core::user::{self, User};

/// Write `bytes` as `dir`'s file `name`, `me`'s, over the one there.
fn keep(dir: &Path, name: &str, bytes: &[u8], me: &User) -> Result<PathBuf, String> {
    let path = dir.join(name);
    let _ = fs::remove_file(&path);
    user::new_file(&path, Some(me)).and_then(|mut f| f.write_all(bytes)).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path)
}

/// Write `m` in the pass's folder.
pub fn keep_manifest(dir: &Path, m: &Manifest, me: &User) -> Result<(), String> {
    keep(dir, MANIFEST, m.text().as_bytes(), me).map(|_| ())
}

/// The reads of a pass's rounds, kept in its folder `dir` beside its
/// manifest: The pooled comparison of the rounds' proms and no others by
/// scheduler, as prism compare writes it; the rows the paired table counts,
/// each round read against itself; and the text, which it returns. What a
/// prom keeps of its iteration's recordings is no reading of the bench, and
/// no round is read by it.
pub fn read(dir: &Path, m: &Manifest, montauk: &Path, me: &User) -> Result<String, String> {
    if m.rounds.is_empty() {
        return Err("no round wrote its prom".into());
    }
    let keep = |name: &str, bytes: &[u8]| keep(dir, name, bytes, me);
    let mut lines = vec![format!("PRISM ROUNDS {}", m.bench), format!("arms: {}", m.arms.join(", ")), format!("rounds: {}", m.rounds.len()), String::new()];
    for r in &m.rounds {
        let name = r.prom.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        lines.push(format!("  round {}: {}: {name}", r.round, r.order.join(" then ")));
    }
    let paths: Vec<PathBuf> = m.rounds.iter().map(|r| r.prom.clone()).collect();
    let ask = Ask { pairs: Some(Pairs::All), ..Ask::by("scheduler") };
    let rows: Vec<_> = crate::compare::readings(montauk.as_os_str(), &paths, None)?.into_iter().filter(|row| !m.kept.contains(&row.metric)).collect();
    let pooled = pc::compare::compared(&rows, &ask)?;
    for warning in &pooled.warnings {
        log::warn(format!("{}: {warning}", m.bench));
    }
    keep("pooled.json", format!("{}\n", crate::compare::document(&pooled).render()).as_bytes())?;
    lines.push(String::new());
    lines.push(format!("POOLED  (the pass's {} proms and no others)", paths.len()));
    lines.push(pc::compare::text(&pooled));
    let runs = pc::compare::by_run(&rows, &ask)?;
    let mut reads = Vec::new();
    for r in &m.rounds {
        let own = runs.iter().find(|(file, _)| Path::new(file) == r.prom);
        let (_, means) = own.ok_or_else(|| format!("round {}: montauk read no row of {}", r.round, r.prom.display()))?;
        reads.push(means.clone());
    }
    let paired = pc::paired(&reads, &m.arms, m.completeness.as_deref(), &m.captured);
    let rows = |rows: &[String]| rows.iter().map(|r| format!("{r}\n")).collect::<String>();
    let pairs = keep("pairs.txt", rows(&paired.pairs).as_bytes())?;
    let lone = keep("lone.txt", rows(&paired.lone).as_bytes())?;
    let withheld = keep("withheld.txt", rows(&paired.withheld).as_bytes())?;
    let above = pb::stats::count_by_first(&pairs, Some("3 > $2"))?;
    let below = pb::stats::count_by_first(&pairs, Some("3 < $2"))?;
    let level = pb::stats::count_by_first(&pairs, Some("3 == $2"))?;
    let lost = pb::stats::count_by_first(&lone, None)?;
    let withheld = pb::stats::count_by_first(&withheld, None)?;
    let count = |of: &BTreeMap<String, u64>, id: usize| of.get(&id.to_string()).copied().unwrap_or(0);
    let counted: Vec<pb::PairCount> = paired
        .keys
        .iter()
        .enumerate()
        .map(|(id, k)| pb::PairCount {
            metric: k.metric.clone(),
            cell: k.cell.clone(),
            a: k.a.clone(),
            b: k.b.clone(),
            above: count(&above, id),
            below: count(&below, id),
            level: count(&level, id),
            lost: count(&lost, id),
            withheld: count(&withheld, id),
        })
        .collect();
    let table = pb::paired_table(m.rounds.len(), &m.arms, &counted, pc::LIKE_COMPLETENESS);
    if !table.is_empty() {
        lines.push(String::new());
        lines.extend(table);
    }
    let text = format!("{}\n", lines.join("\n"));
    keep("report.txt", text.as_bytes())?;
    Ok(text)
}
