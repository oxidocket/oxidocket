// SPDX-License-Identifier: MPL-2.0

//! Serde helpers shared by request types.

use serde::{Deserialize, Deserializer};

/// Distinguish "field absent" (`None`) from "field set to null" (`Some(None)`)
/// in PATCH bodies:
/// `#[serde(default, deserialize_with = "crate::api::serde_util::double_option")]`
pub fn double_option<'de, T, D>(de: D) -> Result<Option<Option<T>>, D::Error>
where
    T: Deserialize<'de>,
    D: Deserializer<'de>,
{
    Option::<T>::deserialize(de).map(Some)
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    #[derive(Deserialize)]
    struct Patch {
        #[serde(default, deserialize_with = "super::double_option")]
        lead: Option<Option<String>>,
    }

    #[test]
    fn absent_null_and_value_are_distinct() {
        let p: Patch = serde_json::from_str("{}").unwrap();
        assert_eq!(p.lead, None);
        let p: Patch = serde_json::from_str(r#"{"lead":null}"#).unwrap();
        assert_eq!(p.lead, Some(None));
        let p: Patch = serde_json::from_str(r#"{"lead":"x"}"#).unwrap();
        assert_eq!(p.lead, Some(Some("x".into())));
    }
}
