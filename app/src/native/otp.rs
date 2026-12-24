//! Two-factor codes (TOTP, RFC 6238). Accounts come from an `otpauth://totp/` link (what a setup QR code holds) or a
//! bare base32 key, and live in `%APPDATA%\pebl\codes.bin`, encrypted with DPAPI so only this Windows user can read
//! them. Secrets leave this module only as codes; nothing here is logged or traced.
use serde::{Deserialize, Serialize};
use std::path::Path;
use windows::Win32::{
    Foundation::{HLOCAL, LocalFree},
    Security::Cryptography::*,
};

const FILE: &str = "codes.bin";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Algo {
    Sha1,
    Sha256,
    Sha512,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Account {
    pub issuer: String,
    pub name: String,
    secret: Vec<u8>,
    digits: u32,
    period: u64,
    algo: Algo,
}

/// What a pasted or scanned text holds.
#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    Account(Account),
    /// A bare key: it still needs a name.
    Key(Vec<u8>),
}

impl Account {
    pub fn new(name: &str, secret: Vec<u8>) -> Account {
        Account { issuer: String::new(), name: name.trim().into(), secret, digits: 6, period: 30, algo: Algo::Sha1 }
    }

    /// The code at Unix time `secs` (an en dash should Windows refuse the hash).
    pub fn code(&self, secs: u64) -> String {
        let (handle, n) = match self.algo {
            Algo::Sha1 => (BCRYPT_HMAC_SHA1_ALG_HANDLE, 20),
            Algo::Sha256 => (BCRYPT_HMAC_SHA256_ALG_HANDLE, 32),
            Algo::Sha512 => (BCRYPT_HMAC_SHA512_ALG_HANDLE, 64),
        };
        let mut mac = [0u8; 64];
        if unsafe { BCryptHash(handle, Some(&self.secret), &(secs / self.period).to_be_bytes(), &mut mac[..n]) }.is_err() {
            return "\u{2013}".into();
        }
        let at = (mac[n - 1] & 0x0f) as usize;
        let bin = u32::from_be_bytes([mac[at] & 0x7f, mac[at + 1], mac[at + 2], mac[at + 3]]);
        format!("{:0w$}", bin % 10u32.pow(self.digits), w = self.digits as usize)
    }

    /// The part of the current code's period still to run, 1 -> 0, at `ms` (Unix milliseconds).
    pub fn left(&self, ms: u64) -> f32 {
        let period = self.period * 1000;
        (period - ms % period) as f32 / period as f32
    }

    /// When (Unix ms) the code after the one at `ms` starts.
    pub fn next_ms(&self, ms: u64) -> u64 {
        let period = self.period * 1000;
        (ms / period + 1) * period
    }

    pub fn same_key(&self, other: &Account) -> bool {
        self.secret == other.secret
    }
}

/// A key in base32 (any case; spaces, dashes and padding ignored).
fn base32(text: &str) -> Option<Vec<u8>> {
    let (mut out, mut bits, mut n) = (Vec::new(), 0u32, 0u32);
    for c in text.chars().filter(|c| !matches!(c, ' ' | '-' | '=')) {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u32 - 'A' as u32,
            c @ '2'..='7' => c as u32 - '2' as u32 + 26,
            _ => return None,
        };
        bits = (bits << 5) | v;
        n += 5;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
            bits &= (1 << n) - 1;
        }
    }
    Some(out)
}

/// %XX escapes decoded (a bad one is kept as it is).
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn parse(text: &str) -> Option<Parsed> {
    let text = text.trim();
    let scheme = text.get(..8).is_some_and(|s| s.eq_ignore_ascii_case("otpauth:"));
    if !scheme {
        // Random words decode as base32 too: a real key is at least 80 bits.
        return base32(text).filter(|k| k.len() >= 10).map(Parsed::Key);
    }
    // Only time-based codes; HOTP counters and app exports are not.
    let rest = text.get(15..).filter(|_| text[..15].eq_ignore_ascii_case("otpauth://totp/"))?;
    let (label, query) = rest.split_once('?').unwrap_or((rest, ""));
    let label = unescape(label);
    let (mut issuer, name) = match label.split_once(':') {
        Some((i, n)) => (i.trim().to_string(), n.trim().to_string()),
        None => (String::new(), label.trim().to_string()),
    };
    let mut account = Account::new(&name, Vec::new());
    for (k, v) in query.split('&').filter_map(|p| p.split_once('=')) {
        let v = unescape(v);
        match k.to_ascii_lowercase().as_str() {
            "secret" => account.secret = base32(&v)?,
            "issuer" if !v.trim().is_empty() => issuer = v.trim().into(),
            "digits" => account.digits = v.parse().ok().filter(|d| (6..=8).contains(d))?,
            "period" => account.period = v.parse().ok().filter(|p| (1..=300).contains(p))?,
            "algorithm" => {
                account.algo = match v.to_ascii_uppercase().as_str() {
                    "SHA1" => Algo::Sha1,
                    "SHA256" => Algo::Sha256,
                    "SHA512" => Algo::Sha512,
                    _ => return None,
                }
            }
            _ => {}
        }
    }
    account.issuer = issuer;
    (!account.secret.is_empty()).then_some(Parsed::Account(account))
}

/// DPAPI for this user: sealed (`seal`) or opened.
fn dpapi(data: &[u8], seal: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr().cast_mut() };
    let mut out = CRYPT_INTEGER_BLOB { cbData: 0, pbData: std::ptr::null_mut() };
    unsafe {
        let done = if seal {
            CryptProtectData(&input, windows::core::w!("pebl"), None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
        };
        done.ok()?;
        let bytes = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(Some(HLOCAL(out.pbData.cast())));
        Some(bytes)
    }
}

/// The saved accounts. Err: a file is there but can't be opened (another Windows account's, or damaged): it must
/// not be written over.
pub fn load(dir: &Path) -> Result<Vec<Account>, ()> {
    match std::fs::read(dir.join(FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(_) => Err(()),
        Ok(sealed) => dpapi(&sealed, false).and_then(|json| serde_json::from_slice(&json).ok()).ok_or(()),
    }
}

pub fn save(dir: &Path, accounts: &[Account]) -> std::io::Result<()> {
    let json = serde_json::to_vec(accounts)?;
    let sealed = dpapi(&json, true).ok_or_else(|| std::io::Error::other("DPAPI refused"))?;
    crate::notes::replace(dir, FILE, &sealed)
}

/// The setup link in a QR code among screen pixels: a bottom-up 32-bit DIB, as `capture_region` gives.
pub fn scan(dib: &[u8]) -> Option<Account> {
    let int = |at: usize| Some(i32::from_le_bytes(dib.get(at..at + 4)?.try_into().ok()?));
    let (w, h) = (int(4)?.max(0) as usize, int(8)?.max(0) as usize);
    let px = dib.get(40..40 + w.checked_mul(h)?.checked_mul(4)?)?;
    let mut image = rqrr::PreparedImage::prepare_from_greyscale(w, h, |x, y| {
        let i = ((h - 1 - y) * w + x) * 4;
        ((px[i] as u32 * 29 + px[i + 1] as u32 * 150 + px[i + 2] as u32 * 77) >> 8) as u8
    });
    image.detect_grids().into_iter().find_map(|g| match parse(&g.decode().ok()?.1)? {
        Parsed::Account(a) => Some(a),
        Parsed::Key(_) => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rfc(secret: &[u8], algo: Algo) -> Account {
        Account { digits: 8, algo, ..Account::new("x", secret.to_vec()) }
    }

    #[test]
    fn rfc6238_vectors() {
        let sha1 = rfc(b"12345678901234567890", Algo::Sha1);
        let sha256 = rfc(b"12345678901234567890123456789012", Algo::Sha256);
        let sha512 = rfc(b"1234567890123456789012345678901234567890123456789012345678901234", Algo::Sha512);
        for (t, a, b, c) in [(59, "94287082", "46119246", "90693936"), (1111111109, "07081804", "68084774", "25091201"), (20000000000, "65353130", "77737706", "47863826")] {
            assert_eq!((sha1.code(t).as_str(), sha256.code(t).as_str(), sha512.code(t).as_str()), (a, b, c), "{t}");
        }
        assert_eq!(Account::new("x", b"12345678901234567890".to_vec()).code(59), "287082");
    }

    #[test]
    fn keys_and_links() {
        assert_eq!(base32("jbsw y3dp-ehpk3pxp"), Some(b"Hello!\xde\xad\xbe\xef".to_vec()));
        assert_eq!(base32("ABC1"), None);
        assert_eq!(parse("JBSWY3DPEHPK3PXP"), Some(Parsed::Key(b"Hello!\xde\xad\xbe\xef".to_vec())));
        assert_eq!(parse("hello world"), None);
        let Some(Parsed::Account(a)) = parse("otpauth://totp/ACME%20Co:john@example.com?secret=JBSWY3DPEHPK3PXP&issuer=ACME%20Co&algorithm=SHA256&digits=8&period=60") else { panic!() };
        assert_eq!((a.issuer.as_str(), a.name.as_str(), a.digits, a.period, a.algo), ("ACME Co", "john@example.com", 8, 60, Algo::Sha256));
        let Some(Parsed::Account(a)) = parse("OTPAUTH://TOTP/alice?secret=JBSWY3DPEHPK3PXP") else { panic!() };
        assert_eq!((a.issuer.as_str(), a.name.as_str(), a.digits, a.period), ("", "alice", 6, 30));
        for bad in ["otpauth://hotp/a?secret=JBSWY3DPEHPK3PXP&counter=1", "otpauth://totp/a", "otpauth://totp/a?secret=JBSWY3DPEHPK3PXP&digits=12", "otpauth://totp/a?secret=JBSWY3DPEHPK3PXP&algorithm=MD5"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn timing() {
        let a = Account::new("x", vec![1; 10]);
        assert_eq!((a.left(60_000), a.left(75_000), a.next_ms(75_000)), (1.0, 0.5, 90_000));
    }

    #[test]
    fn sealed_round_trip() {
        let dir = std::env::temp_dir().join(format!("pebl-otp-{}", crate::clipboard::now_ms()));
        assert_eq!(load(&dir), Ok(Vec::new()));
        let list = vec![Account::new("Synthetic", vec![7; 10])];
        save(&dir, &list).unwrap();
        assert!(!std::fs::read(dir.join(FILE)).unwrap().windows(9).any(|w| w == b"Synthetic"));
        assert_eq!(load(&dir), Ok(list));
        std::fs::write(dir.join(FILE), b"junk").unwrap();
        assert_eq!(load(&dir), Err(()));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
