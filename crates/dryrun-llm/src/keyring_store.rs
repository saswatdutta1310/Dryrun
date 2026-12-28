use keyring::{Entry, Error as KeyringError};

use crate::openai::ApiKey;
use crate::provider::LlmError;

pub const DEFAULT_KEYRING_SERVICE: &str = "dryrun-llm";

/// Stores and retrieves LLM provider API keys from the OS keyring.
///
/// Keys are kept out of logs and the SQLite database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyringStore {
    service: String,
}

impl Default for KeyringStore {
    fn default() -> Self {
        Self::default_service()
    }
}

impl KeyringStore {
    #[must_use]
    pub fn default_service() -> Self {
        Self {
            service: DEFAULT_KEYRING_SERVICE.to_owned(),
        }
    }

    pub fn new(service: impl Into<String>) -> Result<Self, LlmError> {
        let service = service.into();
        if service.trim().is_empty() {
            return Err(LlmError::Config(
                "keyring service name cannot be empty".to_owned(),
            ));
        }
        Ok(Self { service })
    }

    #[must_use]
    pub fn service(&self) -> &str {
        &self.service
    }

    /// Saves `key` for `account` in the OS keyring.
    pub fn set_key(&self, account: &str, key: &ApiKey) -> Result<(), LlmError> {
        let entry = self.entry(account)?;
        entry
            .set_password(key.expose())
            .map_err(|e| LlmError::Keyring(format!("failed to store key for `{account}`: {e}")))
    }

    /// Retrieves the API key for `account` from the OS keyring, or `None` if absent.
    pub fn get_key(&self, account: &str) -> Result<Option<ApiKey>, LlmError> {
        let entry = self.entry(account)?;
        match entry.get_password() {
            Ok(secret) => Ok(Some(ApiKey::new(secret)?)),
            Err(KeyringError::NoEntry) => Ok(None),
            Err(e) => Err(LlmError::Keyring(format!(
                "failed to read key for `{account}`: {e}"
            ))),
        }
    }

    /// Removes any stored API key for `account` from the OS keyring.
    pub fn delete_key(&self, account: &str) -> Result<(), LlmError> {
        let entry = self.entry(account)?;
        match entry.delete_credential() {
            Ok(()) | Err(KeyringError::NoEntry) => Ok(()),
            Err(e) => Err(LlmError::Keyring(format!(
                "failed to delete key for `{account}`: {e}"
            ))),
        }
    }

    fn entry(&self, account: &str) -> Result<Entry, LlmError> {
        if account.trim().is_empty() {
            return Err(LlmError::Config(
                "keyring account name cannot be empty".to_owned(),
            ));
        }
        Entry::new(&self.service, account)
            .map_err(|e| LlmError::Keyring(format!("failed to open keyring entry: {e}")))
    }
}

#[cfg(test)]
mod tests {
    use std::any::Any;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    use keyring::Error as KeyringError;
    use keyring::credential::{
        Credential, CredentialApi, CredentialBuilderApi, CredentialPersistence,
    };

    use super::KeyringStore;
    use crate::openai::{ApiKey, OpenAiConfig};

    type SecretMap = Arc<Mutex<HashMap<(String, String), Vec<u8>>>>;

    #[derive(Debug, Default)]
    struct InMemoryBuilder {
        map: SecretMap,
    }

    #[derive(Debug)]
    struct InMemoryCred {
        key: (String, String),
        map: SecretMap,
    }

    impl CredentialApi for InMemoryCred {
        fn set_secret(&self, secret: &[u8]) -> keyring::Result<()> {
            let mut guard = self
                .map
                .lock()
                .map_err(|_| KeyringError::PlatformFailure("lock".into()))?;
            guard.insert(self.key.clone(), secret.to_vec());
            Ok(())
        }

        fn get_secret(&self) -> keyring::Result<Vec<u8>> {
            let guard = self
                .map
                .lock()
                .map_err(|_| KeyringError::PlatformFailure("lock".into()))?;
            guard.get(&self.key).cloned().ok_or(KeyringError::NoEntry)
        }

        fn delete_credential(&self) -> keyring::Result<()> {
            let mut guard = self
                .map
                .lock()
                .map_err(|_| KeyringError::PlatformFailure("lock".into()))?;
            guard
                .remove(&self.key)
                .map(|_| ())
                .ok_or(KeyringError::NoEntry)
        }

        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    impl CredentialBuilderApi for InMemoryBuilder {
        fn build(
            &self,
            _target: Option<&str>,
            service: &str,
            user: &str,
        ) -> keyring::Result<Box<Credential>> {
            Ok(Box::new(InMemoryCred {
                key: (service.to_owned(), user.to_owned()),
                map: Arc::clone(&self.map),
            }))
        }

        fn as_any(&self) -> &dyn Any {
            self
        }

        fn persistence(&self) -> CredentialPersistence {
            CredentialPersistence::ProcessOnly
        }
    }

    #[test]
    fn stores_reads_and_deletes_keys_in_keyring_without_leaking_secrets() {
        keyring::set_default_credential_builder(Box::new(InMemoryBuilder::default()));

        let store = KeyringStore::default_service();
        let account = "openai-test-account";
        assert_eq!(store.get_key(account), Ok(None));

        let secret = "sk-top-secret-keyring-value";
        let key = ApiKey::new(secret).unwrap_or_else(|e| panic!("api key: {e}"));
        assert!(!format!("{key:?}").contains(secret));
        assert!(!format!("{key}").contains(secret));

        let cfg = OpenAiConfig::hosted(key.clone());
        assert!(!format!("{cfg:?}").contains(secret));

        store
            .set_key(account, &key)
            .unwrap_or_else(|e| panic!("set_key: {e}"));
        let loaded = store
            .get_key(account)
            .unwrap_or_else(|e| panic!("get_key: {e}"))
            .unwrap_or_else(|| panic!("expected stored key"));
        assert_eq!(loaded.expose(), secret);

        store
            .delete_key(account)
            .unwrap_or_else(|e| panic!("delete_key: {e}"));
        assert_eq!(store.get_key(account), Ok(None));
        assert_eq!(store.delete_key(account), Ok(()));
    }
}
