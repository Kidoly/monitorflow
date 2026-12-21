//! The check against a fake engine on a Unix socket: which containers it
//! watches, restarting ones counted as stopped, and images out of date.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use monitorflow_sensors::{Sample, Sensor};
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;

use super::Docker;

type Asked = Arc<Mutex<Vec<String>>>;

/// Answers each path of `answers` with its JSON and any other with 404,
/// one request per connection as the engine does over HTTP/1.0, then
/// collects once. Returns the samples and the paths asked, in order.
async fn collect(answers: HashMap<String, Value>) -> (Vec<Sample>, Vec<String>) {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let socket: PathBuf = std::env::temp_dir().join(format!(
        "mf-docker-{}-{}.sock",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_file(&socket);
    let listener = UnixListener::bind(&socket).unwrap();
    let asked = Asked::default();
    let log = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = Vec::new();
            let mut buf = [0u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                match stream.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => request.extend_from_slice(&buf[..n]),
                }
            }
            let line = String::from_utf8_lossy(&request);
            let path = line.split(' ').nth(1).unwrap_or("").to_owned();
            log.lock().unwrap().push(path.clone());
            let answer = match answers.get(&path) {
                Some(body) => format!("HTTP/1.0 200 OK\r\n\r\n{body}"),
                None => "HTTP/1.0 404 Not Found\r\n\r\n{\"message\":\"no such image\"}".into(),
            };
            let _ = stream.write_all(answer.as_bytes()).await;
            let _ = stream.shutdown().await;
        }
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let samples = Docker::at(socket.clone()).collect(deadline).await.unwrap();
    let _ = std::fs::remove_file(&socket);
    let asked = asked.lock().unwrap().clone();
    (samples, asked)
}

/// An engine with `/version`, the list of `containers` (ID, name,
/// inspection) and `more` answers.
fn answers(containers: &[(&str, &str, Value)], more: &[(&str, Value)]) -> HashMap<String, Value> {
    let mut answers = HashMap::from([("/version".to_owned(), json!({"Version": "27.4.1"}))]);
    // Docker's list names an image whose tag moved by its ID.
    let list: Vec<Value> = containers
        .iter()
        .map(|(id, name, _)| json!({"Id": id, "Names": [format!("/{name}")], "Image": "sha256:x"}))
        .collect();
    answers.insert("/containers/json?all=1".into(), Value::Array(list));
    for (id, _, inspected) in containers {
        answers.insert(format!("/containers/{id}/json"), inspected.clone());
    }
    for (path, body) in more {
        answers.insert((*path).to_owned(), body.clone());
    }
    answers
}

/// An inspection: `status` as Docker reports it, `Running` true while
/// restarting.
fn container(status: &str, exit: i64, policy: &str, reference: &str, image: &str) -> Value {
    let restarting = status == "restarting";
    json!({
        "State": {"Status": status, "Running": status == "running" || restarting,
                  "Restarting": restarting, "ExitCode": exit},
        "RestartCount": 0,
        "HostConfig": {"RestartPolicy": {"Name": policy}},
        "Config": {"Image": reference},
        "Image": image,
    })
}

fn find<'a>(samples: &'a [Sample], metric: &str, instance: &str) -> Option<&'a Sample> {
    samples
        .iter()
        .find(|s| s.sensor == metric && s.instance == instance)
}

fn of(samples: &[Sample], metric: &str, instance: &str) -> Option<f64> {
    find(samples, metric, instance).map(|s| s.value)
}

#[tokio::test]
async fn restart_policies_restarting_and_images_out_of_date() {
    let job = "registry.example.com/team/job:2";
    let containers = [
        // Made before `docker pull nginx:1` brought a new image.
        (
            "a1",
            "web-1",
            container("running", 0, "always", "nginx:1", "sha256:old"),
        ),
        (
            "a2",
            "web-2",
            container("running", 0, "no", "nginx:1", "sha256:old"),
        ),
        // Up to date; Podman's IDs may come without their prefix.
        (
            "b1",
            "db",
            container("running", 0, "unless-stopped", "postgres:19", "c0ffee"),
        ),
        // redis:7 was untagged since: unknown.
        (
            "c1",
            "loop",
            container("restarting", 1, "always", "redis:7", "sha256:r7"),
        ),
        // The engine gave up restarting it after an error.
        (
            "d1",
            "job-failed",
            container("exited", 3, "on-failure", job, "sha256:j2"),
        ),
        // Finished their work: left out.
        (
            "d2",
            "job-done",
            container("exited", 0, "on-failure", "alpine:3", "sha256:a3"),
        ),
        (
            "e1",
            "once",
            container("exited", 1, "no", "alpine:3", "sha256:a3"),
        ),
    ];
    let more = [
        ("/images/nginx:1/json", json!({"Id": "sha256:new"})),
        ("/images/postgres:19/json", json!({"Id": "sha256:c0ffee"})),
        (
            "/images/registry.example.com/team/job:2/json",
            json!({"Id": "sha256:j2"}),
        ),
    ];
    let (samples, asked) = collect(answers(&containers, &more)).await;

    assert_eq!(of(&samples, "up", ""), Some(1.0), "{samples:?}");
    assert_eq!(of(&samples, "containers_running", ""), Some(3.0));
    // `loop` and `job-failed`.
    assert_eq!(of(&samples, "containers_stopped", ""), Some(2.0));
    assert_eq!(of(&samples, "containers_image_outdated", ""), Some(2.0));
    assert_eq!(of(&samples, "container_running", "loop"), Some(0.0));
    assert_eq!(of(&samples, "container_running", "job-failed"), Some(0.0));
    for left_out in ["job-done", "once"] {
        assert!(
            !samples.iter().any(|s| s.instance == left_out),
            "{left_out}"
        );
    }
    let outdated = |instance| of(&samples, "container_image_outdated", instance);
    assert_eq!(
        ["web-1", "web-2", "db", "job-failed", "loop"].map(outdated),
        [Some(1.0), Some(1.0), Some(0.0), Some(0.0), None]
    );
    // The reference the container was made from, not the list's ID.
    for metric in ["container_image_outdated", "container_running"] {
        assert_eq!(
            find(&samples, metric, "web-1").unwrap().labels["image"],
            "nginx:1"
        );
    }
    // One request per reference, none for containers left out.
    let images: Vec<&String> = asked.iter().filter(|p| p.starts_with("/images/")).collect();
    assert_eq!(
        images,
        [
            "/images/nginx:1/json",
            "/images/postgres:19/json",
            "/images/redis:7/json",
            "/images/registry.example.com/team/job:2/json",
        ]
    );
}

#[tokio::test]
async fn references_that_cannot_go_in_a_path_are_not_asked() {
    let odd = container("running", 0, "always", "app:1?all=1", "sha256:f1");
    let (samples, asked) = collect(answers(&[("f1", "odd", odd)], &[])).await;
    assert_eq!(of(&samples, "container_running", "odd"), Some(1.0));
    assert_eq!(of(&samples, "container_image_outdated", "odd"), None);
    assert_eq!(of(&samples, "containers_image_outdated", ""), Some(0.0));
    assert!(!asked.iter().any(|p| p.starts_with("/images/")));
}

#[test]
fn references_in_a_path() {
    let good = [
        "nginx",
        "nginx:1.27",
        "registry.example.com:5000/team/app:1.2",
        "app@sha256:0f",
    ];
    for reference in good {
        assert!(super::reference_in_path(reference), "{reference}");
    }
    let long = "a".repeat(513);
    let bad = [
        "",
        "/nginx",
        "../containers/a1",
        "app:1?x=1",
        "app 1",
        "app%2f",
        "app#1",
        &long,
    ];
    for reference in bad {
        assert!(!super::reference_in_path(reference), "{reference}");
    }
}
