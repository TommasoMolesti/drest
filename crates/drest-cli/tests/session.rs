//! Oracle 4 of milestone 1: the `drest` binary runs a scripted session.
//!
//! These tests are owned by the maintainer (ADR 2); do not weaken them.

use std::io::Write;
use std::process::{Command, Stdio};

fn run_drest(input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_drest"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("the drest binary starts");
    child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input.as_bytes())
        .expect("input is written");
    let output = child.wait_with_output().expect("drest exits");
    assert!(
        output.status.success(),
        "drest exited with {}",
        output.status
    );
    String::from_utf8(output.stdout).expect("output is UTF-8")
}

#[test]
fn example_session_from_the_milestone_document() {
    let output = run_drest("put x 1\nget x\ndelete x\nget x\nexit\n");
    assert_eq!(output, "OK\n\"1\"\ndeleted\n(nil)\n");
}

#[test]
fn quoted_values_errors_and_end_of_input() {
    let input = "\
put greeting \"hello world\"
get greeting
delete missing
put x
fly
get
";
    let output = run_drest(input);
    let expected = "\
OK
\"hello world\"
(not found)
error: usage: put <key> <value>
error: unknown command 'fly', type help
error: usage: get <key>
";
    assert_eq!(output, expected);
}

#[test]
fn rejects_a_key_over_the_limit() {
    let key = "k".repeat(1025);
    let output = run_drest(&format!("put {key} v\nget {key}\n"));
    let error = "error: key is 1025 bytes, the limit is 1024\n";
    assert_eq!(output, format!("{error}{error}"));
}

#[test]
fn nothing_after_exit_is_run() {
    assert_eq!(run_drest("put x 1\nexit\nget x\n"), "OK\n");
}
