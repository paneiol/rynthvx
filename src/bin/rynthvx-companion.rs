//! Small PC companion that shares explicitly chosen voice/instrument library
//! folders with RynthVX on the same local network.
//!
//! Usage:
//!   rynthvx-companion --share "C:\path\to\Voices" [--share "C:\path\to\Instruments"]
//!                     [--name "My PC"] [--bind 0.0.0.0:47810] [--token CODE]
//!
//! Nothing is shared implicitly: every `--share` folder is scanned with the
//! same catalog code as the editor, and only catalog-listed files are served.

use rynthvx::synthesis::companion::{ServerState, format_token, generate_token};
use rynthvx::synthesis::companion::server;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::process::ExitCode;

fn default_name() -> String {
    std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .unwrap_or_else(|| "RynthVX PC".to_owned())
}

fn local_ip() -> Option<String> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    Some(socket.local_addr().ok()?.ip().to_string())
}

fn main() -> ExitCode {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut name = default_name();
    let mut bind = "0.0.0.0:47810".to_owned();
    let mut token: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--share" => match args.next() {
                Some(path) => roots.push(PathBuf::from(path)),
                None => {
                    eprintln!("--share needs a folder path");
                    return ExitCode::FAILURE;
                }
            },
            "--name" => match args.next() {
                Some(value) => name = value,
                None => {
                    eprintln!("--name needs a value");
                    return ExitCode::FAILURE;
                }
            },
            "--bind" => match args.next() {
                Some(value) => bind = value,
                None => {
                    eprintln!("--bind needs an address such as 0.0.0.0:47810");
                    return ExitCode::FAILURE;
                }
            },
            "--token" => match args.next() {
                Some(value) => token = Some(value),
                None => {
                    eprintln!("--token needs a pairing code");
                    return ExitCode::FAILURE;
                }
            },
            "--help" | "-h" => {
                println!(
                    "Usage: rynthvx-companion --share FOLDER [--share FOLDER ...]\n\
                     \x20                     [--name NAME] [--bind 0.0.0.0:47810] [--token CODE]\n\n\
                     Serves only the library folders you pass with --share over the local network.\n\
                     Enter the displayed address and pairing code in RynthVX on the iPad."
                );
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("Unknown argument {other}");
                return ExitCode::FAILURE;
            }
        }
    }
    if roots.is_empty() {
        eprintln!("No shared folders. Pass at least one --share FOLDER (see --help).");
        return ExitCode::FAILURE;
    }
    let token = token.unwrap_or_else(generate_token);
    let normalized = rynthvx::synthesis::companion::normalize_token(&token);
    if normalized.is_empty() {
        eprintln!("The pairing code cannot be empty.");
        return ExitCode::FAILURE;
    }
    let state = ServerState::new(&name, &normalized, &roots);
    let handle = match server::start(&bind, state) {
        Ok(handle) => handle,
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::FAILURE;
        }
    };
    let addr = handle.local_addr();
    let port = addr.port();
    println!("RynthVX companion \"{name}\"");
    for root in &roots {
        println!("  sharing {}", root.display());
    }
    println!();
    println!("Pairing code: {}", format_token(&normalized));
    match local_ip() {
        Some(ip) => println!("On the iPad enter address: {ip}  port: {port}"),
        None => println!("On the iPad enter this PC's local IP address and port: {port}"),
    }
    println!("Press Ctrl+C to stop.");
    loop {
        std::thread::park();
    }
}
