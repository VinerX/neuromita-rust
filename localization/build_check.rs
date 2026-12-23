#![allow(dead_code)]

use std::collections::BTreeMap;

#[path = "compile_catalog.rs"]
mod catalog;
#[path = "../src/localization/error.rs"]
mod error;
#[path = "id.rs"]
mod id;
#[path = "../src/localization/message.rs"]
mod message;

use catalog::{FallbackPolicy, Localizer};
use error::LocalizationError;
use message::{Argument, LocalizedText};

pub fn compile(
    sources: BTreeMap<String, String>,
    bundles: &[(String, String)],
) -> Result<Vec<u8>, LocalizationError> {
    Localizer::from_bundles(
        sources,
        bundles
            .iter()
            .map(|(locale, json)| (locale.as_str(), json.as_str())),
        FallbackPolicy::EnglishThenSource,
    )?
    .encode_bundled()
}
