//! Secret Service I/O is confined to one ordered worker, separate from supervision.
use crate::{auth::Secret, credentials::CredentialKey};
use secret_service::{EncryptionType, blocking::SecretService};
use std::{collections::HashMap, sync::mpsc, thread, time::Duration};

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
                let result = perform(&scope, &job).map_err(|e| format!("GNOME Keyring: {e}. Unlock the login keyring in Passwords and Keys, then retry. Passwords remain available for this session."));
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
    let connection = zbus::blocking::connection::Builder::session()
        .map_err(|e| e.to_string())?
        .method_timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| e.to_string())?;
    // Bound the entire operation, including a provider's interactive prompt. Closing
    // the connection also wakes Secret Service's blocking prompt signal iterator.
    let timeout_connection = connection.clone();
    let (done, deadline) = mpsc::channel::<()>();
    let watchdog = thread::spawn(move || {
        if deadline.recv_timeout(Duration::from_secs(15)).is_err() {
            let _ = timeout_connection.close();
        }
    });
    let result = (|| {
        let service = SecretService::connect_with_existing(EncryptionType::Dh, connection)
            .map_err(|e| e.to_string())?;
        let identity = super::digest(&serde_json::to_vec(&job.key).map_err(|e| e.to_string())?);
        let attributes = HashMap::from([
            ("application", "dev.Porter.Porter"),
            ("configuration", scope),
            ("identity", identity.as_str()),
            ("reference", job.reference.as_str()),
        ]);
        if let Operation::Save(secret) = &job.operation {
            let collection = service
                .get_default_collection()
                .map_err(|e| e.to_string())?;
            collection.ensure_unlocked().map_err(|e| e.to_string())?;
            collection
                .create_item(
                    "Porter SSH password",
                    attributes,
                    secret.bytes(),
                    true,
                    "text/plain; charset=utf-8",
                )
                .map_err(|e| e.to_string())?;
            return Ok(Value::Saved);
        }
        let items = service
            .search_items(attributes.clone())
            .map_err(|e| e.to_string())?;
        if !items.locked.is_empty() {
            return Err("saved password is locked".into());
        }
        if matches!(job.operation, Operation::Load) && items.unlocked.len() != 1 {
            return Err("saved password is missing or ambiguous".into());
        }
        for item in items.unlocked {
            let actual = item.get_attributes().map_err(|e| e.to_string())?;
            if !attributes
                .iter()
                .all(|(k, v)| actual.get(*k).is_some_and(|a| a == v))
            {
                return Err("saved password identity does not match".into());
            }
            if matches!(job.operation, Operation::Load) {
                return item
                    .get_secret()
                    .map(Secret::from_bytes)
                    .map(Value::Loaded)
                    .map_err(|e| e.to_string());
            }
            item.delete().map_err(|e| e.to_string())?;
        }
        Ok(Value::Deleted)
    })();
    let _ = done.send(());
    let _ = watchdog.join();
    result
}
