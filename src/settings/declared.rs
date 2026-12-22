//! Settings an area declares next to the code that reads them. The page draws
//! them after the general ones and the file stores them under their key.
use super::Preferences;
use serde::{
    Deserialize,
    de::{
        DeserializeSeed, Deserializer, Error, IntoDeserializer, MapAccess, Visitor,
        value::MapAccessDeserializer,
    },
};
use serde_json::Value;
use std::fmt;

/// Every declared setting, in the order of the page and the file.
pub const DECLARED: &[&Setting] = &[
    &crate::listing::SORT,
    &crate::listing::GROUP,
    &crate::listing::SHOWN,
    &crate::listing::DETAILS,
    &crate::forge::PULLS,
    &crate::branch::fetch::EVERY,
    &crate::resources::alert::MEMORY,
    &crate::resources::alert::DISK,
    &crate::files::READ,
    &crate::before::SCREENS,
    &crate::past::WORDS,
    &crate::app::explorer::HIDDEN_FILES,
    &crate::app::explorer::IGNORED_FILES,
    &crate::app::explorer::FOLLOW,
    &crate::files::WRAP,
    &crate::diff::SPLIT,
];

#[derive(Debug, PartialEq, Eq)]
pub struct Setting {
    /// The name in the file. Renaming one drops the saved choice.
    pub key: &'static str,
    pub name: &'static str,
    pub description: &'static str,
    pub kind: Kind,
    /// The position in the options, 0 or 1 for a switch.
    pub default: u8,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Kind {
    /// Off or on, saved as false or true.
    Switch,
    /// One of several, as (saved value, label) and in page order.
    Choice {
        values: &'static [&'static str],
        labels: &'static [&'static str],
    },
}

impl Setting {
    pub fn options(&self) -> &'static [&'static str] {
        match self.kind {
            Kind::Switch => &["Off", "On"],
            Kind::Choice { labels, .. } => labels,
        }
    }

    fn value(&self, choice: u8) -> Value {
        match self.kind {
            Kind::Switch => (choice != 0).into(),
            Kind::Choice { values, .. } => values[choice as usize].into(),
        }
    }

    fn read<'de, M: MapAccess<'de>>(&self, map: &mut M) -> Result<u8, M::Error> {
        match self.kind {
            Kind::Switch => map.next_value::<bool>().map(u8::from),
            Kind::Choice { values, .. } => {
                let text = map.next_value::<String>()?;
                values
                    .iter()
                    .position(|v| *v == text)
                    .map(|i| i as u8)
                    .ok_or_else(|| Error::custom(format!("unknown {} `{text}`", self.key)))
            }
        }
    }
}

/// One choice for each declared setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Choices([u8; DECLARED.len()]);

impl Default for Choices {
    fn default() -> Self {
        Self(std::array::from_fn(|i| DECLARED[i].default))
    }
}

fn index(setting: &Setting) -> usize {
    DECLARED
        .iter()
        .position(|s| *s == setting)
        .expect("a declared setting is in the list")
}

impl Preferences {
    pub fn on(&self, setting: &Setting) -> bool {
        self.choice(setting) != 0
    }

    pub fn choice(&self, setting: &Setting) -> usize {
        self.declared.0[index(setting)].into()
    }

    pub fn choose(&mut self, setting: &Setting, choice: usize) {
        self.declared.0[index(setting)] = choice as u8;
    }

    pub(super) fn from_json(text: &str) -> serde_json::Result<Self> {
        let mut json = serde_json::Deserializer::from_str(text);
        let prefs = json.deserialize_map(Reader)?;
        json.end()?;
        Ok(prefs)
    }

    pub(super) fn to_json(self) -> serde_json::Result<String> {
        let general = serde_json::to_string_pretty(&self)?;
        let mut text = general.trim_end_matches("\n}").to_owned();
        // An slc from before a setting refuses the whole file when it names one.
        // Such a file is written only once the user has chosen something new.
        let chosen = DECLARED.iter().zip(self.declared.0);
        for (setting, choice) in chosen.filter(|(s, choice)| s.default != *choice) {
            text += &format!(",\n  \"{}\": {}", setting.key, setting.value(choice));
        }
        Ok(text + "\n}\n")
    }
}

/// Takes the declared keys out of the object. The rest goes to the general
/// fields, which still reject a name nobody knows.
struct Reader;

impl<'de> Visitor<'de> for Reader {
    type Value = Preferences;

    fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("struct Preferences")
    }

    fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Preferences, M::Error> {
        let mut declared = Choices::default();
        let general = General {
            map,
            declared: &mut declared,
        };
        let mut prefs = Preferences::deserialize(MapAccessDeserializer::new(general))?;
        prefs.declared = declared;
        Ok(prefs)
    }
}

struct General<'a, M> {
    map: M,
    declared: &'a mut Choices,
}

impl<'de, M: MapAccess<'de>> MapAccess<'de> for General<'_, M> {
    type Error = M::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, M::Error> {
        while let Some(key) = self.map.next_key::<String>()? {
            let Some(i) = DECLARED.iter().position(|s| s.key == key) else {
                return seed.deserialize(key.into_deserializer()).map(Some);
            };
            self.declared.0[i] = DECLARED[i].read(&mut self.map)?;
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, M::Error> {
        self.map.next_value_seed(seed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declared_settings_follow_the_general_ones_and_bad_values_are_located() {
        let mut prefs = Preferences::default();
        for setting in DECLARED {
            assert_eq!(prefs.choice(setting), usize::from(setting.default));
        }
        // As the file was before there were declared settings: an earlier slc
        // reads it until something new is chosen.
        let known = "\"waiting_effect\": \"breathe\"\n}\n";
        assert!(prefs.to_json().unwrap().ends_with(known));
        for setting in DECLARED {
            let last = setting.options().len() - 1;
            let other = if setting.default == 0 { last } else { 0 };
            prefs.choose(setting, other);
        }
        let text = prefs.to_json().unwrap();
        assert!(
            text.ends_with("\"wrap_files\": true,\n  \"split_diffs\": true\n}\n"),
            "{text}"
        );
        assert_eq!(Preferences::from_json(&text).unwrap(), prefs);
        for (text, message) in [
            ("{\n\"wrap_files\": 1}", "expected a boolean at line 2"),
            ("{\n\"other\": 1}", "unknown field `other`"),
            ("{} {}", "trailing characters"),
            ("[]", "expected struct Preferences"),
        ] {
            let error = Preferences::from_json(text).unwrap_err().to_string();
            assert!(error.contains(message), "{error}");
        }
    }

    #[test]
    fn a_choice_is_saved_by_value_and_shown_by_label() {
        let order = Setting {
            key: "order",
            name: "Order",
            description: "",
            kind: Kind::Choice {
                values: &["name", "date"],
                labels: &["By name", "Newest"],
            },
            default: 0,
        };
        assert_eq!(order.options()[1], "Newest");
        assert_eq!(order.value(1), "date");
        for (value, expected) in [("date", Some(1)), ("Newest", None)] {
            struct One<'a>(&'a Setting);
            impl<'de> Visitor<'de> for One<'_> {
                type Value = u8;
                fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                    f.write_str("an object")
                }
                fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<u8, M::Error> {
                    map.next_key::<String>()?;
                    self.0.read(&mut map)
                }
            }
            let text = format!("{{\"order\": \"{value}\"}}");
            let mut json = serde_json::Deserializer::from_str(&text);
            assert_eq!(json.deserialize_map(One(&order)).ok(), expected);
        }
    }
}
