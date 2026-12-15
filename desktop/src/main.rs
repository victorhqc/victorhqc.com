use std::process::ExitCode;

#[cfg(target_os = "macos")]
fn main() -> ExitCode {
    desktop_victorhqc_com::run()
}

#[cfg(not(target_os = "macos"))]
fn main() -> ExitCode {
    eprintln!("The desktop app requires macOS.");
    ExitCode::FAILURE
}
