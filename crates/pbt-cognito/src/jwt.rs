//! Tokens as Cognito writes them: JSON Web Tokens signed with RS256, by keys made from a seed, and the
//! forms a forged token takes (ADR 0049).

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use hmac::{Hmac, Mac};
use rand_chacha::ChaCha20Rng;
use rand_chacha::rand_core::SeedableRng;
use rsa::pkcs1v15::{Signature, SigningKey, VerifyingKey};
use rsa::pkcs8::{EncodePublicKey, LineEnding};
use rsa::sha2::{Digest, Sha256};
use rsa::signature::{SignatureEncoding, Signer, Verifier};
use rsa::traits::PublicKeyParts;
use rsa::{RsaPrivateKey, RsaPublicKey};
use serde_json::{Value as Json, json};

/// A signing key, made from its seed: the same seed gives the same key, in every run.
pub struct Key {
    private: RsaPrivateKey,
    /// The key's id, as a token's header and the keys' set name it.
    pub kid: String,
}

/// The keys made so far, by seed. Making an RSA key takes long enough that every test case cannot.
static KEYS: LazyLock<Mutex<HashMap<String, &'static Key>>> = LazyLock::new(Default::default);

/// The signatures made so far, by the header and claims they sign, which name the key; at most
/// `SIGNED_KEPT`, after which they are forgotten.
static SIGNED: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Default::default);
const SIGNED_KEPT: usize = 100_000;

/// The key made from `seed`.
pub fn key(seed: &str) -> &'static Key {
    if let Some(k) = KEYS.lock().expect("keys").get(seed) {
        return k;
    }
    let digest = Sha256::digest(seed.as_bytes());
    let mut rng = ChaCha20Rng::from_seed(digest.into());
    let private = RsaPrivateKey::new(&mut rng, 2048).expect("an RSA key");
    let kid = STANDARD.encode(Sha256::digest(format!("kid:{seed}").as_bytes()));
    let made: &'static Key = Box::leak(Box::new(Key { private, kid }));
    KEYS.lock()
        .expect("keys")
        .entry(seed.to_string())
        .or_insert(made)
}

impl Key {
    fn public(&self) -> RsaPublicKey {
        self.private.to_public_key()
    }

    /// The public key as a JSON Web Key, as a pool's `jwks.json` lists it.
    pub fn jwk(&self) -> Json {
        let public = self.public();
        json!({
            "alg": "RS256",
            "e": URL_SAFE_NO_PAD.encode(public.e().to_bytes_be()),
            "kid": self.kid,
            "kty": "RSA",
            "n": URL_SAFE_NO_PAD.encode(public.n().to_bytes_be()),
            "use": "sig",
        })
    }

    /// The public key in PEM, the secret of a token forged with HMAC.
    pub fn public_pem(&self) -> String {
        self.public()
            .to_public_key_pem(LineEnding::LF)
            .expect("a public key in PEM")
    }

    /// A token with `claims`, signed with RS256.
    pub fn sign(&self, claims: &Json) -> String {
        let header = json!({"kid": self.kid, "alg": "RS256"});
        let input = format!("{}.{}", part(&header), part(claims));
        // RS256 signs the same input the same way, and signing is slow, so a signature already made is
        // used again, as a search of the model signs the same sign-ins in many sequences (ADR 0078).
        if let Some(signature) = SIGNED.lock().expect("signatures").get(&input) {
            return format!("{input}.{signature}");
        }
        let signature = SigningKey::<Sha256>::new(self.private.clone()).sign(input.as_bytes());
        let signature = URL_SAFE_NO_PAD.encode(signature.to_bytes());
        let mut signed = SIGNED.lock().expect("signatures");
        if signed.len() >= SIGNED_KEPT {
            signed.clear();
        }
        signed.insert(input.clone(), signature.clone());
        format!("{input}.{signature}")
    }

    /// Whether `token`'s signature is this key's, over its header and claims as written.
    pub fn verifies(&self, token: &Token) -> bool {
        let Ok(signature) = Signature::try_from(token.signature.as_slice()) else {
            return false;
        };
        VerifyingKey::<Sha256>::new(self.public())
            .verify(token.input().as_bytes(), &signature)
            .is_ok()
    }
}

/// A JSON value as one part of a token: its compact JSON, base64url without padding.
fn part(value: &Json) -> String {
    URL_SAFE_NO_PAD.encode(value.to_string())
}

/// A token taken apart.
#[derive(Debug, Clone)]
pub struct Token {
    /// The header and claims as they are written in the token.
    pub header_part: String,
    pub claims_part: String,
    pub header: Json,
    pub claims: Json,
    pub signature: Vec<u8>,
}

impl Token {
    /// `text` as a token, if it is three parts whose first two are JSON objects.
    pub fn parse(text: &str) -> Option<Token> {
        let mut parts = text.split('.');
        let (h, c, s) = (parts.next()?, parts.next()?, parts.next()?);
        if parts.next().is_some() {
            return None;
        }
        let decode = |p: &str| URL_SAFE_NO_PAD.decode(p).ok();
        let header: Json = serde_json::from_slice(&decode(h)?).ok()?;
        let claims: Json = serde_json::from_slice(&decode(c)?).ok()?;
        let signature = decode(s)?;
        (header.is_object() && claims.is_object()).then(|| Token {
            header_part: h.to_string(),
            claims_part: c.to_string(),
            header,
            claims,
            signature,
        })
    }

    fn input(&self) -> String {
        format!("{}.{}", self.header_part, self.claims_part)
    }

    pub fn kid(&self) -> Option<&str> {
        self.header.get("kid").and_then(Json::as_str)
    }

    pub fn claim(&self, name: &str) -> Option<&Json> {
        self.claims.get(name)
    }

    /// The token with `claims` in place of its own, and its header and signature as they were: a claim
    /// changed after signing.
    pub fn with_claims(&self, claims: &Json) -> String {
        format!(
            "{}.{}.{}",
            self.header_part,
            part(claims),
            URL_SAFE_NO_PAD.encode(&self.signature)
        )
    }
}

/// A token with `alg: none` and no signature.
pub fn unsigned(kid: &str, claims: &Json) -> String {
    format!(
        "{}.{}.",
        part(&json!({"kid": kid, "alg": "none"})),
        part(claims)
    )
}

/// A token signed with HMAC-SHA256, with `secret` as the key.
pub fn hmac(kid: &str, claims: &Json, secret: &[u8]) -> String {
    let input = format!(
        "{}.{}",
        part(&json!({"kid": kid, "alg": "HS256"})),
        part(claims)
    );
    let mut mac = Hmac::<Sha256>::new_from_slice(secret).expect("any key length");
    mac.update(input.as_bytes());
    format!(
        "{input}.{}",
        URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
    )
}

/// A UUID made from `seed`, shaped as a random one (version 4), as Cognito's `sub` and `jti` are.
pub fn uuid(seed: &str) -> String {
    let mut b: [u8; 16] = Sha256::digest(seed.as_bytes())[..16]
        .try_into()
        .expect("16 bytes");
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// Text made from `seed`, `n` hexadecimal digits long.
pub fn digest_hex(seed: &str, n: usize) -> String {
    Sha256::digest(seed.as_bytes())
        .iter()
        .map(|x| format!("{x:02x}"))
        .collect::<String>()[..n]
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_made_from_its_seed() {
        let a = key("pool:eu-west-1_test:id");
        let b = key("pool:eu-west-1_test:id");
        assert!(std::ptr::eq(a, b));
        assert_eq!(a.jwk(), b.jwk());
        assert_ne!(a.kid, key("pool:eu-west-1_test:access").kid);
    }

    #[test]
    fn a_signed_token_verifies_and_one_changed_does_not() {
        let k = key("pool:eu-west-1_test:id");
        let token = k.sign(&json!({"sub": "a", "exp": 1}));
        let parsed = Token::parse(&token).unwrap();
        assert!(k.verifies(&parsed));
        assert_eq!(parsed.kid(), Some(k.kid.as_str()));
        let changed = parsed.with_claims(&json!({"sub": "a", "exp": 2}));
        assert!(!k.verifies(&Token::parse(&changed).unwrap()));
        assert!(!key("pool:eu-west-1_test:access").verifies(&parsed));
    }

    #[test]
    fn a_uuid_is_shaped_as_a_random_one() {
        let u = uuid("x");
        assert_eq!(u.len(), 36);
        assert_eq!(&u[14..15], "4");
        assert_eq!(u, uuid("x"));
        assert_ne!(u, uuid("y"));
    }
}
