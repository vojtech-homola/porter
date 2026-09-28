//! Secret-owning memory and attempt-scoped, cancellable authentication.
use crate::ssh::Endpoint;
use serde::{Deserialize, Serialize};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU32, Ordering},
    mpsc::{self, Receiver, SyncSender},
};
use std::time::{Duration, Instant};
/// Owns secret bytes without Debug/Serialize. Volatile clearing is best effort, not a
/// defense against a compromised process or OS paging/crash dumps.
pub struct Secret(Vec<u8>);
impl Secret {
    pub fn take(value: &mut String) -> Self {
        Self(std::mem::take(value).into_bytes())
    }
    pub fn from_bytes(value: Vec<u8>) -> Self {
        Self(value)
    }
    pub fn bytes(&self) -> &[u8] {
        &self.0
    }
    pub fn duplicate(&self) -> Self {
        Self(self.0.clone())
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        for byte in &mut self.0 {
            unsafe {
                std::ptr::write_volatile(byte, 0);
            }
        }
        std::sync::atomic::compiler_fence(Ordering::SeqCst);
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptKind {
    Password,
    HostKey,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthPrompt {
    pub id: u64,
    pub kind: PromptKind,
    pub message: String,
}
pub struct AuthRequest {
    pub prompt: AuthPrompt,
    pub answer: SyncSender<Option<Secret>>,
}
#[derive(Serialize, Deserialize)]
pub struct HelperRequest {
    pub token: String,
    pub prompt: String,
    pub hint: String,
}
pub fn classify(prompt: &str, hint: &str, endpoint: &Endpoint) -> Result<PromptKind, String> {
    let lower = prompt.to_ascii_lowercase();
    if lower.contains("authenticity of host")
        && prompt.contains("SHA256:")
        && lower.contains("are you sure")
    {
        return Ok(PromptKind::HostKey);
    }
    let expected = format!("{}@{}'s password:", endpoint.user, endpoint.host);
    if prompt.trim() == expected {
        return Ok(PromptKind::Password);
    }
    if lower.contains("passphrase") {
        return Err("Load encrypted private keys into ssh-agent before connecting.".into());
    }
    Err(format!(
        "Unsupported SSH prompt ({hint}). Intermediary host passwords and multi-step authentication require terminal/agent setup."
    ))
}
pub struct AuthBroker {
    pub pipe: String,
    pub token: String,
    pub requests: Receiver<AuthRequest>,
    pub errors: Receiver<String>,
    cancel: Arc<AtomicBool>,
    owner_pid: Arc<AtomicU32>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl AuthBroker {
    pub fn start(endpoint: Endpoint, cached: Option<Secret>) -> Result<Self, String> {
        #[cfg(any(windows, target_os = "linux"))]
        {
            let token = crate::platform::random_token().map_err(|e| e.to_string())?;
            let pipe = crate::platform::auth_transport::endpoint().map_err(|e| e.to_string())?;
            let server =
                crate::platform::auth_transport::Server::new(&pipe).map_err(|e| e.to_string())?;
            let cancel = Arc::new(AtomicBool::new(false));
            let worker_cancel = cancel.clone();
            let owner_pid = Arc::new(AtomicU32::new(0));
            let worker_owner = owner_pid.clone();
            let (tx, rx) = mpsc::sync_channel(1);
            let (etx, erx) = mpsc::sync_channel(4);
            let expected = token.clone();
            let worker = std::thread::spawn(move || {
                let mut cache = cached;
                let mut sequence = 0;
                let mut password_submitted = false;
                while !worker_cancel.load(Ordering::Acquire) {
                    let request = match server.receive(&worker_cancel) {
                        Ok(Some(request)) => request,
                        Ok(None) => continue,
                        Err(e) => {
                            let _ = etx.try_send(e.to_string());
                            continue;
                        }
                    };
                    let result = (|| -> Result<Option<Secret>, String> {
                        let request: HelperRequest = serde_json::from_slice(&request)
                            .map_err(|_| "Malformed authentication helper request")?;
                        if request.token != expected {
                            return Err("Authentication token mismatch".into());
                        }
                        let kind = classify(&request.prompt, &request.hint, &endpoint)?;
                        if kind == PromptKind::Password {
                            let client = server.client_pid().map_err(|e| e.to_string())?;
                            let parent =
                                crate::platform::parent_pid(client).map_err(|e| e.to_string())?;
                            let deadline = Instant::now() + Duration::from_secs(1);
                            while worker_owner.load(Ordering::Acquire) == 0
                                && Instant::now() < deadline
                                && !worker_cancel.load(Ordering::Acquire)
                            {
                                std::thread::sleep(Duration::from_millis(5));
                            }
                            if parent != worker_owner.load(Ordering::Acquire) || parent == 0 {
                                return Err("Intermediary host authentication requires an agent or terminal. Its helper cannot receive the destination password.".into());
                            }
                            if password_submitted {
                                return Err("A password was already submitted for this attempt. Retry explicitly.".into());
                            }
                            password_submitted = true;
                            if let Some(secret) = cache.take() {
                                return Ok(Some(secret));
                            }
                        }
                        sequence += 1;
                        let (atx, arx) = mpsc::sync_channel(1);
                        tx.try_send(AuthRequest {
                            prompt: AuthPrompt {
                                id: sequence,
                                kind,
                                message: request.prompt,
                            },
                            answer: atx,
                        })
                        .map_err(|_| "Authentication request queue is busy")?;
                        let deadline = Instant::now() + Duration::from_secs(120);
                        loop {
                            if worker_cancel.load(Ordering::Acquire) {
                                return Ok(None);
                            }
                            match arx.recv_timeout(Duration::from_millis(20)) {
                                Ok(answer) => return Ok(answer),
                                Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(None),
                                Err(_) => {
                                    if Instant::now() >= deadline {
                                        return Err("Authentication prompt timed out".into());
                                    }
                                }
                            }
                        }
                    })();
                    let response = match result {
                        Ok(r) => r,
                        Err(e) => {
                            let _ = etx.try_send(e);
                            None
                        }
                    };
                    if let Err(error) =
                        server.respond(response.as_ref().map(Secret::bytes), &worker_cancel)
                        && !worker_cancel.load(Ordering::Acquire)
                    {
                        let _ = etx.try_send(format!("Authentication reply failed: {error}"));
                    }
                }
            });
            Ok(Self {
                pipe,
                token,
                requests: rx,
                errors: erx,
                cancel,
                owner_pid,
                worker: Some(worker),
            })
        }
        #[cfg(not(any(windows, target_os = "linux")))]
        {
            let _ = (endpoint, cached);
            Err("Authentication IPC is not implemented on this platform".into())
        }
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }
    pub fn bind_process(&self, pid: u32) {
        self.owner_pid.store(pid, Ordering::Release);
    }
}
impl Drop for AuthBroker {
    fn drop(&mut self) {
        self.cancel();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
/// Invoked before GUI startup. The helper has no access to the configuration store.
pub fn run_helper() -> Result<(), String> {
    #[cfg(any(windows, target_os = "linux"))]
    {
        let pipe = std::env::var("PORTER_AUTH_PIPE").map_err(|_| "Missing authentication pipe")?;
        let token =
            std::env::var("PORTER_AUTH_TOKEN").map_err(|_| "Missing authentication token")?;
        let mut args = std::env::args().skip(1);
        // OpenSSH invokes the same executable with its prompt argument. --askpass is also
        // accepted for tests and explicit helpers; the environment selects this mode.
        let first = args.next().unwrap_or_default();
        let prompt = if first == "--askpass" {
            args.next().unwrap_or_default()
        } else {
            first
        };
        let request = HelperRequest {
            token,
            prompt,
            hint: std::env::var("SSH_ASKPASS_PROMPT").unwrap_or_default(),
        };
        let reply = crate::platform::auth_transport::request(
            &pipe,
            &serde_json::to_vec(&request).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        use std::io::Write;
        std::io::stdout()
            .write_all(reply.bytes())
            .and_then(|_| std::io::stdout().flush())
            .map_err(|e| e.to_string())
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err("Authentication helper is unsupported on this platform".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn endpoint() -> Endpoint {
        Endpoint {
            host: "example.com".into(),
            user: "u".into(),
            port: 22,
        }
    }
    #[test]
    fn cached_password_cannot_answer_another_endpoint() {
        assert_eq!(
            classify("u@example.com's password:", "", &endpoint()).unwrap(),
            PromptKind::Password
        );
        assert!(classify("u@bastion's password:", "", &endpoint()).is_err());
        assert!(classify("Enter passphrase for key 'x':", "", &endpoint()).is_err());
        assert!(classify("Verification code:", "", &endpoint()).is_err());
    }
    #[test]
    fn host_trust_requires_actual_fingerprint_prompt() {
        assert!(classify("Are you sure?", "confirm", &endpoint()).is_err());
        assert_eq!(classify("The authenticity of host 'example.com' cannot be established.\nED25519 key fingerprint is SHA256:abc.\nAre you sure you want to continue connecting (yes/no/[fingerprint])?","confirm",&endpoint()).unwrap(),PromptKind::HostKey);
    }
    #[test]
    fn whitespace_is_preserved() {
        let mut s = "  päss  ".to_owned();
        let secret = Secret::take(&mut s);
        assert!(s.is_empty());
        assert_eq!(secret.bytes(), "  päss  ".as_bytes());
    }
}
