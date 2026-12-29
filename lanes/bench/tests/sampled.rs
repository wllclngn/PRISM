mod common;

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use prism_bench::{Iteration, Mapped, Sample, Sampler, Source, VALUE, described, pool_mapped};

use common::fixture;

/// The files a sampling of `words` writes under `dir`, made empty, and
/// their paths.
fn files(dir: &Path, words: &[&str]) -> (Vec<File>, Vec<PathBuf>) {
    let paths: Vec<PathBuf> = words.iter().map(|word| dir.join(format!("{word}.txt"))).collect();
    (paths.iter().map(|path| File::create(path).unwrap()).collect(), paths)
}

/// Each line of a samples file as its four columns.
fn lines(path: &Path) -> Vec<Vec<String>> {
    fs::read_to_string(path).unwrap().lines().map(|line| line.split(' ').map(String::from).collect()).collect()
}

/// A source of two words: The first a per-CPU number on two CPUs, which
/// rises by one an asking, and the second one number of entry 3 that stays.
fn rising(asked: Arc<AtomicUsize>) -> Source {
    Box::new(move || {
        let n = asked.fetch_add(1, Ordering::SeqCst) as i128;
        Ok(vec![
            Sample { of: 0, key: 0, cpu: Some(0), value: 100 + n },
            Sample { of: 0, key: 0, cpu: Some(5), value: 200 + n },
            Sample { of: 1, key: 3, cpu: None, value: -7 },
        ])
    })
}

/// Wait until `asked` has counted `n` askings begun.
fn until(asked: &AtomicUsize, n: usize) {
    while asked.load(Ordering::SeqCst) < n {
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_sampling_asks_at_once_then_each_period_and_once_more_at_its_stop() {
    let dir = fixture("sampled-periods");
    let (made, paths) = files(&dir, &["knobs.slice_ns", "domain_of"]);
    let asked = Arc::new(AtomicUsize::new(0));
    let sampler = Sampler::start(rising(asked.clone()), made, Duration::from_millis(300)).unwrap();
    // Stopped as its third asking is seen, a whole period ahead of a fourth:
    // At 0, 300 and 600 ms, and once more at the stop.
    until(&asked, 3);
    let left = sampler.stop();
    assert_eq!((left.asked, left.failed.clone()), (4, None), "{left:?}");
    assert_eq!(asked.load(Ordering::SeqCst), 4);

    let knob = lines(&paths[0]);
    assert_eq!(knob.len(), 8, "two CPUs an asking: {knob:?}");
    assert_eq!(knob[0], ["0.000", "0", "0", "100"], "seconds, the entry, the CPU and the number");
    assert_eq!(knob[1], ["0.000", "0", "5", "200"]);
    assert_eq!(knob[7][1..], ["0", "5", "203"], "the last asking is the fourth");
    let at: Vec<f64> = knob.iter().step_by(2).map(|line| line[0].parse().unwrap()).collect();
    assert!((0.3..0.6).contains(&at[1]) && (0.6..0.9).contains(&at[2]), "a period apart from the start, and none early: {at:?}");
    assert!((at[2]..0.9).contains(&at[3]), "the last one at the stop, ahead of the next period: {at:?}");

    let table = lines(&paths[1]);
    assert_eq!(table.len(), 4);
    assert_eq!(table[0], ["0.000", "3", "-", "-7"], "a map that keeps no value a CPU names none");
    assert_eq!(VALUE, 4, "the number is the fourth column");
}

#[test]
fn a_sampling_stopped_at_once_holds_its_first_asking_and_its_last() {
    let dir = fixture("sampled-short");
    let (made, paths) = files(&dir, &["a", "b"]);
    let sampler = Sampler::start(rising(Arc::new(AtomicUsize::new(0))), made, Duration::from_secs(60)).unwrap();
    let left = sampler.stop();
    assert_eq!((left.asked, left.failed), (2, None), "it waits out no period to stop");
    assert_eq!(lines(&paths[1]).len(), 2);
}

#[test]
fn a_source_that_fails_ends_the_sampling_with_what_it_wrote_kept() {
    let dir = fixture("sampled-failed");
    let (made, paths) = files(&dir, &["a"]);
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let source: Source = Box::new(move || match counted.fetch_add(1, Ordering::SeqCst) {
        0 => Ok(vec![Sample { of: 0, key: 0, cpu: None, value: 1 }]),
        _ => Err("the map is gone".to_string()),
    });
    let sampler = Sampler::start(source, made, Duration::from_millis(20)).unwrap();
    thread::sleep(Duration::from_millis(150));
    let left = sampler.stop();
    assert_eq!((left.asked, left.failed.as_deref()), (1, Some("the map is gone")));
    assert_eq!(asked.load(Ordering::SeqCst), 2, "it is not asked again once it has failed");
    assert_eq!(lines(&paths[0]), [["0.000", "0", "-", "1"]]);

    // A number of a word the run does not name is the source's failure too.
    let (made, _) = files(&dir, &["b"]);
    let stray: Source = Box::new(|| Ok(vec![Sample { of: 4, key: 0, cpu: None, value: 1 }]));
    let left = Sampler::start(stray, made, Duration::from_secs(60)).unwrap().stop();
    assert_eq!((left.asked, left.failed.as_deref()), (0, Some("a number of word 5, and the run names 1")));
}

#[test]
fn a_source_slower_than_the_period_is_not_asked_to_make_the_periods_up() {
    let dir = fixture("sampled-slow");
    let (made, paths) = files(&dir, &["a"]);
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = asked.clone();
    let source: Source = Box::new(move || {
        counted.fetch_add(1, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(130));
        Ok(vec![Sample { of: 0, key: 0, cpu: None, value: 1 }])
    });
    let sampler = Sampler::start(source, made, Duration::from_millis(50)).unwrap();
    until(&asked, 3);
    let left = sampler.stop();
    assert_eq!((left.asked, left.failed), (4, None));
    // An asking runs through two periods and the next waits for the third
    // to begin: At 0, at 150 ms or later and at 300 ms or later, where one
    // that made the two up would ask again at 130 ms and at 260.
    let at: Vec<f64> = lines(&paths[0]).iter().map(|line| line[0].parse().unwrap()).collect();
    assert!(at[0] == 0.0 && at[1] >= 0.15 && at[2] >= 0.3, "{at:?}");
}

/// A samples file of `values` in its fourth column.
fn samples(dir: &Path, name: &str, values: &[&str]) -> PathBuf {
    let path = dir.join(name);
    let text: String = values.iter().enumerate().map(|(k, value)| format!("{k}.000 0 {} {value}\n", k % 2)).collect();
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn a_column_of_whole_numbers_is_described_as_the_numbers_they_are() {
    let dir = fixture("sampled-described");
    // The largest 64-bit number and one past a double's 53 bits read whole.
    let file = samples(&dir, "wide.txt", &["18446744073709551615", "9007199254740993", "5", "5"]);
    let said = described(std::slice::from_ref(&file), VALUE).unwrap().expect("four numbers");
    assert_eq!(said.n, 4);
    let whole = [&said.min, &said.q25, &said.q50, &said.q75, &said.max].map(ToString::to_string);
    assert_eq!(whole, ["5", "5", "9007199254740993", "18446744073709551615", "18446744073709551615"]);
    assert!(said.mean > 4.6e18 && said.stdev > 0.0, "{said:?}");

    let signed = samples(&dir, "signed.txt", &["-3", "4", "9"]);
    let said = described(std::slice::from_ref(&signed), VALUE).unwrap().expect("three numbers");
    assert_eq!((said.n, said.min.to_string(), said.q50.to_string(), said.max.to_string()), (3, "-3".into(), "4".into(), "9".into()));
    assert!((said.mean - 10.0 / 3.0).abs() < 1e-9, "{said:?}");

    // Two files are one column, as a pool over two iterations asks.
    let both = described(&[file, signed.clone()], VALUE).unwrap().expect("seven numbers");
    assert_eq!((both.n, both.min.to_string()), (7, "-3".into()));

    let none = samples(&dir, "none.txt", &[]);
    assert_eq!(described(&[none], VALUE), Ok(None), "a file of no line holds nothing to describe");
    assert_eq!(described(&[], VALUE), Ok(None));
    let text = samples(&dir, "text.txt", &["1.5"]);
    let refused = described(&[text], VALUE).unwrap_err();
    assert!(refused.contains("is no 64-bit integer"), "sublimation's own refusal: {refused}");
}

#[test]
fn the_fields_iterations_read_pool_as_one_column_in_the_order_first_named() {
    let dir = fixture("sampled-pooled");
    let read = |name: &str, values: &[&str], k: usize| {
        let file = samples(&dir, &format!("{name}-{k}.txt"), values);
        let said = described(std::slice::from_ref(&file), VALUE).unwrap();
        Mapped { of: name.to_string(), file: Some(file), said, unread: None }
    };
    let unread = |name: &str, why: &str| Mapped { of: name.to_string(), unread: Some(why.to_string()), ..Mapped::default() };
    let iterations = [
        Iteration { mapped: vec![read("knobs.slice_ns", &["1", "2"], 1), unread("knobs.nope", "knobs has no field 'nope'"), read("only_once", &["8"], 1)], ..Iteration::default() },
        Iteration { mapped: vec![read("knobs.slice_ns", &["3", "4", "5"], 2), unread("knobs.nope", "knobs has no field 'nope'")], ..Iteration::default() },
        // An iteration under an arm that came back with nothing to read.
        Iteration::default(),
    ];
    let pooled = pool_mapped(&iterations);
    let said = |m: &Mapped| m.said.as_ref().map(|d| (d.n, d.min.to_string(), d.max.to_string()));
    assert_eq!(pooled.iter().map(|m| m.of.as_str()).collect::<Vec<_>>(), ["knobs.slice_ns", "knobs.nope", "only_once"]);
    assert_eq!(said(&pooled[0]), Some((5, "1".into(), "5".into())), "both iterations' samples as one column");
    assert_eq!((said(&pooled[1]), pooled[1].unread.as_deref()), (None, Some("knobs has no field 'nope'")));
    assert_eq!((said(&pooled[2]), pooled[2].unread.clone()), (Some((1, "8".into(), "8".into())), None));
    assert!(pooled.iter().all(|m| m.file.is_none()), "a pool is of several files and names none");
    assert_eq!(pool_mapped(&[Iteration::default()]), []);
}
