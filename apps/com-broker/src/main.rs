//! One STA process owns all COM interfaces; the host may terminate it on timeout.
#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]
#[cfg(windows)]
mod windows;
fn main() {
    if let Err(e) = run() {
        eprintln!("COM broker: {e}");
        std::process::exit(1);
    }
}
#[cfg(windows)]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    let _apartment = winsafe::CoInitializeEx(winsafe::co::COINIT::APARTMENTTHREADED | winsafe::co::COINIT::DISABLE_OLE1DDE)?;
    gridcraft_vba_bridge::automation::serve(windows::Windows::default())?;
    Ok(())
}
#[cfg(not(windows))]
fn run() -> Result<(), Box<dyn std::error::Error>> {
    Err("Native COM automation requires Windows".into())
}
