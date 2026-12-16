use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

pub fn run() -> Result<()> {
    let exe = std::env::current_exe().context("couldn't find the mcping binary")?;

    if let Some(cmd) = package_manager(&exe.to_string_lossy()) {
        println!("mcping was installed with a package manager, remove it with:");
        println!("  {cmd}");
        return Ok(());
    }

    if cfg!(windows) {
        println!("delete {} to uninstall mcping", exe.display());
        if let Some(dir) = exe.parent() {
            let completions = dir.join("mcping-completions.ps1");
            if completions.exists() {
                println!("and {} (tab completion)", completions.display());
            }
        }
        return Ok(());
    }

    std::fs::remove_file(&exe).with_context(|| format!("couldn't remove {}", exe.display()))?;
    println!("removed {}", exe.display());

    // tab completion the install script set up; the zsh line in .zshrc checks the file exists first
    let var = |name| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    if let Some(home) = var("HOME") {
        for file in completion_files(&home, var("XDG_DATA_HOME"), var("XDG_CONFIG_HOME")) {
            if std::fs::remove_file(&file).is_ok() {
                println!("removed {}", file.display());
            }
        }
    }
    Ok(())
}

/// Where install.sh puts the tab-completion scripts.
fn completion_files(home: &Path, data: Option<PathBuf>, config: Option<PathBuf>) -> [PathBuf; 3] {
    let data = data.unwrap_or_else(|| home.join(".local/share"));
    let config = config.unwrap_or_else(|| home.join(".config"));
    [
        data.join("bash-completion/completions/mcping"),
        data.join("zsh/site-functions/_mcping"),
        config.join("fish/completions/mcping.fish"),
    ]
}

fn package_manager(path: &str) -> Option<&'static str> {
    let path = path.replace('\\', "/").to_lowercase();
    if path.starts_with("/nix/store/") || path.contains("/.nix-profile/") {
        Some("nix profile remove mcping")
    } else if path.contains("/.cargo/bin/") {
        Some("cargo uninstall mcping")
    } else if path.contains("/microsoft/winget/") {
        Some("winget uninstall avynnx.mcping")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::{completion_files, package_manager};
    use std::path::{Path, PathBuf};

    #[test]
    #[cfg(unix)]
    fn finds_completion_files() {
        let files = completion_files(Path::new("/home/me"), None, None);
        assert_eq!(
            files.map(|f| f.display().to_string()),
            [
                "/home/me/.local/share/bash-completion/completions/mcping",
                "/home/me/.local/share/zsh/site-functions/_mcping",
                "/home/me/.config/fish/completions/mcping.fish",
            ]
        );
        let files = completion_files(
            Path::new("/home/me"),
            Some(PathBuf::from("/data")),
            Some(PathBuf::from("/cfg")),
        );
        assert_eq!(
            files[0],
            Path::new("/data/bash-completion/completions/mcping")
        );
        assert_eq!(files[2], Path::new("/cfg/fish/completions/mcping.fish"));
    }

    #[test]
    fn detects_how_mcping_was_installed() {
        assert_eq!(
            package_manager("/nix/store/abc123-mcping-0.1.1/bin/mcping"),
            Some("nix profile remove mcping")
        );
        assert_eq!(
            package_manager("/home/me/.cargo/bin/mcping"),
            Some("cargo uninstall mcping")
        );
        assert_eq!(
            package_manager(
                r"C:\Users\me\AppData\Local\Microsoft\WinGet\Packages\avynnx.mcping_Microsoft.Winget.Source_8wekyb3d8bbwe\mcping.exe"
            ),
            Some("winget uninstall avynnx.mcping")
        );
        assert_eq!(
            package_manager(r"C:\Users\me\AppData\Local\Microsoft\WinGet\Links\mcping.exe"),
            Some("winget uninstall avynnx.mcping")
        );
        assert_eq!(package_manager("/home/me/.local/bin/mcping"), None);
    }
}
