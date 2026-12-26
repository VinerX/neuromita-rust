use super::{PresetCatalogError, PresetCredentials};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    fs::File,
    io::Read,
    path::PathBuf,
};

const MAX_CREDENTIAL_BYTES: u64 = 1_048_576;

#[derive(Clone, PartialEq, Eq)]
pub struct SecretKey(std::sync::Arc<str>);
impl SecretKey {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into().into())
    }
    pub fn expose(&self) -> &str {
        &self.0
    }
}
impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey([REDACTED])")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "source", content = "name", rename_all = "snake_case")]
pub enum CredentialReference {
    Environment(String),
    Local(String),
}

impl CredentialReference {
    pub fn parse(value: &str) -> Result<Self, PresetCatalogError> {
        let reference = match value.split_once(':') {
            Some(("env", name)) => Self::Environment(name.into()),
            Some(("local", name)) => Self::Local(name.into()),
            _ => {
                return Err(PresetCatalogError::Invalid(
                    "credential reference requires env: or local:".into(),
                ));
            }
        };
        reference.validate()?;
        Ok(reference)
    }
    pub fn validate(&self) -> Result<(), PresetCatalogError> {
        let name = match self {
            Self::Environment(name) | Self::Local(name) => name,
        };
        if name.is_empty()
            || name.len() > 128
            || name.as_bytes()[0].is_ascii_digit()
            || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            return Err(PresetCatalogError::Invalid(
                "invalid credential reference name".into(),
            ));
        }
        Ok(())
    }
}
impl From<String> for CredentialReference {
    fn from(name: String) -> Self {
        Self::Environment(name)
    }
}
impl From<&str> for CredentialReference {
    fn from(name: &str) -> Self {
        Self::Environment(name.into())
    }
}
impl fmt::Display for CredentialReference {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Environment(name) => write!(f, "env:{name}"),
            Self::Local(name) => write!(f, "local:{name}"),
        }
    }
}

pub struct ApplicationPresetCredentials {
    path: PathBuf,
    writes: std::sync::Mutex<()>,
}
impl ApplicationPresetCredentials {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            writes: std::sync::Mutex::new(()),
        }
    }

    pub(crate) fn secure_existing(&self) -> Result<(), PresetCatalogError> {
        self.open_local().map(|_| ())
    }

    fn open_local(&self) -> Result<Option<File>, PresetCatalogError> {
        let mut options = std::fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY);
        }
        let storage_error =
            || PresetCatalogError::Storage("cannot open private local credential store".into());
        let file = match options.open(&self.path) {
            Ok(file) => file,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(storage_error()),
        };
        let metadata = file.metadata().map_err(|_| storage_error())?;
        if !metadata.is_file() || metadata.len() > MAX_CREDENTIAL_BYTES {
            return Err(storage_error());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            if metadata.nlink() != 1 {
                return Err(storage_error());
            }
            if metadata.permissions().mode() & 0o7777 != 0o600 {
                file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    .map_err(|_| storage_error())?;
            }
        }
        Ok(Some(file))
    }

    fn read_local(&self) -> Result<Option<BTreeMap<String, String>>, PresetCatalogError> {
        let Some(file) = self.open_local()? else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        file.take(MAX_CREDENTIAL_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| {
                PresetCatalogError::Storage("cannot read local credential store".into())
            })?;
        if bytes.len() as u64 > MAX_CREDENTIAL_BYTES {
            return Err(PresetCatalogError::Storage(
                "local credential store exceeds bounds".into(),
            ));
        }
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| PresetCatalogError::Storage("invalid local credential store".into()))
    }
}
fn validate_key(key: &SecretKey) -> Result<(), PresetCatalogError> {
    let value = key.expose();
    if value.is_empty()
        || value.len() > 16_384
        || value.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(PresetCatalogError::Invalid(
            "API key must be nonempty without whitespace".into(),
        ));
    }
    Ok(())
}

const MANAGED_PREFIX: &str = "preset_managed_";

pub(super) fn managed_name(name: &str) -> bool {
    name.strip_prefix(MANAGED_PREFIX).is_some_and(|suffix| {
        suffix.len() == 32
            && suffix
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Ephemeral edit batch, never an authoritative credential store.
pub(super) struct CredentialEdit<'a> {
    backing: &'a dyn PresetCredentials,
    staged: Vec<(String, SecretKey)>,
}

impl<'a> CredentialEdit<'a> {
    pub(super) fn new(backing: &'a dyn PresetCredentials) -> Self {
        Self {
            backing,
            staged: Vec::new(),
        }
    }

    pub(super) fn stage(
        &mut self,
        key: &SecretKey,
    ) -> Result<CredentialReference, PresetCatalogError> {
        validate_key(key)?;
        if let Some((name, _)) = self.staged.iter().find(|(_, value)| value == key) {
            return Ok(CredentialReference::Local(name.clone()));
        }
        let name = format!("{MANAGED_PREFIX}{}", uuid::Uuid::new_v4().simple());
        self.staged.push((name.clone(), key.clone()));
        Ok(CredentialReference::Local(name))
    }

    pub(super) fn resolve(
        &self,
        reference: &CredentialReference,
    ) -> Result<String, PresetCatalogError> {
        if let CredentialReference::Local(name) = reference
            && let Some((_, value)) = self.staged.iter().find(|(candidate, _)| candidate == name)
        {
            return Ok(value.expose().to_owned());
        }
        self.backing.resolve(reference)
    }

    pub(super) fn owns(&self, name: &str) -> bool {
        self.staged.iter().any(|(candidate, _)| candidate == name)
    }

    pub(super) fn commit(&self) -> Result<(), PresetCatalogError> {
        self.backing.store_catalog_batch(&self.staged)
    }

    pub(super) fn rollback_unpublished(&self) {
        let names = self.staged.iter().map(|(name, _)| name.as_str()).collect();
        if let Err(error) = self.backing.discard_catalog_keys(&names) {
            tracing::warn!(%error, "unpublished credential cleanup deferred");
        }
    }
}

impl ApplicationPresetCredentials {
    fn publish_local(
        &self,
        values: &BTreeMap<String, String>,
    ) -> Result<crate::portable::PublicationDurability, PresetCatalogError> {
        let bytes = serde_json::to_vec_pretty(values)
            .map_err(|_| PresetCatalogError::Storage("cannot encode credential store".into()))?;
        if bytes.len() as u64 > MAX_CREDENTIAL_BYTES {
            return Err(PresetCatalogError::Storage(
                "credential store exceeds bounds".into(),
            ));
        }
        crate::portable::file_publication::atomic_replace_private(&self.path, &bytes)
            .map_err(|_| PresetCatalogError::Storage("cannot save local credential store".into()))
    }

    fn remove_managed(&self, remove: impl Fn(&str) -> bool) -> Result<(), PresetCatalogError> {
        let _guard = self.writes.lock().expect("credential store poisoned");
        let Some(mut values) = self.read_local()? else {
            return Ok(());
        };
        let before = values.len();
        values.retain(|name, _| !managed_name(name) || !remove(name));
        if values.len() != before
            && let crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(reason) =
                self.publish_local(&values)?
        {
            tracing::warn!(%reason, "managed credential retirement durability unconfirmed");
        }
        Ok(())
    }
}

impl PresetCredentials for ApplicationPresetCredentials {
    fn store(&self, key: &SecretKey) -> Result<CredentialReference, PresetCatalogError> {
        validate_key(key)?;
        let _guard = self.writes.lock().expect("credential store poisoned");
        let mut values = self.read_local()?.unwrap_or_default();
        let name = format!("preset_{}", uuid::Uuid::new_v4().simple());
        if values.contains_key(&name) {
            return Err(PresetCatalogError::Storage(
                "credential identifier collision".into(),
            ));
        }
        values.insert(name.clone(), key.expose().into());
        if let crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(reason) =
            self.publish_local(&values)?
        {
            tracing::warn!(%reason, "credential publication durability unconfirmed");
        }
        Ok(CredentialReference::Local(name))
    }

    fn store_catalog_batch(&self, keys: &[(String, SecretKey)]) -> Result<(), PresetCatalogError> {
        if keys.is_empty() {
            return Ok(());
        }
        let _guard = self.writes.lock().expect("credential store poisoned");
        let mut values = self.read_local()?.unwrap_or_default();
        for (name, key) in keys {
            validate_key(key)?;
            if !managed_name(name) || values.contains_key(name) {
                return Err(PresetCatalogError::Storage(
                    "invalid or duplicate managed credential identifier".into(),
                ));
            }
            values.insert(name.clone(), key.expose().into());
        }
        match self.publish_local(&values)? {
            crate::portable::PublicationDurability::Durable => Ok(()),
            crate::portable::PublicationDurability::PublishedDurabilityUnconfirmed(_) => {
                Err(PresetCatalogError::Storage(
                    "credentials published but durability unconfirmed; preset not published".into(),
                ))
            }
        }
    }

    fn retain_catalog_keys(&self, live: &BTreeSet<&str>) -> Result<(), PresetCatalogError> {
        self.remove_managed(|name| !live.contains(name))
    }

    fn discard_catalog_keys(&self, keys: &BTreeSet<&str>) -> Result<(), PresetCatalogError> {
        if keys.is_empty() {
            return Ok(());
        }
        self.remove_managed(|name| keys.contains(name))
    }

    fn get(&self, name: &str) -> Result<String, PresetCatalogError> {
        super::EnvironmentPresetCredentials.get(name)
    }
    fn resolve(&self, reference: &CredentialReference) -> Result<String, PresetCatalogError> {
        reference.validate()?;
        match reference {
            CredentialReference::Environment(name) => self.get(name),
            CredentialReference::Local(name) => {
                let values = self.read_local()?.ok_or_else(|| {
                    PresetCatalogError::Storage("local credential store cannot be read".into())
                })?;
                values
                    .get(name)
                    .filter(|value| !value.is_empty() && value.len() <= 16_384)
                    .cloned()
                    .ok_or_else(|| PresetCatalogError::MissingCredential(reference.to_string()))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_without_rewriting_its_target() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = std::env::temp_dir().join(format!("preset-symlink-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let target = root.join("other.json");
        let path = root.join("keys.json");
        std::fs::write(&target, b"{}").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        symlink(&target, &path).unwrap();
        let provider = ApplicationPresetCredentials::new(path);
        assert!(provider.secure_existing().is_err());
        assert!(provider.store(&SecretKey::new("test-secret")).is_err());
        assert_eq!(
            std::fs::metadata(&target).unwrap().permissions().mode() & 0o777,
            0o644
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"{}");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn local_references_are_explicit_and_do_not_fall_back_to_environment() {
        let path =
            std::env::temp_dir().join(format!("preset-secrets-{}.json", uuid::Uuid::new_v4()));
        std::fs::write(&path, r#"{"imported_18":"fixture-secret"}"#).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let provider = ApplicationPresetCredentials::new(path.clone());
        provider.secure_existing().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let reference = CredentialReference::parse("local:imported_18").unwrap();
        assert_eq!(provider.resolve(&reference).unwrap(), "fixture-secret");
        assert!(
            provider
                .resolve(&CredentialReference::Local("missing".into()))
                .is_err()
        );
        assert!(CredentialReference::parse("imported_18").is_err());
        assert_eq!(
            serde_json::to_value(reference).unwrap(),
            serde_json::json!({"source":"local","name":"imported_18"})
        );
        let new_key = provider.store(&SecretKey::new("second-secret")).unwrap();
        assert_eq!(provider.resolve(&new_key).unwrap(), "second-secret");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        std::fs::remove_file(path).unwrap();
    }
}

#[cfg(all(test, windows))]
#[test]
#[ignore = "host ACL probe requires Windows PowerShell"]
fn windows_fixture_credential_store_has_no_broad_read_allow_entry() {
    // Use the real store and no real credential; inspect only this isolated profile.
    let profile = std::env::temp_dir().join(format!("neuromita-acl-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let path = profile.join("preset-credentials.json");
    let store = ApplicationPresetCredentials::new(path.clone());
    let credential = store
        .store(&SecretKey::new("unusable-acl-fixture-value"))
        .unwrap();
    assert!(matches!(credential, CredentialReference::Local(_)));
    store
        .store(&SecretKey::new("other-acl-fixture-value"))
        .unwrap();
    assert_eq!(
        store.resolve(&credential).unwrap(),
        "unusable-acl-fixture-value"
    );
    let probe = std::process::Command::new("powershell.exe")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", r#"
          $ErrorActionPreference = 'Stop'
          $acl = [IO.File]::GetAccessControl($env:NEUROMITA_TEST_ACL_FILE)
          $rules = $acl.GetAccessRules($true, $true, [Security.Principal.SecurityIdentifier])
          $broad = @('S-1-1-0','S-1-5-7','S-1-5-11','S-1-5-32-545','S-1-5-32-546')
          $read = [Security.AccessControl.FileSystemRights]::ReadData
          $matches = @($rules | Where-Object {
            $_.AccessControlType -eq 'Allow' -and $_.IdentityReference.Value -in $broad -and
            ($_.FileSystemRights -band $read) -ne 0
          })
          Write-Output "broad_read_allow_entries=$($matches.Count); inheritance_protected=$($acl.AreAccessRulesProtected)"
          $me = [Security.Principal.WindowsIdentity]::GetCurrent().User
          if ($matches.Count -or !$acl.AreAccessRulesProtected -or $rules.Count -ne 1 -or
              $rules[0].IdentityReference -ne $me -or $rules[0].AccessControlType -ne 'Allow') { exit 3 }
        "#])
        .env("NEUROMITA_TEST_ACL_FILE", &path)
        .output();
    std::fs::remove_file(&path).unwrap();
    std::fs::remove_dir(&profile).unwrap();
    let output = probe.unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    println!("{report}");
    assert!(
        output.status.success(),
        "fixture ACL probe: {report}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
