use std::io::{self, IsTerminal};
use std::process::ExitCode;

use drest_core::StateMachine;
use drest_storage::{FsDisk, LsmStorage, MemStorage, Storage};

const USAGE: &str = "\
Usage: drest [--data-dir <path>]

Without --data-dir, data is kept in memory until the shell exits.
With --data-dir, data is kept on disk in <path>, created if missing.";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let data_dir = match args.as_slice() {
        [] => None,
        [flag, path] if flag == "--data-dir" => Some(path.as_str()),
        [flag] if flag == "--help" || flag == "-h" => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };

    let result = match data_dir {
        None => session(StateMachine::new(MemStorage::new())),
        Some(path) => match FsDisk::open(path).and_then(LsmStorage::open) {
            Ok(storage) => session(StateMachine::new(storage)),
            Err(error) => {
                eprintln!("drest: cannot open {path}: {error}");
                return ExitCode::FAILURE;
            }
        },
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("drest: {error}");
            ExitCode::FAILURE
        }
    }
}

fn session<S: Storage>(mut machine: StateMachine<S>) -> io::Result<()> {
    let stdin = io::stdin();
    let interactive = stdin.is_terminal();
    drest_cli::run(&mut machine, stdin.lock(), io::stdout().lock(), interactive)
}
