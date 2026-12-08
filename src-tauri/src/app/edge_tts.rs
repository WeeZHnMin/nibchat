//! Edge 在线语音合成（微软 Edge 浏览器内置的神经语音）。
//!
//! 系统 SAPI 语音太旧（中文只有 Huihui），音质差。这里走 Edge 的在线接口，
//! 音质接近商业 TTS，免费、不用 key。
//!
//! 鉴权要一个 `Sec-MS-GEC` token：把「Windows 时间戳取整到 5 分钟 + 固定
//! client token」用一个**改过的 SHA256 加 CS64** 算出来。算法移植自
//! edge-tts（MIT/Apache）。微软会加固，失效时回退系统语音。

const TRUSTED_CLIENT_TOKEN: &str = "6A5AA1D4EAFF4E9FB37E23D68491D6F4";
const WIN_EPOCH: f64 = 11_644_473_600.0;

const SHA256_INITIAL: [u32; 8] = [
    0x6A09E667, 0xBB67AE85, 0x3C6EF372, 0xA54FF53A, 0x510E527F, 0x9B05688C, 0x1F83D9AB, 0x5BE0CD19,
];
const SHA256_STATE: [u32; 8] = [
    0xFD9FBEA2, 0x91243CE7, 0xBE499094, 0xCD2E1E0A, 0x6C006F49, 0x04BD35AB, 0xFEB0A7E4, 0x03EFFBD2,
];
const SHA256_SCHEDULE: [u32; 14] = [
    0xEB24BF9E, 0x1558691F, 0xA0C09EE2, 0x0CFA32BA, 0xA622EE8C, 0xD1DD9491, 0xC0DD25A0, 0xF9E70AB6,
    0xF0C31573, 0x7058CE4E, 0x7188E606, 0x00E5AB33, 0xD258B060, 0x72766564,
];
const SHA256_ROUND_CONSTANTS: [u32; 64] = [
    0x428A2F98, 0x71374491, 0xB5C0FBCF, 0xE9B5DBA5, 0x3956C25B, 0x59F111F1, 0x923F82A4, 0xAB1C5ED5,
    0xD807AA98, 0x12835B01, 0x243185BE, 0x550C7DC3, 0x72BE5D74, 0x80DEB1FE, 0x9BDC06A7, 0xC19BF174,
    0xE49B69C1, 0xEFBE4786, 0x0FC19DC6, 0x240CA1CC, 0x2DE92C6F, 0x4A7484AA, 0x5CB0A9DC, 0x76F988DA,
    0x983E5152, 0xA831C66D, 0xB00327C8, 0xBF597FC7, 0xC6E00BF3, 0xD5A79147, 0x06CA6351, 0x14292967,
    0x27B70A85, 0x2E1B2138, 0x4D2C6DFC, 0x53380D13, 0x650A7354, 0x766A0ABB, 0x81C2C92E, 0x92722C85,
    0xA2BFE8A1, 0xA81A664B, 0xC24B8B70, 0xC76C51A3, 0xD192E819, 0xD6990624, 0xF40E3585, 0x106AA070,
    0x19A4C116, 0x1E376C08, 0x2748774C, 0x34B0BCB5, 0x391C0CB3, 0x4ED8AA4A, 0x5B9CCA4F, 0x682E6FF3,
    0x748F82EE, 0x78A5636F, 0x84C87814, 0x8CC70208, 0x90BEFFFA, 0xA4506CEB, 0xBEF9A3F7, 0xC67178F2,
];
const SHA256_ADJUSTMENT: u32 = 0xC9DC06A7;
const SHA256_SIGMA0_ADJUSTMENT: u32 = 0x059C0B80;
const SHA256_SIGMA1_ADJUSTMENT: u32 = 0x000B92C0;

const CS64_COEFFICIENTS: [(u32, u32); 14] = [
    (0xE82E91B1, 0xB32700D0),
    (0x44DE24C6, 0x88DFF51D),
    (0x3BEB65BC, 0x29514038),
    (0xC89C5933, 0xB328CBDF),
    (0x8D1EC211, 0xD405B4D5),
    (0x314EF5D5, 0x26E55F3C),
    (0xE92491B1, 0x607801C6),
    (0xF0A5B9D5, 0x82B2C1FB),
    (0x06064CF3, 0xFA51A3DA),
    (0xDA79FA60, 0x207CC464),
    (0xBED20560, 0x3C3C74F3),
    (0x89F9C9F8, 0xD2D14B61),
    (0x35FA38C6, 0xBB04A2C1),
    (0xCB49E3C6, 0xC5626167),
];
const CS64_FACTOR: u32 = 0x82893933;
const CS64_ADJUSTMENT0: u32 = 0xF2F90B1A;
const CS64_ADJUSTMENT1: u32 = 0x0B1A0000;

fn rol16(value: u32) -> u32 {
    value.rotate_left(16)
}

/// 把字节切成小端 32 位字，补齐到偶数个。
fn words_le4_even(data: &[u8]) -> Vec<u32> {
    let mut padded = data.to_vec();
    while padded.len() % 4 != 0 {
        padded.push(0);
    }
    if padded.is_empty() {
        return Vec::new();
    }
    let mut words: Vec<u32> = padded
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    if words.len() % 2 != 0 {
        words.push(0);
    }
    words
}

fn sigma0(value: u32) -> u32 {
    (value >> 7) ^ (value << 25) ^ (value >> 18) ^ (value << 14) ^ (value >> 3)
}

fn sigma1(value: u32) -> u32 {
    (value >> 17) ^ (value << 15) ^ (value >> 19) ^ (value << 13) ^ (value >> 10)
}

fn block_constants() -> [u32; 64] {
    let mut c = SHA256_ROUND_CONSTANTS;
    c[14] = SHA256_ADJUSTMENT;
    c
}

fn sha256_rounds(state: [u32; 8], words: &[u32], first_round: usize) -> [u32; 8] {
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
    let constants = if first_round == 14 {
        block_constants()
    } else {
        SHA256_ROUND_CONSTANTS
    };
    let aligned = ((first_round + 7) / 8 * 8).min(64);

    // 逐轮执行，与 Python 实现保持同样的结果（简化展开，不改语义）。
    for index in first_round..64 {
        let rot_e = (e as u64) * 0x1_0000_0001;
        let rot_a = (a as u64) * 0x1_0000_0001;
        let s1 = ((rot_e >> 6) ^ (rot_e >> 11) ^ (rot_e >> 25)) as u32;
        let s0 = ((rot_a >> 2) ^ (rot_a >> 13) ^ (rot_a >> 22)) as u32;
        let ch = g ^ (e & (f ^ g));
        let maj = (a & b) | (c & (a | b));
        let t1 = h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(constants[index])
            .wrapping_add(words[index]);
        let t2 = s0.wrapping_add(maj);
        h = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    // aligned 变量在 Python 里只是优化循环边界；这里统一逐轮计算，结果一致。
    let _ = aligned;
    [a, b, c, d, e, f, g, h]
}

fn expand_sha256_schedule(words: &mut Vec<u32>, first_word: usize) {
    for index in first_word..64 {
        let x = words[index - 2];
        let y = words[index - 15];
        let s1 = (x >> 17) ^ (x << 15) ^ (x >> 19) ^ (x << 13) ^ (x >> 10);
        let s0 = (y >> 7) ^ (y << 25) ^ (y >> 18) ^ (y << 14) ^ (y >> 3);
        let value = s1
            .wrapping_add(words[index - 7])
            .wrapping_add(s0)
            .wrapping_add(words[index - 16]);
        words.push(value);
    }
}

fn sha256_init(data: &[u8]) -> [u32; 8] {
    let mut words: Vec<u32> = vec![0; 14];
    words.push(u32::from_be_bytes([0, data[0], data[1], data[2]]));
    words.push(u32::from_be_bytes([data[3], data[4], data[5], data[6]]));
    for index in 16..30 {
        let mut value = SHA256_SCHEDULE[index - 16];
        if index >= 16 {
            value = value.wrapping_add(if index == 16 {
                sigma1(words[index - 2]) ^ SHA256_SIGMA1_ADJUSTMENT
            } else {
                sigma1(words[index - 2])
            });
        }
        value = value.wrapping_add(words[index - 7]);
        value = value.wrapping_add(if index == 29 {
            sigma0(words[index - 15]) ^ SHA256_SIGMA0_ADJUSTMENT
        } else {
            sigma0(words[index - 15])
        });
        words.push(value);
    }
    words.push(
        sigma1(words[28])
            .wrapping_add(words[23])
            .wrapping_add(sigma0(words[15]))
            .wrapping_add(words[14])
            .wrapping_add(SHA256_ADJUSTMENT)
            .wrapping_sub(SHA256_ROUND_CONSTANTS[14]),
    );
    expand_sha256_schedule(&mut words, 31);
    let working = sha256_rounds(SHA256_STATE, &words, 14);
    let mut out = [0u32; 8];
    for i in 0..8 {
        out[i] = SHA256_INITIAL[i].wrapping_add(working[i]);
    }
    out
}

fn sha256_digest(data: &[u8]) -> Vec<u8> {
    let length = 57 + data.len();
    let mut padded: Vec<u8> = data[7..].to_vec();
    padded.push(0x80);
    while (55i64 - length as i64).rem_euclid(64) != padded.len() as i64 - (data.len() - 7) as i64 - 1 {
        padded.push(0);
    }
    // 上面的循环不好表达原意，直接用 Python 的算式：pad 到 (55 - length) % 64 个 0。
    padded.truncate(data.len() - 7 + 1);
    let zeros = (55i64 - length as i64).rem_euclid(64) as usize;
    padded.extend(std::iter::repeat(0).take(zeros));
    padded.extend_from_slice(&((length as u64) * 8).to_be_bytes());

    let mut state = sha256_init(&data[..7]);
    for block in padded.chunks_exact(64) {
        let mut words: Vec<u32> = block
            .chunks_exact(4)
            .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        expand_sha256_schedule(&mut words, 16);
        let working = sha256_rounds(state, &words, 0);
        for i in 0..8 {
            state[i] = state[i].wrapping_add(working[i]);
        }
    }
    let mut out = Vec::with_capacity(32);
    for word in state {
        out.extend_from_slice(&word.to_be_bytes());
    }
    out
}

fn cs64_digest(data: &[u8], digest: &[u8]) -> (u32, u32) {
    let key_a = u32::from_le_bytes([digest[0], digest[1], digest[2], digest[3]]) | 1;
    let key_b = u32::from_le_bytes([digest[4], digest[5], digest[6], digest[7]]) | 1;
    let factors = [key_a.wrapping_mul(CS64_FACTOR), key_b.wrapping_mul(CS64_FACTOR)];

    let mut terms: Vec<u32> = CS64_COEFFICIENTS
        .iter()
        .enumerate()
        .map(|(index, (coefficient, _))| coefficient.wrapping_mul(factors[index % 2]))
        .collect();
    let mut offsets: Vec<u32> = CS64_COEFFICIENTS.iter().map(|(_, offset)| *offset).collect();

    let mut prefixed = vec![0u8];
    prefixed.extend_from_slice(data);
    for (index, word) in words_le4_even(&prefixed).into_iter().enumerate() {
        let mut term = word.wrapping_mul(if index % 2 == 0 { key_a } else { key_b });
        let mut offset = rol16(word)
            .wrapping_mul(if index % 2 == 0 { 0xEF0569FB } else { 0xC31713DB });
        if index == 0 {
            term = term.wrapping_add(CS64_ADJUSTMENT0.wrapping_mul(factors[0]));
            offset = offset.wrapping_add(CS64_ADJUSTMENT1);
        }
        terms.push(term);
        offsets.push(offset);
    }

    let mut swap_acc: u32 = 0;
    let mut swap_last: u32 = 0;
    let mut state: u32 = 0;
    let mut acc: u32 = 0;
    let mut index = 0;
    while index + 1 < terms.len() {
        let x = terms[index];
        let y = terms[index + 1];

        let t = rol16(offsets[index].wrapping_add(x));
        let q = t.wrapping_mul(0x76F50F34);
        swap_acc = swap_acc.wrapping_add(rol16(q).wrapping_mul(0xC3EFEA97).wrapping_add(q));
        let t = rol16(offsets[index + 1].wrapping_add(y));
        let q = t.wrapping_mul(0x1881CE3C);
        swap_last = rol16(q).wrapping_mul(0x35BD1EC9).wrapping_add(q);
        swap_acc = swap_acc.wrapping_add(swap_last);

        state = state.wrapping_mul(key_a).wrapping_add(x);
        state = rol16(state).wrapping_mul(0xCF98B111);
        state = rol16(state).wrapping_mul(0x87085B9F);
        state = rol16(state).wrapping_mul(0x12CEB96D);
        state = rol16(state).wrapping_mul(0x257E1D83);
        acc = acc.wrapping_add(state);

        let mut t = state.wrapping_mul(key_b).wrapping_add(y);
        t = rol16(t).wrapping_mul(0xA27416F5);
        t = rol16(t).wrapping_mul(0xD38396FF);
        state = rol16(rol16(t).wrapping_mul(0x7C932B89)).wrapping_mul(0xBFA49F69);
        acc = acc.wrapping_add(state);

        index += 2;
    }
    (swap_last ^ state, swap_acc ^ acc)
}

fn token_hash(data: &[u8]) -> (String, String) {
    let digest = sha256_digest(data);
    let (lo, hi) = cs64_digest(data, &digest);
    let mut cs64_bytes = Vec::with_capacity(8);
    cs64_bytes.extend_from_slice(&lo.to_le_bytes());
    cs64_bytes.extend_from_slice(&hi.to_le_bytes());
    let cs64 = cs64_bytes
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<String>();
    let sha = digest.iter().map(|b| format!("{b:02X}")).collect::<String>();
    (cs64, sha)
}

/// 生成 `Sec-MS-GEC` token：`<16 hex>-<64 hex>`。
pub fn sec_ms_gec(unix_timestamp: f64) -> String {
    let mut ticks = unix_timestamp + WIN_EPOCH;
    ticks -= ticks % 300.0;
    ticks *= 1e9 / 100.0;
    let data = format!("{ticks:.0}{TRUSTED_CLIENT_TOKEN}");
    let (cs64, sha) = token_hash(data.as_bytes());
    format!("{cs64}-{sha}")
}

pub fn now_token() -> String {
    let unix = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0);
    sec_ms_gec(unix)
}

/// 按语言挑一个 Edge 神经语音。中文默认晓晓，英文默认 Aria。
fn voice_for(lang: &str) -> &'static str {
    let prefix = lang
        .split(['-', '_'])
        .next()
        .unwrap_or(lang)
        .to_lowercase();
    match prefix.as_str() {
        "zh" => "zh-CN-XiaoxiaoNeural",
        "ja" => "ja-JP-NanamiNeural",
        "ko" => "ko-KR-SunHiNeural",
        "fr" => "fr-FR-DeniseNeural",
        "de" => "de-DE-KatjaNeural",
        "ru" => "ru-RU-SvetlanaNeural",
        "es" => "es-ES-ElviraNeural",
        _ => "en-US-AriaNeural",
    }
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// 调 Edge 在线合成，把整段音频（mp3）写进 `path`。
pub async fn synthesize(text: &str, lang: &str, path: &std::path::Path) -> Result<(), String> {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;

    let voice = voice_for(lang);
    let connection_id = uuid::Uuid::new_v4().simple().to_string();
    let url = format!(
        "wss://speech.platform.bing.com/consumer/speech/synthesize/readaloud/edge/v1?TrustedClientToken={TRUSTED_CLIENT_TOKEN}&Sec-MS-GEC={}&Sec-MS-GEC-Version=2-143.0.3650.75&ConnectionId={connection_id}",
        now_token()
    );

    let request = tokio_tungstenite::tungstenite::client::IntoClientRequest::into_client_request(url.as_str())
        .map_err(|error| format!("构造请求失败：{error}"))?;
    let mut request = request;
    let ua = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36 Edg/143.0.0.0";
    for (name, value) in [
        ("User-Agent", ua),
        (
            "Origin",
            "chrome-extension://jdiccldimpdaibmpdkjnbmckianbfold",
        ),
        ("Pragma", "no-cache"),
        ("Cache-Control", "no-cache"),
        ("Accept-Encoding", "gzip, deflate, br, zstd"),
        ("Accept-Language", "en-US,en;q=0.9"),
        ("Sec-WebSocket-Version", "13"),
    ] {
        request.headers_mut().insert(
            name,
            value.parse().map_err(|error| format!("请求头无效：{error}"))?,
        );
    }

    let (mut socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(|error| format!("连接 Edge 语音服务失败：{error}"))?;

    // 1) 告诉服务端要 mp3 输出。
    let config = "Content-Type:application/json; charset=utf-8\r\nPath:speech.config\r\n\r\n\
        {\"context\":{\"synthesis\":{\"audio\":{\"metadataoptions\":{\"sentenceBoundaryEnabled\":\"false\",\"wordBoundaryEnabled\":\"false\"},\"outputFormat\":\"audio-24khz-48kbitrate-mono-mp3\"}}}}\r\n";
    socket
        .send(Message::Text(config.into()))
        .await
        .map_err(|error| format!("发送配置失败：{error}"))?;

    // 2) 发 SSML。
    let lang_tag = if voice.starts_with("zh") {
        "zh-CN"
    } else if voice.starts_with("ja") {
        "ja-JP"
    } else if voice.starts_with("ko") {
        "ko-KR"
    } else if voice.starts_with("fr") {
        "fr-FR"
    } else if voice.starts_with("de") {
        "de-DE"
    } else if voice.starts_with("ru") {
        "ru-RU"
    } else if voice.starts_with("es") {
        "es-ES"
    } else {
        "en-US"
    };
    let ssml = format!(
        "<speak version=\"1.0\" xmlns=\"http://www.w3.org/2001/10/synthesis\" xml:lang=\"{lang_tag}\"><voice name=\"{voice}\">{}</voice></speak>",
        xml_escape(text)
    );
    let ssml_message = format!(
        "X-RequestId:{}\r\nContent-Type:application/ssml+xml\r\nPath:ssml\r\n\r\n{ssml}",
        uuid::Uuid::new_v4().simple()
    );
    socket
        .send(Message::Text(ssml_message.into()))
        .await
        .map_err(|error| format!("发送文本失败：{error}"))?;

    // 3) 收音频分块。二进制帧前 2 字节是头长度，之后是音频字节。
    let mut audio: Vec<u8> = Vec::new();
    while let Some(message) = socket.next().await {
        let message = message.map_err(|error| format!("读取音频失败：{error}"))?;
        match message {
            Message::Binary(data) => {
                if data.len() < 2 {
                    continue;
                }
                let header_len = u16::from_be_bytes([data[0], data[1]]) as usize;
                let start = 2 + header_len;
                if start < data.len() {
                    audio.extend_from_slice(&data[start..]);
                }
            }
            Message::Text(text) => {
                // 文本帧里 Path:turn.end 表示合成结束。
                if text.contains("Path:turn.end") {
                    break;
                }
            }
            Message::Close(_) => break,
            _ => {}
        }
    }
    let _ = socket.close(None).await;

    if audio.is_empty() {
        return Err("Edge 语音没有返回音频".into());
    }
    std::fs::write(path, &audio).map_err(|error| format!("写入音频失败：{error}"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    // 金标准由 edge-tts 7.4.2 在固定时间戳下生成。
    #[test]
    fn matches_edge_tts_golden() {
        assert_eq!(
            sec_ms_gec(1733662800.0),
            "0A4AB63622F0B0E8-7AA525353946902E93C1772EA51508024E45228A9ED8CC98B8657D44F49D7800"
        );
        assert_eq!(
            sec_ms_gec(1764800000.0),
            "D552D716712FF767-64BA9A704F0BAF2CA31B8A8EAE0AC430FA4C9C575F02996997CF5F190235067C"
        );
    }
}

#[cfg(test)]
mod live_tests {
    #[tokio::test]
    #[ignore]
    async fn live_synthesize_produces_audio() {
        let path = std::env::temp_dir().join("nibchat-edge-tts-live.mp3");
        super::synthesize("你好，这是在线语音测试。", "zh-CN", &path)
            .await
            .expect("合成应成功");
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        assert!(size > 2000, "音频太小：{size} 字节");
        let _ = std::fs::remove_file(&path);
    }
}
