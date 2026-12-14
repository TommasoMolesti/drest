//! Interactive command-line client for Drest.
//!
//! The client runs a single node inside its own process: in memory, so data
//! lives as long as the session, or on disk with `--data-dir`.

use std::io::{self, BufRead, Write};

use drest_core::{Command, Error, Response, StateMachine};
use drest_storage::Storage;

const PROMPT: &str = "drest> ";

const HELP: &str = "\
Commands:
  put <key> <value>   store a value
  get <key>           read a value
  delete <key>        remove a key
  help                show this help
  exit                leave the shell
Write values with spaces in double quotes: put greeting \"hello world\"
Inside quotes, \\\" \\\\ \\n \\r and \\t are escapes.";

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
/// Inside quotes, `\"`, `\\`, `\n`, `\r` and `\t` are escapes: the same
/// ones [`format_result`] writes, so printed values can be pasted back.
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
                        Some('n') => word.push('\n'),
                        Some('r') => word.push('\r'),
                        Some('t') => word.push('\t'),
                        Some(other) => return Err(format!("unknown escape \\{other}")),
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

/// Shows a value as quoted text when it is UTF-8 without control characters
/// other than newline, carriage return and tab, and as hexadecimal otherwise.
/// Quoted text uses only the escapes the parser accepts.
fn format_bytes(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text)
            if !text
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t')) =>
        {
            let mut quoted = String::with_capacity(text.len() + 2);
            quoted.push('"');
            for c in text.chars() {
                match c {
                    '"' => quoted.push_str("\\\""),
                    '\\' => quoted.push_str("\\\\"),
                    '\n' => quoted.push_str("\\n"),
                    '\r' => quoted.push_str("\\r"),
                    '\t' => quoted.push_str("\\t"),
                    other => quoted.push(other),
                }
            }
            quoted.push('"');
            quoted
        }
        _ => {
            let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
            format!("0x{hex}")
        }
    }
}

/// Runs a session against `machine`: reads lines from `input` until `exit`
/// or end of input. The prompt is written only when `interactive` is true.
pub fn run<S: Storage>(
    machine: &mut StateMachine<S>,
    mut input: impl BufRead,
    mut output: impl Write,
    interactive: bool,
) -> io::Result<()> {
    let mut buffer = Vec::new();
    loop {
        if interactive {
            write!(output, "{PROMPT}")?;
            output.flush()?;
        }
        buffer.clear();
        if input.read_until(b'\n', &mut buffer)? == 0 {
            if interactive {
                writeln!(output)?;
            }
            return Ok(());
        }
        let Ok(line) = std::str::from_utf8(&buffer) else {
            writeln!(output, "error: the line is not valid UTF-8")?;
            continue;
        };
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        match parse_line(line) {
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
    use drest_storage::MemStorage;

    use super::*;

    fn memory() -> StateMachine<MemStorage> {
        StateMachine::new(MemStorage::new())
    }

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
    fn parses_escapes() {
        assert_eq!(
            parse_line(r#"put t "a\tb\nc\rd""#),
            Ok(put("t", "a\tb\nc\rd"))
        );
        assert!(parse_line(r#"put t "a\xb""#).is_err());
    }

    #[test]
    fn printed_values_parse_back_to_the_same_bytes() {
        for value in [
            "plain",
            "with space",
            "quote \" and \\ backslash",
            "tab\tnew\nline\rcr",
            "",
            "è ✓",
        ] {
            let printed = format_result(&Ok(Response::Value(Some(value.as_bytes().to_vec()))));
            assert_eq!(
                parse_line(&format!("put k {printed}")),
                Ok(put("k", value)),
                "{printed}"
            );
        }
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
        assert_eq!(
            format_result(&Ok(Response::Value(Some(vec![b'a', 1])))),
            "0x6101"
        );
        assert_eq!(format_result(&Ok(Response::Value(None))), "(nil)");
        assert_eq!(format_result(&Ok(Response::Deleted(true))), "deleted");
        assert_eq!(format_result(&Ok(Response::Deleted(false))), "(not found)");
        assert_eq!(format_result(&Err(Error::EmptyKey)), "error: key is empty");
    }

    #[test]
    fn invalid_utf8_line_is_an_error_and_the_session_continues() {
        let mut output = Vec::new();
        run(
            &mut memory(),
            &b"put x \xff\nget x\n"[..],
            &mut output,
            false,
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "error: the line is not valid UTF-8\n(nil)\n"
        );
    }

    #[test]
    fn interactive_session_shows_the_prompt() {
        let mut output = Vec::new();
        run(&mut memory(), "get x\n".as_bytes(), &mut output, true).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap(),
            "drest> (nil)\ndrest> \n"
        );
    }
}
