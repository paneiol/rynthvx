//! Windows companion for Linux packages. Reuse the standalone extraction code.
#[cfg(windows)]
#[path = "../../src/synthesis/phone_conversion/payload.rs"]
mod payload;
#[cfg(windows)]
#[path = "../../src/synthesis/phone_conversion/helper/windows.rs"]
mod windows;

#[cfg(windows)]
fn main() -> std::io::Result<()> {
    use std::io::Write;
    let mut args = std::env::args_os().skip(1);
    let Some(path) = args.next().filter(|_| args.next().is_none()) else {
        return Err(std::io::Error::other("Expected one installed SV2 module"));
    };
    let bytes = windows::extract(std::path::Path::new(&path))?;
    std::io::stdout().lock().write_all(&bytes)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Build the Wine companion for x86_64-pc-windows-gnu");
    std::process::exit(1);
}
