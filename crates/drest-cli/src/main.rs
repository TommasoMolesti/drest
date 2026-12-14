use std::io::{self, IsTerminal};
use std::process::ExitCode;

fn main() -> ExitCode {
    let stdin = io::stdin();
    let interactive = stdin.is_terminal();
    match drest_cli::run(stdin.lock(), io::stdout().lock(), interactive) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("drest: {error}");
            ExitCode::FAILURE
        }
    }
}
