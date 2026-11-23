//! Injectable process and output collection boundaries.
use std::{
    collections::VecDeque,
    io::{self, Read},
    process::Command,
    sync::{Arc, Mutex},
    thread,
};
pub trait ManagedProcess: Send {
    fn id(&self) -> u32;
    fn try_wait(&mut self) -> io::Result<Option<i32>>;
    fn terminate(&mut self) -> io::Result<()>;
    /// WouldBlock means exit was observed but its status/descendant cleanup is pending.
    fn owns_listener(&self, address: std::net::Ipv4Addr, port: u16) -> io::Result<bool>;
    fn take_stdout(&mut self) -> Option<Box<dyn Read + Send>>;
    fn take_stderr(&mut self) -> Option<Box<dyn Read + Send>>;
}
pub trait ProcessBackend: Send + Sync {
    fn spawn(&self, command: &mut Command) -> io::Result<Box<dyn ManagedProcess>>;
}
pub struct NativeProcessBackend;
impl ProcessBackend for NativeProcessBackend {
    fn spawn(&self, command: &mut Command) -> io::Result<Box<dyn ManagedProcess>> {
        #[cfg(windows)]
        {
            crate::platform::windows::spawn(command).map(|p| Box::new(p) as Box<dyn ManagedProcess>)
        }
        #[cfg(target_os = "macos")]
        {
            crate::platform::macos::process::spawn(command)
                .map(|p| Box::new(p) as Box<dyn ManagedProcess>)
        }
    }
}
#[derive(Default)]
struct OutputState {
    bytes: VecDeque<u8>,
    done: bool,
    truncated: bool,
    error: Option<String>,
}
#[derive(Clone)]
pub struct OutputCapture {
    state: Arc<Mutex<OutputState>>,
}
#[derive(Debug, Clone)]
pub struct OutputSnapshot {
    pub text: String,
    pub done: bool,
    pub truncated: bool,
    pub error: Option<String>,
}
impl OutputCapture {
    pub fn start(reader: Option<Box<dyn Read + Send>>, capacity: usize) -> Self {
        let state = Arc::new(Mutex::new(OutputState::default()));
        let writer = state.clone();
        if let Some(mut reader) = reader {
            thread::spawn(move || {
                let mut bytes = [0; 4096];
                loop {
                    match reader.read(&mut bytes) {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut s = writer.lock().unwrap_or_else(|e| e.into_inner());
                            for byte in &bytes[..n] {
                                if s.bytes.len() == capacity {
                                    s.bytes.pop_front();
                                    s.truncated = true;
                                }
                                s.bytes.push_back(*byte);
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            writer.lock().unwrap_or_else(|e| e.into_inner()).error =
                                Some(e.to_string());
                            break;
                        }
                    }
                }
                writer.lock().unwrap_or_else(|e| e.into_inner()).done = true;
            });
        } else {
            state.lock().unwrap().done = true;
        }
        Self { state }
    }
    pub fn snapshot(&self) -> OutputSnapshot {
        let s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let bytes: Vec<u8> = s.bytes.iter().copied().collect();
        OutputSnapshot {
            text: String::from_utf8_lossy(&bytes).into_owned(),
            done: s.done,
            truncated: s.truncated,
            error: s.error.clone(),
        }
    }
    #[cfg(test)]
    pub(crate) fn fixture(text: &[u8], done: bool) -> Self {
        Self {
            state: Arc::new(Mutex::new(OutputState {
                bytes: text.iter().copied().collect(),
                done,
                ..Default::default()
            })),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn captures_bounded_tail_and_invalid_encoding() {
        let capture =
            OutputCapture::start(Some(Box::new(io::Cursor::new(vec![0xff; 100_000]))), 65536);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !capture.snapshot().done {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        let s = capture.snapshot();
        assert!(s.truncated);
        assert!(s.error.is_none());
        assert_eq!(s.text.chars().count(), 65536);
    }
    #[test]
    fn output_is_published_before_eof() {
        struct Gate {
            first: bool,
            rx: std::sync::mpsc::Receiver<()>,
        }
        impl Read for Gate {
            fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
                if self.first {
                    self.first = false;
                    b[..5].copy_from_slice(b"error");
                    Ok(5)
                } else {
                    self.rx.recv().unwrap();
                    Ok(0)
                }
            }
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let c = OutputCapture::start(Some(Box::new(Gate { first: true, rx })), 64);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while c.snapshot().text.is_empty() {
            assert!(std::time::Instant::now() < deadline);
            thread::yield_now();
        }
        assert!(!c.snapshot().done);
        tx.send(()).unwrap();
    }
}
