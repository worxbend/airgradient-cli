//! Startup splash screen loop, racing frame deadlines against user input and
//! process termination signals.
//!
//! Kept apart from [`super::event_loop`] because the splash runs once before
//! the fetch scheduler or refresh cadence exists: any bound Normal-mode key
//! skips straight into the main loop as a priming event, while a termination
//! signal skips out cleanly with `RuntimeEvent::Quit`.

use std::time::Duration;

use crate::tui::{
    app::{SPLASH_TOTAL_FRAMES, TuiApp},
    runtime::{
        RuntimeError,
        event::{InputMode, RuntimeEvent},
        schedule::RuntimeClock,
        signals::ShutdownSignal,
        terminal::TerminalRuntime,
    },
};

pub(super) const SPLASH_FRAME_INTERVAL: Duration = Duration::from_millis(50);

/// Shows the startup splash for a fixed number of frames using the app's
/// already-resolved theme. Any real user keypress skips it immediately: bound
/// Normal-mode keys (such as `q`/`Esc`/`t`/`c`/`h`) are returned so the caller
/// can feed them into the main loop as a priming event, while unbound keys
/// (`DismissSplash`) skip cleanly with `Ok(None)`. A termination signal ends
/// the splash immediately with `Ok(Some(RuntimeEvent::Quit))`.
///
/// Non-input events (`Ignored` such as focus/key-release/mouse events, and
/// `Resize`) do not abort the splash; resizes trigger an immediate redraw.
pub(super) async fn run_splash<T, C>(
    terminal: &mut T,
    app: &mut TuiApp,
    clock: &mut C,
    shutdown: &mut ShutdownSignal,
) -> Result<Option<RuntimeEvent>, RuntimeError>
where
    T: TerminalRuntime,
    C: RuntimeClock,
{
    let mut priming_event = None;

    for frame in 0..SPLASH_TOTAL_FRAMES {
        if shutdown.is_triggered().await {
            priming_event = Some(RuntimeEvent::Quit);
            break;
        }

        app.splash_frame = Some(frame);
        terminal.draw(app)?;

        match poll_splash_frame(terminal, app, clock, shutdown).await? {
            SplashPoll::Continue => {}
            SplashPoll::Skip(event) => {
                priming_event = event;
                break;
            }
        }
    }

    app.splash_frame = None;
    Ok(priming_event)
}

enum SplashPoll {
    Continue,
    Skip(Option<RuntimeEvent>),
}

async fn poll_splash_frame<T, C>(
    terminal: &mut T,
    app: &TuiApp,
    clock: &mut C,
    shutdown: &mut ShutdownSignal,
) -> Result<SplashPoll, RuntimeError>
where
    T: TerminalRuntime,
    C: RuntimeClock,
{
    let frame_deadline = clock.now() + SPLASH_FRAME_INTERVAL;

    loop {
        let remaining = frame_deadline.saturating_duration_since(clock.now());
        let ready = tokio::select! {
            biased;
            () = shutdown.wait() => return Ok(SplashPoll::Skip(Some(RuntimeEvent::Quit))),
            polled = terminal.poll_event(remaining) => polled?,
        };
        if !ready {
            return Ok(SplashPoll::Continue);
        }

        let event = tokio::select! {
            biased;
            () = shutdown.wait() => return Ok(SplashPoll::Skip(Some(RuntimeEvent::Quit))),
            read = terminal.read_event(InputMode::Splash) => read?,
        };

        match event {
            RuntimeEvent::Ignored => {}
            RuntimeEvent::Resize => terminal.draw(app)?,
            RuntimeEvent::DismissSplash => return Ok(SplashPoll::Skip(None)),
            event => return Ok(SplashPoll::Skip(Some(event))),
        }

        if clock.now() >= frame_deadline {
            return Ok(SplashPoll::Continue);
        }
    }
}
