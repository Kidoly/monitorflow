//! The files worker as the agent starts it (ADR-0198): the binary's
//! `remote-files-worker`, its requests on stdin and nothing but its
//! answers on stdout.

use std::process::{Command, Stdio};

use monitorflow_agent::remote::files::pipe;
use monitorflow_common::proto::v1::{
    file_request, file_response, FileRequest, FileResponse, FileSignal,
};

#[test]
fn the_binary_answers_on_its_pipes_and_stops_at_their_end() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "abc").unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_monitorflow-agent"))
        .args(["remote-files-worker", "--max-transfer-bytes=1048576"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let requests = [
        file_request::Op::List(dir.path().to_str().unwrap().into()),
        file_request::Op::Download(dir.path().join("a.txt").to_str().unwrap().into()),
        file_request::Op::Roots(FileSignal {}),
    ];
    for (id, op) in requests.into_iter().enumerate() {
        let request = FileRequest {
            id: id as u32,
            op: Some(op),
        };
        pipe::write(&mut stdin, &request).unwrap();
    }
    let mut answers = Vec::new();
    // The listing, the download's start, chunk and end, the roots.
    while answers.len() < 5 {
        let answer: FileResponse = pipe::read(&mut stdout).unwrap().unwrap();
        answers.push(answer);
    }
    drop(stdin);
    assert!(child.wait().unwrap().success());
    assert!(pipe::read::<FileResponse>(&mut stdout).unwrap().is_none());

    let of = |id| answers.iter().filter(move |a| a.id == id);
    match &of(0).next().unwrap().body {
        Some(file_response::Body::Listing(listing)) => assert_eq!(listing.entries[0].name, "a.txt"),
        other => panic!("{other:?}"),
    }
    let download: Vec<_> = of(1).map(|a| a.body.clone().unwrap()).collect();
    assert!(matches!(download[0], file_response::Body::DownloadStart(ref s) if s.size == 3));
    assert_eq!(download[1], file_response::Body::Chunk(b"abc".to_vec()));
    assert!(matches!(download[2], file_response::Body::Done(ref d) if d.size == 3));
    assert!(matches!(
        of(2).next().unwrap().body,
        Some(file_response::Body::Roots(_))
    ));
}
