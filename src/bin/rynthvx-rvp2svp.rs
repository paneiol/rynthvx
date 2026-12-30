use std::{path::PathBuf, process::ExitCode};

use rynthvx::storage;

fn main() -> ExitCode {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.is_empty() || args.len() > 2 {
        eprintln!("Usage: rynthvx-rvp2svp <input.rvp> [output.svp]");
        return ExitCode::FAILURE;
    }
    let input = &args[0];
    let output = args.get(1).cloned().unwrap_or_else(|| input.with_extension("svp"));
    if output == *input {
        eprintln!("Input and output are the same file");
        return ExitCode::FAILURE;
    }
    match storage::load(input).and_then(|project| storage::save(&output, &project)) {
        Ok(()) => {
            println!("Wrote {}", output.display());
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
