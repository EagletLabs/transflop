//! Public, read-only presentation settings. A package never contains credentials.
use base64::{engine::general_purpose::STANDARD, Engine};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Optional overrides for the light deployment theme.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorRole {
    Ink,
    Soft,
    Deep,
    Sky,
    SkyOver,
    Pale,
    PaleOver,
    Ground,
    Line,
    PartLine,
    Dashes,
    Good,
    GoodDeep,
    GoodPale,
    GoodOver,
    GoodLine,
    GoodTile,
    Warn,
    WarnLine,
    Bad,
    BadPale,
    BadLine,
    Off,
    OffText,
    Violet,
    Grey,
    SwitchOff,
    Track,
    OnDeepHint,
    OnDeep,
    NameFrom,
    NameTo,
    Panel,
    Card,
    OnPrimary,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Label {
    pub en: String,
    pub nl: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub de: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub es: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub label: Label,
    pub url: String,
    pub icon: Option<String>,
    #[serde(default)]
    pub invert: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct Brand {
    pub name: String,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub colors: BTreeMap<ColorRole, String>,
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
            colors: BTreeMap::new(),
            accent: "#3b5bdb".into(),
            hover: "#2f47b0".into(),
            bar_hover: "#293e99".into(),
            logo: None,
            favicon: None,
            font: None,
            home: None,
            home_icon: None,
            menu_label: Label {
                en: "Apps".into(),
                nl: "Apps".into(),
                de: Some("Apps".into()),
                fr: Some("Applications".into()),
                es: Some("Aplicaciones".into()),
            },
            menu_icon: None,
            shortcuts: vec![],
            menu: vec![],
            signed_in_as: None,
        }
    }
}

/// One complete snapshot. Only referenced, validated assets are included.
#[derive(Default, Serialize, Deserialize)]
pub struct Bundle {
    pub brand: Brand,
    #[serde(default)]
    pub custom: bool,
    pub assets: BTreeMap<String, String>,
}

impl Bundle {
    pub fn bytes(&self, name: &str) -> Option<Vec<u8>> {
        STANDARD.decode(self.assets.get(name)?).ok()
    }
}
