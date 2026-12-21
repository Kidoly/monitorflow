//! Starts a files session's worker (ADR-0198) and joins its pipes to the
//! session: requests in, as [`super::pipe`] messages, and each answer out
//! as one encoded `FileResponse`.

use std::io::{self, Write};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;

use monitorflow_common::proto::v1::FileResponse;
use prost::Message;
use tokio::sync::mpsc;

use crate::remote::{Control, Spawner, Spec, Terminal};

/// Answers waiting for the session.
const ANSWERS: usize = 64;

/// The worker as the agent's user, or on Linux with `user` (the
/// terminal's account), through the root helper `remote-files`.
pub fn spawner(user: Option<String>) -> Spawner {
    #[cfg(windows)]
    if let Some(user) = &user {
        tracing::warn!(%user, "remote.terminal_user is for Linux; files are seen as the agent's account");
    }
    Arc::new(move |spec: &Spec| {
        let exe = std::env::current_exe()?;
        start(worker(&exe, user.as_deref(), spec), spec)
    })
}

/// The worker of the binary at `exe`, as the user running it: tests run
/// the agent's binary this way.
pub fn worker_at(exe: std::path::PathBuf) -> Spawner {
    Arc::new(move |spec: &Spec| start(worker(&exe, None, spec), spec))
}

/// The command and what it reads first on its stdin.
struct Worker {
    command: Command,
    preamble: Vec<u8>,
}

fn worker(exe: &std::path::Path, user: Option<&str>, spec: &Spec) -> Worker {
    #[cfg(unix)]
    if user.is_some() {
        let mut command = Command::new("sudo");
        command.args(super::helper::HELPER);
        return Worker {
            command,
            // The helper checks the signed command, then the requests
            // follow on the same pipe.
            preamble: spec.request.clone(),
        };
    }
    let _ = user;
    let mut command = Command::new(exe);
    command
        .arg("remote-files-worker")
        .arg(format!("--max-transfer-bytes={}", spec.max_transfer_bytes));
    #[cfg(unix)]
    command
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin");
    Worker {
        command,
        preamble: Vec::new(),
    }
}

fn start(mut worker: Worker, _spec: &Spec) -> io::Result<Terminal> {
    let mut child = worker
        .command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child.stdin.take().expect("piped");
    let stdout = child.stdout.take().expect("piped");
    // Owned by `Kill` before anything can fail: an early return then ends
    // and reaps the worker, which would otherwise run on, waiting for input.
    let mut control = Kill(Some(child));
    if let Err(error) = stdin.write_all(&worker.preamble) {
        control.kill();
        return Err(error);
    }
    Ok(join(stdin, stdout, Box::new(control)))
}

/// The worker in a thread of this process, on pipes, for tests.
#[cfg(test)]
pub fn in_process() -> Spawner {
    Arc::new(|spec: &Spec| {
        let (requests, stdin) = io::pipe()?;
        let (stdout, answers) = io::pipe()?;
        let max = spec.max_transfer_bytes;
        std::thread::spawn(move || super::run(requests, answers, max));
        Ok(join(stdin, stdout, Box::new(Kill(None))))
    })
}

/// The session's ends of the worker's pipes.
fn join(
    mut stdin: impl Write + Send + 'static,
    mut stdout: impl std::io::Read + Send + 'static,
    control: Box<dyn Control>,
) -> Terminal {
    let (input, requests) = std::sync::mpsc::sync_channel::<Vec<u8>>(crate::remote::INPUT_QUEUE);
    std::thread::spawn(move || {
        // Ends when the session drops its sender: the worker then reads
        // the end of its input and stops.
        for bytes in requests {
            if stdin
                .write_all(&bytes)
                .and_then(|()| stdin.flush())
                .is_err()
            {
                break;
            }
        }
    });
    let (answers, output) = mpsc::channel(ANSWERS);
    std::thread::spawn(move || {
        while let Ok(Some(answer)) = super::pipe::read::<FileResponse>(&mut stdout) {
            if answers.blocking_send(answer.encode_to_vec()).is_err() {
                break;
            }
        }
    });
    Terminal {
        output,
        input,
        control,
    }
}

/// Ends the worker; reaped in a thread so the session never waits.
struct Kill(Option<Child>);

impl Control for Kill {
    fn resize(&self, _cols: u16, _rows: u16) -> io::Result<()> {
        Ok(())
    }

    fn kill(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
        }
    }
}
