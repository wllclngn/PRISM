mod common;

use std::fs;
use std::io::Cursor;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, UNIX_EPOCH};

use common::{as_helper, logged, message, role, fixture};
use prism_core::log::{self, Level};

#[test]
fn helper() {
    let Some(role) = role() else { return };
    match role.as_str() {
        "child-mode" => {
            log::intro("prism child v0");
            log::info("an info line");
            log::warn("a warning");
            log::interrupted();
            log::report("a report body");
            log::finish();
        }
        "start" => {
            let dir = std::env::var("PRISM_TEST_DIR").unwrap();
            let path = log::start("prism-test", dir.as_ref(), Level::Info, None).unwrap();
            println!("PATH={}", path.display());
            log::intro("prism test v0");
            log::debug("a debug line");
            log::info("  indented\n  second line");
            log::section("fork-thread", "trace");
            log::error("an error");
            for (key, value) in log::child_env() {
                println!("ENV {key}={}", value.to_string_lossy());
            }
            log::finish();
        }
        "ask" => {
            let dir = std::env::var("PRISM_TEST_DIR").unwrap();
            let path = log::start("prism-test", dir.as_ref(), Level::Warn, None).unwrap();
            println!("PATH={}", path.display());
            let yes = log::ask("Install montauk now");
            println!("ANSWER={yes}");
        }
        "lend" => {
            let file = std::env::var("PRISM_TEST_FILE").unwrap();
            log::into(file.as_ref(), || log::info("said after it"));
        }
        "dated" => {
            let at = UNIX_EPOCH + Duration::from_secs(86_400);
            println!("DATED={} STAMP={}", log::date_zone(at), log::stamp_at(at));
        }
        other => panic!("unknown role {other}"),
    }
}

#[test]
fn every_level_puts_its_message_at_one_column() {
    let lines: Vec<String> = [Level::Debug, Level::Info, Level::Warn, Level::Error]
        .into_iter()
        .map(|level| log::render("08:51:58", level, "hello"))
        .collect();
    assert_eq!(lines[0], "[08:51:58] [DEBUG]  hello\n");
    assert_eq!(lines[1], "[08:51:58] [INFO]   hello\n");
    assert_eq!(lines[2], "[08:51:58] [WARN]   hello\n");
    assert_eq!(lines[3], "[08:51:58] [ERROR]  hello\n");
    for line in &lines {
        assert_eq!(line.find("hello"), Some(20), "{line:?}");
    }
}

#[test]
fn every_line_of_a_message_is_stamped_flat() {
    let text = log::render("10:00:00", Level::Info, "  first\n    second\n");
    assert_eq!(text, "[10:00:00] [INFO]   first\n[10:00:00] [INFO]   second\n");
}

#[test]
fn an_answer_is_a_yes_as_y_or_yes_alone() {
    let answers = [
        ("y\n", true),
        ("Y\n", true),
        ("yes\n", true),
        ("  YES  \n", true),
        ("n\n", false),
        ("yeah\n", false),
        ("\n", false),
        ("", false),
    ];
    for (typed, yes) in answers {
        assert_eq!(log::ask_on(&mut Cursor::new(typed), "Install montauk now"), yes, "{typed:?}");
    }
}

#[test]
fn a_question_shows_whatever_the_floor_and_the_log_keeps_its_answer() {
    let dir = fixture("log-ask");
    let typed = dir.join("typed");
    fs::write(&typed, "yes\n").unwrap();
    let run = |stdin: Stdio| as_helper("ask").env("PRISM_TEST_DIR", &dir).stdin(stdin).output().unwrap();
    let answered = run(fs::File::open(&typed).unwrap().into());
    let ended = run(Stdio::null());
    for (out, yes, kept) in [(&answered, true, "Install montauk now [Y/N]: yes"), (&ended, false, "Install montauk now [Y/N]: ")] {
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(stdout.contains("[INFO]   Install montauk now [Y/N]: "), "shown under a WARN floor: {stdout}");
        assert!(stdout.contains(&format!("ANSWER={yes}")), "{stdout}");
        let path = stdout.lines().find_map(|l| l.strip_prefix("PATH=")).expect("the log's path");
        let log = fs::read_to_string(path).unwrap();
        assert_eq!(log.lines().map(message).collect::<Vec<_>>(), [kept], "{log}");
    }
    let stdout = String::from_utf8_lossy(&ended.stdout);
    assert!(stdout.contains("[Y/N]: \nANSWER=false"), "the end of input ends the question's line: {stdout}");
}

#[test]
fn levels_parse_by_name() {
    for level in [Level::Debug, Level::Info, Level::Warn, Level::Error] {
        assert_eq!(Level::parse(level.name()), Some(level));
    }
    assert_eq!(Level::parse("info"), None);
    assert!(Level::Debug < Level::Info && Level::Warn < Level::Error);
}

#[test]
fn an_error_is_told_in_the_kernels_words_without_its_number() {
    let gone = fs::read("/nonexistent/prism").unwrap_err();
    assert_eq!(log::reason(&gone), "No such file or directory");
    assert_eq!(log::reason(&std::io::Error::other("its own words")), "its own words");
}

fn date(format: &str) -> String {
    let out = Command::new("date").arg(format).output().expect("date runs");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A stamp is local time and names no zone, so a date says how far the box
/// stood from UTC: Here a day past the epoch, on a box east of UTC by hours
/// and a half, on one west of it and on one at it.
#[test]
fn a_date_says_how_far_its_box_stands_from_utc() {
    for (zone, dated, stamp) in [
        ("EAST-5:30", "1970-01-02 05:30:00 +0530", "19700102-053000"),
        ("WEST8", "1970-01-01 16:00:00 -0800", "19700101-160000"),
        ("UTC0", "1970-01-02 00:00:00 +0000", "19700102-000000"),
    ] {
        let out = as_helper("dated").env("TZ", zone).output().expect("the helper runs");
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(said.lines().any(|line| line == format!("DATED={dated} STAMP={stamp}")), "{zone}: {said}");
    }
}

#[test]
fn the_clock_reads_the_box_local_time() {
    let before = date("+%Y%m%d-%H%M");
    let stamp = log::stamp();
    let after = date("+%Y%m%d-%H%M");
    assert_eq!(stamp.len(), 15, "{stamp}");
    assert!(stamp[..13] == before || stamp[..13] == after, "{stamp} against {before}/{after}");
    let clock = log::clock();
    let bytes = clock.as_bytes();
    assert_eq!(clock.len(), 8, "{clock}");
    assert!(bytes[2] == b':' && bytes[5] == b':', "{clock}");
    assert!(clock.chars().filter(|c| *c != ':').all(|c| c.is_ascii_digit()), "{clock}");
    let before = date("+%Y-%m-%d %H:%M");
    let dated = log::dated();
    let after = date("+%Y-%m-%d %H:%M");
    assert_eq!(dated.len(), 19, "{dated}");
    assert!(dated[..16] == before || dated[..16] == after, "{dated} against {before}/{after}");
    assert!(dated.as_bytes()[16] == b':' && dated[17..].bytes().all(|b| b.is_ascii_digit()), "{dated}");
}

#[test]
fn a_child_keeps_its_parents_floor_and_log() {
    let dir = fixture("log-child");
    let file = dir.join("parent.log");
    fs::write(&file, "").unwrap();
    let out = as_helper("child-mode")
        .env("PRISM_CHILD", "1")
        .env("PRISM_FLOOR", "WARN")
        .env("PRISM_LOG", &file)
        .output()
        .unwrap();
    assert!(out.status.success());
    let shown: Vec<String> = logged(&out.stdout).iter().map(|l| message(l).to_string()).collect();
    assert_eq!(shown, vec!["a warning"], "the terminal shows WARN and up, and no intro");
    let kept = fs::read_to_string(&file).unwrap();
    let kept: Vec<&str> = kept.lines().map(message).collect();
    assert_eq!(kept, vec!["an info line", "a warning", "interrupted: Cleaning up"]);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("a report body"), "a child prints no report");
}

/// The log a child is handed stands already, where its parent made it: A
/// name that holds none is left empty, what a link there leads to is not
/// written, and a folder others can write holds no log of PRISM's.
#[test]
fn a_log_the_environment_names_is_never_made_and_never_reached_through_a_link() {
    let dir = fixture("log-named");
    let child = |log: &Path| {
        let out = as_helper("child-mode").env("PRISM_CHILD", "1").env("PRISM_LOG", log).output().unwrap();
        assert!(out.status.success(), "{}", log.display());
        let shown: Vec<String> = logged(&out.stdout).iter().map(|l| message(l).to_string()).collect();
        assert_eq!(shown, vec!["an info line", "a warning"], "the terminal has its lines all the same");
    };
    let absent = dir.join("absent.log");
    child(&absent);
    assert!(!absent.exists(), "nothing is made at the name");

    let (kept, link) = (dir.join("kept"), dir.join("link.log"));
    fs::write(&kept, "as it was\n").unwrap();
    symlink(&kept, &link).unwrap();
    child(&link);
    assert_eq!(fs::read_to_string(&kept).unwrap(), "as it was\n", "what a link leads to is not written");

    let open = dir.join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let loose = open.join("loose");
    fs::create_dir(&loose).unwrap();
    fs::set_permissions(&loose, fs::Permissions::from_mode(0o777)).unwrap();
    let theirs = loose.join("run.log");
    fs::write(&theirs, "").unwrap();
    child(&theirs);
    assert_eq!(fs::read_to_string(&theirs).unwrap(), "", "a folder others can write holds no log of PRISM's");
}

#[test]
fn a_started_log_keeps_every_line_and_names_itself_last() {
    let dir = fixture("log-start");
    let out = as_helper("start").env("PRISM_TEST_DIR", &dir).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let stdout = String::from_utf8_lossy(&out.stdout);
    let path = stdout.lines().find_map(|l| l.strip_prefix("PATH=")).expect("the log's path");
    assert!(path.starts_with(dir.to_str().unwrap()) && path.ends_with(".log"), "{path}");
    let name = std::path::Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("prism-test-") && name.len() == "prism-test-".len() + 15 + 4, "{name}");

    let shown: Vec<String> = logged(&out.stdout).iter().map(|l| message(l).to_string()).collect();
    assert_eq!(
        shown,
        vec![
            "prism test v0".to_string(),
            "indented".into(),
            "second line".into(),
            "fork-thread: TRACE".into(),
            "an error".into(),
            format!("LOG: {path}"),
        ]
    );
    assert!(stdout.contains("second line\n\n["), "a section opens with a blank line");

    let kept = fs::read_to_string(path).unwrap();
    assert!(kept.contains("[DEBUG]  a debug line"), "DEBUG goes to the file below the floor");
    assert_eq!(kept.lines().filter(|l| l.is_empty()).count(), 1, "the section's blank is kept");

    let again = as_helper("start").env("PRISM_TEST_DIR", &dir).output().unwrap();
    let again = String::from_utf8_lossy(&again.stdout).into_owned();
    let second = again.lines().find_map(|l| l.strip_prefix("PATH=")).expect("the second log's path");
    assert_ne!(second, path, "a second run never shares the first one's log");
    assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);

    assert!(stdout.contains("ENV PRISM_CHILD=1"));
    assert!(stdout.contains("ENV PRISM_FLOOR=INFO"));
    assert!(stdout.contains(&format!("ENV PRISM_LOG={path}")));
}

/// A dead run's log is lent to what cleans up after it only while the
/// folder it stands in is still the user's own: One that others can write
/// to by now holds whatever they put at the log's name.
#[test]
fn a_log_is_lent_only_while_its_folder_is_the_users_own() {
    // A folder anyone may make names in, as /tmp is, and PRISM's in it.
    let open = fixture("log-lent").join("open");
    fs::create_dir(&open).unwrap();
    fs::set_permissions(&open, fs::Permissions::from_mode(0o1777)).unwrap();
    let runs = open.join("runs");
    fs::create_dir(&runs).unwrap();
    fs::set_permissions(&runs, fs::Permissions::from_mode(0o755)).unwrap();
    let file = runs.join("run.log");
    fs::write(&file, "").unwrap();
    let lend = || assert!(as_helper("lend").env("PRISM_TEST_FILE", &file).output().unwrap().status.success());
    let kept = || fs::read_to_string(&file).unwrap().lines().map(|line| message(line).to_string()).collect::<Vec<_>>();
    lend();
    assert_eq!(kept(), ["said after it"]);
    fs::set_permissions(&runs, fs::Permissions::from_mode(0o777)).unwrap();
    lend();
    assert_eq!(kept(), ["said after it"], "and nothing more once others can write there");
}

/// A stamp at UTC is the calendar's whatever zone the box keeps.
#[test]
fn a_run_is_stamped_at_utc_by_the_calendar() {
    for (secs, want) in [
        (0, "19700101-000000Z"),
        (946_684_799, "19991231-235959Z"),
        (951_868_800, "20000301-000000Z"),
        (1_709_210_096, "20240229-123456Z"),
        (1_800_000_000, "20270115-080000Z"),
        (4_102_444_800, "21000101-000000Z"),
        (4_107_542_400, "21000301-000000Z"),
    ] {
        assert_eq!(log::stamp_utc(UNIX_EPOCH + Duration::from_secs(secs)), want, "{secs}");
    }
    let (earlier, later) = (log::stamp_utc(UNIX_EPOCH + Duration::from_secs(1_799_999_999)), log::stamp_utc(UNIX_EPOCH + Duration::from_secs(1_800_000_000)));
    assert!(earlier < later, "a later run's name sorts after an earlier one's");
}

#[test]
fn names_are_listed_as_a_sentence_lists_them() {
    assert_eq!(log::listed::<&str>(&[]), "");
    assert_eq!(log::listed(&["a"]), "a");
    assert_eq!(log::listed(&["a", "b"]), "a and b");
    assert_eq!(log::listed(&["a".to_string(), "b".to_string(), "c".to_string()]), "a, b and c");
}
