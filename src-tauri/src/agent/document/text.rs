pub fn truncate(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        return text.to_string();
    }
    let kept: String = text.chars().take(limit).collect();
    format!("{kept}…（已截断）")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_text_passes_through_unchanged() {
        assert_eq!(truncate("hello", 10), "hello");
        assert_eq!(truncate("", 5), "");
    }

    #[test]
    fn exactly_at_the_limit_is_not_truncated() {
        assert_eq!(truncate("12345", 5), "12345");
    }

    #[test]
    fn over_the_limit_keeps_the_prefix_and_marks_it() {
        let out = truncate("1234567890", 4);
        assert!(out.starts_with("1234"));
        assert!(out.ends_with("（已截断）"));
    }

    #[test]
    fn chinese_text_is_cut_by_char_not_byte() {
        // 按字节切会把汉字劈成半个，这里确认按字符切。
        let out = truncate("一二三四五六七八九十", 3);
        assert!(out.starts_with("一二三"), "实际是：{out}");
        assert!(out.ends_with("（已截断）"));
    }
}
