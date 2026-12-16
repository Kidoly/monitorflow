//! Files sessions (ADR-0198): browsing, transfers and changes to the
//! host's files from the server's Files tab.
//!
//! The operations run in a worker process, `monitorflow-agent
//! remote-files-worker`, as the account terminals run as: the agent's
//! user, or on Linux the `remote.terminal_user` the host's administrator
//! chose, through a root helper. The agent passes it the session's
//! requests on its stdin and seals what it answers on its stdout
//! ([`pipe`]); a session's end kills it with whatever it was doing.

#[cfg(unix)]
pub mod helper;
pub mod ops;
pub mod pipe;
#[cfg(test)]
mod tests;

use std::io::{self, Read, Write};

use monitorflow_common::proto::v1::{file_request, file_response, FileRequest, FileResponse};
use monitorflow_common::remote_files::code;

/// The worker: answers requests from `input` on `output` until the agent
/// closes the pipe. `max_bytes` is the session's largest transfer, from
/// the signed command.
pub fn run(mut input: impl Read, mut output: impl Write, max_bytes: u64) -> io::Result<()> {
    while let Some(request) = pipe::read::<FileRequest>(&mut input)? {
        let body = answer(request.op, max_bytes);
        pipe::write(
            &mut output,
            &FileResponse {
                id: request.id,
                body: Some(body),
            },
        )?;
    }
    Ok(())
}

/// What one request answers.
pub fn answer(op: Option<file_request::Op>, max_bytes: u64) -> file_response::Body {
    use file_request::Op;
    use file_response::Body;
    let result = match op {
        Some(Op::Roots(_)) => Ok(Body::Roots(ops::roots())),
        Some(Op::List(path)) => ops::list(&path).map(Body::Listing),
        Some(Op::Preview(path)) => ops::preview(&path).map(Body::Preview),
        Some(Op::CreateFolder(path)) => ops::create_folder(&path).map(Body::Done),
        Some(Op::Rename(r)) => ops::rename(&r.from, &r.to, r.overwrite, max_bytes).map(Body::Done),
        Some(Op::Delete(d)) => ops::delete(&d.path, d.recursive).map(Body::Done),
        Some(_) => Err(ops::error(
            code::FAILED,
            "this agent does not transfer files yet",
        )),
        None => Err(ops::error(code::INVALID, "the request is empty")),
    };
    result.unwrap_or_else(Body::Error)
}
