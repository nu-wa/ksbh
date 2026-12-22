//! Fingerprints the ClientHello of each new connection before TLS reads it. Only installed when
//! `proxy.ja4` is on.

use ::std::{sync::Arc, time::Duration};

use async_trait::async_trait;
use pingora::{
    listeners::PreTlsProcess,
    protocols::{GetSocketDigest, l4::stream::Stream},
};
use tokio::io::AsyncReadExt;

use ksbh_core::clients::{Clients, ja4};

/// A client that has not finished its ClientHello by then is left to the TLS handshake and its
/// own timeout, without a fingerprint.
const READ_TIMEOUT: Duration = Duration::from_secs(5);

pub struct Ja4Reader(pub Arc<Clients>);

#[async_trait]
impl PreTlsProcess for Ja4Reader {
    async fn process(&self, stream: &mut Stream) -> pingora::Result<()> {
        let digest = stream.get_socket_digest();
        let Some(peer) = digest
            .as_ref()
            .and_then(|digest| digest.peer_addr()?.as_inet().copied())
        else {
            return Ok(());
        };

        let mut read = Vec::new();
        let mut fingerprint = None;
        #[expect(
            clippy::let_underscore_must_use,
            reason = "on timeout the connection continues without a fingerprint"
        )]
        let _ = tokio::time::timeout(READ_TIMEOUT, async {
            let mut chunk = [0u8; 4096];
            loop {
                match stream.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    #[expect(
                        clippy::indexing_slicing,
                        reason = "read returns at most the buffer length"
                    )]
                    Ok(length) => read.extend_from_slice(&chunk[..length]),
                }
                match ja4::parse(&read) {
                    ja4::Parsed::NeedMore => {}
                    ja4::Parsed::NotTls => return,
                    ja4::Parsed::Fingerprint(found) => {
                        fingerprint = Some(found);
                        return;
                    }
                }
            }
        })
        .await;

        // TLS has to see every byte that was read here.
        stream.rewind(&read);
        self.0.signals.set_ja4(peer, fingerprint);

        Ok(())
    }
}
