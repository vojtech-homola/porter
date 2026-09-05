//! Passwords are persisted only as account-protected ciphertext, bound to an SSH endpoint.
use crate::{
    auth::Secret,
    config::{RemoteId, SshTarget},
    ssh::Endpoint,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Hash, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialKey {
    pub remote: RemoteId,
    pub target: SshTarget,
    pub endpoint: Endpoint,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedPassword {
    pub identity: CredentialKey,
    pub windows_dpapi: Vec<u8>,
}
impl SavedPassword {
    fn seal(identity: CredentialKey, password: &Secret) -> Result<Self, String> {
        let binding = serde_json::to_vec(&identity).map_err(|e| e.to_string())?;
        let windows_dpapi = crate::platform::credentials::protect(password.bytes(), &binding)
            .map_err(|e| format!("Password could not be saved: {e}"))?;
        Ok(Self {
            identity,
            windows_dpapi,
        })
    }
    fn open(&self) -> Result<Secret, String> {
        let binding = serde_json::to_vec(&self.identity).map_err(|e| e.to_string())?;
        crate::platform::credentials::unprotect(&self.windows_dpapi, &binding)
            .map_err(|_| "A saved password could not be unlocked with this Windows account. Enter it again to replace the saved copy.".into())
    }
}

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct CredentialState {
    pub passwords: Vec<SavedPassword>,
    pub error: Option<String>,
}

#[derive(Default)]
pub(crate) struct CredentialCache {
    session: HashMap<CredentialKey, Secret>,
    state: CredentialState,
}
impl CredentialCache {
    pub fn load(passwords: Vec<SavedPassword>) -> Self {
        let mut cache = Self {
            state: CredentialState {
                passwords,
                error: None,
            },
            ..Self::default()
        };
        for saved in &cache.state.passwords {
            match saved.open() {
                Ok(secret) => {
                    cache.session.insert(saved.identity.clone(), secret);
                }
                Err(error) => cache.state.error = Some(error),
            }
        }
        cache
    }
    pub fn state(&self) -> CredentialState {
        self.state.clone()
    }
    pub fn get(&self, key: &CredentialKey) -> Option<&Secret> {
        self.session.get(key)
    }
    pub fn values(&self) -> impl Iterator<Item = &Secret> {
        self.session.values()
    }
    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.session.is_empty()
    }
    pub fn insert(&mut self, key: CredentialKey, secret: Secret) {
        // Remove the previous persisted value even if protecting the replacement fails.
        self.state.passwords.retain(|saved| saved.identity != key);
        match SavedPassword::seal(key.clone(), &secret) {
            Ok(saved) => {
                self.state.passwords.push(saved);
                self.state.error = None;
            }
            Err(error) => self.state.error = Some(error),
        }
        self.session.insert(key, secret);
    }
    pub fn remove(&mut self, key: &CredentialKey) {
        self.session.remove(key);
        self.state.passwords.retain(|saved| &saved.identity != key);
    }
    pub fn forget(&mut self, remote: RemoteId) {
        self.session.retain(|key, _| key.remote != remote);
        self.state
            .passwords
            .retain(|saved| saved.identity.remote != remote);
        self.state.error = None;
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{
        config::{AppConfig, RemoteConfig},
        storage::{ConfigStore, LoadOutcome},
    };

    fn identity() -> CredentialKey {
        CredentialKey {
            remote: RemoteId::new(1).unwrap(),
            target: SshTarget::Config {
                alias: "fixture".into(),
                host_name: None,
            },
            endpoint: Endpoint {
                host: "127.0.0.1".into(),
                user: "fixture".into(),
                port: 2222,
            },
        }
    }
    #[test]
    fn state_file_round_trip_restores_password_and_forget_survives_reload() {
        let key = identity();
        let secret = "  fixture pąssword  ";
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.json");
        let mut cache = CredentialCache::default();
        cache.insert(key.clone(), Secret::from_bytes(secret.as_bytes().to_vec()));
        assert!(cache.state().error.is_none(), "{:?}", cache.state().error);
        let config = AppConfig {
            next_remote_id: 2,
            remotes: vec![RemoteConfig {
                id: key.remote,
                label: None,
                target: key.target.clone(),
                expanded: true,
                next_port_id: 1,
                ports: vec![],
            }],
            saved_passwords: cache.state().passwords,
            ..AppConfig::default()
        };
        let mut store = ConfigStore::open(path.clone()).unwrap();
        assert!(matches!(store.load(), LoadOutcome::Missing(_)));
        store.save(&config).unwrap();
        drop(store);
        drop(cache);
        let bytes = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(secret));
        let mut store = ConfigStore::open(path.clone()).unwrap();
        let LoadOutcome::Loaded(mut config) = store.load() else {
            panic!("state must reload")
        };
        let mut restored = CredentialCache::load(config.saved_passwords.clone());
        assert_eq!(restored.get(&key).unwrap().bytes(), secret.as_bytes());
        let mut other_endpoint = key.clone();
        other_endpoint.endpoint.port += 1;
        assert!(restored.get(&other_endpoint).is_none());
        restored.forget(key.remote);
        config.saved_passwords = restored.state().passwords;
        store.save(&config).unwrap();
        drop(store);
        let mut store = ConfigStore::open(path).unwrap();
        let LoadOutcome::Loaded(config) = store.load() else {
            panic!("state must reload")
        };
        assert!(CredentialCache::load(config.saved_passwords).is_empty());
    }
    #[test]
    fn protected_password_rejects_changed_identity_and_corruption() {
        let mut saved =
            SavedPassword::seal(identity(), &Secret::from_bytes(b"fixture".to_vec())).unwrap();
        saved.identity.endpoint.host = "other.invalid".into();
        assert!(saved.open().is_err());
        saved.identity = identity();
        saved.windows_dpapi.truncate(8);
        let restored = CredentialCache::load(vec![saved]);
        assert!(restored.is_empty());
        assert!(restored.state().error.is_some());
        // Keep the original protected data for recovery until it is replaced or forgotten.
        assert_eq!(restored.state().passwords.len(), 1);
    }
}
