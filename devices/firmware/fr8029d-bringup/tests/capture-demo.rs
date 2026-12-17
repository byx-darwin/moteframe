//! Check the timed acquisition and its BLE-facing frame contract.
#[path = "../src/capture_buffer.rs"]
mod capture_buffer;
#[path = "../src/capture_demo.rs"]
mod capture_demo;

use capture_demo::DemoCapture;

fn command(capture: &DemoCapture, op: u8) -> [u8; 20] {
    let mut out = [0xff; 20];
    assert!(capture.request(&[0xae, op], &mut out));
    assert_eq!(out[..2], [0xae, op]);
    out
}

fn count(frame: &[u8; 20], offset: usize) -> u32 {
    u32::from_le_bytes(core::array::from_fn(|i| frame[offset + i]))
}

fn acknowledge(capture: &DemoCapture, first: u32, count: u8) -> [u8; 20] {
    let [a, b, c, d] = first.to_le_bytes();
    let mut out = [0xff; 20];
    assert!(capture.request(&[0xae, 6, a, b, c, d, count], &mut out));
    assert_eq!(out[..2], [0xae, 6]);
    out
}

#[test]
fn samples_only_at_the_timer_deadline_and_independently_of_reads() {
    let capture = DemoCapture::new();
    assert_eq!(capture.delay_us(123), None);
    assert_eq!(command(&capture, 1)[2], 1);
    assert_eq!(capture.delay_us(123), Some(0));
    capture.poll(123);
    assert_eq!(capture.delay_us(123), Some(10_000));
    capture.poll(10_122);
    assert_eq!(capture.delay_us(10_122), Some(1));
    assert_eq!(command(&capture, 2)[3], 0);

    capture.poll(10_123);
    capture.poll(10_123);
    let batch = command(&capture, 2);
    assert_eq!(batch[3], 1);
    assert_eq!(count(&batch, 4), 0);
    assert_eq!(&batch[10..12], &0u16.to_le_bytes());
    assert_eq!(command(&capture, 2), batch);
    assert_eq!(acknowledge(&capture, 0, 1)[2], 1);
    assert_eq!(command(&capture, 2)[3], 0);
    assert_eq!(count(&command(&capture, 5), 8), 1);
}

#[test]
fn retains_latest_samples_while_the_client_is_absent_and_drains_after_stop() {
    let capture = DemoCapture::new();
    command(&capture, 1);
    capture.poll(0);
    for index in 1..=40 {
        capture.poll(index * 10_000);
    }

    // The reconnected client can repeat start without resetting an active capture.
    let status = command(&capture, 1);
    assert_eq!(status[3], 32);
    assert_eq!(count(&status, 4), 40);
    assert_eq!(count(&status, 8), 40);
    assert_eq!(count(&status, 12), 8);
    assert_eq!(count(&status, 16), 0);
    assert_eq!(command(&capture, 3)[2], 0);
    capture.poll(700_000);
    assert_eq!(capture.delay_us(700_000), None);

    let mut sequence = 8u16;
    while sequence < 40 {
        let packet = command(&capture, 2);
        assert_eq!(count(&packet, 4), u32::from(sequence));
        assert_eq!(u16::from(packet[3]), (40 - sequence).min(5));
        assert_eq!(acknowledge(&capture, u32::from(sequence), packet[3])[2], 0);
        let (samples, _) = packet[10..].as_chunks::<2>();
        for &sample in samples.iter().take(usize::from(packet[3])) {
            assert_eq!(u16::from_le_bytes(sample), sequence);
            sequence += 1;
        }
    }
    assert_eq!(command(&capture, 2)[3], 0);
    assert_eq!(count(&command(&capture, 5), 8), 40);

    let restarted = command(&capture, 1);
    assert_eq!(restarted[2], 1);
    assert_eq!(count(&restarted, 8), 0);
    assert_eq!(count(&restarted, 12), 0);
    capture.poll(700_000);
    capture.poll(710_000);
    assert_eq!(count(&command(&capture, 2), 4), 0);
}

#[test]
fn overdue_ticks_are_counted_without_a_catch_up_burst_or_shifting_deadlines() {
    let capture = DemoCapture::new();
    command(&capture, 1);
    capture.poll(100);
    capture.poll(80_101);
    let status = command(&capture, 5);
    assert_eq!(status[3], 1);
    assert_eq!(count(&status, 8), 1);
    assert_eq!(count(&status, 16), 7);
    assert_eq!(capture.delay_us(80_101), Some(9_999));

    capture.poll(90_100);
    let batch = command(&capture, 2);
    assert_eq!(batch[3], 2);
    assert_eq!(&batch[10..14], &[0, 0, 1, 0]);
    assert_eq!(count(&command(&capture, 5), 16), 7);
}

#[test]
fn ignores_other_protocols_and_invalid_demo_commands() {
    let capture = DemoCapture::new();
    let mut out = [0xf4; 20];
    for request in [&[][..], &[0xae], &[0xae, 1, 0], &[0xae, 4], &[0xad, 1]] {
        assert!(!capture.request(request, &mut out));
        assert_eq!(out, [0xf4; 20]);
    }
    assert_eq!(capture.delay_us(0), None);
}

#[test]
fn repeated_reads_and_acknowledgements_survive_missing_notifications() {
    let capture = DemoCapture::new();
    command(&capture, 1);
    capture.poll(0);
    for index in 1..=7 {
        capture.poll(index * 10_000);
    }
    assert_eq!(acknowledge(&capture, 0, 5)[2], 3);
    let batch = command(&capture, 2);
    assert_eq!(batch[3], 5);
    assert_eq!(command(&capture, 2), batch);
    assert_eq!(acknowledge(&capture, 0, 0)[2], 3);
    assert_eq!(acknowledge(&capture, 1, 5)[2], 3);
    assert_eq!(acknowledge(&capture, 0, 4)[2], 3);
    assert_eq!(command(&capture, 5)[3], 7);

    let status = acknowledge(&capture, 0, 5);
    assert_eq!(status[2], 1);
    assert_eq!(status[3], 2);
    assert_eq!(acknowledge(&capture, 0, 5), status);
    let remaining = command(&capture, 2);
    assert_eq!(count(&remaining, 4), 5);
    assert_eq!(remaining[3], 2);
    assert_eq!(acknowledge(&capture, 0, 5), status);
    assert_eq!(acknowledge(&capture, 5, 2)[3], 0);
    assert_eq!(acknowledge(&capture, 0, 5)[2], 3);

    command(&capture, 3);
    command(&capture, 1);
    assert_eq!(acknowledge(&capture, 5, 2)[2], 3);
}

#[test]
fn acknowledgements_consume_only_the_still_retained_part_of_the_offer() {
    let capture = DemoCapture::new();
    command(&capture, 1);
    capture.poll(0);
    for index in 1..=29 {
        capture.poll(index * 10_000);
    }
    assert_eq!(count(&command(&capture, 2), 4), 0);
    for index in 30..=34 {
        capture.poll(index * 10_000);
    }
    let status = acknowledge(&capture, 0, 5);
    assert_eq!(status[2], 1);
    assert_eq!(status[3], 29);
    assert_eq!(count(&status, 12), 2);
    assert_eq!(count(&command(&capture, 2), 4), 5);

    for index in 35..=80 {
        capture.poll(index * 10_000);
    }
    let overwritten = command(&capture, 5);
    let status = acknowledge(&capture, 5, 5);
    assert_eq!(status[2], 1);
    assert_eq!(status[3], 32);
    assert_eq!(status[3..], overwritten[3..]);
    assert_eq!(count(&command(&capture, 2), 4), 48);
}

#[test]
fn clock_exhaustion_stops_sampling_without_discarding_the_last_batch() {
    let capture = DemoCapture::new();
    command(&capture, 1);
    capture.poll(u64::MAX - 10_000);
    assert_eq!(capture.delay_us(u64::MAX - 1), Some(1));
    capture.poll(u64::MAX);
    assert_eq!(capture.delay_us(0), None);
    capture.poll(0);
    let frame = command(&capture, 2);
    assert_eq!(&frame[2..4], &[0, 1]);
    assert_eq!(acknowledge(&capture, 0, 1)[3], 0);
    command(&capture, 1);
    capture.poll(0);
    capture.poll(10_000);
    assert_eq!(command(&capture, 2)[3], 1);
}

// Model the retained interval [head, produced) instead of mirroring the ring
// indices or the firmware's outstanding-offer counter.
#[derive(Default)]
struct CaptureModel {
    capture: DemoCapture,
    head: u32,
    produced: u32,
    dropped: u32,
    offer: Option<(u32, u8)>,
    last_ack: Option<(u32, u8)>,
}

impl CaptureModel {
    fn step(&mut self, event: u32) {
        match event % 8 {
            0..=2 => {
                // A slow reader can miss more than a full ring between requests.
                for _ in 0..=((event >> 8) % 40) {
                    self.produced += 1;
                    self.capture.poll(u64::from(self.produced) * 10_000);
                    if self.produced - self.head > 32 {
                        self.head += 1;
                        self.dropped += 1;
                    }
                }
            }
            3 | 4 => {
                let frame = command(&self.capture, 2);
                let n = u8::try_from((self.produced - self.head).min(5))
                    .unwrap_or_else(|_| unreachable!());
                assert_eq!((count(&frame, 4), frame[3]), (self.head, n));
                for (i, bytes) in (self.head..)
                    .zip(frame[10..].as_chunks::<2>().0)
                    .take(usize::from(n))
                {
                    assert_eq!(bytes, &i.to_le_bytes()[..2]);
                }
                self.offer = (n > 0).then_some((self.head, n));
            }
            5 => {
                if let Some((start, n)) = self.offer.take() {
                    assert_eq!(acknowledge(&self.capture, start, n)[2], 1);
                    self.head = self.head.max(start + u32::from(n));
                    self.last_ack = Some((start, n));
                }
            }
            6 => {
                if let Some((start, n)) = self.last_ack {
                    assert_eq!(acknowledge(&self.capture, start, n)[2], 1);
                } else {
                    assert_eq!(acknowledge(&self.capture, 0, 0)[2], 3);
                }
            }
            _ => {
                // A reconnect can repeat Start, then send a mismatched ACK.
                command(&self.capture, 1);
                assert_eq!(acknowledge(&self.capture, self.produced, 1)[2], 3);
            }
        }
        let status = command(&self.capture, 5);
        assert_eq!(status[2], 1);
        assert_eq!(u32::from(status[3]), self.produced - self.head);
        assert_eq!(count(&status, 4), self.produced);
        assert_eq!(count(&status, 8), self.produced);
        assert_eq!(count(&status, 12), self.dropped);
        assert_eq!(count(&status, 16), 0);
    }
}

#[test]
fn seeded_capture_replay() {
    use std::{sync::mpsc, thread, time::Duration};

    for seed in [1_u32, 0x8029_d00d, 0xdead_beef, u32::MAX] {
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            let mut model = CaptureModel::default();
            command(&model.capture, 1);
            model.capture.poll(0);
            let mut x = seed;
            for _ in 0..512 {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                model.step(x);
                if tx.send(()).is_err() {
                    return;
                }
            }
        });
        // Only complete steps send a receipt. A panic or a stall reports the
        // first failing prefix, even when the producer ran ahead of this loop.
        for prefix in 1..=512 {
            if let Err(error) = rx.recv_timeout(Duration::from_secs(5)) {
                panic!("capture seed={seed:#010x} prefix={prefix} error={error:?}");
            }
        }
        assert!(worker.join().is_ok());
    }
}
