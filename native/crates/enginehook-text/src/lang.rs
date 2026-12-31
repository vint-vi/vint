//! The languages the interface is written in, and what each needs beyond its
//! words: the plural form of a count and the marks inside a number. The rules
//! are those of the Unicode CLDR for whole numbers
//! (<https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html>).
//! Shared with the build script: nothing here may need the rest of the crate.

/// A language of the interface. English is the source of every text.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    En,
    It,
    Fr,
    De,
    Es,
    PtBr,
    Pl,
    Ru,
    Ja,
    Ko,
    ZhCn,
    ZhTw,
    Tr,
}

impl Lang {
    pub const ALL: [Lang; 13] = [
        Lang::En,
        Lang::It,
        Lang::Fr,
        Lang::De,
        Lang::Es,
        Lang::PtBr,
        Lang::Pl,
        Lang::Ru,
        Lang::Ja,
        Lang::Ko,
        Lang::ZhCn,
        Lang::ZhTw,
        Lang::Tr,
    ];

    /// The value in the settings file and the name of the language's file.
    pub const fn code(self) -> &'static str {
        match self {
            Lang::En => "en",
            Lang::It => "it",
            Lang::Fr => "fr",
            Lang::De => "de",
            Lang::Es => "es",
            Lang::PtBr => "pt-br",
            Lang::Pl => "pl",
            Lang::Ru => "ru",
            Lang::Ja => "ja",
            Lang::Ko => "ko",
            Lang::ZhCn => "zh-cn",
            Lang::ZhTw => "zh-tw",
            Lang::Tr => "tr",
        }
    }

    /// The language's name in its own script: shown the same in every language.
    pub const fn name(self) -> &'static str {
        match self {
            Lang::En => "English",
            Lang::It => "Italiano",
            Lang::Fr => "Français",
            Lang::De => "Deutsch",
            Lang::Es => "Español",
            Lang::PtBr => "Português (Brasil)",
            Lang::Pl => "Polski",
            Lang::Ru => "Русский",
            Lang::Ja => "日本語",
            Lang::Ko => "한국어",
            Lang::ZhCn => "简体中文",
            Lang::ZhTw => "繁體中文",
            Lang::Tr => "Türkçe",
        }
    }

    pub fn from_code(code: &str) -> Option<Lang> {
        Lang::ALL.into_iter().find(|lang| lang.code().eq_ignore_ascii_case(code))
    }

    pub const fn index(self) -> usize {
        self as usize
    }

    /// The plural forms a count can take in this language, the last being the
    /// one every choice must have.
    pub const fn forms(self) -> &'static [&'static str] {
        match self {
            Lang::En | Lang::De | Lang::Tr => &["one", "other"],
            Lang::It | Lang::Es | Lang::Fr | Lang::PtBr => &["one", "many", "other"],
            Lang::Pl | Lang::Ru => &["one", "few", "many", "other"],
            Lang::Ja | Lang::Ko | Lang::ZhCn | Lang::ZhTw => &["other"],
        }
    }

    /// The plural form of the whole number `n`.
    pub const fn form(self, n: u64) -> &'static str {
        let (ones, tens) = (n % 10, n % 100);
        let teens = tens >= 12 && tens <= 14;
        match self {
            Lang::En | Lang::De | Lang::Tr => {
                if n == 1 { "one" } else { "other" }
            }
            Lang::It | Lang::Es => match n {
                1 => "one",
                _ if n != 0 && n % 1_000_000 == 0 => "many",
                _ => "other",
            },
            Lang::Fr | Lang::PtBr => match n {
                0 | 1 => "one",
                _ if n % 1_000_000 == 0 => "many",
                _ => "other",
            },
            Lang::Pl => {
                if n == 1 {
                    "one"
                } else if ones >= 2 && ones <= 4 && !teens {
                    "few"
                } else {
                    "many"
                }
            }
            Lang::Ru => {
                if ones == 1 && tens != 11 {
                    "one"
                } else if ones >= 2 && ones <= 4 && !teens {
                    "few"
                } else {
                    "many"
                }
            }
            Lang::Ja | Lang::Ko | Lang::ZhCn | Lang::ZhTw => "other",
        }
    }

    /// The mark before the decimals of a number.
    pub const fn decimal(self) -> char {
        match self {
            Lang::En | Lang::Ja | Lang::Ko | Lang::ZhCn | Lang::ZhTw => '.',
            Lang::It | Lang::Fr | Lang::De | Lang::Es | Lang::PtBr | Lang::Pl | Lang::Ru | Lang::Tr => ',',
        }
    }

    /// The mark between the thousands of a number of five digits or more
    /// (shorter ones are written whole in every language here: 3840).
    pub const fn thousands(self) -> char {
        match self {
            Lang::En | Lang::Ja | Lang::Ko | Lang::ZhCn | Lang::ZhTw => ',',
            Lang::It | Lang::De | Lang::Es | Lang::PtBr | Lang::Tr => '.',
            // A narrow space that does not break the line, and one that does not.
            Lang::Fr => '\u{202F}',
            Lang::Pl | Lang::Ru => '\u{A0}',
        }
    }

    /// Writes the whole number `n` as this language does.
    pub fn whole(self, n: i64, out: &mut String) {
        let digits = n.unsigned_abs().to_string();
        if n < 0 {
            out.push('-');
        }
        for (i, digit) in digits.chars().enumerate() {
            if i != 0 && (digits.len() - i) % 3 == 0 && digits.len() >= 5 {
                out.push(self.thousands());
            }
            out.push(digit);
        }
    }

    /// Writes `value` with `places` decimals as this language does.
    pub fn decimals(self, value: f64, places: u8, out: &mut String) {
        if !value.is_finite() {
            out.push('?');
            return;
        }
        let scale = 10f64.powi(i32::from(places));
        let scaled = (value.abs() * scale).round();
        if value < 0.0 && scaled != 0.0 {
            out.push('-');
        }
        self.whole((scaled / scale).trunc() as i64, out);
        if places != 0 {
            out.push(self.decimal());
            let rest = (scaled % scale) as u64;
            out.push_str(&format!("{rest:0width$}", width = usize::from(places)));
        }
    }
}
