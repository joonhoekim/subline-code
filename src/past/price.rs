//! What tokens cost, in dollars for a million of them. The table has a date
//! and knows only the models it names: nothing is guessed from a similar name.
use super::scan::Tokens;
use crate::config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

const FILE: &str = "prices.json";
const BUILT_IN: &str = include_str!("prices.json");

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rate {
    pub input: f64,
    pub output: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cached: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write: Option<f64>,
    /// For a cache that lasts an hour.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_long: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Long {
    /// A request that reads more tokens than this has the other price.
    pub above: u64,
    pub rate: Rate,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Price {
    /// The first day, YYYY-MM-DD. Without one it holds from the beginning.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub rate: Rate,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub long: Option<Long>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prices {
    /// The day somebody last compared the table with the price lists.
    pub dated: String,
    pub models: BTreeMap<String, Vec<Price>>,
    /// The date of the entries that are the user's.
    #[serde(skip)]
    pub own: Option<String>,
}

impl Rate {
    /// None when tokens were used that have no price here.
    fn cost(&self, tokens: &Tokens) -> Option<f64> {
        let mut sum = 0.0;
        for (count, price) in [
            (tokens.input, Some(self.input)),
            (tokens.cached, self.cached),
            (tokens.write, self.write),
            (tokens.write_long, self.write_long),
            (tokens.output, Some(self.output)),
        ] {
            if count > 0 {
                sum += count as f64 * price?;
            }
        }
        Some(sum / 1e6)
    }
}

/// The name without the day of a release and without a mark for its context.
fn plain(model: &str) -> &str {
    let model = model.split_once('[').map_or(model, |(name, _)| name);
    let model = model.split_once('@').map_or(model, |(name, _)| name);
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    if let Some((name, day)) = model.rsplit_once('-')
        && digits(day, 8)
    {
        return name;
    }
    let end = model.len().saturating_sub(11);
    match model
        .get(end..)
        .map(|day| day.split('-').collect::<Vec<_>>())
    {
        Some(day) if matches!(&day[..], ["", y, m, d] if digits(y, 4) && digits(m, 2) && digits(d, 2)) => {
            &model[..end]
        }
        _ => model,
    }
}

impl Prices {
    pub fn built_in() -> Self {
        serde_json::from_str(BUILT_IN).expect("the built-in prices are valid")
    }

    /// The built-in table with the user's entries in place of its own.
    pub fn load() -> Result<Self, String> {
        let mut prices = Self::built_in();
        if let Some(text) = config::setting(FILE)? {
            let own: Self =
                serde_json::from_str(&text).map_err(|e| format!("Cannot read slc/{FILE} · {e}"))?;
            prices.own = Some(own.dated);
            prices.models.extend(own.models);
        }
        Ok(prices)
    }

    /// Whose prices these are and from when.
    pub fn about(&self) -> String {
        let own = self.own.as_ref();
        let own = own.map_or(String::new(), |day| format!(", your own of {day}"));
        format!("List prices of {}{own}", self.dated)
    }

    /// None for a model the table does not have.
    pub fn cost(&self, model: &str, day: &str, tokens: &Tokens) -> Option<f64> {
        let known = self.models.get(model);
        let all = known.or_else(|| self.models.get(plain(model)))?;
        let began = |p: &&Price| p.from.as_deref().is_none_or(|from| from <= day);
        let price = all
            .iter()
            .filter(began)
            .max_by_key(|p| p.from.as_deref().unwrap_or_default())?;
        let long = price.long.as_ref().filter(|l| tokens.read() > l.above);
        long.map_or(&price.rate, |l| &l.rate).cost(tokens)
    }
}
