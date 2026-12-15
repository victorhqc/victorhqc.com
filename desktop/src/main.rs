use std::process::ExitCode;

#[cfg(target_os = "macos")]
fn main() -> ExitCode {
    // Photo imports resolve deps/exiftool relative to the checkout, even from Finder.
    if let Some(root) = std::env::var_os("VICTORHQC_ROOT")
        && let Err(error) = std::env::set_current_dir(&root)
    {
        eprintln!("Could not open {root:?}: {error}");
        return ExitCode::FAILURE;
    }
    desktop_victorhqc_com::run()
}

#[cfg(not(target_os = "macos"))]
fn main() -> ExitCode {
    eprintln!("The desktop app requires macOS.");
    ExitCode::FAILURE
}
