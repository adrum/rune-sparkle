//! EdDSA (Ed25519) signatures, compatible with Sparkle's and WinSparkle's.
//!
//! An update's `sparkle:edSignature` is the base64 Ed25519 signature of the
//! file's raw bytes. The public key is the base64 of its 32 bytes, the value
//! Sparkle's `generate_keys` prints and apps put in `SUPublicEDKey`. Keys,
//! signatures and signed feeds made with Sparkle's `generate_keys`,
//! `sign_update` and `generate_appcast` verify here, and the other way round.
//!
//! DSA signatures (`sparkle:dsaSignature`) are deprecated in both projects
//! and are never accepted: an update has to carry an EdDSA signature.

use std::path::Path;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ed25519_dalek::{Signature, VerifyingKey};

use crate::error::{Error, Result};

/// The public half of an update-signing key.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.to_base64())
    }
}

impl PublicKey {
    /// Reads a key in Sparkle's format: the base64 of its 32 bytes.
    pub fn from_base64(s: &str) -> Result<PublicKey> {
        let bytes = decode_exact::<32>(s.trim()).map_err(|e| Error::Key(format!("public key: {e}")))?;
        VerifyingKey::from_bytes(&bytes).map(PublicKey).map_err(|e| Error::Key(e.to_string()))
    }

    pub fn from_bytes(bytes: &[u8; 32]) -> Result<PublicKey> {
        VerifyingKey::from_bytes(bytes).map(PublicKey).map_err(|e| Error::Key(e.to_string()))
    }

    pub fn to_base64(&self) -> String {
        STANDARD.encode(self.0.as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        self.0.as_bytes()
    }

    /// Checks a base64 signature over `data`.
    pub fn verify(&self, data: &[u8], signature_base64: &str) -> Result<()> {
        let signature = parse_signature(signature_base64)?;
        self.0
            .verify_strict(data, &signature)
            .map_err(|_| Error::Signature("the signature doesn't match the file".into()))
    }

    /// Checks a base64 signature over a file's contents.
    pub fn verify_file(&self, path: &Path, signature_base64: &str) -> Result<()> {
        let data = std::fs::read(path).map_err(Error::io("reading the download", path))?;
        self.verify(&data, signature_base64)
    }
}

impl std::str::FromStr for PublicKey {
    type Err = Error;
    fn from_str(s: &str) -> Result<Self> {
        PublicKey::from_base64(s)
    }
}

fn parse_signature(signature_base64: &str) -> Result<Signature> {
    let s = signature_base64.trim();
    if s.is_empty() || s.len() > 1000 {
        return Err(Error::Signature("malformed EdDSA signature".into()));
    }
    let bytes = decode_exact::<64>(s).map_err(|e| Error::Signature(format!("EdDSA signature: {e}")))?;
    Ok(Signature::from_bytes(&bytes))
}

fn decode_exact<const N: usize>(s: &str) -> std::result::Result<[u8; N], String> {
    let bytes = STANDARD.decode(s).map_err(|e| format!("not valid base64 ({e})"))?;
    <[u8; N]>::try_from(bytes.as_slice()).map_err(|_| format!("expected {N} bytes, found {}", bytes.len()))
}

// ---------------------------------------------------------------------------
// Signed feeds (Sparkle 2.9): the appcast followed by
//
//   <!-- sparkle-signatures:
//   edSignature: <base64>
//   length: <bytes signed>
//   -->
//
// The signature covers every byte before the block.

const FEED_BLOCK_PREFIX: &[u8] = b"<!-- sparkle-signatures:\n";
const FEED_BLOCK_SUFFIX: &[u8] = b"-->";

/// An appcast split from its signature block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedFeed<'a> {
    /// The bytes the signature covers: everything before the block.
    pub content: &'a [u8],
    pub ed_signature: Option<String>,
    pub length: Option<u64>,
}

/// Splits a signed appcast. Returns `None` when there's no signature block.
pub fn split_signed_feed(data: &[u8]) -> Option<SignedFeed<'_>> {
    let start = rfind(data, FEED_BLOCK_PREFIX)?;
    let after = start + FEED_BLOCK_PREFIX.len();
    let end = after + find(&data[after..], FEED_BLOCK_SUFFIX)?;
    let block = std::str::from_utf8(&data[after..end]).ok()?;
    let mut feed = SignedFeed { content: &data[..start], ed_signature: None, length: None };
    for line in block.lines() {
        if let Some(sig) = line.strip_prefix("edSignature:") {
            feed.ed_signature = Some(sig.trim().to_string());
        } else if let Some(len) = line.strip_prefix("length:") {
            feed.length = len.trim().parse().ok();
        }
    }
    Some(feed)
}

/// How strictly to treat an appcast's own signature.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FeedSigning {
    /// Verify it when the feed is signed; accept unsigned feeds. Sparkle's
    /// default.
    #[default]
    VerifyIfSigned,
    /// Refuse feeds that aren't signed (Sparkle's `SURequireSignedFeed`).
    Require,
    /// Don't look at it.
    Ignore,
}

/// Verifies a feed against `key` per `policy`, returning the bytes to parse.
pub fn verify_feed<'a>(data: &'a [u8], key: &PublicKey, policy: FeedSigning) -> Result<&'a [u8]> {
    if policy == FeedSigning::Ignore {
        return Ok(split_signed_feed(data).map_or(data, |f| f.content));
    }
    let Some(feed) = split_signed_feed(data) else {
        return match policy {
            FeedSigning::Require => Err(Error::FeedSignature("the appcast isn't signed".into())),
            _ => Ok(data),
        };
    };
    let signature = feed
        .ed_signature
        .as_deref()
        .ok_or_else(|| Error::FeedSignature("the signature block has no edSignature".into()))?;
    if let Some(length) = feed.length
        && length != feed.content.len() as u64
    {
        return Err(Error::FeedSignature(format!(
            "{length} bytes were signed, but the appcast has {} before its signature",
            feed.content.len()
        )));
    }
    key.verify(feed.content, signature)
        .map_err(|_| Error::FeedSignature("the signature doesn't match the appcast".into()))?;
    Ok(feed.content)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn rfind(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).rposition(|w| w == needle)
}

// ---------------------------------------------------------------------------
// Signing, for tools.

#[cfg(feature = "sign")]
pub use signing::*;

#[cfg(feature = "sign")]
mod signing {
    use super::*;
    use ed25519_dalek::hazmat::{ExpandedSecretKey, raw_sign};
    use ed25519_dalek::{Sha512, SigningKey};

    /// A private update-signing key.
    ///
    /// Sparkle's `generate_keys -x` exports the base64 of the key's 32-byte
    /// seed. Keys made by Sparkle before 2.5 export 96 bytes instead: the
    /// expanded 64-byte private key and the 32-byte public key. Both load.
    pub struct PrivateKey {
        inner: Inner,
        public: VerifyingKey,
    }

    #[allow(clippy::large_enum_variant)]
    enum Inner {
        Seed(SigningKey),
        Expanded(Box<ExpandedSecretKey>),
    }

    impl PrivateKey {
        /// Makes a new random key.
        pub fn generate() -> Result<PrivateKey> {
            let mut seed = [0u8; 32];
            getrandom::fill(&mut seed).map_err(|e| Error::Key(format!("no randomness: {e}")))?;
            Ok(Self::from_seed(&seed))
        }

        pub fn from_seed(seed: &[u8; 32]) -> PrivateKey {
            let key = SigningKey::from_bytes(seed);
            PrivateKey { public: key.verifying_key(), inner: Inner::Seed(key) }
        }

        /// Reads Sparkle's exported private key: base64 of a 32-byte seed,
        /// or of the older 96-byte form. Whitespace is ignored.
        pub fn from_base64(s: &str) -> Result<PrivateKey> {
            let cleaned: String = s.chars().filter(|c| !c.is_whitespace()).collect();
            let bytes =
                STANDARD.decode(cleaned).map_err(|e| Error::Key(format!("private key: not valid base64 ({e})")))?;
            match bytes.len() {
                32 => Ok(Self::from_seed(bytes.as_slice().try_into().expect("32 bytes"))),
                96 => {
                    let expanded: [u8; 64] = bytes[..64].try_into().expect("64 bytes");
                    let public: [u8; 32] = bytes[64..].try_into().expect("32 bytes");
                    let esk = ExpandedSecretKey::from_bytes(&expanded);
                    let public = VerifyingKey::from_bytes(&public).map_err(|e| Error::Key(e.to_string()))?;
                    if VerifyingKey::from(&esk) != public {
                        return Err(Error::Key("the private and public halves of the key don't match".into()));
                    }
                    Ok(PrivateKey { inner: Inner::Expanded(Box::new(esk)), public })
                }
                n => Err(Error::Key(format!(
                    "private key must decode to 32 bytes (or 96 for the older format), not {n}"
                ))),
            }
        }

        /// The seed, base64: what `generate_keys -x` writes. `None` for a key
        /// in the older format, which has no seed.
        pub fn seed_base64(&self) -> Option<String> {
            match &self.inner {
                Inner::Seed(k) => Some(STANDARD.encode(k.to_bytes())),
                Inner::Expanded(_) => None,
            }
        }

        pub fn public_key(&self) -> PublicKey {
            PublicKey(self.public)
        }

        /// Signs `data`, returning the base64 signature.
        pub fn sign(&self, data: &[u8]) -> String {
            let signature = match &self.inner {
                Inner::Seed(k) => ed25519_dalek::Signer::sign(k, data),
                Inner::Expanded(esk) => raw_sign::<Sha512>(esk, data, &self.public),
            };
            STANDARD.encode(signature.to_bytes())
        }

        /// Signs a file, returning its signature and length.
        pub fn sign_file(&self, path: &Path) -> Result<(String, u64)> {
            let data = std::fs::read(path).map_err(Error::io("reading the file to sign", path))?;
            Ok((self.sign(&data), data.len() as u64))
        }

        /// Signs an appcast the way Sparkle's `sign_update` and
        /// `generate_appcast` do: any earlier signature block is dropped, the
        /// rest is signed, and a new block is appended.
        pub fn sign_feed(&self, appcast: &[u8]) -> Vec<u8> {
            let content = split_signed_feed(appcast).map_or(appcast, |f| f.content);
            let signature = self.sign(content);
            let mut out = content.to_vec();
            out.extend_from_slice(
                format!("<!-- sparkle-signatures:\nedSignature: {signature}\nlength: {}\n-->\n", content.len())
                    .as_bytes(),
            );
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // WinSparkle's test vectors (tests/eddsa.cpp).
    const WS_PUBLIC: &str = "G67rL6eZhgVbnl1nnphlrq7M3RuVXvaxqTqEexPcYAE=";
    const WS_PAYLOAD1: &[u8] = &[
        0x00, 0x01, 0x02, 0x03, 0x0d, 0x0a, 0x7f, 0x80, 0xfe, 0xff, b'W', b'i', b'n', b'S', b'p', b'a', b'r', b'k',
        b'l', b'e', 0x00,
    ];
    const WS_PAYLOAD1_SIG: &str =
        "hK57iDPc5XJMtPRRYu+P8hYeXzFU3cduE18jhYVkHkEm7jlkcxJo2/eoQoFe6ZJrxPDEBTIKoysMe5I5eQXmCg==";
    const WS_EMPTY_SIG: &str =
        "I/HmOs8NsFpNs0YWgPRaTb/xGy1/K6/xDpk1OtD83Q1qXDeaUDqMqAbWuk2OtA+6XaD5IybHMJNMne+XrfNMBg==";

    #[test]
    fn winsparkle_vectors() {
        let key = PublicKey::from_base64(WS_PUBLIC).unwrap();
        key.verify(WS_PAYLOAD1, WS_PAYLOAD1_SIG).unwrap();
        key.verify(b"", WS_EMPTY_SIG).unwrap();
        assert!(key.verify(b"", WS_PAYLOAD1_SIG).is_err());
        assert!(key.verify(&WS_PAYLOAD1[..20], WS_PAYLOAD1_SIG).is_err());
    }

    #[test]
    fn rfc8032_vectors() {
        let cases = [
            (
                "11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=",
                "5VZDAMNgrHKQhuLMgG6CioSHfx645dl02HPgZSJJAVVfuIIVkKM7rMYeOXAc+bRr0lv18FlbviRlUUFDjnoQCw==",
                &[][..],
            ),
            (
                "PUAXw+hDiVqStwqnTRt+vJyYLM8uxJaMwM1V8Sr0Zgw=",
                "kqAJqfDUyrhyDoILX2QlQKKye1QWUD+Ps3YiI+vbadoIWsHkPhWZbkWPNhPQ8R2MOHsurrQwKu6wDSkWErsMAA==",
                &[0x72][..],
            ),
            (
                "/FHNjmIYoaONpH7QAjDwWAgW7RO6MwOsXeuRFUiQgCU=",
                "YpHWV97sJAJIJ+acOr4BowzlSKKEdDpEXjaA19taw6wY/5tTjRbykK5n92CYTcZZSnwV6XFu0o3AJ77O6h7ECg==",
                &[0xaf, 0x82][..],
            ),
        ];
        for (key, sig, msg) in cases {
            PublicKey::from_base64(key).unwrap().verify(msg, sig).unwrap();
        }
    }

    #[test]
    fn rejects_malformed_signatures() {
        let key = PublicKey::from_base64(WS_PUBLIC).unwrap();
        assert!(key.verify(b"\0", "").is_err());
        // Truncated, and with trailing garbage (WinSparkle's cases).
        assert!(
            key.verify(b"\0", "hK57iDPc5XJMtPRRYu+P8hYeXzFU3cduE18jhYVkHkEm7jlkcxJo2/eoQoFe6ZJrxPDEBTIKoysMe5I5eQXm")
                .is_err()
        );
        assert!(
            key.verify(
                b"\0",
                "hK57iDPc5XJMtPRRYu+P8hYeXzFU3cduE18jhYVkHkEm7jlkcxJo2/eoQoFe6ZJrxPDEBTIKoysMe5I5eQXmCgA="
            )
            .is_err()
        );
        assert!(PublicKey::from_base64("AAAA").is_err());
    }

    #[test]
    fn splits_signed_feeds() {
        let data = b"<rss/>\n<!-- sparkle-signatures:\nedSignature: abc\nlength: 7\n-->\n";
        let feed = split_signed_feed(data).unwrap();
        assert_eq!(feed.content, b"<rss/>\n");
        assert_eq!(feed.ed_signature.as_deref(), Some("abc"));
        assert_eq!(feed.length, Some(7));
        assert!(split_signed_feed(b"<rss/>").is_none());
    }

    #[cfg(feature = "sign")]
    #[test]
    fn sign_and_verify_round_trip() {
        let key = PrivateKey::generate().unwrap();
        let public = key.public_key();
        let sig = key.sign(b"hello");
        public.verify(b"hello", &sig).unwrap();
        assert!(public.verify(b"hellO", &sig).is_err());

        let reloaded = PrivateKey::from_base64(&key.seed_base64().unwrap()).unwrap();
        assert_eq!(reloaded.public_key(), public);

        let feed = key.sign_feed(b"<rss></rss>\n");
        assert_eq!(verify_feed(&feed, &public, FeedSigning::Require).unwrap(), b"<rss></rss>\n");
        // Re-signing replaces the old block rather than stacking another.
        assert_eq!(key.sign_feed(&feed), feed);

        let mut tampered = feed.clone();
        tampered[1] = b'R';
        assert!(verify_feed(&tampered, &public, FeedSigning::VerifyIfSigned).is_err());
        assert!(verify_feed(b"<rss/>", &public, FeedSigning::Require).is_err());
        assert!(verify_feed(b"<rss/>", &public, FeedSigning::VerifyIfSigned).is_ok());
    }

    #[cfg(feature = "sign")]
    #[test]
    fn old_96_byte_keys() {
        use ed25519_dalek::Digest;
        // Sparkle's pre-2.5 keys store orlp/ed25519's private key: the
        // clamped SHA-512 of the seed, then the public key.
        let seed = [7u8; 32];
        let modern = PrivateKey::from_seed(&seed);
        let mut h: [u8; 64] = ed25519_dalek::Sha512::digest(seed).into();
        h[0] &= 248;
        h[31] &= 127;
        h[31] |= 64;
        let mut old = h.to_vec();
        old.extend_from_slice(modern.public_key().as_bytes());
        let old = PrivateKey::from_base64(&STANDARD.encode(&old)).unwrap();
        assert_eq!(old.public_key(), modern.public_key());
        assert!(old.seed_base64().is_none());
        // Ed25519 is deterministic, so both forms sign identically.
        assert_eq!(old.sign(b"data"), modern.sign(b"data"));
    }
}
