//! TLS for the imitations a specification puts at an `https://` address (ADR 0049).
//!
//! For each run the framework makes a certificate authority whose key never leaves the host, and adds its
//! certificate to the trust store of every VM. Each imitation at an `https://` address is served with a
//! certificate for its host, signed by that authority, so a service that checks certificates as it does
//! against AWS trusts the imitation without a change. The imitation itself still sees only decoded
//! requests (ADR 0037): the framework ends TLS before them.
//!
//! The certificates are valid from 2000 to 2100, so that a test case's clock, which starts in 2030 and
//! moves (ADR 0020), never makes one invalid.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;

use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, KeyPair,
    KeyUsagePurpose,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};

/// The authority's name, as a certificate's issuer shows it.
const NAME: &str = "pbt test authority";

/// A certificate authority of one run.
pub struct Authority {
    certificate: rcgen::Certificate,
    key: KeyPair,
}

impl Authority {
    /// A new authority, with a key of its own.
    pub fn new() -> io::Result<Authority> {
        let mut params = CertificateParams::new(Vec::<String>::new()).map_err(other)?;
        params.distinguished_name.push(DnType::CommonName, NAME);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];
        valid_for_every_clock(&mut params);
        let key = KeyPair::generate().map_err(other)?;
        let certificate = params.self_signed(&key).map_err(other)?;
        Ok(Authority { certificate, key })
    }

    /// The authority's certificate, in PEM: what a VM's trust store gets.
    pub fn pem(&self) -> String {
        self.certificate.pem()
    }

    /// A server for `names`, host names or IPv4 addresses, each of which may be a wildcard such as
    /// `*.execute-api.test`, with a certificate of its own signed by the authority.
    pub fn server(&self, names: &[String]) -> io::Result<Server> {
        let mut params = CertificateParams::new(names.to_vec()).map_err(other)?;
        params.distinguished_name.push(
            DnType::CommonName,
            names.first().cloned().unwrap_or_default(),
        );
        params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        valid_for_every_clock(&mut params);
        let key = KeyPair::generate().map_err(other)?;
        let certificate = params
            .signed_by(&key, &self.certificate, &self.key)
            .map_err(other)?;
        let chain: Vec<CertificateDer<'static>> =
            vec![certificate.der().clone(), self.certificate.der().clone()];
        let private = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let mut config =
            ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .map_err(other)?
                .with_no_client_auth()
                .with_single_cert(chain, private)
                .map_err(other)?;
        // The framework reads HTTP/1.1 only; a client that offers HTTP/2 is told so.
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Server {
            config: Arc::new(config),
        })
    }
}

fn valid_for_every_clock(params: &mut CertificateParams) {
    params.not_before = rcgen::date_time_ymd(2000, 1, 1);
    params.not_after = rcgen::date_time_ymd(2100, 1, 1);
}

fn other(e: impl std::fmt::Display) -> io::Error {
    io::Error::other(e.to_string())
}

/// Serves TLS with one certificate, on connections already accepted.
#[derive(Clone)]
pub struct Server {
    config: Arc<ServerConfig>,
}

impl Server {
    /// Completes the handshake on `stream`. Fails as the handshake does, such as when the client does not
    /// trust the authority, or speaks plain HTTP. A client that closes before it sends anything fails with
    /// `UnexpectedEof`; one that closes once it has begun, as Node does when it refuses the certificate
    /// without an alert, fails with `ConnectionAborted`.
    pub fn accept(&self, mut stream: TcpStream) -> io::Result<TlsStream> {
        let mut connection = ServerConnection::new(Arc::clone(&self.config)).map_err(other)?;
        let mut counted = Counted {
            stream: &mut stream,
            read: 0,
        };
        while connection.is_handshaking() {
            match connection.complete_io(&mut counted) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof && counted.read > 0 => {
                    return Err(io::Error::new(
                        io::ErrorKind::ConnectionAborted,
                        "the client closed the connection during the handshake, as one does that does not trust the certificate",
                    ));
                }
                Err(e) => return Err(e),
            }
        }
        Ok(TlsStream(StreamOwned::new(connection, stream)))
    }
}

/// A stream that counts what is read from it.
struct Counted<'a> {
    stream: &'a mut TcpStream,
    read: usize,
}

impl Read for Counted<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.stream.read(buf)?;
        self.read += n;
        Ok(n)
    }
}

impl Write for Counted<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.stream.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// A connection on which the handshake is complete.
pub struct TlsStream(StreamOwned<ServerConnection, TcpStream>);

impl TlsStream {
    /// How long a read waits, as `TcpStream::set_read_timeout`.
    pub fn set_read_timeout(&self, timeout: Option<std::time::Duration>) -> io::Result<()> {
        self.0.sock.set_read_timeout(timeout)
    }

    /// Tells the client nothing more is coming, and closes the writing side, as a server does after its
    /// answer.
    pub fn close(&mut self) -> io::Result<()> {
        self.0.conn.send_close_notify();
        self.0.flush()?;
        while self.0.conn.wants_write() {
            self.0.conn.write_tls(&mut self.0.sock)?;
        }
        self.0.sock.shutdown(Shutdown::Write)
    }
}

impl Read for TlsStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.0.read(buf) {
            // A client that closes without close_notify, as many do once they have the answer.
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
            other => other,
        }
    }
}

impl Write for TlsStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::ServerName;
    use rustls::{ClientConfig, ClientConnection, RootCertStore};
    use std::net::TcpListener;
    use std::thread;

    fn client(authority: &Authority) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots
            .add(authority.certificate.der().clone())
            .expect("the authority's certificate");
        Arc::new(
            ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }

    /// Sends `request` to a server for `names` as host `host`, and returns the answer, or the client's
    /// error.
    fn exchange(
        names: &[&str],
        host: &str,
        trusted: &Authority,
        serving: &Authority,
    ) -> Result<String, String> {
        let names: Vec<String> = names.iter().map(|n| n.to_string()).collect();
        let server = serving.server(&names).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let served = thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let Ok(mut tls) = server.accept(stream) else {
                return;
            };
            let mut buf = [0; 64];
            let n = tls.read(&mut buf).unwrap();
            tls.write_all(&buf[..n]).unwrap();
            tls.close().unwrap();
        });
        let name = ServerName::try_from(host.to_string()).unwrap();
        let mut connection = ClientConnection::new(client(trusted), name).unwrap();
        let mut sock = TcpStream::connect(addr).unwrap();
        let mut tls = rustls::Stream::new(&mut connection, &mut sock);
        let result = tls
            .write_all(b"hello")
            .and_then(|_| {
                let mut out = String::new();
                tls.read_to_string(&mut out).map(|_| out)
            })
            .map_err(|e| e.to_string());
        drop(sock);
        served.join().unwrap();
        result
    }

    #[test]
    fn a_client_that_trusts_the_authority_completes_the_exchange() {
        let a = Authority::new().unwrap();
        assert_eq!(
            exchange(
                &["sqs.eu-west-1.amazonaws.com"],
                "sqs.eu-west-1.amazonaws.com",
                &a,
                &a
            ),
            Ok("hello".to_string())
        );
    }

    #[test]
    fn a_wildcard_covers_the_hosts_under_it() {
        let a = Authority::new().unwrap();
        let names = ["execute-api.test", "*.execute-api.test"];
        assert_eq!(
            exchange(&names, "ws.execute-api.test", &a, &a),
            Ok("hello".to_string())
        );
        assert_eq!(
            exchange(&names, "execute-api.test", &a, &a),
            Ok("hello".to_string())
        );
    }

    #[test]
    fn another_host_or_another_authority_is_refused() {
        let a = Authority::new().unwrap();
        let b = Authority::new().unwrap();
        let wrong_host = exchange(&["sqs.test"], "events.test", &a, &a);
        assert!(
            wrong_host
                .as_ref()
                .is_err_and(|e| e.contains("not valid for name")),
            "{wrong_host:?}"
        );
        let wrong_authority = exchange(&["sqs.test"], "sqs.test", &a, &b);
        assert!(
            wrong_authority
                .as_ref()
                .is_err_and(|e| e.contains("invalid peer certificate")),
            "{wrong_authority:?}"
        );
    }

    #[test]
    fn the_certificate_is_pem() {
        let pem = Authority::new().unwrap().pem();
        assert!(pem.starts_with("-----BEGIN CERTIFICATE-----"), "{pem}");
    }
}
