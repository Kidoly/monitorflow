//! Messages between the agent and its files worker (ADR-0198), on the
//! worker's stdin and stdout: each a big-endian `u32` length, then the
//! message. The same `FileRequest` and `FileResponse` the session carries
//! sealed; on the pipe they never leave the host.

use std::io::{self, Read, Write};

use prost::Message;

/// Largest message either side accepts: a listing of
/// [`monitorflow_common::remote_files::MAX_LIST`] entries fits, with
/// long names.
pub const MAX_MESSAGE: usize = 16 << 20;

pub fn write<M: Message>(out: &mut impl Write, message: &M) -> io::Result<()> {
    let bytes = message.encode_to_vec();
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("message too large"))?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(&bytes)?;
    out.flush()
}

/// The next message, or `None` when the other side closed the pipe
/// between two messages.
pub fn read<M: Message + Default>(input: &mut impl Read) -> io::Result<Option<M>> {
    let mut len = [0u8; 4];
    match input.read_exact(&mut len) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_MESSAGE {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "message too large",
        ));
    }
    let mut bytes = vec![0u8; len];
    input.read_exact(&mut bytes)?;
    M::decode(bytes.as_slice())
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

#[cfg(test)]
mod tests {
    use monitorflow_common::proto::v1::{file_request, FileRequest};

    use super::*;

    #[test]
    fn messages_go_through_and_the_end_is_clean() {
        let mut buffer = Vec::new();
        let request = FileRequest {
            id: 7,
            op: Some(file_request::Op::List("/etc".into())),
        };
        write(&mut buffer, &request).unwrap();
        write(&mut buffer, &request).unwrap();
        let mut input = buffer.as_slice();
        assert_eq!(
            read::<FileRequest>(&mut input).unwrap(),
            Some(request.clone())
        );
        assert_eq!(read::<FileRequest>(&mut input).unwrap(), Some(request));
        assert_eq!(read::<FileRequest>(&mut input).unwrap(), None);
    }

    #[test]
    fn refuses_a_huge_length_and_a_cut_message() {
        let huge = (MAX_MESSAGE as u32 + 1).to_be_bytes();
        assert!(read::<FileRequest>(&mut huge.as_slice()).is_err());
        let cut = [0, 0, 0, 9, 1, 2];
        assert!(read::<FileRequest>(&mut cut.as_slice()).is_err());
    }
}
