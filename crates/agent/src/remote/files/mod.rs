//! Files sessions (ADR-0198): browsing, transfers and changes to the
//! host's files from the server's Files tab.
//!
//! The operations run in a worker process, `monitorflow-agent
//! remote-files-worker`, as the account terminals run as: the agent's
//! user, or on Linux the `remote.terminal_user` the host's administrator
//! chose, through a root helper ([`helper`]). The agent passes it the
//! session's requests on its stdin and seals what it answers on its stdout
//! ([`pipe`], [`spawn`]); a session's end closes its stdin and kills it,
//! and the worker removes what an unfinished upload left.

#[cfg(unix)]
pub mod helper;
pub mod ops;
pub mod pipe;
mod spawn;
#[cfg(test)]
mod tests;
pub mod transfer;

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

use monitorflow_common::proto::v1::{file_request, file_response, FileRequest, FileResponse};
use monitorflow_common::remote_files::{code, MAX_REQUESTS};

#[cfg(test)]
pub use spawn::in_process;
pub use spawn::{spawner, worker_at};
use transfer::{Flow, Pipe, Sink, Upload};

/// The worker: answers requests from `input` on `output` until the agent
/// closes the pipe. `max_bytes` is the session's largest transfer, from
/// the signed command.
pub fn run(
    input: impl Read,
    output: impl Write + Send + 'static,
    max_bytes: u64,
) -> io::Result<()> {
    let sink: Arc<dyn Sink> = Arc::new(Pipe(Mutex::new(output)));
    Worker::new(max_bytes, sink).serve(input)
}

/// The requests in progress.
pub struct Worker {
    max_bytes: u64,
    sink: Arc<dyn Sink>,
    downloads: HashMap<u32, Arc<Flow>>,
    uploads: HashMap<u32, Upload>,
}

impl Worker {
    pub fn new(max_bytes: u64, sink: Arc<dyn Sink>) -> Self {
        Worker {
            max_bytes,
            sink,
            downloads: HashMap::new(),
            uploads: HashMap::new(),
        }
    }

    fn serve(mut self, mut input: impl Read) -> io::Result<()> {
        while let Some(request) = pipe::read::<FileRequest>(&mut input)? {
            if let Some(body) = self.handle(request.id, request.op) {
                if !self.sink.send(FileResponse {
                    id: request.id,
                    body: Some(body),
                }) {
                    break;
                }
            }
        }
        // The session ended: downloads stop, unfinished uploads go.
        for flow in self.downloads.values() {
            flow.cancel();
        }
        Ok(())
    }

    /// Applies one request; `Some` is its answer now, `None` when it
    /// answers later or not at all (flow control).
    pub fn handle(&mut self, id: u32, op: Option<file_request::Op>) -> Option<file_response::Body> {
        use file_request::Op;
        use file_response::Body;
        let result = match op {
            Some(Op::Delivered(frames)) => {
                if let Some(flow) = self.downloads.get(&id) {
                    flow.delivered(frames);
                }
                return None;
            }
            Some(Op::Cancel(_)) => {
                if let Some(flow) = self.downloads.remove(&id) {
                    // Its thread answers `cancelled`.
                    flow.cancel();
                    return None;
                }
                self.uploads.remove(&id)?;
                Err(ops::error(code::CANCELLED, "the upload was cancelled"))
            }
            Some(Op::UploadChunk(bytes)) => {
                let upload = self.uploads.get_mut(&id)?;
                match upload.write(&bytes) {
                    Ok(Some(chunks)) => Ok(Body::Delivered(chunks)),
                    Ok(None) => return None,
                    Err(e) => {
                        self.uploads.remove(&id);
                        Err(e)
                    }
                }
            }
            Some(Op::UploadFinish(_)) => match self.uploads.remove(&id) {
                Some(upload) => upload.finish().map(Body::Done),
                None => Err(ops::error(code::INVALID, "no upload of that number")),
            },
            Some(Op::Download(path)) => {
                self.forget_finished();
                if let Err(e) = self.room_for(id) {
                    Err(e)
                } else {
                    let flow =
                        transfer::spawn_download(id, path, self.max_bytes, self.sink.clone());
                    self.downloads.insert(id, flow);
                    return None;
                }
            }
            Some(Op::UploadStart(start)) => {
                self.forget_finished();
                self.room_for(id)
                    .and_then(|()| Upload::start(&start, self.max_bytes))
                    .map(|upload| {
                        self.uploads.insert(id, upload);
                        // The central server sends chunks once it reads this.
                        Body::Delivered(0)
                    })
            }
            Some(Op::Roots(_)) => Ok(Body::Roots(ops::roots())),
            Some(Op::List(path)) => ops::list(&path).map(Body::Listing),
            Some(Op::Preview(path)) => ops::preview(&path).map(Body::Preview),
            Some(Op::CreateFolder(path)) => ops::create_folder(&path).map(Body::Done),
            Some(Op::Rename(r)) => {
                ops::rename(&r.from, &r.to, r.overwrite, self.max_bytes).map(Body::Done)
            }
            Some(Op::Delete(d)) => ops::delete(&d.path, d.recursive).map(Body::Done),
            None => Err(ops::error(code::INVALID, "the request is empty")),
        };
        Some(result.unwrap_or_else(Body::Error))
    }

    /// A new transfer needs a free number and fewer than
    /// [`MAX_REQUESTS`] under way.
    fn room_for(&self, id: u32) -> ops::Result<()> {
        if self.downloads.contains_key(&id) || self.uploads.contains_key(&id) {
            return Err(ops::error(code::INVALID, "that request number is in use"));
        }
        if self.downloads.len() + self.uploads.len() >= MAX_REQUESTS {
            return Err(ops::error(
                code::FAILED,
                format!("{MAX_REQUESTS} transfers are under way in this session already"),
            ));
        }
        Ok(())
    }

    /// Downloads whose thread ended no longer count.
    fn forget_finished(&mut self) {
        self.downloads.retain(|_, flow| Arc::strong_count(flow) > 1);
    }
}
