use std::path::{Path, PathBuf};
use std::process::Command;

const STUDIO: &str = "Synthesizer V Studio 2 Pro";
const HELPER: &str = "rynthvx-phone-helper.exe";

fn prefix_for(path: &Path) -> Option<&Path> {
    path.ancestors()
        .find(|p| p.file_name().is_some_and(|n| n == "drive_c"))?
        .parent()
}

fn default_prefix() -> Option<PathBuf> {
    std::env::var_os("WINEPREFIX")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".wine")))
        .filter(|p| p.is_absolute() && p.join("drive_c").is_dir())
}

fn program_dirs(prefix: &Path) -> Vec<PathBuf> {
    let drive = prefix.join("drive_c");
    let mut dirs = vec![
        drive.join("Program Files"),
        drive.join("Program Files (x86)"),
    ];
    if let Some(local) = app_data(prefix) {
        dirs.push(local.join("Local/Programs"));
    }
    dirs
}

fn app_data(prefix: &Path) -> Option<PathBuf> {
    let user = std::env::var_os("USER")?;
    if Path::new(&user).file_name()? != user.as_os_str() {
        return None;
    }
    Some(prefix.join("drive_c/users").join(user).join("AppData"))
}

pub(crate) fn library(install: &Path) -> Option<PathBuf> {
    let path = app_data(prefix_for(install)?)?
        .join("Roaming/Dreamtonics/Synthesizer V Studio 2/databases");
    path.is_dir().then_some(path)
}

pub(super) fn cached_conversion(directory: &Path) -> Option<PathBuf> {
    let prefix = prefix_for(directory)
        .map(Path::to_owned)
        .or_else(default_prefix)?;
    Some(app_data(&prefix)?.join("Local/RynthV/models/phoneme-conversion.bin"))
}

pub(crate) fn installs() -> Vec<PathBuf> {
    default_prefix()
        .iter()
        .flat_map(|p| program_dirs(p))
        .map(|p| p.join(STUDIO))
        .filter(|p| p.join("synthv-studio.exe").is_file())
        .collect()
}

pub(super) fn add_roots(roots: &mut Vec<PathBuf>) {
    // A manually selected clf-data2 directory may belong to another prefix.
    let mut prefixes = Vec::new();
    for prefix in roots
        .iter()
        .filter_map(|p| prefix_for(p).map(Path::to_owned))
        .chain(default_prefix())
    {
        if !prefixes.contains(&prefix) {
            prefixes.push(prefix);
        }
    }
    for prefix in prefixes {
        for programs in program_dirs(&prefix) {
            roots.push(programs.join(STUDIO));
            roots.push(programs.join("Common Files/VST3"));
            roots.push(programs.join("Common/VST3"));
        }
    }
}

pub(super) fn command(module: &Path, resources: Option<&Path>) -> std::io::Result<Command> {
    let prefix = prefix_for(module)
        .filter(|p| p.is_absolute())
        .ok_or_else(|| {
            std::io::Error::other("Select the SV2 installation inside its Wine prefix")
        })?;
    let relative = module
        .strip_prefix(prefix.join("drive_c"))
        .map_err(std::io::Error::other)?;
    if relative
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
    {
        return Err(std::io::Error::other("Invalid Wine module path"));
    }
    let path = relative
        .to_str()
        .ok_or_else(|| std::io::Error::other("Invalid Wine module path"))?;
    let helper = match resources {
        Some(dir) => dir.join(HELPER),
        None => std::env::current_exe()?.with_file_name(HELPER),
    };
    if !helper.is_file() {
        return Err(std::io::Error::other(format!(
            "Missing Wine companion {}",
            helper.display()
        )));
    }
    let mut command = Command::new(std::env::var_os("WINELOADER").unwrap_or_else(|| "wine".into()));
    command
        .env("WINEPREFIX", prefix)
        .arg(helper)
        .arg(format!("C:\\{}", path.replace('/', "\\")));
    Ok(command)
}
