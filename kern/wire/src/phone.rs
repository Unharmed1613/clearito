/// Turns "0171 3920000", "+49 171…" and "0049171…" into "+491713920000". Returns `None` for
/// anything that is not a German mobile number.
pub fn german_mobile(input: &str) -> Option<String> {
    let compact: String = input
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '/' | '-'))
        .collect();
    let national = match compact
        .strip_prefix("+49")
        .or_else(|| compact.strip_prefix("0049"))
    {
        Some(rest) => rest.strip_prefix("(0)").unwrap_or(rest).replace(['(', ')'], ""),
        None => compact.replace(['(', ')'], "").strip_prefix('0')?.to_owned(),
    };
    is_mobile(national.as_bytes()).then(|| format!("+49{national}"))
}

/// `1(5\d{9}|(6[023]|7\d)\d{7,8})`
fn is_mobile(digits: &[u8]) -> bool {
    if !digits.iter().all(u8::is_ascii_digit) {
        return false;
    }
    match digits {
        [b'1', b'5', rest @ ..] => rest.len() == 9,
        [b'1', b'6', b'0' | b'2' | b'3', rest @ ..] | [b'1', b'7', _, rest @ ..] => {
            matches!(rest.len(), 7 | 8)
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_german_mobiles() {
        for input in [
            "0171 3920000",
            "01713920000",
            "+49 171 3920000",
            "+491713920000",
            "0049171 3920000",
            "0171/3920000",
            "0171-392-00-00",
            "(0171) 3920000",
            "+49 (0)171 3920000",
            "0049 (0) 171 3920000",
            " 0171\u{a0}3920000 ",
        ] {
            assert_eq!(german_mobile(input).as_deref(), Some("+491713920000"), "{input}");
        }
        for valid in ["+4915123456789", "+491601234567", "+4917612345678"] {
            assert_eq!(german_mobile(valid).as_deref(), Some(valid));
        }
    }

    #[test]
    fn rejects_everything_else() {
        for input in [
            "",
            "+49",
            "030 12345678",
            "+43 664 1234567",
            "+1 202 5550123",
            "+49 171 392000",
            "+49 171 392000000",
            "+49 151 2345678",
            "+49 151 234567890",
            "+49 161 1234567",
            "+49 0171 3920000",
            "+49 (0)(0)171 3920000",
            "171 3920000",
            "0171 392000a",
            "0171 392٠٠٠٠",
            "++491713920000",
            "0171+3920000",
        ] {
            assert_eq!(german_mobile(input), None, "{input}");
        }
    }
}
