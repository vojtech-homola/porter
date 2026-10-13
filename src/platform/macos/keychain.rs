//! Keychain I/O runs on one ordered worker so native authorization cannot block Stop.
use crate::{auth::Secret, credentials::CredentialKey};
use security_framework::passwords::{
    PasswordOptions, delete_generic_password, generic_password, set_generic_password,
};
use std::{sync::mpsc, thread};

pub(crate) enum Operation {
    Load,
    Save(Secret),
    Delete,
}
pub(crate) struct Job {
    pub key: CredentialKey,
    pub reference: String,
    pub revision: u64,
    pub operation: Operation,
}
pub(crate) enum Value {
    Loaded(Secret),
    Saved,
    Deleted,
}
pub(crate) struct Completion {
    pub key: CredentialKey,
    pub reference: String,
    pub revision: u64,
    pub result: Result<Value, String>,
}
pub(crate) struct Worker {
    pub jobs: mpsc::Sender<Job>,
    pub results: mpsc::Receiver<Completion>,
}
impl Worker {
    pub fn start(scope: String) -> Self {
        let (jobs, receiver) = mpsc::channel::<Job>();
        let (sender, results) = mpsc::channel();
        thread::spawn(move || {
            for job in receiver {
                let result = perform(&scope, &job).map_err(|e| format!(
                    "macOS Keychain: {e}. Unlock the login keychain and allow Porter access, then retry. An entered password remains available for this session."
                ));
                if sender
                    .send(Completion {
                        key: job.key,
                        reference: job.reference,
                        revision: job.revision,
                        result,
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        Self { jobs, results }
    }
}
fn perform(scope: &str, job: &Job) -> Result<Value, String> {
    let identity = super::digest(&serde_json::to_vec(&job.key).map_err(|e| e.to_string())?);
    let account = format!("{scope}/{identity}/{}", job.reference);
    const SERVICE: &str = "dev.Porter.Porter";
    match &job.operation {
        Operation::Load => {
            generic_password(PasswordOptions::new_generic_password(SERVICE, &account))
                .map(Secret::from_bytes)
                .map(Value::Loaded)
                .map_err(|e| e.to_string())
        }
        Operation::Save(secret) => set_generic_password(SERVICE, &account, secret.bytes())
            .map(|()| Value::Saved)
            .map_err(|e| e.to_string()),
        Operation::Delete => match delete_generic_password(SERVICE, &account) {
            Ok(()) => Ok(Value::Deleted),
            // errSecItemNotFound: Forget is also successful when an entry is already gone.
            Err(error) if error.code() == -25300 => Ok(Value::Deleted),
            Err(error) => Err(error.to_string()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Creates and deletes one temporary entry in the login Keychain"]
    fn native_keychain_round_trip_is_bound_to_identity_and_configuration() {
        let scope = super::super::random_token().unwrap();
        let key = CredentialKey {
            remote: crate::config::RemoteId::new(1).unwrap(),
            target: crate::config::SshTarget::Config {
                alias: "porter-keychain-test".into(),
                host_name: None,
            },
            endpoint: crate::ssh::Endpoint {
                host: "fixture.invalid".into(),
                user: "fixture".into(),
                port: 22,
            },
        };
        let mut job = Job {
            key,
            reference: super::super::random_token().unwrap(),
            revision: 1,
            operation: Operation::Delete,
        };
        struct Cleanup<'a>(&'a str, &'a Job);
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let job = Job {
                    key: self.1.key.clone(),
                    reference: self.1.reference.clone(),
                    revision: 0,
                    operation: Operation::Delete,
                };
                let _ = perform(self.0, &job);
            }
        }
        let cleanup_job = Job {
            key: job.key.clone(),
            reference: job.reference.clone(),
            revision: 0,
            operation: Operation::Delete,
        };
        let _cleanup = Cleanup(&scope, &cleanup_job);
        job.operation = Operation::Save(Secret::from_bytes(b"  fixture password  ".to_vec()));
        assert!(matches!(perform(&scope, &job).unwrap(), Value::Saved));
        job.operation = Operation::Load;
        let Value::Loaded(secret) = perform(&scope, &job).unwrap() else {
            panic!("password expected")
        };
        assert_eq!(secret.bytes(), b"  fixture password  ");
        assert!(perform("another-configuration", &job).is_err());
        job.key.endpoint.host = "another-host.invalid".into();
        assert!(perform(&scope, &job).is_err());
        job.key = cleanup_job.key.clone();
        job.operation = Operation::Delete;
        assert!(matches!(perform(&scope, &job).unwrap(), Value::Deleted));
        assert!(matches!(perform(&scope, &job).unwrap(), Value::Deleted));
        job.operation = Operation::Load;
        assert!(perform(&scope, &job).is_err());
    }
}
