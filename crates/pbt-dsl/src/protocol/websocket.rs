//! WebSocket (RFC 6455) as a codec beneath a session (ADR 0034): the upgrade from HTTP, and frames, from the
//! client's side, and from the server's for an imitation that holds sessions (ADR 0048). It does no I/O: it is given the bytes read, says what they hold, and gives the bytes to
//! send. A protocol carried by WebSocket, such as `graphql-transport-ws`, sends and reads text through it.
//!
//! The key of the upgrade and the mask of the frames the client sends are fixed rather than random, so that
//! what is sent depends only on the test case. The service is not the framework's adversary.

/// The `Sec-WebSocket-Key` of every upgrade: sixteen bytes, in base64.
const KEY: &str = "cGJ0LWRzbC13ZWJzb2NrZQ==";

/// The mask of every frame the client sends.
const MASK: [u8; 4] = *b"pbt!";

/// What the bytes read hold.
#[derive(Debug, Clone, PartialEq)]
pub enum Frame {
    /// The service accepted the upgrade.
    Upgraded,
    /// The service answered the upgrade with something other than `101 Switching Protocols`.
    Refused {
        status: u16,
    },
    Text(String),
    Binary(Vec<u8>),
    /// The service closed the WebSocket, with the code and the reason it gave, if any.
    Close {
        code: Option<u16>,
        reason: String,
    },
    /// Bytes to send back: a pong for a ping, or the reply to a close.
    Send(Vec<u8>),
    /// Something that is not WebSocket, after which nothing more is read.
    Broken(String),
}

#[derive(Debug, PartialEq)]
enum State {
    Upgrading,
    Open,
    Done,
}

/// The GUID that a server's `Sec-WebSocket-Accept` hashes with the client's key.
const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

/// One WebSocket, from the client's side or the server's.
pub struct WebSocket {
    state: State,
    /// Whether this is the server's side, which sends frames unmasked.
    server: bool,
    /// Bytes read and not yet understood.
    buffer: Vec<u8>,
    /// The opcode and the payload so far of a message that came in fragments.
    fragments: Option<(u8, Vec<u8>)>,
}

impl WebSocket {
    /// A WebSocket and the request that asks the service to upgrade to it, at `path`, with `subprotocol`
    /// and the headers given.
    pub fn handshake(
        path: &str,
        subprotocol: &str,
        headers: &[(String, String)],
    ) -> (WebSocket, Vec<u8>) {
        let mut all = vec![
            ("Sec-WebSocket-Key".to_string(), KEY.to_string()),
            ("Sec-WebSocket-Version".to_string(), "13".to_string()),
            (
                "Sec-WebSocket-Protocol".to_string(),
                subprotocol.to_string(),
            ),
        ];
        all.extend(headers.iter().cloned());
        let socket = WebSocket {
            state: State::Upgrading,
            server: false,
            buffer: Vec::new(),
            fragments: None,
        };
        (socket, pbt_http::encode_upgrade(path, "websocket", &all))
    }

    /// The server's side of a WebSocket whose upgrade it has accepted.
    pub fn accepted() -> WebSocket {
        WebSocket {
            state: State::Open,
            server: true,
            buffer: Vec::new(),
            fragments: None,
        }
    }

    /// What the bytes read hold, in order, given what was read before.
    pub fn read(&mut self, bytes: &[u8]) -> Vec<Frame> {
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            match self.state {
                State::Done => {
                    self.buffer.clear();
                    return out;
                }
                State::Upgrading => {
                    let Some(head) = pbt_http::response_head(&self.buffer) else {
                        return out;
                    };
                    self.buffer.drain(..head.len);
                    if head.status == 101 {
                        self.state = State::Open;
                        out.push(Frame::Upgraded);
                    } else {
                        self.state = State::Done;
                        out.push(Frame::Refused {
                            status: head.status,
                        });
                    }
                }
                State::Open => match self.frame() {
                    Some(frame) => out.extend(frame),
                    None => return out,
                },
            }
        }
    }

    /// The next frame in the buffer, once all of it has been read, and what it means: nothing yet for a
    /// fragment of a message.
    fn frame(&mut self) -> Option<Option<Frame>> {
        let b = &self.buffer;
        if b.len() < 2 {
            return None;
        }
        let fin = b[0] & 0x80 != 0;
        let opcode = b[0] & 0x0f;
        let masked = b[1] & 0x80 != 0;
        let (len, mut at) = match b[1] & 0x7f {
            126 => {
                if b.len() < 4 {
                    return None;
                }
                (u16::from_be_bytes([b[2], b[3]]) as usize, 4)
            }
            127 => {
                if b.len() < 10 {
                    return None;
                }
                let n = u64::from_be_bytes(b[2..10].try_into().expect("8 bytes"));
                (usize::try_from(n).unwrap_or(usize::MAX), 10)
            }
            n => (n as usize, 2),
        };
        let mask = if masked {
            if b.len() < at + 4 {
                return None;
            }
            at += 4;
            Some([b[at - 4], b[at - 3], b[at - 2], b[at - 1]])
        } else {
            None
        };
        if b.len() - at < len {
            return None;
        }
        let mut payload = b[at..at + len].to_vec();
        if let Some(m) = mask {
            for (i, byte) in payload.iter_mut().enumerate() {
                *byte ^= m[i % 4];
            }
        }
        self.buffer.drain(..at + len);
        Some(match opcode {
            0 => {
                let Some((first, mut so_far)) = self.fragments.take() else {
                    return Some(Some(self.broken("a continuation with nothing to continue")));
                };
                so_far.extend(payload);
                if fin {
                    Some(message(first, so_far))
                } else {
                    self.fragments = Some((first, so_far));
                    None
                }
            }
            1 | 2 if !fin => {
                self.fragments = Some((opcode, payload));
                None
            }
            1 | 2 => Some(message(opcode, payload)),
            8 => {
                self.state = State::Done;
                let code =
                    (payload.len() >= 2).then(|| u16::from_be_bytes([payload[0], payload[1]]));
                let reason =
                    String::from_utf8_lossy(payload.get(2..).unwrap_or_default()).into_owned();
                return Some(Some(Frame::Close { code, reason }));
            }
            9 => Some(Frame::Send(self.encode(10, &payload))),
            10 => None,
            other => Some(self.broken(&format!("a frame with the unknown opcode {other}"))),
        })
    }

    fn broken(&mut self, why: &str) -> Frame {
        self.state = State::Done;
        Frame::Broken(format!("the WebSocket sent {why}"))
    }

    /// The bytes of a text message.
    pub fn text(&self, text: &str) -> Vec<u8> {
        self.encode(1, text.as_bytes())
    }

    /// The bytes of a binary message.
    pub fn binary(&self, data: &[u8]) -> Vec<u8> {
        self.encode(2, data)
    }

    /// The bytes of a close, with its code and reason.
    pub fn close(&self, code: u16, reason: &str) -> Vec<u8> {
        let mut payload = code.to_be_bytes().to_vec();
        payload.extend_from_slice(reason.as_bytes());
        self.encode(8, &payload)
    }

    /// A frame this side sends: final, and masked from the client.
    fn encode(&self, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mask = if self.server { 0 } else { 0x80 };
        let mut out = vec![0x80 | opcode];
        match payload.len() {
            n @ 0..=125 => out.push(mask | n as u8),
            n @ 126..=0xffff => {
                out.push(mask | 126);
                out.extend_from_slice(&(n as u16).to_be_bytes());
            }
            n => {
                out.push(mask | 127);
                out.extend_from_slice(&(n as u64).to_be_bytes());
            }
        }
        if self.server {
            out.extend_from_slice(payload);
        } else {
            out.extend_from_slice(&MASK);
            out.extend(payload.iter().enumerate().map(|(i, b)| b ^ MASK[i % 4]));
        }
        out
    }
}

/// The server's answer to an upgrade whose `Sec-WebSocket-Key` is `key`: `101 Switching Protocols`, with
/// `headers` besides the upgrade's own.
pub fn accept(key: &str, headers: &[(String, String)]) -> Vec<u8> {
    let digest = ring::digest::digest(
        &ring::digest::SHA1_FOR_LEGACY_USE_ONLY,
        format!("{key}{GUID}").as_bytes(),
    );
    let mut out = String::from(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n",
    );
    out.push_str(&format!(
        "Sec-WebSocket-Accept: {}\r\n",
        pbt_lambda::base64::encode(digest.as_ref())
    ));
    for (name, value) in headers {
        out.push_str(&format!("{name}: {value}\r\n"));
    }
    out.push_str("\r\n");
    out.into_bytes()
}

/// A message, once all of it has been read.
fn message(opcode: u8, payload: Vec<u8>) -> Frame {
    if opcode == 1 {
        match String::from_utf8(payload) {
            Ok(text) => Frame::Text(text),
            Err(e) => Frame::Binary(e.into_bytes()),
        }
    } else {
        Frame::Binary(payload)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame as a service sends it: final and unmasked.
    fn from_service(opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![0x80 | opcode];
        if payload.len() < 126 {
            out.push(payload.len() as u8);
        } else {
            out.push(126);
            out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(payload);
        out
    }

    fn upgraded() -> WebSocket {
        let (mut ws, _) = WebSocket::handshake("/graphql", "graphql-transport-ws", &[]);
        let answer = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\n\r\n";
        assert_eq!(ws.read(answer.as_bytes()), [Frame::Upgraded]);
        ws
    }

    #[test]
    fn asks_to_upgrade_with_the_subprotocol() {
        let (_, request) = WebSocket::handshake(
            "/graphql",
            "graphql-transport-ws",
            &[("Authorization".into(), "Bearer ada".into())],
        );
        let request = String::from_utf8(request).unwrap();
        assert!(request.starts_with("GET /graphql HTTP/1.1\r\n"));
        assert!(request.contains("Upgrade: websocket\r\n"));
        assert!(request.contains("Sec-WebSocket-Protocol: graphql-transport-ws\r\n"));
        assert!(request.ends_with("Authorization: Bearer ada\r\n\r\n"));
    }

    #[test]
    fn reads_messages_across_reads_and_in_fragments() {
        let mut ws = upgraded();
        let long = "x".repeat(300);
        let frame = from_service(1, long.as_bytes());
        assert_eq!(ws.read(&frame[..100]), []);
        assert_eq!(ws.read(&frame[100..]), [Frame::Text(long)]);

        let mut first = from_service(1, b"he");
        first[0] &= 0x7f;
        let rest = from_service(0, b"llo");
        assert_eq!(ws.read(&first), []);
        assert_eq!(ws.read(&rest), [Frame::Text("hello".into())]);
    }

    #[test]
    fn answers_a_ping_and_reads_a_close() {
        let mut ws = upgraded();
        let Frame::Send(pong) = &ws.read(&from_service(9, b"hi"))[0] else {
            panic!("a pong")
        };
        assert_eq!(pong[0], 0x8a);
        assert_eq!(pong[1], 0x82);
        let unmasked: Vec<u8> = pong[6..]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ MASK[i % 4])
            .collect();
        assert_eq!(unmasked, b"hi");

        let mut close = 4403u16.to_be_bytes().to_vec();
        close.extend_from_slice(b"Forbidden");
        assert_eq!(
            ws.read(&from_service(8, &close)),
            [Frame::Close {
                code: Some(4403),
                reason: "Forbidden".into()
            }]
        );
        assert_eq!(ws.read(&from_service(1, b"after")), []);
    }

    #[test]
    fn a_refused_upgrade_is_reported() {
        let (mut ws, _) = WebSocket::handshake("/graphql", "graphql-transport-ws", &[]);
        assert_eq!(
            ws.read(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n"),
            [Frame::Refused { status: 404 }]
        );
    }

    #[test]
    fn the_server_accepts_with_the_key_s_hash_and_sends_unmasked() {
        // RFC 6455's own example.
        let answer = String::from_utf8(accept("dGhlIHNhbXBsZSBub25jZQ==", &[])).unwrap();
        assert!(answer.starts_with("HTTP/1.1 101 Switching Protocols\r\n"));
        assert!(answer.contains("Sec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n"));
        let mut server = WebSocket::accepted();
        assert_eq!(server.text("hi"), [0x81, 0x02, b'h', b'i']);
        let client = upgraded();
        assert_eq!(
            server.read(&client.text("hello")),
            [Frame::Text("hello".into())]
        );
        assert_eq!(
            server.read(&client.close(1000, "")),
            [Frame::Close {
                code: Some(1000),
                reason: String::new()
            }]
        );
    }

    #[test]
    fn masks_what_the_client_sends() {
        let ws = upgraded();
        let frame = ws.text("hi");
        assert_eq!(&frame[..2], &[0x81, 0x82]);
        assert_eq!(&frame[2..6], &MASK);
        assert_eq!(frame[6] ^ MASK[0], b'h');
    }
}
