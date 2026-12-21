//! The part of WebAuthn a passkey sign-in needs, without OpenSSL: a small
//! CBOR reader, authenticator data and COSE key parsing, and signature
//! checks for ES256, EdDSA and RS256. Attestation is not checked ("none"):
//! for a forum of friends, which device made the key doesn't matter.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

pub fn b64(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

pub fn unb64(s: &str) -> Result<Vec<u8>, String> {
    URL_SAFE_NO_PAD
        .decode(s.trim_end_matches('='))
        .map_err(|_| "bad base64".to_string())
}

pub const ES256: i64 = -7;
pub const EDDSA: i64 = -8;
pub const RS256: i64 = -257;

// ---------------------------------------------------------------- CBOR

#[derive(Debug, Clone, PartialEq)]
pub enum Cbor {
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Cbor>),
    Map(Vec<(Cbor, Cbor)>),
    Bool(bool),
    Null,
}

impl Cbor {
    pub fn get(&self, key: &Cbor) -> Option<&Cbor> {
        match self {
            Cbor::Map(m) => m.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    pub fn get_int(&self, k: i128) -> Option<&Cbor> {
        self.get(&Cbor::Int(k))
    }
    pub fn get_text(&self, k: &str) -> Option<&Cbor> {
        self.get(&Cbor::Text(k.into()))
    }
    pub fn bytes(&self) -> Option<&[u8]> {
        match self {
            Cbor::Bytes(b) => Some(b),
            _ => None,
        }
    }
    pub fn int(&self) -> Option<i128> {
        match self {
            Cbor::Int(i) => Some(*i),
            _ => None,
        }
    }
}

/// Reads one CBOR item; returns it and the bytes after it.
pub fn cbor(input: &[u8]) -> Result<(Cbor, &[u8]), String> {
    cbor_depth(input, 0)
}

fn cbor_depth(input: &[u8], depth: u32) -> Result<(Cbor, &[u8]), String> {
    if depth > 16 {
        return Err("CBOR nested too deeply".into());
    }
    let (&first, rest) = input.split_first().ok_or("CBOR ended early")?;
    let major = first >> 5;
    let info = first & 0x1f;
    let (arg, mut rest): (u64, &[u8]) = match info {
        0..=23 => (u64::from(info), rest),
        24..=27 => {
            let n = 1usize << (info - 24);
            if rest.len() < n {
                return Err("CBOR ended early".into());
            }
            let mut v = 0u64;
            for b in &rest[..n] {
                v = (v << 8) | u64::from(*b);
            }
            (v, &rest[n..])
        }
        _ => return Err("indefinite CBOR lengths aren't supported".into()),
    };
    let take = |rest: &[u8], n: u64| -> Result<(Vec<u8>, usize), String> {
        let n = usize::try_from(n).map_err(|_| "CBOR too long")?;
        if rest.len() < n {
            return Err("CBOR ended early".into());
        }
        Ok((rest[..n].to_vec(), n))
    };
    let item = match major {
        0 => Cbor::Int(i128::from(arg)),
        1 => Cbor::Int(-1 - i128::from(arg)),
        2 => {
            let (b, n) = take(rest, arg)?;
            rest = &rest[n..];
            Cbor::Bytes(b)
        }
        3 => {
            let (b, n) = take(rest, arg)?;
            rest = &rest[n..];
            Cbor::Text(String::from_utf8(b).map_err(|_| "CBOR text isn't UTF-8")?)
        }
        4 => {
            if arg > 1024 {
                return Err("CBOR array too long".into());
            }
            let mut v = Vec::new();
            for _ in 0..arg {
                let (x, r) = cbor_depth(rest, depth + 1)?;
                v.push(x);
                rest = r;
            }
            Cbor::Array(v)
        }
        5 => {
            if arg > 1024 {
                return Err("CBOR map too long".into());
            }
            let mut v = Vec::new();
            for _ in 0..arg {
                let (k, r) = cbor_depth(rest, depth + 1)?;
                let (x, r) = cbor_depth(r, depth + 1)?;
                v.push((k, x));
                rest = r;
            }
            Cbor::Map(v)
        }
        6 => return cbor_depth(rest, depth + 1), // a tag: ignore it
        7 => match info {
            20 => Cbor::Bool(false),
            21 => Cbor::Bool(true),
            22 | 23 => Cbor::Null,
            _ => return Err("CBOR floats aren't supported".into()),
        },
        _ => unreachable!(),
    };
    Ok((item, rest))
}

// ---------------------------------------------------------------- data

#[derive(Debug, Clone, PartialEq)]
pub struct AuthData {
    pub rp_id_hash: [u8; 32],
    pub user_present: bool,
    pub user_verified: bool,
    pub sign_count: u32,
    /// Set when registering: (credential id, COSE public key bytes).
    pub credential: Option<(Vec<u8>, Vec<u8>)>,
}

pub fn auth_data(b: &[u8]) -> Result<AuthData, String> {
    if b.len() < 37 {
        return Err("authenticator data is too short".into());
    }
    let mut rp_id_hash = [0u8; 32];
    rp_id_hash.copy_from_slice(&b[..32]);
    let flags = b[32];
    let sign_count = u32::from_be_bytes([b[33], b[34], b[35], b[36]]);
    let credential = if flags & 0x40 != 0 {
        let rest = &b[37..];
        if rest.len() < 18 {
            return Err("credential data is too short".into());
        }
        let len = usize::from(u16::from_be_bytes([rest[16], rest[17]]));
        let rest = &rest[18..];
        if rest.len() < len {
            return Err("credential id is cut off".into());
        }
        let id = rest[..len].to_vec();
        let key_start = &rest[len..];
        let (_, after) = cbor(key_start)?;
        let key = key_start[..key_start.len() - after.len()].to_vec();
        Some((id, key))
    } else {
        None
    };
    Ok(AuthData {
        rp_id_hash,
        user_present: flags & 0x01 != 0,
        user_verified: flags & 0x04 != 0,
        sign_count,
        credential,
    })
}

/// The authenticator data inside a registration's attestation object.
pub fn attestation_auth_data(attestation_object: &[u8]) -> Result<Vec<u8>, String> {
    let (obj, _) = cbor(attestation_object)?;
    obj.get_text("authData")
        .and_then(Cbor::bytes)
        .map(<[u8]>::to_vec)
        .ok_or_else(|| "no authenticator data".into())
}

/// The COSE algorithm of a public key, if it's one we can check.
pub fn key_alg(cose: &[u8]) -> Result<i64, String> {
    let (k, _) = cbor(cose)?;
    let alg = k
        .get_int(3)
        .and_then(Cbor::int)
        .ok_or("key has no algorithm")?;
    let alg = i64::try_from(alg).map_err(|_| "odd algorithm")?;
    match alg {
        ES256 | EDDSA | RS256 => Ok(alg),
        _ => Err(format!("unsupported key algorithm {alg}")),
    }
}

/// What clientDataJSON must say.
pub struct Expect<'a> {
    pub kind: &'a str,
    pub challenge: &'a str,
    pub origin: &'a str,
}

pub fn check_client_data(client_data_json: &[u8], e: &Expect<'_>) -> Result<(), String> {
    let v: serde_json::Value =
        serde_json::from_slice(client_data_json).map_err(|_| "client data isn't JSON")?;
    let field = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("");
    if field("type") != e.kind {
        return Err("wrong ceremony type".into());
    }
    if field("challenge") != e.challenge {
        return Err("the challenge doesn't match".into());
    }
    if field("origin") != e.origin {
        return Err(format!("unexpected origin {}", field("origin")));
    }
    Ok(())
}

pub fn rp_id_hash(rp_id: &str) -> [u8; 32] {
    Sha256::digest(rp_id.as_bytes()).into()
}

/// Checks a sign-in assertion's signature over authData ‖ SHA-256(clientData).
pub fn verify(
    cose: &[u8],
    auth_data: &[u8],
    client_data_json: &[u8],
    sig: &[u8],
) -> Result<(), String> {
    let mut msg = auth_data.to_vec();
    msg.extend_from_slice(&Sha256::digest(client_data_json));
    let (k, _) = cbor(cose)?;
    let b = |label: i128| {
        k.get_int(label)
            .and_then(Cbor::bytes)
            .ok_or("key is missing a part")
    };
    match key_alg(cose)? {
        ES256 => {
            use p256::ecdsa::signature::Verifier;
            let (x, y) = (b(-2)?, b(-3)?);
            if x.len() != 32 || y.len() != 32 {
                return Err("bad P-256 key".into());
            }
            let mut sec1 = vec![4u8];
            sec1.extend_from_slice(x);
            sec1.extend_from_slice(y);
            let key =
                p256::ecdsa::VerifyingKey::from_sec1_bytes(&sec1).map_err(|_| "bad P-256 key")?;
            let sig =
                p256::ecdsa::Signature::from_der(sig).map_err(|_| "bad signature encoding")?;
            key.verify(&msg, &sig)
                .map_err(|_| "signature doesn't verify".into())
        }
        EDDSA => {
            use ed25519_dalek::Verifier;
            let x: [u8; 32] = b(-2)?.try_into().map_err(|_| "bad Ed25519 key")?;
            let key = ed25519_dalek::VerifyingKey::from_bytes(&x).map_err(|_| "bad Ed25519 key")?;
            let sig: [u8; 64] = sig.try_into().map_err(|_| "bad signature length")?;
            key.verify(&msg, &ed25519_dalek::Signature::from_bytes(&sig))
                .map_err(|_| "signature doesn't verify".into())
        }
        RS256 => rsa_pkcs1_sha256(b(-1)?, b(-2)?, &msg, sig),
        _ => Err("unsupported key".into()),
    }
}

/// RSASSA-PKCS1-v1_5 with SHA-256, verification only (public values).
fn rsa_pkcs1_sha256(n: &[u8], e: &[u8], msg: &[u8], sig: &[u8]) -> Result<(), String> {
    use num_bigint::BigUint;
    let n_int = BigUint::from_bytes_be(n);
    let k = n.iter().skip_while(|b| **b == 0).count();
    if !(256..=512).contains(&k) {
        return Err("RSA key size not accepted".into());
    }
    // Real keys use 65537. A huge exponent would make every check slow.
    if e.len() > 8 {
        return Err("RSA exponent not accepted".into());
    }
    if sig.len() != k {
        return Err("bad RSA signature length".into());
    }
    let s = BigUint::from_bytes_be(sig);
    if s >= n_int {
        return Err("bad RSA signature".into());
    }
    let m = s.modpow(&BigUint::from_bytes_be(e), &n_int).to_bytes_be();
    let mut em = vec![0u8; k - m.len()];
    em.extend_from_slice(&m);
    // EM = 00 01 FF..FF 00 DigestInfo(SHA-256) hash
    const PREFIX: [u8; 19] = [
        0x30, 0x31, 0x30, 0x0d, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01,
        0x05, 0x00, 0x04, 0x20,
    ];
    let hash = Sha256::digest(msg);
    let t_len = PREFIX.len() + hash.len();
    let mut expected = vec![0x00, 0x01];
    expected.extend(std::iter::repeat_n(0xff, k - t_len - 3));
    expected.push(0x00);
    expected.extend_from_slice(&PREFIX);
    expected.extend_from_slice(&hash);
    if em == expected {
        Ok(())
    } else {
        Err("signature doesn't verify".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use p256::ecdsa::signature::Signer;

    fn cbor_bytes(b: &[u8]) -> Vec<u8> {
        let mut v = vec![0x58, b.len() as u8];
        v.extend_from_slice(b);
        v
    }

    /// A COSE ES256 key: {1: 2, 3: -7, -1: 1, -2: x, -3: y}.
    fn cose_es256(key: &p256::ecdsa::VerifyingKey) -> Vec<u8> {
        let p = key.to_sec1_point(false);
        let mut v = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21];
        v.extend(cbor_bytes(p.x().unwrap()));
        v.push(0x22);
        v.extend(cbor_bytes(p.y().unwrap()));
        v
    }

    #[test]
    fn cbor_basics() {
        let (v, rest) =
            cbor(&[0xa2, 0x01, 0x02, 0x63, b'a', b'b', b'c', 0x38, 0x18, 0xff]).unwrap();
        assert_eq!(rest, &[0xff]);
        assert_eq!(v.get_int(1), Some(&Cbor::Int(2)));
        assert_eq!(v.get_text("abc"), Some(&Cbor::Int(-25)));
        assert!(cbor(&[0x5f]).is_err());
        assert!(cbor(&[0x58, 0x05, 1]).is_err());
        assert!(cbor(&[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn es256_round_trip() {
        let sk = p256::ecdsa::SigningKey::from_slice(&[7u8; 32]).unwrap();
        let cose = cose_es256(sk.verifying_key());
        assert_eq!(key_alg(&cose).unwrap(), ES256);

        // Registration-style authenticator data with the credential in it.
        let mut ad = rp_id_hash("forum.test").to_vec();
        ad.push(0x45); // UP | UV | AT
        ad.extend_from_slice(&0u32.to_be_bytes());
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&3u16.to_be_bytes());
        ad.extend_from_slice(&[9, 9, 9]);
        ad.extend_from_slice(&cose);
        let parsed = auth_data(&ad).unwrap();
        assert!(parsed.user_present && parsed.user_verified);
        assert_eq!(parsed.credential, Some((vec![9, 9, 9], cose.clone())));

        let client = br#"{"type":"webauthn.get","challenge":"abc","origin":"http://forum.test"}"#;
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(client));
        let sig: p256::ecdsa::Signature = sk.sign(&msg);
        let der = sig.to_der();
        verify(&cose, &ad, client, der.as_bytes()).unwrap();
        assert!(verify(&cose, &ad, b"{}", der.as_bytes()).is_err());
        check_client_data(
            client,
            &Expect {
                kind: "webauthn.get",
                challenge: "abc",
                origin: "http://forum.test",
            },
        )
        .unwrap();
        assert!(
            check_client_data(
                client,
                &Expect {
                    kind: "webauthn.get",
                    challenge: "abd",
                    origin: "http://forum.test"
                }
            )
            .is_err()
        );
        assert!(
            check_client_data(
                client,
                &Expect {
                    kind: "webauthn.get",
                    challenge: "abc",
                    origin: "http://evil.test"
                }
            )
            .is_err()
        );
    }

    #[test]
    fn eddsa_round_trip() {
        use ed25519_dalek::Signer;
        let sk = ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]);
        let mut cose = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21];
        cose.extend(cbor_bytes(sk.verifying_key().as_bytes()));
        let ad = [0u8; 37];
        let mut msg = ad.to_vec();
        msg.extend_from_slice(&Sha256::digest(b"cd"));
        let sig = sk.sign(&msg);
        verify(&cose, &ad, b"cd", &sig.to_bytes()).unwrap();
        assert!(verify(&cose, &ad, b"cx", &sig.to_bytes()).is_err());
    }

    #[test]
    fn rsa_known_vector() {
        // An openssl-made 2048-bit key (thrown away); only public values here.
        let n = hex::decode("b276c66e3f87602cdc837bf039a77c4ae232471a50e65442fe83eda8e89f1c029cf13055dbaede5396e55aa0f3564a9ab74bf52e3e7881b70d42c718b141b68358b0ce56a95f0b697b2ee0b6c01f12bd0756de413eb4dedf2a9a5e147cb1b19e1a3e975a2d1650454902bb78d96aa5c0c9f7b474a86430b90a44564a12a23880dd6d5e415c69982465355ae9dfaa5231b5548a8af2b6dff28891bd11e5a717c3290ab92e85c9a9b2b49b0874954897c626254b365b0d754427ae20f9ed3b84b9e62fe26b3292c793f6a50b6487202732cec25ae4fcf254d8600dbaaa9cd6c9a88f94eaff76a64707f88ebb74a3809694b58f6e120ffde96e70faac4c74246933").unwrap();
        let sig = hex::decode("677f256fd69c8db1798cf35209abefbded4eb290227678e064e5c7571014951b1e00875710a2e365dce5e4cccea690b157cbf9d6804f26c65a18d0ab9194dc8fff7346f094fdf03d4bc8fd7448801f302f4f4ee88b4dbdb6e6e511e73b5116a9c9441ed2741fb3ce07fcdee75891d8f8dd9099c038c0d81355df35d42983f6743f91d016e99cc83e07091ba0b9fa563a860af770f21208e3b360cb811fe2dced25c8269820fa6edb018ac0d80ae6842f36c46918884e57b5dc747470c01a8bed1102bad52d30e35889e7c68d1ae8cf24f066158711ba9c5bff3208d171b879a511d38be3d91ea896d700c25b0013ebcd6e5807342f3daaae64421e422c3957d4").unwrap();
        rsa_pkcs1_sha256(&n, &[1, 0, 1], b"authdata+clienthash", &sig).unwrap();
        assert!(rsa_pkcs1_sha256(&n, &[1, 0, 1], b"authdata+clienthasH", &sig).is_err());
        let mut bad = sig.clone();
        bad[100] ^= 1;
        assert!(rsa_pkcs1_sha256(&n, &[1, 0, 1], b"authdata+clienthash", &bad).is_err());
    }

    #[test]
    fn rsa_padding_is_checked() {
        // A tiny textbook key is refused by size before anything else.
        assert!(rsa_pkcs1_sha256(&[0xc5; 64], &[1, 0, 1], b"m", &[1; 64]).is_err());
    }

    #[test]
    fn base64url() {
        assert_eq!(b64(&[0xfb, 0xff]), "-_8");
        assert_eq!(unb64("-_8").unwrap(), vec![0xfb, 0xff]);
        assert_eq!(unb64("-_8=").unwrap(), vec![0xfb, 0xff]);
    }
}
