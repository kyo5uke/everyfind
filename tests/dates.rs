//! `dm:` and `dc:`: dates read by the size pass, kept live by the journal, and asked about in
//! a query. What a date *means* is unit-tested beside its parser, in `index::date`.

mod common;

use common::DRIVE;
use everyfind::index::date::{Civil, Clock};
use everyfind::index::query::parse_at;
use everyfind::index::{build_from_volume, Index};
use everyfind::snapshot;
use everyfind::volume::{reason, FakeEvent, FakeRecord, FakeVolume};
use everyfind::watch::{Synced, Watched};

/// Midnight UTC, as the index stores it.
fn on(year: i64, month: u32, day: u32) -> u32 {
    Civil::day(year, month, day).as_utc() as u32
}

/// Names matching `q`, in a UTC that stands at noon on 2024-06-15.
fn find(index: &Index, q: &str) -> Vec<String> {
    let clock = Clock {
        now: i64::from(on(2024, 6, 15)) + 12 * 3_600,
        to_local: |s| Some(Civil::from_utc(s)),
        to_utc: |c| Some(c.as_utc()),
    };
    let mut names: Vec<String> = index
        .search_query(&parse_at(q, &clock), true, false)
        .into_iter()
        .filter(|&id| id != index.root())
        .map(|id| index.name(id).to_owned())
        .collect();
    names.sort();
    names
}

fn tree() -> Vec<FakeRecord> {
    vec![
        FakeRecord::dir(5, 5, ""),
        FakeRecord::dir(10, 5, "photos").times(on(2024, 6, 15), on(2019, 1, 1)),
        FakeRecord::file(20, 10, "old.jpg").times(on(2019, 7, 20), on(2024, 6, 15)),
        FakeRecord::file(21, 10, "new.jpg").times(on(2024, 6, 15) + 60, on(2024, 6, 15)),
        // The last second of one year and the first of the next.
        FakeRecord::file(22, 10, "eve.txt").times(on(2024, 1, 1) - 1, on(2023, 12, 31)),
        FakeRecord::file(23, 10, "day.txt").times(on(2024, 1, 1), on(2024, 1, 1)),
        // A record the pass could not read the dates of.
        FakeRecord::file(24, 10, "unread.jpg"),
    ]
}

#[test]
fn modified_and_created_are_two_different_dates() {
    let idx = build_from_volume(&mut FakeVolume::new(tree()), DRIVE).unwrap();

    assert_eq!(find(&idx, "dm:2024"), ["day.txt", "new.jpg", "photos"]);
    assert_eq!(find(&idx, "dm:2023"), ["eve.txt"]);
    assert_eq!(find(&idx, "dm:<2024"), ["eve.txt", "old.jpg"]);
    assert_eq!(find(&idx, "dm:today"), ["new.jpg", "photos"]);
    assert_eq!(find(&idx, "dm:last12hours"), ["new.jpg", "photos"]);
    assert_eq!(find(&idx, "dm:2019-01..2023-12"), ["eve.txt", "old.jpg"]);

    assert_eq!(find(&idx, "dc:2019"), ["photos"]);
    assert_eq!(find(&idx, "dc:2024-06"), ["new.jpg", "old.jpg"]);
    // Both, with their long names, and beside an ordinary term.
    assert_eq!(
        find(&idx, "jpg datemodified:<2020 datecreated:>=2024-06-15"),
        ["old.jpg"]
    );
    assert_eq!(find(&idx, "file: dm:2024 !ext:txt"), ["new.jpg"]);
    assert_eq!(find(&idx, "folder: dm:2024"), ["photos"]);
}

/// A date nobody has read is stored as zero. It must not pass for 1970.
#[test]
fn an_unread_date_is_not_an_old_one() {
    let idx = build_from_volume(&mut FakeVolume::new(tree()), DRIVE).unwrap();
    for q in ["dm:<2100", "dm:>1970", "dm:<=1970", "dc:<2100"] {
        let hits = find(&idx, q);
        assert!(!hits.contains(&"unread.jpg".to_owned()), "{q}: {hits:?}");
    }
    assert!(find(&idx, "!dm:<2100").contains(&"unread.jpg".to_owned()));
}

/// Mid-keystroke and malformed dates fall back to a literal word, as `size:` does.
#[test]
fn what_is_not_a_date_is_a_word() {
    let mut records = tree();
    records.push(FakeRecord::file(30, 5, "dm:20 notes.txt").times(1, 1));
    let idx = build_from_volume(&mut FakeVolume::new(records), DRIVE).unwrap();
    assert_eq!(find(&idx, "dm:20"), ["dm:20 notes.txt"]);
    assert!(
        find(&idx, "da:2024").is_empty(),
        "not a date this index has"
    );
}

#[test]
fn a_snapshot_keeps_the_dates() {
    let idx = build_from_volume(&mut FakeVolume::new(tree()), DRIVE).unwrap();
    let path = std::env::temp_dir().join(format!("ef-dates-{}.bin", std::process::id()));
    snapshot::save(&path, &idx, 1, 0).unwrap();
    let loaded = snapshot::load(&path).unwrap().index;
    let _ = std::fs::remove_file(&path);
    assert_eq!(find(&loaded, "dm:2024"), find(&idx, "dm:2024"));
    assert_eq!(find(&loaded, "dc:2019"), ["photos"]);
}

/// One poll over `events`, with the dates the files have by the time they are stat'ed.
fn poll(events: Vec<FakeEvent>, live: &[(u64, (u32, u32))]) -> (Watched, Vec<u64>) {
    let mut vol = FakeVolume::new(tree())
        .with_events(events)
        .with_live_times(live.iter().copied());
    vol.set_journal(1, 0, 0);
    let mut w = Watched::enumerate(&mut vol, DRIVE).unwrap();
    let Synced::Applied(a) = w.sync(&mut vol).unwrap() else {
        panic!("the journal did not apply");
    };
    w.refresh_sizes(&vol, &a.resized);
    (w, a.resized.iter().map(|(frn, _)| *frn).collect())
}

/// The journal says that something changed and never what the date became, so each of these has
/// to lead to a stat. Setting a date on its own is one of them: it is what an unzip does to
/// every file it writes, and it touches no data.
#[test]
fn a_change_is_dated_by_the_poll_that_sees_it() {
    let later = on(2024, 6, 20);
    let set = FakeEvent {
        reason: reason::BASIC_INFO_CHANGE,
        ..FakeEvent::create(100, 20, 10, "old.jpg")
    };
    let (w, _) = poll(vec![set.close()], &[(20, (on(2001, 1, 1), on(2000, 1, 1)))]);
    assert_eq!(find(&w.index, "dm:2001"), ["old.jpg"]);
    assert_eq!(find(&w.index, "dc:2000"), ["old.jpg"]);

    // A new file, a new directory, and the directory both went into.
    let (w, _) = poll(
        vec![
            FakeEvent::create(100, 40, 10, "made.txt").close(),
            FakeEvent::create(101, 41, 10, "sub").dir().close(),
        ],
        &[
            (40, (later, later)),
            (41, (later, later)),
            (10, (later, on(2019, 1, 1))),
        ],
    );
    assert_eq!(
        find(&w.index, "dm:2024-06-20"),
        ["made.txt", "photos", "sub"]
    );
    assert_eq!(find(&w.index, "dc:2019"), ["photos"]);
    assert!(
        w.index
            .du(w.index.resolve_path("C:\\").unwrap(), 1, 10)
            .total_clusters
            == 0,
        "dates alone must not pass for sizes"
    );
}

/// Deleting a file and renaming one write to the directory and to nothing else: it gets a new
/// date, and the renamed file keeps the ones it had without being asked again.
#[test]
fn a_directory_is_dated_by_what_happens_in_it() {
    let live = [(10, (on(2024, 6, 20), on(2019, 1, 1)))];
    for events in [
        vec![FakeEvent::delete(100, 20, 10, "old.jpg").close()],
        vec![
            FakeEvent::rename_old(100, 20, 10, "old.jpg"),
            FakeEvent::rename_new(101, 20, 10, "older.jpg").close(),
        ],
    ] {
        let (w, stated) = poll(events, &live);
        assert_eq!(stated, [10], "the directory, once, and nothing else");
        assert_eq!(find(&w.index, "dm:2024-06-20"), ["photos"]);
    }
    let (w, _) = poll(
        vec![FakeEvent::rename_new(100, 20, 10, "older.jpg").close()],
        &live,
    );
    assert_eq!(find(&w.index, "dm:2019"), ["older.jpg"]);
}
