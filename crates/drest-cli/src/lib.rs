//! Interactive command-line client for Drest.
//!
//! In milestone 1 the client runs a single in-memory node inside its own
//! process, so data lives as long as the session.

use std::io::{self, BufRead, Write};

use drest_core::{Command, Error, Response, StateMachine};
use drest_storage::MemStorage;

const PROMPT: &str = "drest> ";

const HELP: &str = "\
Commands:
  put <key> <value>   store a value
  get <key>           read a value
  delete <key>        remove a key
  help                show this help
  exit                leave the shell
Write values with spaces in double quotes: put greeting \"hello world\"";

/// What a line of input asks for.
#[derive(Debug, PartialEq, Eq)]
pub enum Input {
    /// A command for the store.
    Command(Command),
    /// Show the help.
    Help,
    /// Leave the shell.
    Exit,
    /// An empty line.
    Nothing,
}

/// Parses one line of input.
pub fn parse_line(line: &str) -> Result<Input, String> {
    let words = split_words(line)?;
    let Some((name, args)) = words.split_first() else {
        return Ok(Input::Nothing);
    };
    let input = match (name.as_str(), args) {
        ("put", [key, value]) => Input::Command(Command::Put {
            key: key.as_bytes().to_vec(),
            value: value.as_bytes().to_vec(),
        }),
        ("get", [key]) => Input::Command(Command::Get {
            key: key.as_bytes().to_vec(),
        }),
        ("delete", [key]) => Input::Command(Command::Delete {
            key: key.as_bytes().to_vec(),
        }),
        ("help", []) => Input::Help,
        ("exit" | "quit", []) => Input::Exit,
        ("put", _) => return Err("usage: put <key> <value>".to_string()),
        ("get", _) => return Err("usage: get <key>".to_string()),
        ("delete", _) => return Err("usage: delete <key>".to_string()),
        ("help" | "exit" | "quit", _) => return Err(format!("{name} takes no arguments")),
        _ => return Err(format!("unknown command '{name}', type help")),
    };
    Ok(input)
}

/// Splits a line into words, keeping double-quoted text together.
/// Inside quotes, `\"` is a quote and `\\` a backslash.
fn split_words(line: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(&first) = chars.peek() else {
            return Ok(words);
        };
        let mut word = String::new();
        if first == '"' {
            chars.next();
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some('\\') => match chars.next() {
                        Some(escaped @ ('"' | '\\')) => word.push(escaped),
                        Some(other) => {
                            word.push('\\');
                            word.push(other);
                        }
                        None => return Err("unterminated quote".to_string()),
                    },
                    Some(c) => word.push(c),
                    None => return Err("unterminated quote".to_string()),
                }
            }
            if chars.peek().is_some_and(|c| !c.is_whitespace()) {
                return Err("a quoted value must be followed by a space".to_string());
            }
        } else {
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                word.push(c);
            }
        }
        words.push(word);
    }
}

/// Formats the result of a command as one line of output.
pub fn format_result(result: &Result<Response, Error>) -> String {
    match result {
        Ok(Response::Ok) => "OK".to_string(),
        Ok(Response::Value(Some(value))) => format_bytes(value),
        Ok(Response::Value(None)) => "(nil)".to_string(),
        Ok(Response::Deleted(true)) => "deleted".to_string(),
        Ok(Response::Deleted(false)) => "(not found)".to_string(),
        Err(error) => format!("error: {error}"),
    }
}

/// Shows a value as quoted UTF-8 text when possible, as hexadecimal otherwise.
fn format_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => format!("{text:?}"),
        Err(_) => {
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("0x{hex}")
        }
    }
}

/// Runs a session: reads lines from `input` until `exit` or end of input.
/// The prompt is written only when `interactive` is true.
pub fn run(input: impl BufRead, mut output: impl Write, interactive: bool) -> io::Result<()> {
    let mut machine = StateMachine::new(MemStorage::new());
    let mut lines = input.lines();
    loop {
        if interactive {
            write!(output, "{PROMPT}")?;
            output.flush()?;
        }
        let Some(line) = lines.next() else {
            if interactive {
                writeln!(output)?;
            }
            return Ok(());
        };
        match parse_line(&line?) {
            Ok(Input::Command(command)) => {
                writeln!(output, "{}", format_result(&machine.apply(command)))?
            }
            Ok(Input::Help) => writeln!(output, "{HELP}")?,
            Ok(Input::Exit) => return Ok(()),
            Ok(Input::Nothing) => {}
            Err(message) => writeln!(output, "error: {message}")?,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(key: &str, value: &str) -> Input {
        Input::Command(Command::Put {
            key: key.as_bytes().to_vec(),
            value: value.as_bytes().to_vec(),
        })
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse_line("put x 1"), Ok(put("x", "1")));
        assert_eq!(
            parse_line("  get   x "),
            Ok(Input::Command(Command::Get { key: b"x".to_vec() }))
        );
        assert_eq!(
            parse_line("delete x"),
            Ok(Input::Command(Command::Delete { key: b"x".to_vec() }))
        );
        assert_eq!(parse_line("help"), Ok(Input::Help));
        assert_eq!(parse_line("exit"), Ok(Input::Exit));
        assert_eq!(parse_line("quit"), Ok(Input::Exit));
        assert_eq!(parse_line("   "), Ok(Input::Nothing));
    }

    #[test]
    fn parses_quoted_values() {
        assert_eq!(
            parse_line(r#"put g "hello world""#),
            Ok(put("g", "hello world"))
        );
        assert_eq!(
            parse_line(r#"put q "say \"hi\"""#),
            Ok(put("q", "say \"hi\""))
        );
        assert_eq!(parse_line(r#"put b "a\\b""#), Ok(put("b", "a\\b")));
        assert_eq!(parse_line(r#"put e """#), Ok(put("e", "")));
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(parse_line("put x").is_err());
        assert!(parse_line("get").is_err());
        assert!(parse_line("delete a b").is_err());
        assert!(parse_line("help me").is_err());
        assert!(parse_line(r#"put x "open"#).is_err());
        assert!(parse_line(r#"put x "a"b"#).is_err());
        assert_eq!(
            parse_line("fly away"),
            Err("unknown command 'fly', type help".to_string())
        );
    }

    #[test]
    fn formats_results() {
        assert_eq!(format_result(&Ok(Response::Ok)), "OK");
        assert_eq!(
            format_result(&Ok(Response::Value(Some(b"1".to_vec())))),
            "\"1\""
        );
        assert_eq!(
            format_result(&Ok(Response::Value(Some(vec![0xff, 0x00])))),
            "0xff00"
        );
        assert_eq!(format_result(&Ok(Response::Value(None))), "(nil)");
        assert_eq!(format_result(&Ok(Response::Deleted(true))), "deleted");
        assert_eq!(format_result(&Ok(Response::Deleted(false))), "(not found)");
        assert_eq!(format_result(&Err(Error::EmptyKey)), "error: key is empty");
    }

    #[test]
    fn interactive_session_shows_the_prompt() {
        let mut output = Vec::new();
        run("get x\n".as_bytes(), &mut output, true).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "drest> (nil)\ndrest> \n"
        );
    }
}
