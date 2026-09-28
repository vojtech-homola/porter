use super::{CredentialKey, CredentialState, SavedPassword};
use crate::{
    auth::Secret,
    config::RemoteId,
    platform::linux::keyring::{Completion, Job, Operation, Value, Worker},
};
use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

#[derive(Default)]
pub(crate) struct CredentialCache {
    session: HashMap<CredentialKey, Secret>,
    state: CredentialState,
    worker: Option<Worker>,
    revisions: HashMap<CredentialKey, u64>,
    saves: HashMap<CredentialKey, String>,
    loads: HashSet<(CredentialKey, u64)>,
    deletions: Vec<(CredentialKey, String)>,
    pending: usize,
    sequence: u64,
}
impl CredentialCache {
    pub fn for_config(path: Option<&Path>) -> Self {
        let mut cache = Self::default();
        if let Some(path) = path {
            match crate::platform::linux::namespace(path) {
                Ok(scope) => cache.worker = Some(Worker::start(scope)),
                Err(e) => cache.state.error = Some(format!("Cannot scope saved passwords: {e}")),
            }
        }
        cache
    }
    fn revision(&mut self, key: &CredentialKey) -> u64 {
        self.sequence += 1;
        self.revisions.insert(key.clone(), self.sequence);
        self.sequence
    }
    fn submit(&mut self, job: Job) {
        if self
            .worker
            .as_ref()
            .is_some_and(|w| w.jobs.send(job).is_ok())
        {
            self.pending += 1;
        } else {
            self.state.error = Some("Password could not be saved: credential storage is unavailable. It remains available for this session.".into());
        }
    }
    pub fn load_passwords(&mut self, passwords: Vec<SavedPassword>) {
        for (key, reference) in std::mem::take(&mut self.saves) {
            self.submit(Job {
                key,
                reference,
                revision: 0,
                operation: Operation::Delete,
            });
        }
        self.session.clear();
        self.loads.clear();
        self.revisions.clear();
        self.state.passwords = passwords;
        for saved in self.state.passwords.clone() {
            let revision = self.revision(&saved.identity);
            if let Some(reference) = saved.linux_secret_service {
                if self.worker.is_some() {
                    self.loads.insert((saved.identity.clone(), revision));
                    self.submit(Job {
                        key: saved.identity,
                        reference,
                        revision,
                        operation: Operation::Load,
                    });
                } else {
                    self.state.error = Some(
                        "Saved passwords are unavailable without a configuration scope".into(),
                    );
                }
            } else {
                self.state.error = Some("This password belongs to a Windows account. Enter it again to save it in GNOME Keyring.".into());
            }
        }
    }
    pub fn state(&self) -> CredentialState {
        CredentialState {
            pending: self.busy(),
            ..self.state.clone()
        }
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
    pub fn busy(&self) -> bool {
        self.pending != 0
    }
    pub fn loading(&self) -> bool {
        !self.loads.is_empty()
    }
    pub fn insert(&mut self, key: CredentialKey, secret: Secret) {
        self.remove(&key);
        let revision = self.revision(&key);
        match crate::platform::random_token() {
            Ok(reference) if self.worker.is_some() => {
                self.saves.insert(key.clone(), reference.clone());
                self.submit(Job {
                    key: key.clone(),
                    reference,
                    revision,
                    operation: Operation::Save(secret.duplicate()),
                });
            }
            Ok(_) => self.state.error = Some(
                "Password is available only for this session; credential storage is unavailable."
                    .into(),
            ),
            Err(e) => self.state.error = Some(format!("Password could not be saved: {e}")),
        }
        self.session.insert(key, secret);
    }
    pub fn remove(&mut self, key: &CredentialKey) {
        self.revision(key);
        self.session.remove(key);
        self.loads.retain(|(k, _)| k != key);
        let mut references: Vec<_> = self
            .state
            .passwords
            .iter()
            .filter(|p| &p.identity == key)
            .filter_map(|p| p.linux_secret_service.clone())
            .collect();
        self.state.passwords.retain(|p| &p.identity != key);
        if let Some(reference) = self.saves.remove(key) {
            references.push(reference);
        }
        references.extend(
            self.deletions
                .iter()
                .filter(|(k, _)| k == key)
                .map(|(_, r)| r.clone()),
        );
        self.deletions.retain(|(k, _)| k != key);
        references.sort();
        references.dedup();
        for reference in references {
            self.submit(Job {
                key: key.clone(),
                reference,
                revision: 0,
                operation: Operation::Delete,
            });
        }
    }
    pub fn forget(&mut self, remote: RemoteId) {
        self.state.error = None;
        let mut keys: HashSet<_> = self
            .revisions
            .keys()
            .filter(|k| k.remote == remote)
            .cloned()
            .collect();
        keys.extend(
            self.deletions
                .iter()
                .filter(|(k, _)| k.remote == remote)
                .map(|(k, _)| k.clone()),
        );
        for key in keys {
            self.remove(&key);
        }
    }
    pub fn poll(&mut self) {
        let results: Vec<_> = self
            .worker
            .as_ref()
            .map(|w| w.results.try_iter().collect())
            .unwrap_or_default();
        for completion in results {
            self.complete(completion);
        }
    }
    fn complete(&mut self, completion: Completion) {
        self.pending = self.pending.saturating_sub(1);
        let Completion {
            key,
            reference,
            revision,
            result,
        } = completion;
        self.loads.remove(&(key.clone(), revision));
        if revision == 0 {
            if let Err(error) = result {
                self.deletions.push((key, reference));
                self.state.error = Some(format!(
                    "Password reference forgotten, but keyring deletion failed: {error}. Use Forget password again after unlocking, or delete the Porter entry in Passwords and Keys."
                ));
            }
            return;
        }
        if self.revisions.get(&key) != Some(&revision) {
            return;
        }
        match result {
            Ok(Value::Loaded(secret)) => {
                self.session.insert(key, secret);
            }
            Ok(Value::Saved) => {
                self.saves.remove(&key);
                self.state.passwords.retain(|p| p.identity != key);
                self.state.passwords.push(SavedPassword {
                    identity: key,
                    windows_dpapi: vec![],
                    linux_secret_service: Some(reference),
                });
                if self.deletions.is_empty() {
                    self.state.error = None;
                }
            }
            Ok(Value::Deleted) => {}
            Err(error) => {
                if self.saves.remove(&key).is_some() {
                    self.submit(Job {
                        key,
                        reference,
                        revision: 0,
                        operation: Operation::Delete,
                    });
                }
                self.state.error = Some(error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key() -> CredentialKey {
        CredentialKey {
            remote: RemoteId::new(1).unwrap(),
            target: crate::config::SshTarget::Config {
                alias: "fixture".into(),
                host_name: None,
            },
            endpoint: crate::ssh::Endpoint {
                host: "host".into(),
                user: "user".into(),
                port: 22,
            },
        }
    }
    #[test]
    fn forget_rejects_late_load_and_save_results() {
        let key = key();
        let mut cache = CredentialCache::default();
        let revision = cache.revision(&key);
        cache.forget(key.remote);
        for result in [
            Value::Loaded(Secret::from_bytes(b"secret".to_vec())),
            Value::Saved,
        ] {
            cache.complete(Completion {
                key: key.clone(),
                reference: "a".repeat(64),
                revision,
                result: Ok(result),
            });
        }
        assert!(cache.is_empty());
        assert!(cache.state.passwords.is_empty());
    }
    #[test]
    fn unavailable_keyring_keeps_only_the_session_password() {
        let mut cache = CredentialCache::default();
        cache.insert(key(), Secret::from_bytes(b"  secret  ".to_vec()));
        assert_eq!(cache.get(&key()).unwrap().bytes(), b"  secret  ");
        assert!(cache.state.passwords.is_empty());
        assert!(cache.state.error.is_some());
    }
}
