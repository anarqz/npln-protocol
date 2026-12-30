// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2026 anarqz and contributors. Part of npln-protocol: https://github.com/anarqz/npln-protocol
// Free software under the GNU AGPL v3 or later (LICENSE), with the terms in ADDITIONAL-TERMS.md.
//! A game's lobby on the NPLN protocol, listening: the `gateway` crate (TLS, HTTP/2, gRPC framing, TURN, the NAT probes, the voice
//! relay) in front of the `lobby` crate's Core. `tests/own_players.rs` is a whole server program.

use std::error::Error;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};
/// The gateway's view of the Core. The two crates don't depend on each
/// other; this converts their call and reply types.
struct Adapter(lobby::Core);

impl gateway::Backend for Adapter {
    fn open(&self, call: &gateway::Call, out: UnboundedSender<gateway::Out>) {
        let (tx, mut rx) = unbounded_channel::<lobby::Out>();
        self.0.open(
            &lobby::Call {
                conn: call.conn,
                stream: call.stream,
                path: call.path,
                authority: call.authority,
                bearer: call.bearer,
                peer: call.peer,
            },
            tx,
        );
        // Ends when the Core drops the stream's sender (after End, or never
        // for a stream it keeps open).
        tokio::spawn(async move {
            while let Some(o) = rx.recv().await {
                let g = match o {
                    lobby::Out::Message(m) => gateway::Out::Message(m),
                    lobby::Out::End { grpc_status, message, details } => gateway::Out::End { grpc_status, message, details },
                };
                if out.send(g).is_err() {
                    break;
                }
            }
        });
    }
    fn message(&self, conn: u64, stream: u64, body: &[u8]) {
        self.0.message(conn, stream, body)
    }
    fn half_closed(&self, conn: u64, stream: u64) {
        self.0.half_closed(conn, stream)
    }
    fn reset(&self, conn: u64, stream: u64) {
        self.0.reset(conn, stream)
    }
    fn connection_closed(&self, conn: u64) {
        self.0.connection_closed(conn)
    }
    fn rtt(&self, conn: u64, rtt: Duration) {
        self.0.rtt(conn, rtt)
    }
    fn file_limit(&self, name: &str) -> Option<usize> {
        self.0.file_limit(name)
    }
    fn file(&self, name: &str, sent: Option<&[u8]>) -> Result<Vec<u8>, u16> {
        self.0.file(name, sent)
    }
    fn relay(&self, client: std::net::SocketAddr, live: bool) {
        self.0.relay(client, live)
    }
}

/// The voice relay's view of the Core: ticket check, rooms, account ids.
struct VoiceRooms(lobby::Core);

impl gateway::voice::Rooms for VoiceRooms {
    fn user(&self, ticket: &str) -> Option<String> {
        self.0.voice_user(ticket)
    }
    fn room(&self, uid: &str) -> Option<(u128, Vec<String>)> {
        self.0.voice_room(uid).map(|r| (r.lobby.as_u128(), r.members))
    }
    fn account(&self, uid: &str) -> u64 {
        lobby::account_id(uid)
    }
    fn friends(&self, a: &str, b: &str) -> bool {
        self.0.voice_friends(a, b)
    }
}

/// The voice relay beside a lobby.
#[derive(Clone, Copy, Debug)]
pub struct Voice {
    pub listen: std::net::SocketAddr,
    /// Whether it carries cameras too, and past how many bytes per second of them senders are told to slow down.
    pub video: bool,
    pub video_budget: usize,
}

/// Serves `core` to games until something fails. Your program makes the Core: it says who its players are
/// ([`lobby::Core::with_players`]) and what its game adds ([`lobby::GameRules`]), and keeps the Core's roster and bans
/// ([`lobby::players`]). The TURN credentials the Core tells games are
/// [`lobby::ice`]'s.
pub async fn serve_core(core: lobby::Core, games: gateway::GatewayConfig, voice: Option<Voice>) -> Result<(), Box<dyn Error>> {
    let rooms = Arc::new(VoiceRooms(core.clone()));
    let voice = match voice {
        Some(v) => {
            let sock = tokio::net::UdpSocket::bind(v.listen).await.map_err(|e| format!("voice relay on {}: {e}", v.listen))?;
            gateway::log::line(format!("voice relay on {} (udp)", v.listen));
            Some((sock, v))
        }
        None => None,
    };
    let stats_secs = std::env::var(product::get().env("VOICE_STATS")).ok().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    let voice = async move {
        match voice {
            Some((sock, v)) => gateway::voice::run(sock, rooms, gateway::voice::Options { video: v.video, video_budget: v.video_budget, stats_secs }).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        r = gateway::serve(games, Arc::new(Adapter(core))) => r?,
        r = voice => r?,
    }
    Ok(())
}

/// A certificate and its key (PEM) for the hosts `names` ([`lobby::GameRules::host_names`]: a game still asks for the
/// official names, its patch redirects the connection), and for this computer. Same profile as the built-in
/// certificate: RSA 2048, self-signed, its own CA. `title` is what it is called.
pub fn certificate(names: &[String], title: &str) -> Result<(String, String), Box<dyn Error>> {
    use rsa::pkcs8::EncodePrivateKey;
    let key = rsa::RsaPrivateKey::new(&mut rand::rngs::OsRng, 2048)?;
    let der = key.to_pkcs8_der()?;
    let pkcs8 = rustls_pki_types::PrivatePkcs8KeyDer::from(der.as_bytes().to_vec());
    let kp = rcgen::KeyPair::from_pkcs8_der_and_sign_algo(&pkcs8, &rcgen::PKCS_RSA_SHA256)?;
    let names: Vec<String> = names.iter().cloned().chain(["localhost".to_owned()]).collect();
    let mut p = rcgen::CertificateParams::new(names)?;
    p.distinguished_name = rcgen::DistinguishedName::new();
    p.distinguished_name.push(rcgen::DnType::CommonName, title);
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let now = time::OffsetDateTime::now_utc();
    p.not_before = now - time::Duration::days(1);
    p.not_after = now + time::Duration::days(3650);
    let cert = p.self_signed(&kp)?;
    Ok((cert.pem(), kp.serialize_pem()))
}
