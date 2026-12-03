//! Tests of the lasting problem-file list.

use crate::problems::{FILE_NAME, MAX_ENTRIES, ProblemList};
use std::path::{Path, PathBuf};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("nvp-problems-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    d
}

#[test]
fn the_list_is_saved_reloaded_and_entries_can_be_removed() {
    let dir = temp("roundtrip");
    let f = dir.join("a.svg");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&f, b"<svg/>").unwrap();
    let id = format!("import.svg:{}", crate::file_key(&f));
    let mut l = ProblemList::load(Some(&dir));
    assert!(l.items().is_empty());
    assert!(l.add(&id, &f));
    assert!(l.add("export.png:0123", Path::new("/x/out.png")));
    let again = ProblemList::load(Some(&dir));
    assert_eq!(again.items().len(), 2);
    assert_eq!(again.items()[0].feature(), "import.svg");
    assert_eq!(again.find_file("import.", &f).map(|p| &p.id), Some(&id));
    assert!(again.find_file("export.", &f).is_none());
    // The file changes: the entry no longer matches it.
    std::fs::write(&f, b"<svg>changed</svg>").unwrap();
    assert!(again.find_file("import.", &f).is_none());
    let mut l = again;
    assert!(l.remove(&id));
    assert!(!l.remove(&id));
    assert_eq!(ProblemList::load(Some(&dir)).items().len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_list_is_bounded_and_the_newest_entries_stay() {
    let dir = temp("bounded");
    let mut l = ProblemList::load(Some(&dir));
    for i in 0..(MAX_ENTRIES + 20) {
        assert!(l.add(
            &format!("import.png:{i:04}"),
            Path::new(&format!("/f/{i}.png"))
        ));
    }
    assert_eq!(l.items().len(), MAX_ENTRIES);
    assert_eq!(l.items()[0].id, "import.png:0020");
    assert_eq!(ProblemList::load(Some(&dir)).items().len(), MAX_ENTRIES);
    // A hand-made file with too many lines is cut on load as well.
    let text: String = (0..200)
        .map(|i| format!("import.png:{i}\t0\t/p/{i}\n"))
        .collect();
    std::fs::write(dir.join(FILE_NAME), text).unwrap();
    assert_eq!(ProblemList::load(Some(&dir)).items().len(), MAX_ENTRIES);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_repeat_crash_moves_the_entry_up_and_shows_it_again() {
    let mut l = ProblemList::load(None);
    l.add("import.svg:a", Path::new("/a.svg"));
    l.add("import.svg:b", Path::new("/b.svg"));
    l.acknowledge("import.svg:a");
    assert_eq!(l.unseen(&["import."]).len(), 1);
    l.add("import.svg:a", Path::new("/a.svg"));
    assert_eq!(l.items().len(), 2);
    assert_eq!(l.items()[1].id, "import.svg:a");
    assert_eq!(l.unseen(&["import."]).len(), 2);
    assert!(l.unseen(&["thumb."]).is_empty());
}

#[test]
fn hostile_paths_and_files_are_refused_or_skipped() {
    let mut l = ProblemList::load(None);
    assert!(!l.add("import.svg:a", Path::new("/a\nb.svg")));
    assert!(!l.add("import.svg:a", Path::new("/a\tb.svg")));
    assert!(!l.add("", Path::new("/a.svg")));
    let dir = temp("hostile");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join(FILE_NAME),
        b"garbage\n\x00\xff\t9\t/p\nimport.svg:ok\t1\t/ok.svg\n\t0\t/x\n",
    )
    .unwrap();
    let l = ProblemList::load(Some(&dir));
    assert_eq!(l.items().len(), 1);
    assert!(l.items()[0].acknowledged);
    let _ = std::fs::remove_dir_all(&dir);
}
