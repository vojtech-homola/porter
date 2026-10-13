#![cfg(target_os = "macos")]

use porter::{platform::macos::process::spawn_with_helper, process::ManagedProcess};
use std::{
    io::Read,
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn askpass_helper_preserves_the_password_and_rejects_another_parent() {
    use porter::{
        auth::{AuthBroker, Secret},
        ssh::Endpoint,
    };
    fn helper(broker: &AuthBroker) -> std::process::Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_porter"))
            .args(["--askpass", "fixture@fixture.invalid's password:"])
            .env("PORTER_AUTH_PIPE", &broker.pipe)
            .env("PORTER_AUTH_TOKEN", &broker.token)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("askpass helper timed out");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        child.wait_with_output().unwrap()
    }
    let endpoint = Endpoint {
        host: "fixture.invalid".into(),
        user: "fixture".into(),
        port: 22,
    };
    let broker = AuthBroker::start(
        endpoint.clone(),
        Some(Secret::from_bytes(b"  fixture password  ".to_vec())),
    )
    .unwrap();
    broker.bind_process(std::process::id());
    let output = helper(&broker);
    assert!(output.status.success());
    assert_eq!(output.stdout, b"  fixture password  ");
    drop(broker);
    let broker = AuthBroker::start(
        endpoint,
        Some(Secret::from_bytes(b"must not be released".to_vec())),
    )
    .unwrap();
    broker.bind_process(u32::MAX);
    let output = helper(&broker);
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

fn spawn(command: &mut Command) -> impl ManagedProcess {
    spawn_with_helper(command, Path::new(env!("CARGO_BIN_EXE_porter"))).unwrap()
}
#[test]
fn native_supervisor_preserves_output_environment_and_exit_status() {
    let dir = tempfile::tempdir().unwrap();
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "printf '%s' \"$PORTER_TEST_VALUE\"; test \"$PWD\" = \"$PORTER_TEST_CWD\" || exit 9; exit 7"])
        .env("PORTER_TEST_VALUE", "  fixture  ").env("PORTER_TEST_CWD", dir.path().canonicalize().unwrap()).current_dir(dir.path());
    let mut process = spawn(&mut command);
    let mut output = String::new();
    process
        .take_stdout()
        .unwrap()
        .read_to_string(&mut output)
        .unwrap();
    assert_eq!(output, "  fixture  ");
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Some(code) = process.try_wait().unwrap() {
            assert_eq!(code, 7);
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}
#[test]
fn stop_cleans_up_ssh_and_its_child() {
    let dir = tempfile::tempdir().unwrap();
    let pid_file = dir.path().join("child.pid");
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", "sleep 30 & echo $! > \"$1\"; wait", "porter-test"])
        .arg(&pid_file);
    let mut process = spawn(&mut command);
    let deadline = Instant::now() + Duration::from_secs(3);
    let child: i32 = loop {
        if let Ok(text) = std::fs::read_to_string(&pid_file)
            && let Ok(pid) = text.trim().parse()
        {
            break pid;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    };
    process.terminate().unwrap();
    while process.try_wait().unwrap().is_none() {
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
    // The child's leader is reaped by the supervisor. An orphaned child can briefly be a zombie.
    while unsafe { libc::kill(child, 0) } == 0 {
        if libproc::proc_pid::pidinfo::<libproc::bsd_info::BSDInfo>(child, 0)
            .is_ok_and(|info| info.pbi_status == 5)
        {
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(10));
    }
}
