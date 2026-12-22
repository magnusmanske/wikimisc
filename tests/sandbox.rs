//! Linux-only integration test for the shared Landlock sandbox.
//!
//! A restriction is permanent, so the denial checks run in a child process
//! that re-executes this test binary, applies the policy, and then tests from
//! a worker thread created after the restriction.

#![cfg(all(target_os = "linux", feature = "sandbox"))]

use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;
use wikimisc::sandbox::{self, Policy, SandboxStatus};

const CHILD_CASE_ENV: &str = "WIKIMISC_SANDBOX_TEST_CASE";
const CHILD_DIR_ENV: &str = "WIKIMISC_SANDBOX_TEST_DIR";
const CHILD_PORT_ENV: &str = "WIKIMISC_SANDBOX_TEST_PORT";
const CHILD_BIND_PORT_ENV: &str = "WIKIMISC_SANDBOX_TEST_BIND_PORT";
const CHILD_CASE: &str = "sandbox_child";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wikimisc_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_child(case: &str, dir: &Path, port: u16, bind_port: u16) -> Output {
    let exe = std::env::current_exe().expect("current test binary");
    Command::new(exe)
        .arg("--exact")
        .arg(CHILD_CASE)
        .arg("--nocapture")
        .env(CHILD_CASE_ENV, case)
        .env(CHILD_DIR_ENV, dir)
        .env(CHILD_PORT_ENV, port.to_string())
        .env(CHILD_BIND_PORT_ENV, bind_port.to_string())
        .env_remove("RUST_LOG")
        .output()
        .expect("run child test binary")
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let port = listener.local_addr().expect("listener address").port();
    drop(listener);
    port
}

fn assert_denied<T: std::fmt::Debug>(result: std::io::Result<T>) {
    match result {
        Err(error) => assert_eq!(
            error.kind(),
            std::io::ErrorKind::PermissionDenied,
            "expected permission denied, got {error:?}"
        ),
        Ok(value) => panic!("expected permission denied, got {value:?}"),
    }
}

/// Runs inside a child process; does nothing in the parent, where the
/// environment variable is not set.
#[test]
fn sandbox_child() {
    let Ok(case) = std::env::var(CHILD_CASE_ENV) else {
        return;
    };
    let dir = PathBuf::from(std::env::var_os(CHILD_DIR_ENV).expect("test directory"));
    let port: u16 = std::env::var(CHILD_PORT_ENV)
        .expect("port")
        .parse()
        .expect("numeric port");
    let bind_port: u16 = std::env::var(CHILD_BIND_PORT_ENV)
        .expect("bind port")
        .parse()
        .expect("numeric bind port");
    let abi = sandbox::support().abi();
    let unrestricted = case == "unrestricted";
    let mut policy = Policy::default();
    policy.add_read_only(dir.join("allowed.txt"));
    policy.add_read_write(dir.join("rw"));
    if abi >= 4 {
        if unrestricted {
            policy.connect_tcp_unrestricted = true;
        } else {
            policy.connect_tcp.insert(port);
        }
    }
    let status = sandbox::apply(&policy).expect("apply sandbox");
    assert_ne!(
        status,
        SandboxStatus::NotEnforced,
        "sandbox not enforced: {status}"
    );

    let worker = std::thread::spawn(move || {
        assert_eq!(
            std::fs::read_to_string(dir.join("allowed.txt")).expect("allowed file"),
            "ok"
        );
        std::fs::write(dir.join("rw/created.txt"), "ok").expect("read-write directory");
        assert_denied(std::fs::read_to_string(dir.join("config.json")));
        assert_denied(std::fs::write(dir.join("allowed.txt"), "changed"));
        assert_denied(std::fs::write(dir.join("new.txt"), "x"));
        if abi >= 4 {
            let address = SocketAddr::from(([127, 0, 0, 1], port));
            TcpStream::connect_timeout(&address, Duration::from_secs(5)).expect("allowed connect");
            if unrestricted {
                assert_denied(TcpListener::bind(SocketAddr::from((
                    [127, 0, 0, 1],
                    bind_port,
                ))));
            }
        }
    });
    worker.join().expect("worker thread panicked");
}

#[test]
fn test_sandbox_denies_reads_writes_and_connections() {
    let dir = temp_dir("sandbox");
    std::fs::write(dir.join("allowed.txt"), "ok").expect("write allowed file");
    std::fs::write(dir.join("config.json"), "{}").expect("write config file");
    std::fs::create_dir_all(dir.join("rw")).expect("create rw dir");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let port = listener.local_addr().expect("listener address").port();
    let output = run_child("all", &dir, port, free_port());
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "child failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    drop(listener);
}

/// With `connect_tcp_unrestricted`, connecting to a port outside `connect_tcp`
/// succeeds, while the bind filter still applies.
#[test]
fn test_connect_tcp_unrestricted_skips_connect_filter_but_keeps_bind_filter() {
    let abi = sandbox::support().abi();
    if abi < 4 {
        eprintln!("skipping connect_tcp_unrestricted test: Landlock ABI {abi} has no TCP rules");
        return;
    }
    let dir = temp_dir("sandbox_unrestricted");
    std::fs::write(dir.join("allowed.txt"), "ok").expect("write allowed file");
    std::fs::write(dir.join("config.json"), "{}").expect("write config file");
    std::fs::create_dir_all(dir.join("rw")).expect("create rw dir");
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
    let port = listener.local_addr().expect("listener address").port();
    let bind_port = free_port();
    let output = run_child("unrestricted", &dir, port, bind_port);
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        output.status.success(),
        "child failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    drop(listener);
}
