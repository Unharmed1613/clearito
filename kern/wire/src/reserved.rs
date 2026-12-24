use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use unicode_security::skeleton;

/// Whether the name looks like it comes from clearito itself. This cannot catch every spelling.
pub fn is_reserved(name: &str) -> bool {
    simplified(name).contains(&simplified("clearito"))
}

/// Maps characters that look alike to the same letter and drops everything that is not a letter.
fn simplified(name: &str) -> String {
    let plain: String = name.nfkd().filter(|c| !is_combining_mark(*c)).collect();
    skeleton(&plain)
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'i' | '1' | '|' => 'l',
            '0' => 'o',
            c => c,
        })
        .filter(|c| c.is_alphabetic())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_names() {
        for name in [
            "clearito",
            "clearito Support",
            "CLEARITO",
            "cIearito",
            "clear1to",
            "clearit0",
            "c l e a r i t o",
            "clearíto",
            "сlеаritо",
            "ｃｌｅａｒｉｔｏ",
            "Team clear|to",
            "CLEARİTO",
        ] {
            assert!(is_reserved(name), "{name}");
        }
    }

    #[test]
    fn ordinary_names_are_free() {
        for name in [
            "Clara",
            "Clarito",
            "Clear",
            "Rito",
            "Support",
            "محمد",
            "李雷",
            "Zoë 🎉",
            "",
        ] {
            assert!(!is_reserved(name), "{name}");
        }
    }
}
