//! Public, read-only presentation settings. A package never contains credentials.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub en: String,
    pub nl: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: Label,
    pub url: String,
    pub icon: Option<String>,
    #[serde(default)]
    pub invert: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Brand {
    pub name: String,
    pub accent: String,
    pub hover: String,
    pub bar_hover: String,
    pub logo: Option<String>,
    pub favicon: Option<String>,
    pub font: Option<String>,
    pub home: Option<Label>,
    pub home_icon: Option<String>,
    pub menu_label: Label,
    pub menu_icon: Option<String>,
    pub shortcuts: Vec<Link>,
    pub menu: Vec<Link>,
    pub signed_in_as: Option<Label>,
}

impl Default for Brand {
    fn default() -> Self {
        Self {
            name: "Transflop".into(),
            accent: "#08756e".into(),
            hover: "#05635d".into(),
            bar_hover: "#055751".into(),
            logo: None,
            favicon: None,
            font: None,
            home: None,
            home_icon: None,
            menu_label: Label {
                en: "Apps".into(),
                nl: "Apps".into(),
            },
            menu_icon: None,
            shortcuts: vec![],
            menu: vec![],
            signed_in_as: None,
        }
    }
}

/// One snapshot per server start. Only referenced, validated assets are included.
#[derive(Default, Serialize, Deserialize)]
pub struct Bundle {
    pub brand: Brand,
    pub assets: BTreeMap<String, String>,
}

impl Bundle {
    pub fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        STANDARD.decode(self.assets.get(name)?).ok()
    }
}
