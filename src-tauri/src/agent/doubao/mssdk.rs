//! msToken 的获取与刷新。
//!
//! msToken 是 query 里的一个参数，被 a_bogus 一起签进去。它有过期时间，
//! 过期后表现为「一个有效事件都收不到」。刷新方式是固定的一次 HTTP 调用：
//! 把设备指纹打包成 strData 发给 mssdk，从响应头 `x-ms-token` 取新值。

use serde_json::Value;

use crate::agent::doubao::util::{base64_like, base64_std_decode, now_ms, rc4, STD_ALPHABET};

pub const MSSDK_URL: &str = "https://mssdk.bytedance.com/web/r/token?ms_appid=497858";

/// strData 用的字母表。
pub const S1: &[u8; 64] = b"Dkdpgh4ZKsQB80/Mfvw36XI1R25+WUAlEi7NLboqYTOPuzmFjJnryx9HVGcaStCe";

pub fn b64_s1_encode(data: &[u8]) -> String {
    base64_like(data, S1)
}

/// s1 字母表解码（调试/自检用）。
#[allow(dead_code)] // 只在测试与排查时用到
pub fn b64_s1_decode(text: &str) -> Vec<u8> {
    let mut padded = text.to_string();
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let std: String = padded
        .chars()
        .map(|c| {
            if c == '=' {
                '='
            } else {
                let idx = S1.iter().position(|&x| x == c as u8).unwrap_or(0);
                STD_ALPHABET[idx] as char
            }
        })
        .collect();
    base64_std_decode(&std)
}

/// `'A' + key + RC4(key, JSON(fingerprint))`，再按 s1 表编码。
pub fn generate_strdata(fingerprint: &Value) -> String {
    let mut key = [0u8; 1];
    key.copy_from_slice(&uuid::Uuid::new_v4().into_bytes()[..1]);
    let plain = serde_json::to_string(fingerprint).unwrap_or_else(|_| "{}".into());
    let mut payload = vec![b'A', key[0]];
    payload.extend_from_slice(&rc4(&key, plain.as_bytes()));
    b64_s1_encode(&payload)
}

/// 用设备指纹换一个新的 msToken。
pub async fn refresh_token(
    http: &reqwest::Client,
    user_agent: &str,
    fingerprint: &Value,
) -> Result<String, String> {
    let body = serde_json::json!({
        "magic": 538_969_122,
        "version": 1,
        "dataType": 8,
        "strData": generate_strdata(fingerprint),
        "tspFromClient": now_ms(),
        "ulr": 0,
    });

    let response = http
        .post(MSSDK_URL)
        .header("Content-Type", "text/plain;charset=UTF-8")
        .header("User-Agent", user_agent)
        .header("Referer", "https://www.doubao.com/")
        .body(serde_json::to_string(&body).unwrap_or_default())
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await
        .map_err(|error| format!("刷新 msToken 失败：{error}"))?;

    let token = response
        .headers()
        .get("x-ms-token")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();

    if token.is_empty() {
        return Err("刷新 msToken 未拿到新值（登录态可能已失效）".into());
    }
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn s1_alphabet_roundtrip() {
        let data: Vec<u8> = (0..32).collect();
        let encoded = b64_s1_encode(&data);
        assert_eq!(encoded, "DDgdDjfhkEWKdfYBpDy/pJDvgi86hvR14kL54JjUZiS=");
        assert_eq!(b64_s1_decode(&encoded), data);
    }

    #[test]
    fn strdata_has_expected_prefix_and_roundtrips() {
        let fingerprint = serde_json::json!({"nWID": {"screen": "1280x800"}, "wID": {"msgType": 3}});
        let strdata = generate_strdata(&fingerprint);
        let raw = b64_s1_decode(&strdata);
        assert_eq!(raw[0], b'A', "首字节必须是 'A'");
        let key = raw[1];
        let plain = rc4(&[key], &raw[2..]);
        let parsed: Value = serde_json::from_slice(&plain).expect("解密后应能还原 JSON");
        assert_eq!(parsed, fingerprint);
    }

    #[test]
    fn strdata_changes_every_call() {
        let fingerprint = serde_json::json!({"a": 1});
        assert_ne!(generate_strdata(&fingerprint), generate_strdata(&fingerprint));
    }
}
