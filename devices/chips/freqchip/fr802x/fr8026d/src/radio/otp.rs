//! P25Q80 security region access. The board adapter owns QSPI in SRAM.
use super::{Error, TRIM_BYTES};

pub(super) trait Reader {
    fn id(&mut self) -> Result<[u8; 3], Error>;
    fn read_eight(&mut self, address: u32) -> Result<[u8; 8], Error>;
}

pub(super) fn read(
    nor: &mut impl Reader,
    clock: (u32, u32),
    bytes: &mut [u8; TRIM_BYTES],
) -> Result<(), Error> {
    super::validate_clock(clock.0, clock.1)?;
    if nor.id()? != [0x85, 0x60, 0x14] {
        return Err(Error::FlashIdentity);
    }
    for (chunk, address) in bytes
        .as_chunks_mut::<8>()
        .0
        .iter_mut()
        .zip((0x1000..).step_by(8))
    {
        chunk.copy_from_slice(&nor.read_eight(address)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Nor {
        id: [u8; 3],
        transactions: u32,
        fault_at: Option<u32>,
    }
    impl Reader for Nor {
        fn id(&mut self) -> Result<[u8; 3], Error> {
            Ok(self.id)
        }
        fn read_eight(&mut self, address: u32) -> Result<[u8; 8], Error> {
            assert_eq!(address, 0x1000 + self.transactions * 8);
            self.transactions += 1;
            if Some(address) == self.fault_at {
                return Err(Error::FlashAccess);
            }
            Ok(core::array::from_fn(|n| {
                (address as u8).wrapping_add(n as u8)
            }))
        }
    }

    #[test]
    fn only_known_nor_may_issue_security_reads_and_partial_reads_are_discarded() {
        let mut nor = Nor {
            id: [0x85, 0x60, 0x15],
            transactions: 0,
            fault_at: None,
        };
        let mut bytes = [0; TRIM_BYTES];
        assert_eq!(
            read(&mut nor, (0, 0), &mut bytes),
            Err(Error::FlashIdentity)
        );
        assert_eq!(nor.transactions, 0);
        nor.id = [0x85, 0x60, 0x14];
        assert_eq!(read(&mut nor, (1, 0), &mut bytes), Err(Error::Clock));
        assert_eq!(nor.transactions, 0);
        nor.fault_at = Some(0x1010);
        assert_eq!(read(&mut nor, (0, 0), &mut bytes), Err(Error::FlashAccess));
        assert_eq!(nor.transactions, 3);
        nor.fault_at = None;
        nor.transactions = 0;
        assert_eq!(read(&mut nor, (0, 0), &mut bytes), Ok(()));
        assert_eq!(bytes, core::array::from_fn(|n| n as u8));
        assert_eq!(nor.transactions, 20);
    }
}
