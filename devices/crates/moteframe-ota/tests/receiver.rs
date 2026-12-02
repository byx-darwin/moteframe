//! Two simulated board policies exercise the shared receiver without a radio or allocator.
#![allow(
    clippy::unwrap_used,
    reason = "fixture bounds and acknowledgements must hold"
)]
use core::task::Poll;
use moteframe_ota::{Error, Geometry, Install, Medium, Receiver};

#[derive(Debug)]
struct Flash<const E: u32>([u8; 32], usize);
impl<const E: u32> Medium for &mut Flash<E> {
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Error> {
        bytes.copy_from_slice(&self.0[offset as usize..][..bytes.len()]);
        Ok(())
    }
    fn erase(&mut self, offset: u32) -> Result<(), Error> {
        assert!(offset.is_multiple_of(E));
        self.0[offset as usize..][..E as usize].fill(0xff);
        Ok(())
    }
    fn program(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Error> {
        self.1 += 1;
        for (dst, &src) in self.0[offset as usize..].iter_mut().zip(bytes) {
            assert_eq!(*dst & src, src, "illegal NOR zero-to-one write");
            *dst &= src;
        }
        Ok(())
    }
}

struct Policy<const ERASE: u32, const RESUME: u32>;
impl<const E: u32, const R: u32> Geometry for Policy<E, R> {
    const ERASE_BYTES: u32 = E;
    const CHECKPOINT_BYTES: u32 = R;
    const ERASE_US: u32 = 70;
    const PROGRAM_US: u32 = 9;
}
impl<M: Medium, const E: u32, const R: u32, const P: usize> Install<M, P> for Policy<E, R> {
    type Geometry = Self;
    fn poll_begin(
        &mut self,
        _: &mut M,
        _: &[u8; 40],
        _: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<u32, Error>> {
        Poll::Ready(Ok(0))
    }
    fn poll_finish(
        &mut self,
        _: &mut M,
        _: &[u8; 40],
        active: Option<(u32, &mut [u8; P])>,
        _: &mut impl FnMut(u32) -> bool,
    ) -> Poll<Result<(), Error>> {
        Poll::Ready(if active.is_some() {
            Ok(())
        } else {
            Err(Error::Invalid)
        })
    }
}

#[test]
fn checkpoint_and_erase_boundaries_are_both_required() {
    let mut pin = [0; 40];
    pin[0] = 18;
    let mut flash = Flash::<8>([0; 32], 0);
    let mut rx = Receiver::<_, _, 2>::with_policy(&mut flash, Policy::<8, 4>, pin);
    rx.receive(&[1, 18, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    let frame = [2, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us < 106),
        Poll::Pending
    );
    rx.receive(&frame).unwrap();
    rx.suspend();
    let mut resume = [4, 18, 0, 0, 0, 0, 0, 0, 0, 4, 0, 0, 0];
    assert_eq!(rx.receive(&resume), Err(Error::Invalid)); // Wire boundary, middle of erase unit.
    resume[9] = 8;
    rx.receive(&resume).unwrap();
    rx.receive(&[2, 8, 0, 0, 0, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18])
        .unwrap();
    rx.receive(&[3]).unwrap();
    assert_eq!(
        flash.0[..18],
        [
            1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18
        ]
    );
}

#[test]
fn a_one_byte_buffer_uses_board_timing_and_abort_discards_progress() {
    let mut pin = [0; 40];
    pin[0] = 18;
    let mut flash = Flash::<1>([0; 32], 0);
    let mut rx = Receiver::<_, _, 1>::with_policy(&mut flash, Policy::<1, 8>, pin);
    rx.receive(&[1, 18, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(
        rx.poll_receive_with_budget(&[2, 0, 0, 0, 0, 42], |us| us == 79),
        Poll::Ready(Ok(()))
    );
    rx.abort();
    assert_eq!(rx.receive(&[2, 1, 0, 0, 0, 43]), Err(Error::Invalid));
    assert_eq!(flash.0[..2], [42, 0]);
}

#[test]
fn incomplete_finish_is_rejected_before_a_permissive_installer_can_accept() {
    let mut pin = [0; 40];
    pin[0] = 18;
    let mut flash = Flash::<1>([0; 32], 0);
    let mut rx = Receiver::<_, _, 1>::with_policy(&mut flash, Policy::<1, 8>, pin);
    rx.receive(&[1, 18, 0, 0, 0, 0, 0, 0, 0]).unwrap();
    assert_eq!(rx.receive(&[3]), Err(Error::Invalid));
    assert_eq!(rx.receive(&[2, 0, 0, 0, 0, 42]), Err(Error::Invalid));
}

#[test]
fn tiny_target_accepts_a_multi_page_write_once_in_single_page_windows() {
    let mut pin = [0; 40];
    pin[0] = 18;
    let mut flash = Flash::<1>([0; 32], 0);
    let mut rx = Receiver::<_, _, 1>::with_policy(&mut flash, Policy::<1, 1>, pin);
    let begin = [1, 18, 0, 0, 0, 0, 0, 0, 0];
    let frame = [2, 0, 0, 0, 0, 11, 22, 33];
    rx.receive(&begin).unwrap();
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us <= 79),
        Poll::Pending
    );
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |_| false),
        Poll::Pending
    );
    // A changed suffix cannot replace an in-flight write.
    assert_eq!(
        rx.receive(&[2, 0, 0, 0, 0, 11, 22, 44]),
        Err(Error::Invalid)
    );
    rx.receive(&begin).unwrap();
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us <= 79),
        Poll::Pending
    );
    rx.suspend();
    // Only the complete frame can advance the reconnect checkpoint.
    assert_eq!(
        rx.receive(&[4, 18, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0]),
        Err(Error::Invalid)
    );
    rx.receive(&[4, 18, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0])
        .unwrap();
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us <= 79),
        Poll::Pending
    );
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us <= 79),
        Poll::Pending
    );
    assert_eq!(
        rx.poll_receive_with_budget(&frame, |us| us <= 79),
        Poll::Ready(Ok(()))
    );
    assert_eq!(flash.0[..4], [11, 22, 33, 0]);
    assert_eq!(
        flash.1, 5,
        "one page in each interrupted frame, three in the final frame"
    );
}

#[cfg(feature = "sha256")]
#[test]
fn two_byte_reads_verify_known_crc_and_digest_and_expose_the_padding() {
    use moteframe_ota::{ImageScan, manifest};
    let pin = manifest(b"abc").unwrap();
    assert_eq!(&pin[..8], &[3, 0, 0, 0, 0xc2, 0x41, 0x24, 0x35]);
    let digest = [
        0xba, 0x78, 0x16, 0xbf, 0x8f, 0x01, 0xcf, 0xea, 0x41, 0x41, 0x40, 0xde, 0x5d, 0xae, 0x22,
        0x23, 0xb0, 0x03, 0x61, 0xa3, 0x96, 0x17, 0x7a, 0x9c, 0xb4, 0x10, 0xff, 0x61, 0xf2, 0x00,
        0x15, 0xad,
    ];
    assert_eq!(pin[8..], digest);
    let mut flash = Flash::<2>([0xff; 32], 0);
    flash.0[..3].copy_from_slice(b"abc");
    let mut scan = ImageScan::new();
    let mut page = [0; 2];
    assert_eq!(scan.read_page(&mut &mut flash, 0, 3, &mut page), Ok(2));
    assert_eq!(scan.read_page(&mut &mut flash, 0, 3, &mut page), Ok(1));
    assert_eq!(page, [b'c', 0xff]);
    assert_eq!(scan.offset(), 4);
    assert_eq!(scan.verify(&digest), Ok(0x3524_41c2));
}
