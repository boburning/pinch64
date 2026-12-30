// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::sync::mpsc::channel;
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(5);

fn red(value: u8) -> Option<PendingScanout> {
    Some(
        Scanout {
            width: 1,
            height: 1,
            rgba: vec![[value, 0, 0, 255]],
        }
        .into(),
    )
}

#[test]
fn one_pending_window_wake_shows_the_latest_complete_pixels() {
    let (wake, window) = channel();
    let mut pictures = Pictures::start(move |slot| wake.send(slot).is_ok()).unwrap();
    pictures.submit(red(10)).unwrap();
    pictures.submit(red(20)).unwrap();
    pictures.drain();
    let ready = window.recv_timeout(LIMIT).unwrap();
    assert!(window.try_recv().is_err());
    let Some(Picture::Pixels(frame)) = ready.take() else {
        panic!("missing scanout");
    };
    assert_eq!(frame.rgba, [[20, 0, 0, 255]]);
    ready.submitted();
    assert_eq!(pictures.take_counts(), (2, 1));
    assert_eq!(pictures.take_counts(), (0, 0));

    // Darkness can also be discovered only when the reader finishes.
    pictures
        .submit(Some(
            Scanout {
                width: 0,
                height: 0,
                rgba: vec![],
            }
            .into(),
        ))
        .unwrap();
    let ready = window.recv_timeout(LIMIT).unwrap();
    assert!(matches!(ready.take(), Some(Picture::Clear)));
    ready.submitted();
    assert_eq!(pictures.take_counts(), (0, 1));
}

#[test]
fn a_dark_field_revokes_both_a_queued_picture_and_a_read_in_flight() {
    let (wake, window) = channel();
    let (started, reading) = channel();
    let (resume, wait) = channel();
    let mut pictures = Pictures::spawn(
        move |slot| wake.send(slot).is_ok(),
        move |frame| {
            let frame = frame.finish()?;
            if frame.rgba[0][0] == 20 {
                started.send(()).unwrap();
                wait.recv_timeout(LIMIT).unwrap();
            }
            Ok(frame)
        },
    )
    .unwrap();
    pictures.submit(red(10)).unwrap();
    let ready = window.recv_timeout(LIMIT).unwrap();
    pictures.submit(red(20)).unwrap();
    reading.recv_timeout(LIMIT).unwrap();
    pictures.submit(None).unwrap();
    assert!(matches!(ready.take(), Some(Picture::Clear)));
    resume.send(()).unwrap();
    pictures.drain();
    assert!(window.try_recv().is_err());
    assert!(ready.take().is_none());
    pictures.submit(None).unwrap();
    assert!(matches!(
        window.recv_timeout(LIMIT).unwrap().take(),
        Some(Picture::Clear)
    ));
}

#[test]
fn retiring_joins_the_reader_and_invalidates_a_late_window_wake() {
    let (wake, window) = channel();
    let mut pictures = Pictures::start(move |slot| wake.send(slot).is_ok()).unwrap();
    pictures.submit(red(10)).unwrap();
    let stale = window.recv_timeout(LIMIT).unwrap();
    drop(pictures);
    assert!(matches!(
        window.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    let mut reopened = Pictures::start(|_| true).unwrap();
    reopened.submit(red(20)).unwrap();
    reopened.drain();
    assert!(stale.take().is_none());
    assert!(matches!(reopened.ready.take(), Some(Picture::Pixels(_))));
}

#[test]
fn a_replacement_gets_its_own_slot_and_only_its_own_wakes() {
    let (old, old_window) = channel();
    let mut pictures = Pictures::start(move |slot| old.send(slot).is_ok()).unwrap();
    pictures.submit(red(10)).unwrap();
    let stale = old_window.recv_timeout(LIMIT).unwrap();
    pictures.detach();
    assert!(matches!(
        old_window.try_recv(),
        Err(std::sync::mpsc::TryRecvError::Disconnected)
    ));
    let (new, new_window) = channel();
    pictures.attach(move |slot| new.send(slot).is_ok()).unwrap();
    pictures.submit(red(20)).unwrap();
    let fresh = new_window.recv_timeout(LIMIT).unwrap();
    assert!(stale.take().is_none());
    let Some(Picture::Pixels(frame)) = fresh.take() else {
        panic!("no new frame")
    };
    assert_eq!(frame.rgba, [[20, 0, 0, 255]]);
}

#[test]
fn read_failure_or_a_lost_window_stays_failed_across_drains() {
    for mut pictures in [
        Pictures::spawn(|_| true, |_| Err(RdpError::Internal)).unwrap(),
        Pictures::start(|_| false).unwrap(),
    ] {
        pictures.submit(red(10)).unwrap();
        pictures.drain();
        assert!(pictures.failed());
        assert!(pictures.ready.take().is_none());
        assert!(pictures.submit(red(20)).is_err());
        pictures.drain();
        assert!(pictures.failed());
        pictures.detach();
        assert!(pictures.attach(|_| true).is_err());
        assert!(pictures.failed());
    }
}
