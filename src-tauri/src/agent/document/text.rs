/// 超长时保留头尾、砍掉中间。
///
/// 命令输出两头都可能有重要信息：开头是命令回显，结尾是报错或结论。
/// 只留头会把最常看的报错丢掉。
pub fn truncate_keep_ends(text: &str, limit: usize) -> String {
    let total = text.chars().count();
    if total <= limit {
        return text.to_string();
    }
    let head_len = limit / 4;
    let tail_len = limit - head_len;
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(total - tail_len).collect();
    format!(
        "{head}\n…（中间省略 {} 个字符）…\n{tail}",
        total.saturating_sub(limit)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_ends_preserves_head_and_tail() {
        let text: String = (0..1000).map(|index| char::from(b'a' + (index % 26) as u8)).collect();
        let out = truncate_keep_ends(&text, 100);
        let chars: Vec<char> = text.chars().collect();
        assert!(out.starts_with(&chars[..25].iter().collect::<String>()));
        assert!(out.ends_with(&chars[925..].iter().collect::<String>()));
        assert!(out.contains("中间省略 900 个字符"));
    }

    #[test]
    fn keep_ends_leaves_short_text_alone() {
        assert_eq!(truncate_keep_ends("hello", 10), "hello");
    }
}
