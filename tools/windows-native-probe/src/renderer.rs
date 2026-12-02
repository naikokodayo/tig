// SPDX-License-Identifier: GPL-3.0-or-later
use nsh_core::prelude::*;
use nsh_platform_tui::{AppOptions, AppView, CacheOptions, Root};
use ratatui::{backend::TestBackend, Terminal};
use std::{
    io,
    sync::{mpsc, Arc},
    time::{Duration, Instant},
};

#[component]
fn Probe() -> impl IntoElement {
    text("Tig 界!")
}

pub(crate) fn check() -> io::Result<()> {
    let mut options = AppOptions::default();
    options.cache = CacheOptions::off();
    let mut app = AppView::new(options);
    let (wake, redraw) = mpsc::sync_channel(1);
    app.set_wake_callback(Some(Arc::new(move || {
        let _ = wake.try_send(());
    })));
    app.load(Root::of::<Probe>())?;
    let mut terminal = Terminal::new(TestBackend::new(24, 4)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        terminal
            .draw(|frame| {
                let area = frame.area();
                app.render(frame, area);
            })
            .unwrap();
        let cells = terminal.backend().buffer();
        if cells[(0, 0)].symbol() == "T"
            && cells[(4, 0)].symbol() == "界"
            && cells[(6, 0)].symbol() == "!"
        {
            break;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() || redraw.recv_timeout(remaining).is_err() {
            return Err(io::Error::other(
                "NSH did not render the expected ASCII and CJK cells",
            ));
        }
    }
    app.stop();
    println!("NSH AppView rendered ASCII and CJK cells to TestBackend");
    Ok(())
}
