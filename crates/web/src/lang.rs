//! The words on the page: Dutch, or English when someone chose that in the bar (a cookie remembers it). What the browser
//! asks for makes no difference.
//!
//! They are in `lang/<part>/<language>.json`: `frame` is what is around every screen, the settings and the label's
//! settings; `send`, `screens` and `admin` belong to those screens. In all but `frame` every key starts with the
//! part's name ("send.dropHere"), so no two of them take the same. `%%` is where a value goes (`with`). Dutch says "u".
//!
//! **Never keep words in a screen's state**: keep what they are about (a `No`, a number, a choice) and ask for the words
//! while drawing. The language can change at any moment, and half-made things stay as they are then.

use crate::net::{self, Said};
use std::cell::Cell;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lang {
    Nl,
    En,
}

impl Lang {
    pub fn label(self, label: &transflop_shared::branding::Label) -> &str {
        match self { Lang::Nl => &label.nl, Lang::En => &label.en }
    }

    /// What the cookie says; without one, or with something else in it: Dutch.
    pub fn of(cookie: &str) -> Lang {
        if cookie == "en" { Lang::En } else { Lang::Nl }
    }

    pub fn code(self) -> &'static str {
        match self {
            Lang::Nl => "nl",
            Lang::En => "en",
        }
    }
}

macro_rules! words {
    ($code:literal) => {
        [
            ("frame", include_str!(concat!("../lang/frame/", $code, ".json"))),
            ("send", include_str!(concat!("../lang/send/", $code, ".json"))),
            ("screens", include_str!(concat!("../lang/screens/", $code, ".json"))),
            ("admin", include_str!(concat!("../lang/admin/", $code, ".json"))),
        ]
    };
}
const NL: [(&str, &str); 4] = words!("nl");
const EN: [(&str, &str); 4] = words!("en");

/// Both languages, and which of them is spoken now. Every `View` has the same one, also that of work that was under
/// way when the language changed.
pub struct Words {
    now: Cell<Lang>,
    nl: HashMap<String, String>,
    en: HashMap<String, String>,
}

fn read(files: &[(&str, &str)]) -> HashMap<String, String> {
    files.iter().filter_map(|(_, text)| serde_json::from_str::<HashMap<_, _>>(text).ok()).flatten().collect()
}

impl Words {
    pub fn new(now: Lang) -> Words {
        let brand = &crate::branding().brand;
        let load = |files: &[(&str, &str)], lang: Lang| {
            let mut entries = read(files);
            for text in entries.values_mut() {
                if text.contains("{brand}") {
                    *text = text.replace("{brand}", &brand.name);
                }
            }
            if let Some(label) = &brand.signed_in_as {
                entries.insert("signedInAs".into(), lang.label(label).into());
            }
            entries
        };
        Words { now: Cell::new(now), nl: load(&NL, Lang::Nl), en: load(&EN, Lang::En) }
    }

    pub fn lang(&self) -> Lang {
        self.now.get()
    }

    /// From the next word on.
    pub fn speak(&self, lang: Lang) {
        self.now.set(lang);
    }

    fn find(&self, key: &str) -> Option<&str> {
        let own = if self.lang() == Lang::Nl { &self.nl } else { &self.en };
        own.get(key).map(|s| s.as_str())
    }

    /// The words of a key; `t("...")` with the key written out, so the test finds it.
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        let said = self.find(key);
        #[cfg(test)]
        assert!(said.is_some(), "no words for {key:?}");
        said.unwrap_or(key)
    }

    /// With each `%%` replaced by the next of these.
    pub fn with(&self, key: &str, values: &[&str]) -> String {
        let mut parts = self.t(key).split("%%");
        let mut out = parts.next().unwrap_or("").to_string();
        for (n, part) in parts.enumerate() {
            out += values.get(n).copied().unwrap_or("");
            out += part;
        }
        out
    }

    /// How long something is kept: "3 days".
    pub fn keep(&self, seconds: u64) -> String {
        let key = format!("r{seconds}");
        if let Some(said) = self.find(&key) {
            return said.to_string();
        }
        let (n, key) = match seconds {
            s if s % 86400 == 0 => (s / 86400, "rDays"),
            s if s % 3600 == 0 => (s / 3600, "rHours"),
            s => (s / 60, "rMinutes"),
        };
        self.with(key, &[&n.to_string()])
    }

    /// "Sun 27 Dec, 14:40"
    pub fn when(&self, seconds: u64) -> String {
        net::said(seconds, self.lang().code(), Said::When)
    }

    /// "24 December 2026"
    pub fn day(&self, seconds: u64) -> String {
        net::said(seconds, self.lang().code(), Said::Day)
    }

    /// "14:52"
    pub fn time(&self, seconds: u64) -> String {
        net::said(seconds, self.lang().code(), Said::Time)
    }

    /// A size that changes while one looks at it: always as many letters, so what stands behind it stays where it is.
    /// Whole numbers, or always one behind the comma (also a 0) where whole ones say too little: under 10 MB, and GB.
    pub fn counting(&self, bytes: u64) -> String {
        let (mut n, mut unit) = (bytes as f64 / 1024.0, 0);
        while n >= 1023.5 && unit < 4 {
            n /= 1024.0;
            unit += 1;
        }
        let said = if unit == 0 || unit == 1 && n >= 9.95 { format!("{n:.0}") } else { format!("{n:.1}") };
        let said = if self.lang() == Lang::Nl { said.replace('.', ",") } else { said };
        format!("{said} {}", ["kB", "MB", "GB", "TB", "PB"][unit])
    }

    /// "221.3 MB", in Dutch "221,3 MB". Less than 1 kB is said in bytes.
    pub fn size(&self, bytes: u64) -> String {
        if bytes < 1024 {
            return format!("{bytes} B");
        }
        let mut n = bytes as f64 / 1024.0;
        let mut unit = 0;
        // (1023.95 would be said as 1024.0.)
        while n >= 1023.95 && unit < 4 {
            n /= 1024.0;
            unit += 1;
        }
        let mut said = format!("{n:.1}");
        if let Some(round) = said.strip_suffix(".0") {
            said = round.to_string();
        }
        if self.lang() == Lang::Nl {
            said = said.replace('.', ",");
        }
        format!("{said} {}", ["kB", "MB", "GB", "TB", "PB"][unit])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dutch_unless_english_was_chosen() {
        assert_eq!(["", "nl", "en", "de", "en-GB"].map(Lang::of), [Lang::Nl, Lang::Nl, Lang::En, Lang::Nl, Lang::Nl]);
        let w = Words::new(Lang::of(""));
        assert_eq!(w.t("password"), "Wachtwoord");
        w.speak(Lang::En);
        assert_eq!(w.t("password"), "Password");
        w.speak(Lang::Nl);
        assert_eq!(w.t("password"), "Wachtwoord");
    }

    #[test]
    fn every_word_is_there_in_dutch_and_english() {
        let one = |text: &str, what: &str| -> HashMap<String, String> { serde_json::from_str(text).unwrap_or_else(|why| panic!("{what}: {why}")) };
        let mut seen = HashMap::new();
        for ((part, nl), (_, en)) in NL.into_iter().zip(EN) {
            let (nl, en) = (one(nl, part), one(en, part));
            for k in nl.keys().chain(en.keys()) {
                let (Some(a), Some(b)) = (nl.get(k), en.get(k)) else { panic!("{part}: {k} is in one of the two languages") };
                assert!(part == "frame" || k.starts_with(&format!("{part}.")), "{part}: {k} has to begin with {part:?} and a dot");
                assert_eq!(*seen.entry(k.clone()).or_insert(part), part, "{k} is in two files");
                assert_eq!(a.matches("%%").count(), b.matches("%%").count(), "{k}");
                assert!(!a.trim().is_empty() && !b.trim().is_empty(), "{k}");
            }
        }
    }

    /// Every `.t("key")` and `words.with("key"` in the page's source. (A key that isn't written out there is found by the
    /// tests that draw the screens: `t` stops them.)
    #[test]
    fn every_key_that_is_used_has_words() {
        let all = read(&EN);
        let mut found = 0;
        for file in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/src")).unwrap() {
            let path = file.unwrap().path();
            if path.ends_with("lang.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            let source: String = source.lines().filter(|l| !l.trim_start().starts_with("//")).collect();
            for call in [".t(", "words.with("] {
                for (at, _) in source.match_indices(call) {
                    let rest = source[at + call.len()..].trim_start();
                    let Some(key) = rest.strip_prefix('"').and_then(|r| r.split('"').next()) else { continue };
                    assert!(all.contains_key(key), "{}: no words for {key:?}", path.display());
                    found += 1;
                }
            }
        }
        assert!(found > 40, "only {found}: is this test still looking in the right place?");
    }

    #[test]
    fn the_fonts_hold_every_letter() {
        let fonts = [
            include_bytes!("../../../assets/fonts/LiberationSans-Regular.ttf").as_slice(),
            include_bytes!("../../../assets/fonts/LiberationSans-Bold.ttf").as_slice(),
        ];
        for bytes in fonts {
            let face = ttf_parser::Face::parse(bytes, 0).unwrap();
            for c in read(&NL).values().chain(read(&EN).values()).flat_map(|v| v.chars().collect::<Vec<_>>()) {
                assert!(face.glyph_index(c).is_some(), "{c:?}");
            }
        }
    }

    #[test]
    fn sizes_and_times() {
        let (en, nl) = (Words::new(Lang::En), Words::new(Lang::Nl));
        assert_eq!([0, 1023, 1024, 5202, 3 << 30].map(|n| en.size(n)), ["0 B", "1023 B", "1 kB", "5.1 kB", "3 GB"]);
        assert_eq!(en.size((1 << 20) - 1), "1 MB", "never 1024 kB");
        assert_eq!(nl.size(232_049_868), "221,3 MB");
        // What counts up keeps its shape.
        let mb = |n: f64| nl.counting((n * 1048576.0) as u64);
        assert_eq!([0.5, 8.0, 8.42, 9.96, 410.0, 410.3, 1023.8, 1024.0, 5939.0].map(mb), ["512 kB", "8,0 MB", "8,4 MB", "10 MB", "410 MB", "410 MB", "1,0 GB", "1,0 GB", "5,8 GB"]);
        assert_eq!([259_200, 432_000, 7200, 5400].map(|n| nl.keep(n)), ["3 dagen", "5 dagen", "2 uur", "90 minuten"]);
        assert_eq!(nl.with("until", &["morgen"]), "tot morgen");
        assert_eq!(en.with("until", &["100%%"]), "until 100%%", "what is put in stays as it is");
    }
}
