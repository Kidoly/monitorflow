//! The `GetCrl` answer shared by the server and relays (ADR-0025,
//! ADR-0088, ADR-0113).

#[cfg(feature = "grpc-server")]
use rustls::pki_types::CertificateRevocationListDer;
#[cfg(feature = "grpc-server")]
use tonic::{Request, Response, Status};

#[cfg(feature = "grpc-server")]
use super::{peer_identity, PeerRole};
#[cfg(feature = "grpc-server")]
use crate::proto::v1::GetCrlRequest;
use crate::proto::v1::GetCrlResponse;

/// Largest `GetCrlResponse` a relay decodes, well above tonic's 4 MiB
/// default: a CRL takes about 35 bytes per revoked certificate, and two
/// travel during a change of certificate authority (ADR-0113).
pub const MAX_CRL_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// `RevocationService.GetCrl` of the server and of relays: `crls`, the
/// active CA's first, to relays only, which enforce them on their own
/// listener and pass them down a chain (ADR-0025, ADR-0028).
#[cfg(feature = "grpc-server")]
pub fn answer_get_crl(
    request: &Request<GetCrlRequest>,
    crls: &[CertificateRevocationListDer<'_>],
) -> Result<Response<GetCrlResponse>, Status> {
    let peer = peer_identity(request)?;
    if peer.role() != PeerRole::Relay {
        tracing::info!(%peer, "CRL request refused: not a relay");
        return Err(Status::permission_denied("only relays may fetch the CRL"));
    }
    let crl_ders: Vec<Vec<u8>> = crls.iter().map(|crl| crl.to_vec()).collect();
    tracing::debug!(%peer, crls = crl_ders.len(), "CRL sent");
    Ok(Response::new(crl_response(
        crl_ders,
        request.get_ref().reads_crl_ders,
    )))
}

/// `crl_ders`, the active CA's first. `crl_der` repeats the first one only
/// for a caller that does not set `reads_crl_ders`: relays older than
/// ADR-0088 read nothing else, and the copy would otherwise double the size.
pub fn crl_response(crl_ders: Vec<Vec<u8>>, reads_crl_ders: bool) -> GetCrlResponse {
    let crl_der = match reads_crl_ders {
        true => Vec::new(),
        false => crl_ders.first().cloned().unwrap_or_default(),
    };
    GetCrlResponse { crl_der, crl_ders }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_crl_travels_once_for_callers_that_read_the_list() {
        let ders = vec![b"active".to_vec(), b"other".to_vec()];
        let response = crl_response(ders.clone(), true);
        assert!(response.crl_der.is_empty());
        assert_eq!(response.crl_ders, ders);
    }

    #[test]
    fn older_callers_still_get_crl_der() {
        let ders = vec![b"active".to_vec(), b"other".to_vec()];
        let response = crl_response(ders.clone(), false);
        assert_eq!(response.crl_der, b"active");
        assert_eq!(response.crl_ders, ders);
        assert!(crl_response(Vec::new(), false).crl_der.is_empty());
    }
}
