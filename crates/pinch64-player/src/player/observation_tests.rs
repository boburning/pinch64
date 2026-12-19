// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;

#[test]
fn a_slow_observer_gets_only_the_latest_owned_frame_and_sees_retirement_once() {
    let mut player = Player::new(|| {}).unwrap();
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.phase = Phase::Paused;
        for field in 1..=3 {
            out.fields = field;
            out.frame = Some(Frame {
                width: 1,
                height: 1,
                pixels: vec![[field as u8, 10, 20, 255]],
            });
            out.frame_changed = true;
        }
    }
    let first = player.observe(false);
    let FrameUpdate::Replace(frame) = first.frame else {
        panic!("latest image missing")
    };
    assert_eq!(first.revision.field, 3);
    assert!(matches!(
        player.observe(false).frame,
        FrameUpdate::Unchanged
    ));
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.timeline += 1;
        out.frame_changed = true;
    }
    let next = player.observe(false);
    assert_ne!(first.revision.timeline, next.revision.timeline);
    assert!(matches!(next.frame, FrameUpdate::Clear));
    assert!(matches!(
        player.observe(false).frame,
        FrameUpdate::Unchanged
    ));
    assert_eq!(frame.pixels, [[3, 10, 20, 255]]);
}

#[test]
fn rejected_requests_do_not_replace_a_completed_result_or_consume_a_revision() {
    let _devices = crate::player::DESKTOP_IO_TEST.lock().unwrap();
    let (send, wakes) = mpsc::channel();
    let mut player = Player::new(move || {
        let _ = send.send(());
    })
    .unwrap();
    assert!(!player.request(Action::Pause));
    assert!(player.request(Action::RecoverCard {
        profile: PathBuf::new(),
        source: PathBuf::new(),
    }));
    // No video field or timer is needed to observe a failed operation.
    wakes.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(!player.request(Action::ConfirmRecovery { request: 1 }));
    let after = player.observe(false);
    assert_eq!(after.revision.request, 1);
    assert_eq!(after.pending, Pending::None);
    assert_eq!(after.recovery, Recovery::Invalid);
    assert_eq!(player.observe(false).recovery, Recovery::Invalid);
    assert!(wakes.try_recv().is_err());
}

#[test]
fn archive_labels_survive_cancel_and_invalid_rows_never_start_work() {
    let mut player = Player::new(|| {}).unwrap();
    {
        let mut out = player.exchange.output.lock().unwrap();
        out.pending = Pending::Choosing;
        out.archive_labels = Arc::from([String::from("one"), String::from("two")]);
    }
    let choosing = player.observe(false);
    assert!(!player.request(Action::Select {
        request: 0,
        index: 2
    }));
    assert!(!player.request(Action::Select {
        request: 0,
        index: usize::MAX
    }));
    assert!(!player.request(Action::Select {
        request: 1,
        index: 0
    }));
    let same = player.observe(false);
    assert_eq!(choosing.revision, same.revision);
    assert!(Arc::ptr_eq(&choosing.archive_labels, &same.archive_labels));
    assert!(player.cancel_open());
    drop(player);
    assert_eq!(&*choosing.archive_labels, ["one", "two"]);
}

#[test]
fn failed_end_survives_a_missed_wakeup_and_fails_the_join() {
    for observe in [true, false] {
        let (notify, pending) = mpsc::channel();
        let mut player = Player::spawn(move |exchange, requests| {
            assert!(matches!(requests.recv(), Ok(Action::Return { .. })));
            let mut output = exchange.output.lock().unwrap();
            assert_eq!(output.pending, Pending::Returning);
            // A partial publication must not be interpreted as a successful End.
            output.phase = Phase::Home;
            notify.send(()).unwrap();
            panic!("session failed while ending");
        })
        .unwrap();
        player.exchange.output.lock().unwrap().phase = Phase::Paused;
        assert!(player.request(Action::Return {
            discard_programming: false
        }));
        pending.recv_timeout(Duration::from_secs(5)).unwrap();
        if observe {
            let failed = player.observe(false);
            assert_eq!(failed.problem, Problem::Worker);
            assert_eq!(failed.pending, Pending::None);
            assert!(matches!(failed.frame, FrameUpdate::Clear));
            assert_eq!(player.observe(false).problem, Problem::Worker);
            assert!(!player.request(Action::Pause));
        }
        assert!(player.finish().is_err());
    }
}

#[test]
fn failed_progress_flush_is_returned_even_without_a_window() {
    let player = Player::spawn(|_, requests| {
        assert!(requests.recv().is_err());
        Err(std::io::Error::other("flush failed"))
    })
    .unwrap();
    assert_eq!(player.finish().unwrap_err().to_string(), "flush failed");
}
