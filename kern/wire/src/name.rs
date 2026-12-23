use std::fmt;

const MAX_CHARS: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameError {
    Empty,
    TooLong,
}

impl fmt::Display for NameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NameError::Empty => "name is empty",
            NameError::TooLong => "name is too long",
        })
    }
}

impl std::error::Error for NameError {}

/// Removes everything that could make a name invisible or let it pass for another one.
pub fn clean_name(input: &str) -> Result<String, NameError> {
    let visible: String = input
        .chars()
        .filter(|c| c.is_whitespace() || !is_invisible(*c))
        .collect();
    let name = visible.split_whitespace().collect::<Vec<_>>().join(" ");
    match name.chars().count() {
        0 => Err(NameError::Empty),
        1..=MAX_CHARS => Ok(name),
        _ => Err(NameError::TooLong),
    }
}

/// Control characters, everything Unicode calls "default ignorable" (which includes the marks that
/// change the writing direction), and the empty Braille pattern.
fn is_invisible(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
            | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_is_cleaned() {
        assert_eq!(clean_name("  Ada \t\n  Lovelace  ").unwrap(), "Ada Lovelace");
        for c in [
            '\u{202e}',
            '\u{2066}',
            '\u{200b}',
            '\u{200d}',
            '\u{feff}',
            '\u{ad}',
            '\u{3164}',
            '\0',
            '\u{7}',
            '\u{9b}',
            '\u{61c}',
            '\u{fe0f}',
            '\u{2060}',
            '\u{115f}',
            '\u{e0041}',
            '\u{2800}',
        ] {
            assert_eq!(clean_name(&format!("A{c}d{c}a{c}")).unwrap(), "Ada", "{c:?}");
            assert_eq!(clean_name(&format!("Ada {c} L")).unwrap(), "Ada L", "{c:?}");
        }
        for unchanged in ["محمد عبد الله", "Jürgen Weiß", "李雷", "Zoë 🎉"] {
            assert_eq!(clean_name(unchanged).unwrap(), unchanged);
        }
    }

    #[test]
    fn name_length() {
        assert_eq!(clean_name(&"ä".repeat(40)).unwrap().chars().count(), 40);
        assert_eq!(clean_name(&"ä".repeat(41)), Err(NameError::TooLong));
        assert!(clean_name(&format!("{}\u{200b} ", "x".repeat(40))).is_ok());
        for empty in ["", "   ", "\u{200b}\u{202e}", " \u{3164} "] {
            assert_eq!(clean_name(empty), Err(NameError::Empty), "{empty:?}");
        }
    }
}
