//! Language codes shared by the browser, the server and saved profiles.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Lang {
    #[default]
    Nl,
    En,
    De,
    Fr,
    Es,
}

impl Lang {
    pub const ALL: [Self; 5] = [Self::Nl, Self::En, Self::De, Self::Fr, Self::Es];

    pub fn of(code: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|lang| lang.code() == code)
            .unwrap_or_default()
    }

    pub fn code(self) -> &'static str {
        self.pick(["nl", "en", "de", "fr", "es"])
    }

    pub fn name(self) -> &'static str {
        self.pick(["Nederlands", "English", "Deutsch", "Français", "Español"])
    }

    pub fn pick<T: Copy>(self, values: [T; 5]) -> T {
        values[self as usize]
    }

    pub fn label(self, label: &crate::branding::Label) -> &str {
        match self {
            Self::Nl => Some(&label.nl),
            Self::En => Some(&label.en),
            Self::De => label.de.as_ref(),
            Self::Fr => label.fr.as_ref(),
            Self::Es => label.es.as_ref(),
        }
        .unwrap_or(&label.en)
    }
}
