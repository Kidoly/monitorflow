//! Downloads and uploads of a files session (ADR-0198), in the worker.
//!
//! A download runs in a thread of its own, reading the file in chunks of
//! [`MAX_CHUNK`] and waiting while [`WINDOW`] chunks are beyond the last
//! `delivered` the central server sent, so a slow browser slows the
//! reading of the file instead of filling the inboxes on the way.
//!
//! An upload is written as its chunks come, to a temporary file in the
//! target folder; `upload_finish` renames it over the target once the
//! central server audited it. The worker says `delivered` every
//! [`DELIVERED_EVERY`] chunks, and once, with 0, when the upload may
//! start. A temporary file left by a cancelled or cut upload is removed.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use monitorflow_common::proto::v1::{
    file_response, FileDone, FileDownloadStart, FileResponse, FileUploadStart,
};
use monitorflow_common::remote::MAX_CHUNK;
use monitorflow_common::remote_files::{code, DELIVERED_EVERY, WINDOW};

use super::ops::{self, checked, error, io_error, Result};

/// Where answers go: one message at a time, from any thread.
pub trait Sink: Send + Sync {
    fn send(&self, response: FileResponse) -> bool;
}

/// The worker's stdout.
pub struct Pipe<W: Write + Send>(pub Mutex<W>);

impl<W: Write + Send> Sink for Pipe<W> {
    fn send(&self, response: FileResponse) -> bool {
        let mut out = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        super::pipe::write(&mut *out, &response).is_ok()
    }
}

fn answer(id: u32, body: file_response::Body) -> FileResponse {
    FileResponse {
        id,
        body: Some(body),
    }
}

/// A download's progress, shared with its thread.
#[derive(Default)]
pub struct Flow {
    state: Mutex<FlowState>,
    changed: Condvar,
}

#[derive(Default)]
struct FlowState {
    delivered: u64,
    cancelled: bool,
}

impl Flow {
    /// The server passed `frames` chunks on; never backwards.
    pub fn delivered(&self, frames: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.delivered = state.delivered.max(frames);
        self.changed.notify_all();
    }

    pub fn cancel(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.cancelled = true;
        self.changed.notify_all();
    }

    /// Waits until chunk number `sent` may go; false once cancelled.
    fn wait_for(&self, sent: u64) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        while !state.cancelled && sent >= state.delivered + WINDOW {
            state = self
                .changed
                .wait(state)
                .unwrap_or_else(PoisonError::into_inner);
        }
        !state.cancelled
    }
}

/// Opens the file and sends its size; the chunks follow from [`send_file`].
pub fn start_download(path: &str) -> Result<(File, FileDownloadStart)> {
    let path = checked(path)?;
    let (file, meta) = ops::open_regular(path)?;
    Ok((
        file,
        FileDownloadStart {
            size: meta.len(),
            modified_ms: ops::modified_ms(&meta),
        },
    ))
}

/// Sends the file in chunks, then `done`, or an error; stops at
/// `max_bytes`, which files of size 0 such as those of `/proc` may pass.
pub fn send_file(
    id: u32,
    path: &str,
    mut file: impl Read,
    flow: &Flow,
    max_bytes: u64,
    sink: &dyn Sink,
) {
    let mut buffer = vec![0u8; MAX_CHUNK];
    let (mut sent, mut size) = (0u64, 0u64);
    let ending = loop {
        if !flow.wait_for(sent) {
            break file_response::Body::Error(error(code::CANCELLED, "the download was cancelled"));
        }
        let n = match file.read(&mut buffer) {
            Ok(0) => break file_response::Body::Done(FileDone { size, entries: 1 }),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => break file_response::Body::Error(io_error(&e, path)),
        };
        size += n as u64;
        if size > max_bytes {
            break file_response::Body::Error(error(
                code::TOO_LARGE,
                format!("{path} is larger than the largest transfer, {max_bytes} bytes"),
            ));
        }
        if !sink.send(answer(id, file_response::Body::Chunk(buffer[..n].to_vec()))) {
            return;
        }
        sent += 1;
    };
    sink.send(answer(id, ending));
}

/// An upload under way.
pub struct Upload {
    file: Option<File>,
    temp: String,
    target: String,
    overwrite: bool,
    size: u64,
    received: u64,
    chunks: u64,
}

impl Upload {
    /// Checks the target and creates the temporary file beside it.
    pub fn start(start: &FileUploadStart, max_bytes: u64) -> Result<Self> {
        let target = checked(&start.path)?;
        if start.size > max_bytes {
            return Err(error(
                code::TOO_LARGE,
                format!("the file is larger than the largest transfer, {max_bytes} bytes"),
            ));
        }
        match fs::symlink_metadata(target) {
            Ok(meta) if meta.is_dir() => {
                return Err(error(code::NOT_A_FILE, format!("{target} is a folder")))
            }
            Ok(_) if !start.overwrite => {
                return Err(error(code::EXISTS, format!("{target} exists")))
            }
            _ => {}
        }
        let temp = ops::temporary(target);
        let file = File::options()
            .write(true)
            .create_new(true)
            .open(&temp)
            .map_err(|e| io_error(&e, target))?;
        Ok(Upload {
            file: Some(file),
            temp,
            target: target.to_owned(),
            overwrite: start.overwrite,
            size: start.size,
            received: 0,
            chunks: 0,
        })
    }

    /// Writes a chunk; `Ok(Some(n))` when it is time to say `delivered`.
    pub fn write(&mut self, bytes: &[u8]) -> Result<Option<u64>> {
        self.received += bytes.len() as u64;
        if self.received > self.size {
            return Err(error(
                code::INVALID,
                "the upload is longer than the size it announced",
            ));
        }
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| error(code::FAILED, "the upload is closed"))?;
        file.write_all(bytes)
            .map_err(|e| io_error(&e, &self.target))?;
        self.chunks += 1;
        Ok(self
            .chunks
            .is_multiple_of(DELIVERED_EVERY)
            .then_some(self.chunks))
    }

    /// Puts the whole file in place.
    pub fn finish(mut self) -> Result<FileDone> {
        if self.received != self.size {
            return Err(error(
                code::INVALID,
                format!(
                    "the upload ended after {} of {} bytes",
                    self.received, self.size
                ),
            ));
        }
        let file = self.file.take().expect("open until finished");
        file.sync_all().map_err(|e| io_error(&e, &self.target))?;
        drop(file);
        #[cfg(unix)]
        if self.overwrite {
            if let Ok(meta) = fs::metadata(&self.target) {
                let _ = fs::set_permissions(&self.temp, meta.permissions());
            }
        }
        if let Err(e) = ops::rename(&self.temp, &self.target, self.overwrite, u64::MAX) {
            let _ = fs::remove_file(&self.temp);
            return Err(match e.code.as_str() {
                code::EXISTS => error(code::EXISTS, format!("{} exists", self.target)),
                _ => e,
            });
        }
        Ok(FileDone {
            size: self.received,
            entries: 1,
        })
    }
}

impl Drop for Upload {
    /// A cancelled or cut upload leaves nothing behind.
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Starts a download in a thread of its own.
pub fn spawn_download(id: u32, path: String, max_bytes: u64, sink: Arc<dyn Sink>) -> Arc<Flow> {
    let flow = Arc::new(Flow::default());
    let thread_flow = flow.clone();
    std::thread::spawn(move || match start_download(&path) {
        Ok((file, start)) => {
            if sink.send(answer(id, file_response::Body::DownloadStart(start))) {
                send_file(id, &path, file, &thread_flow, max_bytes, &*sink);
            }
        }
        Err(e) => {
            sink.send(answer(id, file_response::Body::Error(e)));
        }
    });
    flow
}
