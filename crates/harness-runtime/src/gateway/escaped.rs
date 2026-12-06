//! Measures text by the bytes it occupies once escaped inside a JSON string.

fn escaped_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\t' | '\r' | '\n' | '\u{8}' | '\u{c}' => 2,
        '\0'..='\u{1f}' => 6,
        _ => ch.len_utf8(),
    }
}

/// Returns the length of the longest prefix of `text` whose JSON-escaped form fits `budget` bytes.
#[must_use]
pub fn escaped_prefix(text: &str, budget: usize) -> usize {
    let mut left = budget;
    for (index, ch) in text.char_indices() {
        let Some(remaining) = left.checked_sub(escaped_len(ch)) else {
            return index;
        };
        left = remaining;
    }
    text.len()
}

/// Returns the start of the longest suffix of `text` whose JSON-escaped form fits `budget` bytes.
#[must_use]
pub fn escaped_suffix(text: &str, budget: usize) -> usize {
    let mut left = budget;
    for (index, ch) in text.char_indices().rev() {
        let Some(remaining) = left.checked_sub(escaped_len(ch)) else {
            return index + ch.len_utf8();
        };
        left = remaining;
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefix_and_suffix_respect_escape_cost_and_character_boundaries() {
        assert_eq!(escaped_prefix("a\"é", 3), 2);
        assert_eq!(escaped_prefix("abc", 9), 3);
        assert_eq!(escaped_prefix("\0\0", 6), 1);
        assert_eq!(escaped_suffix("é\"a", 3), 2);
        assert_eq!(escaped_suffix("abc", 9), 0);
        assert_eq!(escaped_suffix("xé", 1), 3);
    }
}
