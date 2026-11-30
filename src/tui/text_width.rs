// 终端字符显示宽度计算与对齐工具（基于标准 unicode-width 处理 CJK 全角与 ASCII 混排）
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

/// 计算单个 Unicode 字符在终端中的显示列宽（0 / 1 / 2）
pub fn char_width(ch: char) -> usize {
    ch.width().unwrap_or(0)
}

/// 计算纯文本（不含 ANSI 转义序列）在终端中的显示列宽
pub fn str_width(s: &str) -> usize {
    s.width()
}

/// 按显示列宽截断文本，超出时末尾追加 `...`
pub fn truncate_to_width(s: &str, max_w: usize) -> String {
    if str_width(s) <= max_w {
        return s.to_string();
    }
    if max_w <= 3 {
        return ".".repeat(max_w);
    }
    let limit = max_w - 3;
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = char_width(ch);
        if w + cw > limit {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push_str("...");
    out
}

/// 按目标显示列宽左对齐（超出截断、不足右侧补空格）
#[allow(dead_code)]
pub fn pad_to_width(s: &str, target_w: usize) -> String {
    let mut out = truncate_to_width(s, target_w);
    let w = str_width(&out);
    if w < target_w {
        out.push_str(&" ".repeat(target_w - w));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cjk_display_width_and_padding() {
        assert_eq!(str_width("build/"), 6);
        assert_eq!(str_width("下载/"), 5);
        assert_eq!(str_width("<目录>"), 6);
        let a = pad_to_width("build/", 12);
        let b = pad_to_width("下载/", 12);
        assert_eq!(str_width(&a), 12);
        assert_eq!(str_width(&b), 12);
        assert_eq!(str_width(&truncate_to_width("中文长文件名测试.mp4", 10)), 9);
    }
}
