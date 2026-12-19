use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::LazyLock};
type Catalog = HashMap<String, String>;
static ZH: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../locales/zh-CN.json")).unwrap());
static EN: LazyLock<Catalog> =
    LazyLock::new(|| serde_json::from_str(include_str!("../locales/en.json")).unwrap());

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Lang {
    Zh,
    #[default]
    En,
}
impl Lang {
    pub fn t(self, k: &'static str) -> &'static str {
        let catalog = match self {
            Self::Zh => &ZH,
            Self::En => &EN,
        };
        catalog
            .get(k)
            .or_else(|| EN.get(k))
            .map(String::as_str)
            .unwrap_or(k)
    }
    pub fn native(self) -> cpui::Locale {
        match self {
            Self::Zh => cpui::Locale::zh_cn(),
            Self::En => cpui::Locale::en(),
        }
    }
}
#[test]
fn translations_match() {
    assert_eq!(ZH.len(), EN.len());
    for (k, v) in ZH.iter() {
        assert!(
            !v.is_empty() && EN.get(k).is_some_and(|e| !e.is_empty()),
            "{k}"
        );
    }
}
