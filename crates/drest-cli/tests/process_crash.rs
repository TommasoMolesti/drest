//! Oracle 4 of milestone 2, the demo: kill the `drest` process with SIGKILL
//! in the middle of writes, start it again, and every write it had
//! confirmed is still there.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

#![cfg(unix)]
// A real process on a real machine: the determinism rules do not apply.
#![allow(clippy::disallowed_methods)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;

fn start(dir: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_drest"))
        .arg("--data-dir")
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the drest binary starts")
}

#[test]
fn confirmed_writes_survive_sigkill() {
    let dir = tempfile::tempdir().unwrap();

    // Feed far more writes than will complete, from a separate thread, so
    // the process is always busy writing when it is killed.
    let mut child = start(dir.path());
    let mut stdin = child.stdin.take().unwrap();
    let writer = thread::spawn(move || {
        for i in 0..100_000 {
            if writeln!(stdin, "put key{i} value{i}").is_err() {
                break;
            }
        }
    });

    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut confirmed = 0;
    let mut line = String::new();
    while confirmed < 200 {
        line.clear();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line, "OK\n");
        confirmed += 1;
    }
    child.kill().unwrap(); // SIGKILL on Unix
    child.wait().unwrap();
    // Confirmations already in the pipe count too.
    loop {
        line.clear();
        if stdout.read_line(&mut line).unwrap() == 0 {
            break;
        }
        if line == "OK\n" {
            confirmed += 1;
        }
    }
    writer.join().unwrap();
    assert!(confirmed < 100_000, "the process was killed mid-stream");

    let mut child = start(dir.path());
    let mut input = String::new();
    for i in 0..confirmed {
        input.push_str(&format!("get key{i}\n"));
    }
    input.push_str("exit\n");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout).unwrap();
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), confirmed);
    for (i, line) in lines.iter().enumerate() {
        assert_eq!(*line, format!("\"value{i}\""), "key{i}");
    }
}

#[test]
fn data_survives_a_clean_restart() {
    let dir = tempfile::tempdir().unwrap();
    let run = |input: &str| {
        let mut child = start(dir.path());
        child
            .stdin
            .take()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        let output = child.wait_with_output().unwrap();
        assert!(output.status.success());
        String::from_utf8(output.stdout).unwrap()
    };
    assert_eq!(run("put x 1\nput y 2\ndelete y\n"), "OK\nOK\ndeleted\n");
    assert_eq!(run("get x\nget y\n"), "\"1\"\n(nil)\n");
}

#[test]
fn bad_arguments_print_the_usage() {
    let output = Command::new(env!("CARGO_BIN_EXE_drest"))
        .arg("--nope")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(
        String::from_utf8(output.stderr)
            .unwrap()
            .starts_with("Usage: drest")
    );
}
