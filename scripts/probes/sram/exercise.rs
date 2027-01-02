//! Replay fixed-size synthetic observations through the same diagnostic as ARM.
mod diagnostic;
use std::io::{self, Read, Write};

fn main() -> io::Result<()> {
    let mut stdin = io::stdin().lock();
    let mut stdout = io::stdout().lock();
    let mut packet = [0_u8; diagnostic::INPUT * 4];
    while stdin.read(&mut packet[..1])? != 0 {
        stdin.read_exact(&mut packet[1..])?;
        let mut input = [0_u32; diagnostic::INPUT];
        for (slot, bytes) in input.iter_mut().zip(packet.as_chunks::<4>().0) {
            *slot = u32::from_le_bytes(*bytes);
        }
        for word in diagnostic::run(&input) {
            stdout.write_all(&word.to_le_bytes())?;
        }
    }
    stdout.flush()
}
