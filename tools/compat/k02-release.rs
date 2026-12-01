// SPDX-License-Identifier: GPL-2.0-or-later
mod release {
    #![allow(dead_code)]
    include!("k02.rs");
    include!("release/gate.rs");
}

fn main() -> std::process::ExitCode {
    release::entry()
}
