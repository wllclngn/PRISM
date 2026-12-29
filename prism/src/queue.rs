//! prism queue: The line for the box as it stands. Who has the box comes
//! first, then every run that waits for it in the order they go, with what
//! puts one ahead of or behind another.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use prism_core::boxlock::{self, Holder};
use prism_core::line::{self, Place, Stands};
use prism_core::log;
use prism_suite::file::timed;

use crate::json::Json;
use crate::{Opts, box_holder, holder_json, intro, print_json, print_out};

/// How long since `at`: To the second below a minute, and to the minute past
/// one.
fn since(at: SystemTime) -> String {
    let secs = SystemTime::now().duration_since(at).unwrap_or_default().as_secs();
    timed(Duration::from_secs(if secs < 60 { secs } else { secs - secs % 60 }))
}

/// When `place` asked for the box.
fn asked(place: &Place) -> SystemTime {
    UNIX_EPOCH + Duration::from_nanos(place.asked)
}

fn named(place: &Place) -> String {
    place.called().unwrap_or_else(|| place.project.clone())
}

/// What `place` still waits on besides its turn, each once.
fn waits_on<'a>(line: &'a [Place], place: &'a Place) -> Vec<&'a str> {
    let open = |id| line.iter().find(|other| other.id == id);
    let mut names: Vec<&str> = place.after.iter().filter(|(name, id)| open(*id).is_some_and(|other| other.passed(name).is_none())).map(|(name, _)| name.as_str()).collect();
    names.dedup();
    names
}

/// Why `place` goes when it does, where that is not only when it asked.
fn goes(line: &[Place], place: &Place) -> String {
    let after = waits_on(line, place);
    let mut why = Vec::new();
    if !after.is_empty() {
        why.push(format!("after {}", after.join(" and ")));
    }
    if place.later {
        why.push("behind the rest".into());
    }
    if place.stands == Stands::Between {
        why.push("as it asks again".into());
    }
    why.join(", ")
}

pub fn run(o: &Opts) -> i32 {
    let (path, held) = match box_holder() {
        Ok(found) => found,
        Err(e) => return crate::setup_error(format!("the box lock: {e}")),
    };
    let line = line::read(&path);
    let standing: Vec<&Place> = line::order(&line).into_iter().map(|at| &line[at]).filter(|place| matches!(place.stands, Stands::Waits | Stands::Between)).collect();
    // A program that takes the lock and knows no line stands among them in no
    // order anyone keeps.
    let outside: Vec<Holder> = boxlock::waiters(&path).into_iter().filter(|pid| line.iter().all(|place| place.id.pid != *pid)).map(Holder::of).collect();
    if o.json {
        let place = |(n, place): (usize, &&Place)| {
            Json::obj([
                ("place", Json::Int(i64::try_from(n + 1).unwrap_or(i64::MAX))),
                ("project", Json::str(&place.project)),
                ("job", Json::opt_str(place.job.clone())),
                ("pid", Json::Int(i64::from(place.id.pid))),
                ("command", Json::str(Holder::of(place.id.pid).command())),
                ("asked", Json::Int(i64::try_from(place.asked / 1_000_000_000).unwrap_or(i64::MAX))),
                ("after", Json::Arr(waits_on(&line, place).into_iter().map(Json::str).collect())),
                ("later", Json::Bool(place.later)),
                ("between", Json::Bool(place.stands == Stands::Between)),
            ])
        };
        print_json(Json::obj([
            ("box", held.as_ref().map_or(Json::Null, |(by, loaded)| holder_json(&path, by, *loaded))),
            ("line", Json::Arr(standing.iter().enumerate().map(place).collect())),
            ("outside", Json::Arr(outside.iter().map(|by| Json::obj([("pid", Json::Int(i64::from(by.pid))), ("command", Json::str(by.command()))])).collect())),
        ]));
        return 0;
    }
    intro("queue", None);
    let mut rows: Vec<Vec<String>> = Vec::new();
    if let Some((by, loaded)) = &held {
        let place = line.iter().find(|place| place.id.pid == by.pid);
        let job = place.map_or_else(|| by.name.clone(), named);
        let has = by.since().or_else(|| by.started()).map(since).unwrap_or_default();
        let why = if *loaded { "until prism unload".into() } else { String::new() };
        rows.push(vec!["box".into(), job, has, why, by.command()]);
    }
    for (n, place) in standing.iter().enumerate() {
        rows.push(vec![(n + 1).to_string(), named(place), since(asked(place)), goes(&line, place), Holder::of(place.id.pid).command()]);
    }
    for by in &outside {
        rows.push(vec!["-".into(), by.name.clone(), by.started().map(since).unwrap_or_default(), "knows no line".into(), by.command()]);
    }
    if rows.is_empty() {
        log::info("the box is free, and no run waits for it");
        return 0;
    }
    print_out(&prism_vm::table(&["NEXT", "JOB", "FOR", "GOES", "COMMAND"], &rows, "").join("\n"));
    0
}
