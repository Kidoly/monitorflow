use std::fs;
use std::path::Path;

use monitorflow_common::proto::v1::{
    file_request, file_response, FileDelete, FileRename, FileRequest, FileResponse, FileSignal,
};
use monitorflow_common::remote_files::{code, PREVIEW_BYTES};

use super::{ops, pipe, run};

/// A buffer the worker writes to and the test reads after.
#[derive(Clone, Default)]
struct Shared(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);

impl std::io::Write for Shared {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn s(path: &Path) -> String {
    path.to_str().unwrap().to_owned()
}

fn code_of<T: std::fmt::Debug>(result: ops::Result<T>) -> String {
    result.unwrap_err().code
}

#[test]
fn lists_folders_first_then_by_name() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("b.txt"), "bb").unwrap();
    fs::write(dir.path().join("A.txt"), "a").unwrap();
    fs::create_dir(dir.path().join("zeta")).unwrap();
    let listing = ops::list(&s(dir.path())).unwrap();
    let names: Vec<&str> = listing.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["zeta", "A.txt", "b.txt"]);
    assert_eq!(listing.total, 3);
    assert!(!listing.truncated);
    let b = &listing.entries[2];
    assert_eq!((b.kind.as_str(), b.size), ("file", 2));
    assert!(b.modified_ms > 0);
    assert_eq!(listing.entries[0].kind, "folder");
}

#[cfg(unix)]
#[test]
fn lists_rights_owners_and_links() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("run.sh");
    fs::write(&file, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o750)).unwrap();
    fs::create_dir(dir.path().join("real")).unwrap();
    symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
    symlink(dir.path().join("gone"), dir.path().join("dangling")).unwrap();
    let listing = ops::list(&s(dir.path())).unwrap();
    let by = |n: &str| {
        listing
            .entries
            .iter()
            .find(|e| e.name == n)
            .unwrap()
            .clone()
    };
    assert_eq!(by("run.sh").rights, "rwxr-x---");
    assert!(!by("run.sh").owner.is_empty());
    let link = by("link");
    assert_eq!(
        (link.kind.as_str(), link.target_kind.as_str()),
        ("link", "folder")
    );
    assert_eq!(link.link_target, s(&dir.path().join("real")));
    assert_eq!(by("dangling").target_kind, "");
    // A link to a folder is listed with the folders.
    assert!(listing.entries[..2].iter().any(|e| e.name == "link"));
}

#[cfg(unix)]
#[test]
fn rights_read_as_ls_shows_them() {
    assert_eq!(ops::rights(0o644), "rw-r--r--");
    assert_eq!(ops::rights(0o4755), "rwsr-xr-x");
    assert_eq!(ops::rights(0o2644), "rw-r-Sr--");
    assert_eq!(ops::rights(0o1777), "rwxrwxrwt");
    assert_eq!(ops::rights(0o1776), "rwxrwxrwT");
}

#[cfg(unix)]
#[test]
fn names_come_from_passwd_and_group_lines() {
    let text = "root:x:0:0:root:/root:/bin/bash\nbroken\n:x:5:5::/:\nmonitorflow:x:998:998::/var/lib/monitorflow:/usr/sbin/nologin\n";
    let lines: Vec<_> = ops::account::parse(text).collect();
    assert_eq!(lines.len(), 2);
    assert_eq!((lines[1].name, lines[1].id), ("monitorflow", 998));
    assert_eq!(lines[1].home, Some("/var/lib/monitorflow"));
}

#[test]
fn refuses_paths_that_are_not_plain() {
    assert_eq!(code_of(ops::list("relative")), code::INVALID);
    assert_eq!(code_of(ops::list("/tmp/../etc")), code::INVALID);
    assert_eq!(code_of(ops::delete("/", true)), code::INVALID);
    // An absolute path on every system: `/nowhere` has no drive on Windows.
    let dir = tempfile::tempdir().unwrap();
    let missing = s(&dir.path().join("nowhere-at-all-mf"));
    assert_eq!(code_of(ops::list(&missing)), code::NOT_FOUND);
}

#[test]
fn previews_text_and_refuses_binaries() {
    let dir = tempfile::tempdir().unwrap();
    let text = dir.path().join("a.conf");
    fs::write(&text, "listen 80;\n").unwrap();
    let preview = ops::preview(&s(&text)).unwrap();
    assert_eq!(preview.text, "listen 80;\n");
    assert_eq!(preview.size, 11);
    assert!(!preview.truncated);

    let long = dir.path().join("long.log");
    fs::write(&long, "x".repeat(PREVIEW_BYTES + 10)).unwrap();
    let preview = ops::preview(&s(&long)).unwrap();
    assert_eq!(preview.text.len(), PREVIEW_BYTES);
    assert!(preview.truncated);
    assert_eq!(preview.size, PREVIEW_BYTES as u64 + 10);

    let binary = dir.path().join("a.bin");
    fs::write(&binary, [0x7f, b'E', b'L', b'F', 0, 1]).unwrap();
    assert_eq!(code_of(ops::preview(&s(&binary))), code::NOT_TEXT);
    assert_eq!(code_of(ops::preview(&s(dir.path()))), code::NOT_A_FILE);
}

#[test]
fn renames_without_replacing_unless_asked() {
    let dir = tempfile::tempdir().unwrap();
    let a = s(&dir.path().join("a"));
    let b = s(&dir.path().join("b"));
    fs::write(&a, "1").unwrap();
    fs::write(&b, "2").unwrap();
    assert_eq!(code_of(ops::rename(&a, &b, false, 1 << 20)), code::EXISTS);
    assert_eq!(fs::read_to_string(&b).unwrap(), "2");
    let done = ops::rename(&a, &b, true, 1 << 20).unwrap();
    assert_eq!(done.size, 1);
    assert_eq!(fs::read_to_string(&b).unwrap(), "1");
    assert!(!Path::new(&a).exists());

    fs::create_dir(dir.path().join("sub")).unwrap();
    let moved = s(&dir.path().join("sub").join("b"));
    ops::rename(&b, &moved, false, 1 << 20).unwrap();
    assert!(Path::new(&moved).exists());
    assert_eq!(
        code_of(ops::rename(&b, &a, false, 1 << 20)),
        code::NOT_FOUND
    );
}

#[test]
fn creates_one_folder_whose_parent_exists() {
    let dir = tempfile::tempdir().unwrap();
    let new = s(&dir.path().join("new"));
    ops::create_folder(&new).unwrap();
    assert!(Path::new(&new).is_dir());
    assert_eq!(code_of(ops::create_folder(&new)), code::EXISTS);
    let deep = s(&dir.path().join("x").join("y"));
    assert_eq!(code_of(ops::create_folder(&deep)), code::NOT_FOUND);
}

#[test]
fn deletes_folders_with_contents_only_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("logs");
    fs::create_dir_all(folder.join("old")).unwrap();
    fs::write(folder.join("a.log"), "123").unwrap();
    fs::write(folder.join("old").join("b.log"), "45").unwrap();
    assert_eq!(code_of(ops::delete(&s(&folder), false)), code::NOT_EMPTY);
    let done = ops::delete(&s(&folder), true).unwrap();
    assert_eq!((done.entries, done.size), (4, 5));
    assert!(!folder.exists());

    let file = dir.path().join("f");
    fs::write(&file, "abc").unwrap();
    assert_eq!(ops::delete(&s(&file), false).unwrap().size, 3);
    assert!(!file.exists());
}

#[cfg(unix)]
#[test]
fn deleting_a_link_leaves_what_it_points_to() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    fs::create_dir(&real).unwrap();
    fs::write(real.join("keep"), "k").unwrap();
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    ops::delete(&s(&link), true).unwrap();
    assert!(real.join("keep").exists());
}

#[cfg(unix)]
#[test]
fn roots_start_at_the_root() {
    let roots = ops::roots();
    assert_eq!(roots.system, "linux");
    assert_eq!(roots.roots[0].path, "/");
    assert!(!roots.account.is_empty());
}

#[test]
fn the_worker_answers_each_request_by_its_number() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("f"), "x").unwrap();
    let requests = [
        file_request::Op::Roots(FileSignal {}),
        file_request::Op::List(s(dir.path())),
        file_request::Op::Rename(FileRename {
            from: s(&dir.path().join("f")),
            to: s(&dir.path().join("g")),
            overwrite: false,
        }),
        file_request::Op::Delete(FileDelete {
            path: s(&dir.path().join("nothing")),
            recursive: false,
        }),
    ];
    let mut input = Vec::new();
    for (i, op) in requests.into_iter().enumerate() {
        let request = FileRequest {
            id: i as u32 + 10,
            op: Some(op),
        };
        pipe::write(&mut input, &request).unwrap();
    }
    let output = Shared::default();
    run(input.as_slice(), output.clone(), 1 << 20).unwrap();
    let output = output.0.lock().unwrap().clone();
    let mut answers = Vec::new();
    let mut read = output.as_slice();
    while let Some(answer) = pipe::read::<FileResponse>(&mut read).unwrap() {
        answers.push(answer);
    }
    let ids: Vec<u32> = answers.iter().map(|a| a.id).collect();
    assert_eq!(ids, [10, 11, 12, 13]);
    assert!(matches!(
        answers[0].body,
        Some(file_response::Body::Roots(_))
    ));
    assert!(matches!(
        answers[1].body,
        Some(file_response::Body::Listing(_))
    ));
    assert!(matches!(
        answers[2].body,
        Some(file_response::Body::Done(_))
    ));
    match &answers[3].body {
        Some(file_response::Body::Error(e)) => assert_eq!(e.code, code::NOT_FOUND),
        other => panic!("{other:?}"),
    }
    assert!(dir.path().join("g").exists());
}

/// A name the file system accepts (250 bytes) must not make the upload's
/// temporary name too long to create (NAME_MAX is 255).
#[test]
fn temporary_names_stay_within_the_file_name_limit() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["a".repeat(250), "é".repeat(125), "x".to_owned()] {
        let target = dir.path().join(&name);
        let temp = ops::temporary(&s(&target));
        let file_name = Path::new(&temp).file_name().unwrap().to_str().unwrap();
        assert!(file_name.len() <= 255, "{} bytes", file_name.len());
        assert!(file_name.starts_with('.') && file_name.contains(".mf-upload-"));
        assert_eq!(Path::new(&temp).parent(), Some(dir.path()));
        fs::write(&temp, b"x").expect("the temporary file can be created");
    }
}

#[test]
fn names_are_cut_at_character_boundaries() {
    assert_eq!(ops::truncated("abc", 200), "abc");
    assert_eq!(ops::truncated("abcdef", 3), "abc");
    // `é` is two bytes: a cut inside it goes back to its start.
    assert_eq!(ops::truncated("aéé", 2), "a");
    assert_eq!(ops::truncated("aéé", 3), "aé");
}
