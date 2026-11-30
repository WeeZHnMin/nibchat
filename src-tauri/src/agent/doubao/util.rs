use std::time::{SystemTime, UNIX_EPOCH};

/// 装上 rustls 的 crypto provider（ring）。
///
/// reqwest 用的是 `rustls-no-provider` feature：它不替我们选 provider，必须在
/// 建 TLS 连接前自己装一次，否则第一个 HTTPS 请求会 panic。
/// `Once` 保证多线程、多次调用只装一次。
pub fn install_crypto_provider() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// 读图片的像素尺寸（只解析文件头，不解码像素）。
///
/// 项目里的 `image` crate 只开了 `png` feature，而豆包生成图是 jpeg，
/// 所以这里手写：PNG 取 IHDR，JPEG 找 SOF 段。拿不到就返回 None。
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const PNG_MAGIC: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.len() > 24 && bytes[..8] == PNG_MAGIC {
        let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
        let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
        return (width > 0 && height > 0).then_some((width, height));
    }

    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut i = 2usize;
    while i + 9 < bytes.len() {
        if bytes[i] != 0xFF {
            i += 1;
            continue;
        }
        let marker = bytes[i + 1];
        // SOF0..SOF15，但 0xC4(DHT) / 0xC8(JPG) / 0xCC(DAC) 不是 SOF
        if (0xC0..=0xCF).contains(&marker) && !matches!(marker, 0xC4 | 0xC8 | 0xCC) {
            let height = ((bytes[i + 5] as u32) << 8) | bytes[i + 6] as u32;
            let width = ((bytes[i + 7] as u32) << 8) | bytes[i + 8] as u32;
            return (width > 0 && height > 0).then_some((width, height));
        }
        let len = ((bytes[i + 2] as u32) << 8) | bytes[i + 3] as u32;
        i += 2 + len as usize;
    }
    None
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn now_sec() -> u64 {
    now_ms() / 1000
}

pub fn js_shr0_u32(x: f64) -> u32 {
    let i = x.trunc() as i64;
    i.rem_euclid(1i64 << 32) as u32
}

pub fn js_double_not(s: &str) -> i32 {
    match s.trim().parse::<f64>() {
        Ok(f) if f.is_finite() => (f.trunc() as i64).rem_euclid(1i64 << 32) as i32,
        _ => 0,
    }
}

const SM3_IV: [u32; 8] = [
    0x7380_166f,
    0x4914_b2b9,
    0x1724_42d7,
    0xda8a_0600,
    0xa96f_30bc,
    0x1631_38aa,
    0xe38d_ee4d,
    0xb0fb_0e4e,
];

fn sm3_compress(reg: &mut [u32; 8], block: &[u8]) {
    let mut w = [0u32; 68];
    for (i, item) in w.iter_mut().take(16).enumerate() {
        *item = u32::from_be_bytes([
            block[4 * i],
            block[4 * i + 1],
            block[4 * i + 2],
            block[4 * i + 3],
        ]);
    }
    for i in 16..68 {
        let x = w[i - 16] ^ w[i - 9] ^ w[i - 3].rotate_left(15);
        w[i] = x ^ x.rotate_left(15) ^ x.rotate_left(23) ^ w[i - 13].rotate_left(7) ^ w[i - 6];
    }
    let mut w1 = [0u32; 64];
    for i in 0..64 {
        w1[i] = w[i] ^ w[i + 4];
    }

    let (mut a, mut b, mut c, mut d) = (reg[0], reg[1], reg[2], reg[3]);
    let (mut e, mut f, mut g, mut h) = (reg[4], reg[5], reg[6], reg[7]);

    for j in 0..64 {
        let t: u32 = if j < 16 { 0x79cc_4519 } else { 0x7a87_9d8a };
        let a12 = a.rotate_left(12);
        let ss1 = a12
            .wrapping_add(e)
            .wrapping_add(t.rotate_left(j as u32))
            .rotate_left(7);
        let ss2 = ss1 ^ a12;
        let ff = if j < 16 {
            a ^ b ^ c
        } else {
            (a & b) | (a & c) | (b & c)
        };
        let gg = if j < 16 { e ^ f ^ g } else { (e & f) | ((!e) & g) };
        let tt1 = ff.wrapping_add(d).wrapping_add(ss2).wrapping_add(w1[j]);
        let tt2 = gg.wrapping_add(h).wrapping_add(ss1).wrapping_add(w[j]);
        d = c;
        c = b.rotate_left(9);
        b = a;
        a = tt1;
        h = g;
        g = f.rotate_left(19);
        f = e;
        e = tt2 ^ tt2.rotate_left(9) ^ tt2.rotate_left(17);
    }

    for (i, v) in [a, b, c, d, e, f, g, h].iter().enumerate() {
        reg[i] ^= *v;
    }
}

pub fn sm3(data: &[u8]) -> [u8; 32] {
    let mut reg = SM3_IV;
    let bit_len = (data.len() as u64).wrapping_mul(8);

    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for block in padded.chunks_exact(64) {
        sm3_compress(&mut reg, block);
    }

    let mut out = [0u8; 32];
    for (i, r) in reg.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&r.to_be_bytes());
    }
    out
}

pub const STD_ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_std(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(STD_ALPHABET[((n >> 18) & 63) as usize] as char);
        out.push(STD_ALPHABET[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            STD_ALPHABET[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            STD_ALPHABET[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_like(data: &[u8], alphabet: &[u8; 64]) -> String {
    base64_std(data)
        .chars()
        .map(|c| {
            if c == '=' {
                '='
            } else {
                let idx = STD_ALPHABET.iter().position(|&x| x == c as u8).unwrap_or(0);
                alphabet[idx] as char
            }
        })
        .collect()
}

#[allow(dead_code)]
pub fn base64_std_decode(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let mut acc: u32 = 0;
    let mut bits: u32 = 0;
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        let Some(val) = STD_ALPHABET.iter().position(|&x| x == c) else {
            continue;
        };
        acc = (acc << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    out
}

pub fn rc4(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut s: Vec<u8> = (0..=255).collect();
    let mut j: usize = 0;
    for i in 0..256 {
        j = (j + s[i] as usize + key[i % key.len()] as usize) % 256;
        s.swap(i, j);
    }
    let (mut i, mut j) = (0usize, 0usize);
    let mut out = Vec::with_capacity(data.len());
    for &b in data {
        i = (i + 1) % 256;
        j = (j + s[i] as usize) % 256;
        s.swap(i, j);
        out.push(b ^ s[(s[i] as usize + s[j] as usize) % 256]);
    }
    out
}

pub fn rc4_like(key: &[u8], data: &[u8]) -> Vec<u8> {
    if key.is_empty() {
        return data.to_vec();
    }
    let mut s = [0u8; 256];
    for i in 0..256 {
        s[255 - i] = i as u8;
    }
    let mut v2: u32 = 0;
    for v3 in 0..256 {
        let kb = key[v3 % key.len()] as u32;
        let v10 = (v2.wrapping_mul(s[v3] as u32).wrapping_add(v2).wrapping_add(kb)) % 256;
        s.swap(v3, v10 as usize);
        v2 = v10;
    }
    let (mut v4, mut v6) = (0usize, 0usize);
    let mut out = Vec::with_capacity(data.len());
    for &byte in data {
        let v8 = (v4 + 1) % 256;
        let v9 = (v6 + s[v8] as usize) % 256;
        s.swap(v8, v9);
        out.push(byte ^ s[(s[v8] as usize + s[v9] as usize) % 256]);
        v4 = v8;
        v6 = v9;
    }
    out
}

pub fn quote(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn quote_plus(s: &str) -> String {
    let mut out = String::new();
    for &b in s.as_bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' | b'%' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub fn urlencode(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", quote_plus(k), quote_plus(v)))
        .collect::<Vec<_>>()
        .join("&")
}

pub struct SplitMix64(u64);

impl SplitMix64 {
    pub fn from_entropy() -> Self {
        let seed = now_ms()
            ^ u64::from_le_bytes(
                uuid::Uuid::new_v4().into_bytes()[..8]
                    .try_into()
                    .unwrap_or([0u8; 8]),
            );
        Self(seed | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn next_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 / (1u64 << 53) as f64
    }
}

pub fn uuid4() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    }

    /// 只解析文件头。生成图是 jpeg（`image` crate 没开 jpeg feature），
    /// 用户上传的是 png，两种都要认。
    #[test]
    fn image_size_reads_png_and_jpeg_headers() {
        use base64::Engine;
        let png = base64::engine::general_purpose::STANDARD
            .decode("iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=")
            .expect("内置 PNG 应能解码");
        assert_eq!(image_size(&png), Some((1, 1)));

        // 最小 SOF0：precision=8，height=0x0003，width=0x0004
        let jpeg = [
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, 0x00, 0x0B, 0x08, 0x00, 0x03, 0x00, 0x04, 0x03, // SOF0
        ];
        assert_eq!(image_size(&jpeg), Some((4, 3)));

        assert_eq!(image_size(b"not an image"), None);
        assert_eq!(image_size(&[]), None);
    }

    #[test]
    fn sm3_standard_vectors() {
        assert_eq!(
            hex(&sm3(b"abc")),
            "66c7f0f462eeedd9d1f2d46bdc10e4e24167c4875cf2f7a2297da02b8f4ba8e0"
        );
        assert_eq!(
            hex(&sm3(b"")),
            "1ab21d8355cfa17f8e61194831e81a8f22bec8c728fefb747ed035eb5082aa2b"
        );

        for len in [63usize, 64, 65, 127, 128] {
            let data = vec![b'a'; len];
            assert_eq!(sm3(&data).len(), 32);
        }

        assert_ne!(sm3(&[b'a'; 64]), sm3(&[b'a'; 65]));
    }

    #[test]
    fn sm3_padding_boundary_lengths_are_stable() {
        for len in [55usize, 56, 57] {
            let a = sm3(&vec![0x5Au8; len]);
            let b = sm3(&vec![0x5Au8; len]);
            assert_eq!(a, b);
        }
    }

    #[test]
    fn base64_custom_alphabets() {
        let data: Vec<u8> = (0..32).collect();
        let s3 = b"ckdp1h4ZKsUB80/Mfvw36XIgR25+WQAlEi7NLboqYTOPuzmFjJnryx9HVGDaStCe";
        let s4 = b"Dkdpgh2ZmsQB80/MfvV36XI1R45-WUAlEixNLwoqYTOPuzKFjJnry79HbGcaStCe";
        assert_eq!(base64_like(&data, s3), "cc1dcjfhkEWKdfYBpcy/pJcv1i86hvRg4kL54JjQZiS=");
        assert_eq!(base64_like(&data, s4), "DDgdDjfhkEWmdfYBpDy/pJDvgi86hvR12kL52JjUZiS=");

        assert_eq!(base64_std_decode(&base64_std(&data)), data);
    }

    #[test]
    fn rc4_standard_vector() {
        assert_eq!(hex(&rc4(&[0xAB], b"hello world")), "93886c17f96304373e10b6");
    }

    #[test]
    fn url_encoding_matches_python() {
        assert_eq!(quote("a b/中"), "a%20b%2F%E4%B8%AD");
        assert_eq!(quote_plus("a b%"), "a+b%");
        assert_eq!(
            urlencode(&[("aid", "497858"), ("msToken", "x y")]),
            "aid=497858&msToken=x+y"
        );
    }

    #[test]
    fn js_number_semantics() {
        assert_eq!(js_double_not("20-alpha"), 0);
        assert_eq!(js_double_not("08"), 8);
        assert_eq!(js_double_not("1"), 1);
        assert_eq!(js_shr0_u32(-1.5), 0xFFFF_FFFF);
        assert_eq!(js_shr0_u32(3.9), 3);
    }

    #[test]
    fn rng_is_deterministic_and_in_range() {
        let mut a = SplitMix64(42);
        let mut b = SplitMix64(42);
        for _ in 0..16 {
            let x = a.next_f64();
            assert_eq!(x, b.next_f64());
            assert!((0.0..1.0).contains(&x));
        }
    }
}
