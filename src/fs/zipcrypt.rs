//! Password protection of ZIP entries: the old "ZipCrypto" scheme (reading
//! and recognising) and WinZip AES (reading and writing, AE-1/AE-2).

use std::io::{Read, Write};

use aes::cipher::{BlockCipherEncrypt, KeyInit};
use hmac::{Hmac, Mac};
use sha1::Sha1;

pub const BAD_PASSWORD: &str = "Wrong password.";

/// AES details from the 0x9901 extra field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AesInfo {
    /// 1 = 128, 2 = 192, 3 = 256 bits.
    pub strength: u8,
    /// The real compression method (the header says 99).
    pub method: u16,
    /// 2: the CRC field is zero and only the authentication code counts.
    pub version: u16,
}

impl AesInfo {
    pub fn salt_len(self) -> usize {
        4 + 4 * self.strength as usize
    }
    fn key_len(self) -> usize {
        8 + 8 * self.strength as usize
    }
    /// Bytes added around the compressed data.
    pub fn overhead(self) -> u64 {
        self.salt_len() as u64 + 2 + 10
    }
}

// ---- ZipCrypto -------------------------------------------------------------

const fn crc_table() -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}
static CRC: [u32; 256] = crc_table();

struct Keys([u32; 3]);

impl Keys {
    fn new(password: &[u8]) -> Keys {
        let mut k = Keys([0x1234_5678, 0x2345_6789, 0x3456_7890]);
        password.iter().for_each(|&b| k.update(b));
        k
    }
    fn update(&mut self, b: u8) {
        let k = &mut self.0;
        k[0] = CRC[((k[0] ^ b as u32) & 0xFF) as usize] ^ (k[0] >> 8);
        k[1] = k[1].wrapping_add(k[0] & 0xFF).wrapping_mul(134_775_813).wrapping_add(1);
        k[2] = CRC[((k[2] ^ (k[1] >> 24)) & 0xFF) as usize] ^ (k[2] >> 8);
    }
    fn decrypt(&mut self, c: u8) -> u8 {
        let t = (self.0[2] | 2) & 0xFFFF;
        let p = c ^ ((t.wrapping_mul(t ^ 1) >> 8) as u8);
        self.update(p);
        p
    }
}

pub struct ZipCryptoReader<R> {
    inner: R,
    keys: Keys,
}

impl<R: Read> ZipCryptoReader<R> {
    /// `check` is the byte the decrypted header must end with.
    pub fn new(mut inner: R, password: &str, check: u8) -> Result<Self, String> {
        let mut keys = Keys::new(password.as_bytes());
        let mut head = [0u8; 12];
        inner.read_exact(&mut head).map_err(|e| e.to_string())?;
        let mut last = 0;
        for b in head {
            last = keys.decrypt(b);
        }
        if last != check { Err(BAD_PASSWORD.into()) } else { Ok(ZipCryptoReader { inner, keys }) }
    }
}

impl<R: Read> Read for ZipCryptoReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        buf[..n].iter_mut().for_each(|b| *b = self.keys.decrypt(*b));
        Ok(n)
    }
}

// ---- WinZip AES --------------------------------------------------------------

enum Block {
    A128(aes::Aes128),
    A192(aes::Aes192),
    A256(aes::Aes256),
}

/// AES in counter mode with a little-endian counter that starts at 1.
struct Ctr {
    block: Block,
    counter: u128,
    pad: [u8; 16],
    used: usize,
}

impl Ctr {
    fn new(key: &[u8]) -> Ctr {
        let block = match key.len() {
            16 => Block::A128(aes::Aes128::new_from_slice(key).expect("key length")),
            24 => Block::A192(aes::Aes192::new_from_slice(key).expect("key length")),
            _ => Block::A256(aes::Aes256::new_from_slice(key).expect("key length")),
        };
        Ctr { block, counter: 0, pad: [0; 16], used: 16 }
    }
    fn apply(&mut self, data: &mut [u8]) {
        for b in data {
            if self.used == 16 {
                self.counter += 1;
                let mut x = self.counter.to_le_bytes().into();
                match &self.block {
                    Block::A128(a) => a.encrypt_block(&mut x),
                    Block::A192(a) => a.encrypt_block(&mut x),
                    Block::A256(a) => a.encrypt_block(&mut x),
                }
                self.pad = x.into();
                self.used = 0;
            }
            *b ^= self.pad[self.used];
            self.used += 1;
        }
    }
}

/// (encryption key, authentication key, password check)
fn derive(password: &str, salt: &[u8], info: AesInfo) -> (Vec<u8>, Vec<u8>, [u8; 2]) {
    let k = info.key_len();
    let mut out = vec![0u8; 2 * k + 2];
    pbkdf2::pbkdf2_hmac::<Sha1>(password.as_bytes(), salt, 1000, &mut out);
    (out[..k].to_vec(), out[k..2 * k].to_vec(), [out[2 * k], out[2 * k + 1]])
}

pub struct AesReader<R> {
    inner: R,
    ctr: Ctr,
    mac: Option<Hmac<Sha1>>,
    left: u64,
}

impl<R: Read> AesReader<R> {
    /// `total` is the entry's compressed size, including salt and code.
    pub fn new(mut inner: R, password: &str, info: AesInfo, total: u64) -> Result<Self, String> {
        let left = total.checked_sub(info.overhead()).ok_or("The encrypted entry is damaged.")?;
        let mut salt = vec![0u8; info.salt_len()];
        let mut check = [0u8; 2];
        inner.read_exact(&mut salt).and_then(|_| inner.read_exact(&mut check)).map_err(|e| e.to_string())?;
        let (key, auth, want) = derive(password, &salt, info);
        if check != want {
            return Err(BAD_PASSWORD.into());
        }
        let mac = <Hmac<Sha1> as KeyInit>::new_from_slice(&auth).map_err(|e| e.to_string())?;
        Ok(AesReader { inner, ctr: Ctr::new(&key), mac: Some(mac), left })
    }
}

impl<R: Read> Read for AesReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.left == 0 {
            // All data seen: compare the authentication code once.
            if let Some(mac) = self.mac.take() {
                let mut code = [0u8; 10];
                self.inner.read_exact(&mut code)?;
                if mac.finalize().into_bytes()[..10] != code {
                    return Err(std::io::Error::other("The encrypted data was changed or damaged."));
                }
            }
            return Ok(0);
        }
        if buf.is_empty() {
            return Ok(0);
        }
        let n = (buf.len() as u64).min(self.left) as usize;
        let n = self.inner.read(&mut buf[..n])?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        if let Some(m) = &mut self.mac {
            m.update(&buf[..n]);
        }
        self.ctr.apply(&mut buf[..n]);
        self.left -= n as u64;
        Ok(n)
    }
}

/// Encrypts with AES-256. Call [`AesWriter::finish`] for the authentication code.
pub struct AesWriter<'w> {
    out: &'w mut dyn Write,
    ctr: Ctr,
    mac: Hmac<Sha1>,
    pub written: u64,
}

impl<'w> AesWriter<'w> {
    pub const INFO: AesInfo = AesInfo { strength: 3, method: 8, version: 2 };

    pub fn new(out: &'w mut dyn Write, password: &str) -> std::io::Result<Self> {
        let mut salt = [0u8; 16];
        getrandom::fill(&mut salt).map_err(|e| std::io::Error::other(e.to_string()))?;
        let (key, auth, check) = derive(password, &salt, Self::INFO);
        out.write_all(&salt)?;
        out.write_all(&check)?;
        let mac = <Hmac<Sha1> as KeyInit>::new_from_slice(&auth).map_err(|e| std::io::Error::other(e.to_string()))?;
        Ok(AesWriter { out, ctr: Ctr::new(&key), mac, written: 18 })
    }

    pub fn finish(self) -> std::io::Result<u64> {
        self.out.write_all(&self.mac.finalize().into_bytes()[..10])?;
        Ok(self.written + 10)
    }
}

impl Write for AesWriter<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let mut v = data.to_vec();
        self.ctr.apply(&mut v);
        self.mac.update(&v);
        self.out.write_all(&v)?;
        self.written += v.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}
