use crate::agent::doubao::util::{
    base64_like, js_double_not, js_shr0_u32, now_ms, rc4_like, sm3, SplitMix64,
};

// 这几个常量参与签名，服务端一改整串就失效；不要顺手优化。
pub const PAGE_ID: u32 = 1;

pub const AID: u32 = 497858;

pub const BDMS_VERSION: &str = "1.0.1.20-alpha.08";

const SALT: &[u8] = b"dhzx";
const ALPH_S3: &[u8; 64] = b"ckdp1h4ZKsUB80/Mfvw36XIgR25+WQAlEi7NLboqYTOPuzmFjJnryx9HVGDaStCe";
const ALPH_S4: &[u8; 64] = b"Dkdpgh2ZmsQB80/MfvV36XI1R45-WUAlEixNLwoqYTOPuzKFjJnry79HbGcaStCe";

const SCREEN: &[u8] = b"1080|1239|1080|1832|1080|1920|1080|1920|MacIntel";

fn m716(rng: &mut dyn FnMut() -> f64) -> u8 {
    let v0 = (rng() * 240.0) as u32;
    if v0 > 109 {
        (v0 + (v0 % 2) + 1) as u8
    } else {
        v0 as u8
    }
}

fn m718(pair: [u8; 2], mode: u32, rng: &mut dyn FnMut() -> f64) -> Vec<u8> {
    let v1 = (rng() * 65535.0) as u32;
    let (v2, v3): (u32, u32) = if mode == 2 {
        (m716(rng) as u32, 179)
    } else {
        let v2 = v1 & 255;
        let v3 = if mode == 1 { 0 } else { (v1 >> 8) & 255 };
        (v2, v3)
    };
    vec![
        ((v2 & 170) | (pair[0] as u32 & 85)) as u8,
        ((v2 & 85) | (pair[0] as u32 & 170)) as u8,
        ((v3 & 170) | (pair[1] as u32 & 85)) as u8,
        ((v3 & 85) | (pair[1] as u32 & 170)) as u8,
    ]
}

fn m733(quad: [u8; 4], rng: &mut dyn FnMut() -> f64) -> Vec<u8> {
    let mut out = m718([quad[0], quad[1]], 0, rng);
    out.extend(m718([quad[2], quad[3]], 2, rng));
    out
}

fn m735(data: &[u8], rng: &mut dyn FnMut() -> f64) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() / 3 * 4 + 4);
    let mut i = 0usize;
    while i < data.len() {
        if i + 2 < data.len() {
            let r = ((rng() * 1000.0) as u32) & 255;
            out.push(((r & 145) | (data[i] as u32 & 110)) as u8);
            out.push(((r & 66) | (data[i + 1] as u32 & 189)) as u8);
            out.push(((r & 44) | (data[i + 2] as u32 & 211)) as u8);
            out.push(
                ((data[i] as u32 & 145)
                    | (data[i + 1] as u32 & 66)
                    | (data[i + 2] as u32 & 44)) as u8,
            );
        } else {
            out.push(data[i]);
            if i + 1 < data.len() && data[i + 1] != 0 {
                out.push(data[i + 1]);
            }
        }
        i += 3;
    }
    out
}

fn ua_digest(page_id: u32, aid: u32, ua: &str) -> [u8; 32] {
    let key = [
        ((page_id as i64 / 256) & 255) as u8,
        (page_id as i64 % 256) as u8,
        (aid as i64 % 256) as u8,
    ];
    let masked = rc4_like(&key, ua.trim().as_bytes());
    sm3(base64_like(&masked, ALPH_S3).as_bytes())
}

pub struct Abogus {
    ua: String,
    calls: u64,
    created_at: u64,
}

impl Abogus {
    pub fn new(ua: String) -> Self {
        Self {
            ua,
            calls: 0,
            created_at: now_ms(),
        }
    }

    fn bucket(&self) -> u8 {
        if self.calls > 10745 {
            3
        } else if self.calls > 1283 {
            4
        } else if self.calls > 139 {
            5
        } else {
            6
        }
    }

    pub fn sign(&mut self, query: &str, body: &str) -> String {
        let mut rng = SplitMix64::from_entropy();
        let mut next = || rng.next_f64();
        self.sign_with(&now_ms, &mut next, query, body)
    }

    pub fn sign_with(
        &mut self,
        clock: &dyn Fn() -> u64,
        rng: &mut dyn FnMut() -> f64,
        query: &str,
        body: &str,
    ) -> String {
        self.calls += 1;

        let v0: u8 = 3;
        let v1: u64 = clock();
        let v3: u64 = 1;
        let v4: u64 = 14;
        let v2: [u8; 2] = [3, 82];

        let mut seed = query.as_bytes().to_vec();
        seed.extend_from_slice(SALT);
        let v5 = sm3(&sm3(&seed));

        let mut seed = body.as_bytes().to_vec();
        seed.extend_from_slice(SALT);
        let v6 = sm3(&sm3(&seed));

        let v7 = ua_digest(v3 as u32, v4 as u32, &self.ua);

        let v8: u64 = clock();

        let v10_ts: u64 = clock();
        // 复刻「时间戳拼成字符串再解析」：拼接后超出 f64 精度，结果才与 JS 一致。
        let joined = format!("{v10_ts}1721836800000");
        let as_float: f64 = joined.parse().unwrap_or(0.0);
        let periods = (v10_ts as f64 - as_float) / 1000.0 / 60.0 / 60.0 / 24.0 / 14.0;
        let v11 = (js_shr0_u32(periods) & 0xFF) as u8;

        let v10 = self.bucket();
        let v12 = if self.created_at > 0 {
            ((v1.wrapping_sub(self.created_at).wrapping_add(3)) & 0xFF) as u8
        } else {
            2
        };

        let v13 = (v1 & 0xFF) as u8;
        let v14 = ((v1 >> 8) & 0xFF) as u8;
        let v15 = ((v1 >> 16) & 0xFF) as u8;
        let v16 = ((v1 >> 24) & 0xFF) as u8;
        let v17 = ((v1 >> 32) & 0xFF) as u8;
        let v18 = ((v1 >> 40) & 0xFF) as u8;

        let v19 = ((v3 % 256) & 255) as u8;
        let v20 = ((v3 / 256) & 255) as u8;

        let nr = [0u8, 0, 0, 0, 129];
        let v21 = nr[4];
        let v22 = ((nr[4] as u32) >> 8) as u8;
        let v23 = nr[0];
        let v24 = nr[1];
        let v25 = nr[2];
        let v26 = nr[3];

        let v27 = (v4 & 255) as u8;
        let v28 = ((v4 >> 8) & 255) as u8;
        let v29 = ((v4 >> 16) & 255) as u8;
        let v30 = ((v4 >> 24) & 255) as u8;

        let v4b = v5[9];
        let v31 = v5[18];

        let mut v32 = 3usize;
        let mut v33 = v5[3];
        while v33 == 11 {
            v32 += 1;
            v33 = if v32 < v6.len() { v5[v32] } else { 12 };
        }
        let v34 = if (nr[4] & 2) != 0 { 11 } else { v33 };

        let v35 = v6[10];
        let v36 = v6[19];

        let mut v37 = 4usize;
        let mut v38 = v6[4];
        while v38 == 8 {
            v37 += 1;
            v38 = if v37 < v6.len() { v6[v37] } else { 9 };
        }
        let v39 = if (nr[4] & 4) != 0 { 8 } else { v38 };

        let v40 = v7[11];
        let v41 = v7[21];

        let mut v42 = 5usize;
        let mut v43 = v7[5];
        while v43 == 12 {
            v42 += 1;
            v43 = if v42 < v7.len() { v7[v42] } else { 13 };
        }
        let v44 = if (nr[4] & 8) != 0 { 12 } else { v43 };

        let v45 = (v8 & 0xFF) as u8;
        let v46 = ((v8 >> 8) & 0xFF) as u8;
        let v47 = ((v8 >> 16) & 0xFF) as u8;
        let v48 = ((v8 >> 24) & 0xFF) as u8;
        let v49 = ((v8 >> 32) & 0xFF) as u8;
        let v50 = ((v8 >> 40) & 0xFF) as u8;

        let v51 = (PAGE_ID & 0xFF) as u8;
        let v52 = ((PAGE_ID >> 8) & 0xFF) as u8;
        let v53 = ((PAGE_ID >> 16) & 0xFF) as u8;
        let v54 = ((PAGE_ID >> 24) & 0xFF) as u8;

        let v55 = (AID & 0xFF) as u8;
        let v56 = ((AID >> 8) & 0xFF) as u8;
        let v57 = ((AID >> 16) & 0xFF) as u8;
        let v58 = ((AID >> 24) & 0xFF) as u8;

        let v59len = SCREEN.len();
        let v61 = (v59len & 0xFF) as u8;
        let v62 = ((v59len >> 8) & 0xFF) as u8;

        let v59bytes = format!("{},", ((v1 + 3) & 0xFF)).into_bytes();
        let v63len = v59bytes.len();
        let v64 = (v63len & 0xFF) as u8;
        let v65 = ((v63len >> 8) & 0xFF) as u8;

        let parts: Vec<i32> = BDMS_VERSION.split('.').map(js_double_not).collect();
        let ver = [
            (parts.first().copied().unwrap_or(0) & 0xFF) as u8,
            (parts.get(1).copied().unwrap_or(0) & 0xFF) as u8,
            (parts.get(2).copied().unwrap_or(0) & 0xFF) as u8,
            (parts.get(3).copied().unwrap_or(0) & 0xFF) as u8,
        ];
        let v63 = m733(ver, rng);

        let mut v66 = v63[0] ^ v63[1] ^ v63[2] ^ v63[3] ^ v63[4] ^ v63[5];
        let mut v67 = v66 ^ v63[6] ^ v63[7] ^ 41 ^ v11 ^ v10 ^ v12;
        v66 = v67 ^ v13 ^ v14 ^ v15 ^ v16 ^ v17 ^ v18 ^ v19 ^ v20;
        v67 = v66 ^ v21 ^ v22 ^ v23 ^ v24 ^ v25 ^ v26 ^ v27 ^ v28;
        v66 = v67 ^ v29 ^ v30 ^ v4b ^ v31 ^ v34 ^ v35 ^ v36 ^ v39;
        v67 = v66 ^ v40 ^ v41 ^ v44 ^ v45 ^ v46 ^ v47 ^ v48 ^ v49;
        v66 = v67 ^ v50 ^ v0 ^ v51 ^ v52 ^ v53 ^ v54 ^ v55 ^ v56;

        // 50 个槽位的位置就是协议本身，顺序不能动。
        let mut arr = [0u8; 50];
        arr[0] = v18;
        arr[1] = v27;
        arr[2] = v40;
        arr[3] = v46;
        arr[4] = v57;
        arr[5] = v13;
        arr[6] = v54;
        arr[7] = v28;
        arr[8] = v19;
        arr[9] = v31;
        arr[10] = v21;
        arr[11] = v0;
        arr[12] = v34;
        arr[13] = v52;
        arr[14] = v12;
        arr[15] = v4b;
        arr[16] = v49;
        arr[17] = v30;
        arr[18] = v14;
        arr[19] = v55;
        arr[20] = v11;
        arr[21] = v39;
        arr[22] = v15;
        arr[23] = v53;
        arr[24] = v44;
        arr[25] = v23;
        arr[26] = v47;
        arr[27] = v48;
        arr[28] = v10;
        arr[29] = v56;
        arr[30] = v24;
        arr[31] = v58;
        arr[32] = v41;
        arr[33] = v35;
        arr[34] = v25;
        arr[35] = v22;
        arr[36] = v17;
        arr[37] = v51;
        arr[38] = v36;
        arr[39] = v26;
        arr[40] = v50;
        arr[41] = v29;
        arr[42] = v20;
        arr[43] = 41;
        arr[44] = v45;
        arr[45] = v16;
        arr[46] = v61;
        arr[47] = v62;
        arr[48] = v64;
        arr[49] = v65;

        let mut payload = Vec::with_capacity(50 + SCREEN.len() + v59bytes.len() + 1);
        payload.extend_from_slice(&arr);
        payload.extend_from_slice(SCREEN);
        payload.extend_from_slice(&v59bytes);
        payload.push(v66 ^ v57 ^ v58 ^ v61 ^ v62 ^ v64 ^ v65);

        let masked = m735(&payload, rng);

        let mut plain = v63;
        plain.extend_from_slice(&masked);
        let encrypted = rc4_like(&[0xD3], &plain);

        let mut final_bytes = m718(v2, 1, rng);
        final_bytes.extend_from_slice(&encrypted);
        base64_like(&final_bytes, ALPH_S4)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn abogus_full_matches_golden() {
        const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/151.0.0.0 Safari/537.36";
        const FIXED_MS: u64 = 1_735_372_800_123;
        const EXPECTED: &str = "djUfDqSwQZQcCdKSmcru7tM5F0WMNTSynZidbinr9NuMGZeYGcADZYgLaNzk4LYY4Sksw93HnVSAbdfPQ-IHIC9pwmkkuEhR-YOII00L/qwkP0ksgHfFCwkO9Jec0bGzuAKjJIJXUt2O2VclqNrTUp-CSKPnsQzpFHpRdB4aTo016FT9s1MqPuXAGDCKU-3hQstyH6R=";

        let mut signer = Abogus {
            ua: UA.to_string(),
            calls: 0,
            created_at: FIXED_MS,
        };

        let seq: Vec<f64> = (0..64).map(|i| ((i * 37 + 11) % 97) as f64 / 97.0).collect();
        let mut cursor = 0usize;
        let mut rng = move || {
            let v = seq[cursor % seq.len()];
            cursor += 1;
            v
        };

        let out = signer.sign_with(
            &|| FIXED_MS,
            &mut rng,
            "device_platform=web&msToken=x",
            "{}",
        );
        assert_eq!(out, EXPECTED);
        assert_eq!(out.len(), 200);
    }

    #[test]
    fn signature_shape_is_stable() {
        let mut signer = Abogus::new("ua".into());
        let sig = signer.sign("a=1", "{}");

        assert!(!sig.contains('+'), "不应出现标准 base64 的 +");
        assert!((180..=210).contains(&sig.len()), "长度异常：{}", sig.len());

        let again = signer.sign("a=1", "{}");
        assert_ne!(sig, again);
    }

    #[test]
    fn call_counter_buckets() {
        for (calls, expect) in [(0u64, 6u8), (140, 5), (1284, 4), (10746, 3)] {
            let s = Abogus {
                ua: "u".into(),
                calls,
                created_at: 1,
            };
            assert_eq!(s.bucket(), expect);
        }
    }
}
