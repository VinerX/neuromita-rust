include!("../src/localization/catalog.rs");

impl Localizer {
    pub(super) fn encode_bundled(&self) -> Result<Vec<u8>, LocalizationError> {
        let catalogs = self
            .bundled
            .iter()
            .map(|(key, value)| (key, value.as_ref()))
            .collect::<BTreeMap<_, _>>();
        serde_json::to_vec(&catalogs).map_err(|e| LocalizationError::Catalog(e.to_string()))
    }

    pub(super) fn from_bundles<'a>(
        sources: BTreeMap<String, String>,
        bundles: impl IntoIterator<Item = (&'a str, &'a str)>,
        fallback: FallbackPolicy,
    ) -> Result<Self, LocalizationError> {
        let mut localizer = Self::from_sources(sources, fallback)?;
        let mut errors = Vec::new();
        for (locale, json) in bundles {
            if let Err(error) = LocaleId::new(locale).and_then(|id| localizer.merge_json(id, json))
            {
                errors.push(format!("{locale}: {error}"));
            }
        }
        errors.extend(
            localizer
                .validation_errors()
                .into_iter()
                .map(|(locale, error)| format!("{locale}: {error}")),
        );
        if !errors.is_empty() {
            return Err(LocalizationError::Catalog(format!(
                "\n  {}",
                errors.join("\n  ")
            )));
        }
        localizer.bundled = localizer.catalogs.clone();
        Ok(localizer)
    }
}
