//! Standalone host-only probe. The C library is synthetic, never a vendor binary.
use std::ffi::c_void;

#[repr(C)]
#[derive(Default)]
struct Sample {
    version: u8,
    tick: u32,
}

type Callback = unsafe extern "C" fn(*mut c_void, u32) -> i32;

// SAFETY: the host probe owns the aligned counter until sample_read returns.
// The synchronous callback cannot retain the pointer or call Rust recursively.
unsafe extern "C" fn notify(context: *mut c_void, tick: u32) -> i32 {
    if context.is_null() {
        return -1;
    }
    // SAFETY: the caller grants exclusive access to one initialized u32.
    let count = unsafe { &mut *context.cast::<u32>() };
    *count = count.saturating_add(1);
    tick as i32
}

#[cfg(not(miri))]
mod native {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    // SAFETY: the fixture exports these exact C signatures. Validate the
    // version and C layout before passing any Sample pointers.
    unsafe extern "C" {
        fn sample_reads() -> u32;
        fn sdk_version() -> u32;
        fn sample_size() -> usize;
        fn sample_align() -> usize;
        fn tick_offset() -> usize;
        fn sample_read(out: *mut Sample, context: *mut c_void, cb: Callback) -> i32;
    }

    pub(super) fn run(sample: &mut Sample, count: &mut u32) -> i32 {
        assert_eq!(cfg!(debug_assertions), env!("PROBE_PROFILE") == "debug");
        let context = std::ptr::from_mut(count).cast::<c_void>();
        // SAFETY: the host harness owns the linked fixture and calls this once
        // with a live, exclusive counter. All accesses finish before return.
        unsafe {
            if sdk_version().to_string() != env!("EXPECTED_ABI") {
                assert_eq!(sample_reads(), 0);
                eprintln!("stale object before read");
                std::process::exit(42);
            }
            assert_eq!(sample_size(), size_of::<Sample>(), "wrong size");
            assert_eq!(sample_align(), align_of::<Sample>(), "wrong alignment");
            assert_eq!(tick_offset(), offset_of!(Sample, tick), "wrong offset");
            let result = sample_read(sample, context, notify);
            assert_eq!(sample_reads(), 1);
            result
        }
    }
}

mod resources;

fn verify_lease() {
    use resources::{Completion, Error, Map};

    let map = Map::new(1, 3);
    assert_eq!(map.claim(0, 1).unwrap_err(), Error::Denied);
    let lease = map.claim(1, 2).unwrap();
    assert!(lease.readable(1) && lease.writable(2) && !lease.writable(1));
    let held = lease.release(Completion::Uncertain).unwrap_err();
    assert_eq!(map.held(), 3);
    assert!(!held.readable(1) && !held.writable(2));
    assert_eq!(map.claim(0, 2).unwrap_err(), Error::Busy);
    held.release(Completion::Idle).unwrap();
    map.claim(0, 2).unwrap().release(Completion::Idle).unwrap();
    assert_eq!(map.held(), 0);
}

fn main() {
    verify_lease();
    let mut sample = Sample::default();
    let mut count = 0_u32;
    #[cfg(miri)]
    let context = (&raw mut count).cast::<c_void>();
    #[cfg(not(miri))]
    let result = native::run(&mut sample, &mut count);
    #[cfg(miri)]
    let result = {
        // No foreign code under Miri. Exercise the same pointer and callback.
        sample.version = 1;
        sample.tick = 100;
        let cb: Callback = notify;
        // SAFETY: the null branch returns before dereference. The second
        // call borrows the live local counter without other access.
        unsafe {
            let rejected = cb(std::ptr::null_mut(), sample.tick);
            assert_eq!(rejected, -1);
            cb(context, sample.tick)
        }
    };
    assert_eq!(result, i32::from(sample.version) * 100);
    assert_eq!(sample.tick, result as u32);
    assert_eq!(count, 1);
    println!("{} {} {count}", sample.version, sample.tick);
}
