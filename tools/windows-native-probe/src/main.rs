// SPDX-License-Identifier: GPL-3.0-or-later
#[cfg(not(any(windows, feature = "renderer")))]
compile_error!("The platform probe requires Windows");

#[cfg(feature = "renderer")]
mod renderer;
#[cfg(windows)]
mod windows;

fn main() -> std::io::Result<()> {
    #[cfg(windows)]
    if windows::check()? {
        return Ok(());
    }
    #[cfg(feature = "renderer")]
    renderer::check()?;
    Ok(())
}
