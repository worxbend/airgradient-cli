//! Deterministic tests for the dedicated terminal-input OS thread and
//! panic-hook suppression / partial-teardown retryability.

use std::{
    collections::VecDeque,
    io,
    panic::AssertUnwindSafe,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
        mpsc as std_mpsc,
    },
    thread,
    time::Duration,
};

use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};

use super::*;

fn key_press(ch: char) -> Event {
    Event::Key(KeyEvent {
        code: KeyCode::Char(ch),
        modifiers: KeyModifiers::NONE,
        kind: KeyEventKind::Press,
        state: KeyEventState::NONE,
    })
}

#[tokio::test(flavor = "current_thread")]
async fn terminal_input_poll_and_read_preserves_pending_event_across_cancel() {
    let (gate_tx, gate_rx) = std_mpsc::channel::<()>();
    let gate_rx = Mutex::new(gate_rx);
    let events = Mutex::new(VecDeque::from([key_press('r'), key_press('q')]));

    let mut input = TerminalInput::spawn_with(
        4,
        Duration::from_millis(5),
        move |slice| {
            let rx = gate_rx.lock().unwrap();
            Ok(rx.recv_timeout(slice).is_ok())
        },
        move || Ok(events.lock().unwrap().pop_front().unwrap()),
    )
    .expect("terminal input worker should spawn");

    // Zero-timeout poll with no ready event returns Ok(false) immediately.
    assert!(!input.poll_event(Duration::ZERO).await.unwrap());

    // Cancelling `poll_event` before an event arrives leaves the channel intact
    // so the subsequent event is never lost.
    let (trigger, mut shutdown) = ShutdownSignal::manual();
    trigger.trigger();
    let cancelled = tokio::select! {
        biased;
        () = shutdown.wait() => true,
        _ = input.poll_event(Duration::from_secs(5)) => false,
    };
    assert!(cancelled);

    gate_tx.send(()).unwrap();
    assert!(input.poll_event(Duration::from_secs(1)).await.unwrap());
    // Polling again before `read_event` returns the buffered `pending_event`
    // without consuming the next event from the worker.
    assert!(input.poll_event(Duration::ZERO).await.unwrap());
    assert_eq!(
        input.read_event(InputMode::Normal).await.unwrap(),
        RuntimeEvent::Refresh
    );

    gate_tx.send(()).unwrap();
    assert!(input.poll_event(Duration::from_secs(1)).await.unwrap());
    assert_eq!(
        input.read_event(InputMode::Normal).await.unwrap(),
        RuntimeEvent::Quit
    );

    input.stop();
}

#[test]
fn terminal_input_stop_unblocks_full_channel_and_joins_promptly() {
    let (second_send_tx, second_send_rx) = std_mpsc::channel::<()>();
    let sends = Arc::new(AtomicU8::new(0));
    let worker_sends = Arc::clone(&sends);

    let mut input = TerminalInput::spawn_with(
        1,
        Duration::from_millis(5),
        move |_| Ok(true),
        move || {
            let count = worker_sends.fetch_add(1, Ordering::AcqRel);
            if count == 1 {
                // First event filled capacity-1 channel; second `blocking_send`
                // will now park until `stop()` drops `rx`.
                let _ = second_send_tx.send(());
            }
            Ok(key_press('j'))
        },
    )
    .expect("terminal input worker should spawn");

    second_send_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("worker should reach blocked second send");

    input.stop_with_timeout(Duration::from_secs(1));
    assert!(sends.load(Ordering::Acquire) >= 2);
}

#[test]
fn terminal_input_stop_detaches_stalled_worker_and_runtime_drops_promptly() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .enable_time()
        .build()
        .expect("test tokio runtime should build");

    let (entered_tx, entered_rx) = std_mpsc::channel::<()>();
    let (release_tx, release_rx) = std_mpsc::channel::<()>();
    let release_rx = Mutex::new(release_rx);

    runtime.block_on(async {
        let mut input = TerminalInput::spawn_with(
            1,
            Duration::from_millis(5),
            move |_| {
                let _ = entered_tx.send(());
                let _ = release_rx.lock().unwrap().recv();
                Ok(false)
            },
            || Ok(key_press('q')),
        )
        .expect("terminal input worker should spawn");

        entered_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("worker should enter stalled poll");

        input.stop_with_timeout(Duration::from_millis(25));
    });

    let (dropped_tx, dropped_rx) = std_mpsc::channel::<()>();
    let drop_thread = thread::spawn(move || {
        drop(runtime);
        let _ = dropped_tx.send(());
    });

    dropped_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("Tokio Runtime::drop must not block on a detached stalled terminal-input thread");
    drop_thread.join().expect("drop helper should join");

    let _ = release_tx.send(());
}

#[tokio::test(flavor = "current_thread")]
async fn terminal_input_worker_panic_suppresses_terminal_restore_and_surfaces_eof() {
    let suppressed_at_panic = Arc::new(AtomicBool::new(false));
    let worker_flag = Arc::clone(&suppressed_at_panic);

    let mut input = TerminalInput::spawn_with(
        1,
        Duration::from_millis(5),
        move |_| {
            worker_flag.store(is_terminal_panic_restore_suppressed(), Ordering::Release);
            panic!("simulated terminal input worker panic");
        },
        || Ok(key_press('q')),
    )
    .expect("terminal input worker should spawn");

    let error = input
        .poll_event(Duration::from_secs(1))
        .await
        .expect_err("panicked worker closing channel should surface UnexpectedEof");
    assert!(
        suppressed_at_panic.load(Ordering::Acquire),
        "terminal-input worker must suppress panic-hook terminal restoration"
    );
    assert!(
        matches!(
            error,
            RuntimeError::Terminal(ref io_err) if io_err.kind() == io::ErrorKind::UnexpectedEof
        ),
        "unexpected error: {error}"
    );
    input.stop();
}

#[test]
fn panic_restore_suppression_guard_blocks_teardown_and_restores_after_caught_panic() {
    let slot = AtomicU8::new(0);
    let active = TerminalState {
        raw_mode: true,
        alternate_screen: true,
        mouse_capture: true,
        cursor_restore_needed: true,
    };
    sync_terminal_state_to(&slot, active);

    assert!(!is_terminal_panic_restore_suppressed());
    let mut executed = Vec::new();

    let caught = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _outer = suppress_terminal_panic_restore();
        {
            let _inner = suppress_terminal_panic_restore();
            assert!(is_terminal_panic_restore_suppressed());
        }
        // Nested guard drop must keep the outer suppression active.
        assert!(is_terminal_panic_restore_suppressed());
        restore_terminal_state_for_panic(&slot, |step| {
            executed.push(step);
            Ok(())
        });
        panic!("caught background worker panic");
    }));

    assert!(caught.is_err());
    assert!(
        !is_terminal_panic_restore_suppressed(),
        "suppression flag must reset when the guard drops during unwind"
    );
    assert!(
        executed.is_empty(),
        "suppressed panic must not run terminal cleanup steps: {executed:?}"
    );
    assert_eq!(
        terminal_state_from(&slot),
        active,
        "suppressed panic must leave active terminal state intact"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn history_writer_and_background_fetch_suppress_panic_restore_in_worker_scope() {
    let history_suppressed = Arc::new(AtomicBool::new(false));
    let worker_flag = Arc::clone(&history_suppressed);
    let writer = HistoryWriter::spawn_worker(1, move |_rx| {
        worker_flag.store(is_terminal_panic_restore_suppressed(), Ordering::Release);
        panic!("simulated history writer panic");
    });
    writer.shutdown().await;
    assert!(
        history_suppressed.load(Ordering::Acquire),
        "HistoryWriter thread must run under panic-restore suppression"
    );

    // On a current_thread runtime, the spawned fetch task runs on the same OS
    // thread as the event loop; suppression must hold inside `poll` (including
    // when panicking) and clear as soon as `poll` unwinds.
    let fetch_suppressed = Arc::new(AtomicBool::new(false));
    let fetch_flag = Arc::clone(&fetch_suppressed);
    assert!(!is_terminal_panic_restore_suppressed());

    let handle = tokio::spawn(SuppressPanicRestoreFuture::new(async move {
        fetch_flag.store(is_terminal_panic_restore_suppressed(), Ordering::Release);
        panic!("simulated fetch task panic");
    }));

    let error = handle
        .await
        .expect_err("spawned fetch task panic should be caught by JoinHandle");
    assert!(error.is_panic());
    assert!(fetch_suppressed.load(Ordering::Acquire));
    assert!(
        !is_terminal_panic_restore_suppressed(),
        "event-loop thread must remain unsuppressed after fetch poll unwinds"
    );
}

#[test]
fn partial_panic_restore_retains_failed_flags_for_unwind_retry() {
    let slot = AtomicU8::new(0);
    let full_state = TerminalState {
        raw_mode: true,
        alternate_screen: true,
        mouse_capture: true,
        cursor_restore_needed: true,
    };
    sync_terminal_state_to(&slot, full_state);

    let mut panic_hook_steps = Vec::new();
    restore_terminal_state_for_panic(&slot, |step| {
        panic_hook_steps.push(step);
        if step == TerminalCleanupStep::ShowCursor {
            Err(io::Error::other("transient cursor restore failure"))
        } else {
            Ok(())
        }
    });

    assert_eq!(
        panic_hook_steps,
        vec![
            TerminalCleanupStep::DisableMouseCapture,
            TerminalCleanupStep::LeaveAlternateScreen,
            TerminalCleanupStep::ShowCursor,
            TerminalCleanupStep::DisableRawMode,
        ]
    );
    assert_eq!(
        terminal_state_from(&slot),
        TerminalState {
            cursor_restore_needed: true,
            ..TerminalState::NONE
        },
        "failed ShowCursor flag must remain armed in slot for unwind retry"
    );

    // Simulates `SetupGuard::drop` / `TerminalSession::drop` running during
    // stack unwind: intersects its full state with `slot` and retries ONLY the
    // failed step, then clears `slot` to NONE.
    let mut unwind_retry_steps = Vec::new();
    rollback_terminal_setup(&slot, full_state, true, |step| {
        unwind_retry_steps.push(step);
        Ok(())
    });

    assert_eq!(unwind_retry_steps, vec![TerminalCleanupStep::ShowCursor]);
    assert_eq!(terminal_state_from(&slot), TerminalState::NONE);

    // A second unwind pass observes NONE and emits nothing.
    let mut redundant_steps = Vec::new();
    rollback_terminal_setup(&slot, full_state, true, |step| {
        redundant_steps.push(step);
        Ok(())
    });
    assert!(redundant_steps.is_empty());
}
