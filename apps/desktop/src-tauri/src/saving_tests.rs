use std::{
    cell::Cell,
    collections::BTreeMap,
    sync::{Arc, mpsc},
};

use tempfile::TempDir;

use super::*;

/// The application data, and the directory of the user next to it.
struct Fixture {
    dir: TempDir,
    saves: Arc<Saves>,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("user/target")).unwrap();
        let saves = Arc::new(Saves::new(&dir.path().join("data")));
        Self { dir, saves }
    }

    fn target(&self) -> PathBuf {
        fs::canonicalize(self.dir.path())
            .unwrap()
            .join("user")
            .join("target")
    }

    fn begin(&self, names: &[&str]) -> i64 {
        self.saves.begin(1, wanted(names), self.target()).unwrap()
    }

    fn save(&self, names: &[&str]) -> SaveResult {
        let id = self.begin(names);
        self.saves.write(id, &attached(names), || ());
        self.saves.end(id)
    }

    /// Everything that the user has now. Nothing may be outside of the target.
    fn found(&self) -> BTreeMap<String, String> {
        let user = self.target().parent().unwrap().to_owned();
        assert_eq!(fs::read_dir(&user).unwrap().count(), 1);
        let notes = fs::read_dir(self.dir.path().join("data/saving"));
        assert_eq!(notes.map_or(0, Iterator::count), 0);
        contents(&self.target())
    }
}

fn contents(directory: &Path) -> BTreeMap<String, String> {
    let entries = fs::read_dir(directory).unwrap().map(|it| it.unwrap());
    let read = |path| fs::read_to_string(path).unwrap_or_default();
    entries
        .map(|it| (it.file_name().into_string().unwrap(), read(it.path())))
        .collect()
}

fn wanted(names: &[&str]) -> Vec<Wanted> {
    let file = |(id, name): (i64, &&str)| Wanted {
        id,
        name: Some((*name).to_owned()),
    };
    (0..).zip(names).map(file).collect()
}

/// Each contains its number.
fn attached(names: &[&str]) -> Vec<Attached> {
    let file = |(number, name): (usize, &&str)| Attached::test(name, number.to_string().as_bytes());
    names.iter().enumerate().map(file).collect()
}

fn pairs(expected: &[(&str, &str)]) -> BTreeMap<String, String> {
    let owned = |&(name, text): &(&str, &str)| (name.to_owned(), text.to_owned());
    expected.iter().map(owned).collect()
}

const fn result(saved: usize, failed: usize) -> SaveResult {
    SaveResult { saved, failed }
}

#[test]
fn all_files_are_saved_and_marked() {
    let fixture = Fixture::new();
    assert_eq!(fixture.save(&["a.txt", "报告.pdf"]), result(2, 0));
    assert_eq!(fixture.found(), pairs(&[("a.txt", "0"), ("报告.pdf", "1")]));
    if cfg!(windows) {
        for name in ["a.txt", "报告.pdf"] {
            let path = fixture.target().join(name);
            let mark = fs::read_to_string(format!("{}:Zone.Identifier", path.display()));
            assert!(mark.unwrap().contains("ZoneId=3"));
        }
    }
    // Nothing is left to show.
    assert_eq!(fixture.saves.view(), []);
}

#[test]
fn names_that_are_equal_somewhere_get_numbers() {
    let fixture = Fixture::new();
    fs::write(fixture.target().join("A.TXT"), "old").unwrap();
    fs::create_dir(fixture.target().join("dir.txt")).unwrap();
    let names = [
        "a.txt",
        "a.txt",
        "a (2).txt",
        "caf\u{e9}.txt",
        "cafe\u{301}.txt",
        "CAF\u{c9}.txt",
        "dir.txt",
        "a.tar.gz",
        "a.tar.gz",
    ];
    assert_eq!(fixture.save(&names), result(9, 0));
    let expected = [
        ("A.TXT", "old"),
        ("a (2).txt", "0"),
        ("a (3).txt", "1"),
        ("a (2) (2).txt", "2"),
        ("caf\u{e9}.txt", "3"),
        ("cafe\u{301} (2).txt", "4"),
        ("CAF\u{c9} (3).txt", "5"),
        ("dir.txt", ""),
        ("dir (2).txt", "6"),
        ("a.tar.gz", "7"),
        ("a (2).tar.gz", "8"),
    ];
    assert_eq!(fixture.found(), pairs(&expected));
}

#[test]
fn saving_twice_replaces_nothing() {
    let fixture = Fixture::new();
    fixture.save(&["a.txt"]);
    fixture.save(&["b.txt", "a.txt"]);
    let expected = [("a.txt", "0"), ("b.txt", "0"), ("a (2).txt", "1")];
    assert_eq!(fixture.found(), pairs(&expected));
}

#[test]
fn hostile_names_stay_in_the_directory() {
    let fixture = Fixture::new();
    let outside = fixture.dir.path().join("evil.txt");
    let absolute = outside.to_str().unwrap();
    let names = [
        "../up.txt",
        r"..\up.txt",
        absolute,
        "con.txt",
        "..",
        "",
        "x.txt:stream",
        "dot.exe. . ",
        "fdp\u{202e}.exe",
    ];
    assert_eq!(fixture.save(&names), result(9, 0));
    assert!(!outside.exists());
    let expected = [
        ("up.txt", "0"),
        ("up (2).txt", "1"),
        ("evil.txt", "2"),
        ("_con.txt", "3"),
        ("attachment", "4"),
        ("attachment (2)", "5"),
        ("x.txt_stream", "6"),
        ("dot.exe", "7"),
        ("fdp.exe", "8"),
    ];
    assert_eq!(fixture.found(), pairs(&expected));
}

#[test]
fn long_names_keep_their_extension_in_a_long_path() {
    let fixture = Fixture::new();
    let mut deep = fixture.target();
    for _ in 0..3 {
        deep.push("d".repeat(100));
    }
    fs::create_dir_all(&deep).unwrap();
    let long = format!("{}.docx", "长".repeat(500));
    let names = [&*long, &*long, &*long];
    let id = fixture
        .saves
        .begin(1, wanted(&names), deep.clone())
        .unwrap();
    fixture.saves.write(id, &attached(&names), || ());
    assert_eq!(fixture.saves.end(id), result(3, 0));
    let found = contents(&deep);
    assert_eq!(found.len(), 3);
    assert!(found.keys().all(|name| name.ends_with(".docx")));
}

#[test]
fn a_file_of_another_program_is_not_replaced_at_the_last_moment() {
    let fixture = Fixture::new();
    let mut folder = Folder::new(fixture.target(), temporary_name("x"));
    // It comes after the directory was read, while ours is written.
    let race = |file: &mut File| {
        fs::write(fixture.target().join("a.txt"), "theirs")?;
        file.write_all(b"ours")
    };
    folder.put("a.txt", race).unwrap();
    let expected = [("a.txt", "theirs"), ("a (2).txt", "ours")];
    assert_eq!(contents(&fixture.target()), pairs(&expected));
}

#[test]
fn many_at_the_same_time_lose_nothing() {
    let fixture = Fixture::new();
    let names = ["a.txt"; 20];
    thread::scope(|scope| {
        for message_id in 0..4 {
            let (saves, target) = (&fixture.saves, fixture.target());
            scope.spawn(move || {
                let id = saves.begin(message_id, wanted(&names), target).unwrap();
                saves.write(id, &attached(&names), || ());
                assert_eq!(saves.end(id), result(20, 0));
            });
        }
    });
    let found = fixture.found();
    assert_eq!(found.len(), 80);
    for number in 0..20 {
        let same = found.values().filter(|text| **text == number.to_string());
        assert_eq!(same.count(), 4);
    }
}

#[test]
fn what_fails_leaves_nothing_and_can_be_tried_again() {
    let fixture = Fixture::new();
    let names = ["a.txt", "big.bin", "c.txt"];
    let id = fixture.begin(&names);
    let full = |file: &mut File, data: &[u8]| {
        file.write_all(data)?;
        match data {
            b"1" => Err(ErrorKind::StorageFull.into()),
            _ => Ok(()),
        }
    };
    let steps = Cell::new(0);
    let tell = || steps.set(steps.get() + 1);
    fixture.saves.write_with(id, &attached(&names), tell, full);
    assert_eq!(steps.get(), 3);
    assert_eq!(fixture.saves.failures(), 0);
    assert_eq!(fixture.saves.end(id), result(2, 1));
    assert_eq!(fixture.saves.failures(), 1);
    assert_eq!(fixture.found(), pairs(&[("a.txt", "0"), ("c.txt", "2")]));
    let failed = vec![UnsavedFile {
        name: Some("big.bin".to_owned()),
        code: "disk_full".to_owned(),
    }];
    let view = |is_running, done, total| SaveView {
        id,
        message_id: 1,
        is_running,
        done,
        total,
        failed: failed.clone(),
    };
    assert_eq!(fixture.saves.view(), [view(false, 3, 3)]);

    // Only that one, and the first click counts.
    assert!(fixture.saves.begin_again(id, None));
    assert!(!fixture.saves.begin_again(id, None));
    assert_eq!(fixture.saves.view(), [view(true, 0, 1)]);
    let ids = fixture.saves.with_job(id, |job| job.files[0].id);
    assert_eq!(ids, Some(1));
    let again = [Attached::test("big.bin", b"1")];
    fixture.saves.write(id, &again, || ());
    assert_eq!(fixture.saves.end(id), result(1, 0));
    assert_eq!(fixture.saves.view(), []);
    assert_eq!(fixture.found().len(), 3);
}

/// The error of the system itself. Only Windows wants to have the space at once.
#[cfg(windows)]
#[test]
fn a_full_disk_is_recognized() {
    let fixture = Fixture::new();
    let id = fixture.begin(&["a.txt", "b.txt"]);
    let fill = |file: &mut File, data: &[u8]| match data {
        b"0" => file.set_len(1 << 43),
        _ => file.write_all(data),
    };
    fixture
        .saves
        .write_with(id, &attached(&["a.txt", "b.txt"]), || (), fill);
    assert_eq!(fixture.saves.end(id), result(1, 1));
    assert_eq!(fixture.saves.view()[0].failed[0].code, "disk_full");
    assert_eq!(fixture.found(), pairs(&[("b.txt", "1")]));
}

#[test]
fn a_directory_that_is_gone_is_said_once_for_all() {
    let fixture = Fixture::new();
    let names = ["a.txt", "b.txt", "c.txt"];
    let id = fixture.begin(&names);
    let target = fixture.target();
    let tell = || fs::remove_dir_all(&target).unwrap();
    fixture.saves.write(id, &attached(&names), tell);
    assert_eq!(fixture.saves.end(id), result(1, 2));
    let [view] = &fixture.saves.view()[..] else {
        panic!("one is expected");
    };
    let failed = view.failed.iter().map(|it| (it.name.as_deref(), &*it.code));
    let expected = ["b.txt", "c.txt"].map(|name| (Some(name), "directory_missing"));
    assert!(failed.eq(expected));

    // Somewhere else, there is a place for them.
    let other = target.with_file_name("other");
    fs::create_dir(&other).unwrap();
    assert!(fixture.saves.begin_again(id, Some(other.clone())));
    fixture.saves.write(id, &attached(&names)[1..], || ());
    assert_eq!(fixture.saves.end(id), result(2, 0));
    assert_eq!(contents(&other), pairs(&[("b.txt", "1"), ("c.txt", "2")]));
}

#[test]
fn links_are_not_followed() {
    let fixture = Fixture::new();
    let elsewhere = fixture.dir.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("a.txt"), "old").unwrap();
    let elsewhere = fs::canonicalize(elsewhere).unwrap();
    let at = |name| fixture.target().join(name);
    // To a file, to a directory, and to nothing. Windows only lets administrators and developers make
    // links to files.
    if !link(&elsewhere.join("a.txt"), &at("a.txt")) {
        fs::write(at("a.txt"), "").unwrap();
    }
    redirect(&elsewhere, &at("b.txt"));
    redirect(&elsewhere.join("c.txt"), &at("c.txt"));
    assert_eq!(fixture.save(&["a.txt", "b.txt", "c.txt"]), result(3, 0));
    assert_eq!(contents(&elsewhere), pairs(&[("a.txt", "old")]));
    for (name, text) in [("a (2).txt", "0"), ("b (2).txt", "1"), ("c (2).txt", "2")] {
        assert_eq!(fs::read_to_string(at(name)).unwrap(), text);
    }
}

#[cfg(windows)]
fn link(to: &Path, at: &Path) -> bool {
    use std::os::windows::fs::{symlink_dir, symlink_file};
    if to.is_dir() {
        symlink_dir(to, at).is_ok()
    } else {
        symlink_file(to, at).is_ok()
    }
}

#[cfg(unix)]
fn link(to: &Path, at: &Path) -> bool {
    std::os::unix::fs::symlink(to, at).is_ok()
}

/// A junction, which anybody can make, or else a link.
fn redirect(to: &Path, at: &Path) {
    if cfg!(windows) {
        // It does not know the long form of paths.
        let plain = |path: &Path| path.to_str().unwrap().replace(r"\\?\", "");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J", &plain(at), &plain(to)])
            .stdout(std::process::Stdio::null())
            .status();
        assert!(status.unwrap().success());
    } else {
        assert!(link(to, at));
    }
}

#[test]
fn a_directory_that_becomes_a_link_is_not_used() {
    let fixture = Fixture::new();
    let target = fixture.target();
    let elsewhere = fs::canonicalize(fixture.dir.path())
        .unwrap()
        .join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    let id = fixture.begin(&["a.txt", "b.txt"]);
    let tell = || {
        fs::remove_dir_all(&target).unwrap();
        redirect(&elsewhere, &target);
    };
    fixture
        .saves
        .write(id, &attached(&["a.txt", "b.txt"]), tell);
    assert_eq!(fixture.saves.end(id), result(1, 1));
    assert_eq!(contents(&elsewhere), BTreeMap::new());
}

#[cfg(unix)]
#[test]
fn a_directory_that_cannot_be_written_is_named_as_the_reason() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new();
    let allow = |mode| {
        let permissions = fs::Permissions::from_mode(mode);
        fs::set_permissions(fixture.target(), permissions).unwrap();
    };
    allow(0o555);
    if File::create(fixture.target().join("x")).is_ok() {
        // For the administrator, everything can be written.
        return;
    }
    assert_eq!(fixture.save(&["a.txt", "b.txt"]), result(0, 2));
    allow(0o755);
    assert_eq!(
        fixture.saves.view()[0].failed[1].code,
        "directory_protected"
    );
    assert_eq!(fixture.found(), BTreeMap::new());
}

#[test]
fn the_end_of_the_application_leaves_no_part_of_a_file() {
    let fixture = Fixture::new();
    let names = ["a.txt", "big.bin", "c.txt"];
    let id = fixture.begin(&names);
    let (reached, is_reached) = mpsc::channel();
    thread::scope(|scope| {
        let saves = &fixture.saves;
        let fill = move |file: &mut File, data: &[u8]| {
            if data != b"1" {
                return file.write_all(data);
            }
            file.write_all(b"half")?;
            reached.send(()).unwrap();
            // A large file, which takes until the application ends.
            while !saves.is_over.load(Ordering::Relaxed) {
                saves.fill(file, b"more")?;
                thread::yield_now();
            }
            saves.fill(file, data)
        };
        scope.spawn(move || saves.write_with(id, &attached(&names), || (), fill));
        is_reached.recv().unwrap();
        fixture.saves.finish();
        // It has waited, so nothing is left at this moment.
        assert_eq!(fixture.found(), pairs(&[("a.txt", "0")]));
    });
    // The user may have clicked just before.
    let late = fixture.saves.begin(2, wanted(&["d.txt"]), fixture.target());
    fixture
        .saves
        .write(late.unwrap(), &attached(&["d.txt"]), || ());
    assert_eq!(fixture.found().len(), 1);
}

#[test]
fn what_a_killed_process_has_left_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let (notes, target) = (dir.path().join("data/saving"), dir.path().join("target"));
    fs::create_dir_all(&notes).unwrap();
    fs::create_dir(&target).unwrap();
    let key = random_key();
    let other = random_key();
    fs::write(target.join(temporary_name(&key)), "half").unwrap();
    fs::write(target.join(temporary_name(&other)), "of another program").unwrap();
    fs::write(target.join("a.txt"), "whole").unwrap();
    let gone = dir.path().join("not here");
    for (name, folder) in [(&*key, &target), ("a.txt", &target), (&*other, &gone)] {
        fs::write(notes.join(name), folder.to_str().unwrap()).unwrap();
    }
    for note in fs::read_dir(&notes).unwrap() {
        clean_up(&note.unwrap().path());
    }
    let left = temporary_name(&other);
    let expected = [("a.txt", "whole"), (&left, "of another program")];
    assert_eq!(contents(&target), pairs(&expected));
    // The disk with the other directory may come back.
    let mut notes: Vec<_> = contents(&notes).into_keys().collect();
    notes.sort();
    let mut expected = ["a.txt".to_owned(), other];
    expected.sort();
    assert_eq!(notes, expected);
}

#[test]
fn nobody_is_asked_twice_and_no_message_is_saved_twice() {
    let fixture = Fixture::new();
    let choice = fixture.saves.choose(1);
    assert!(choice.is_some());
    assert!(fixture.saves.choose(1).is_none() && fixture.saves.choose(2).is_none());
    drop(choice);
    let id = fixture.begin(&["a.txt"]);
    assert!(fixture.saves.choose(1).is_none());
    assert!(fixture.saves.choose(2).is_some());
    let second = fixture.saves.begin(1, wanted(&["a.txt"]), fixture.target());
    assert_eq!(second, None);
    assert!(fixture.saves.is_running());

    // A download that has failed, for example.
    fixture.saves.fail(id, &Error::NotDownloaded);
    assert_eq!(fixture.saves.end(id), result(0, 1));
    assert_eq!(fixture.saves.view()[0].failed[0].code, "not_downloaded");
    // Everything of the message again replaces what is left of the last time.
    let id = fixture.begin(&["a.txt"]);
    fixture.saves.dismiss(id);
    assert_eq!(fixture.saves.view().len(), 1);
    fixture.saves.fail(id, &Error::NotDownloaded);
    fixture.saves.end(id);
    fixture.saves.dismiss(id);
    assert_eq!(fixture.saves.view(), []);
}
