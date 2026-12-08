//! Mac acceptance tag carried inside a 20-byte GATT echo.

/// One echo from the numbered Mac acceptance run.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct EchoTag {
    run: [u32; 2],
    sequence: u32,
}

impl EchoTag {
    /// Parse the value of a fully transmitted GATT notification.
    #[must_use]
    pub fn read(value: &[u8]) -> Option<Self> {
        let (words, rest) = value.as_chunks::<4>();
        let [magic, low, high, sequence, complement] = words else {
            return None;
        };
        let sequence = u32::from_le_bytes(*sequence);
        if magic != b"DPEC"
            || !rest.is_empty()
            || !(1..=100_000).contains(&sequence)
            || u32::from_le_bytes(*complement) != !sequence
        {
            return None;
        }
        Some(Self {
            run: [u32::from_le_bytes(*low), u32::from_le_bytes(*high)],
            sequence,
        })
    }

    /// Advance a receipt when this notification's link-layer ACK arrives.
    /// The three words are the run ID in little-endian order and the last
    /// contiguous sequence. A discontinuity invalidates that run permanently.
    #[must_use]
    pub fn acknowledge(self, prior: [u32; 3]) -> [u32; 3] {
        let [low, high] = self.run;
        let same = prior[..2] == self.run;
        let starts = self.sequence == 1 && (!same || prior[2] == 0);
        let continues = same && prior[2].checked_add(1) == Some(self.sequence);
        [
            low,
            high,
            if starts || continues {
                self.sequence
            } else {
                u32::MAX
            },
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::EchoTag;

    fn tag(run: u32, sequence: u32) -> EchoTag {
        EchoTag {
            run: [run, 0],
            sequence,
        }
    }

    #[test]
    fn accepts_only_a_complete_numbered_echo() {
        let mut value = *b"DPEC\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\xfe\xff\xff\xff";
        assert_eq!(EchoTag::read(&value), Some(tag(0, 1)));
        assert_eq!(EchoTag::read(&value[..19]), None);
        value[16] ^= 1;
        assert_eq!(EchoTag::read(&value), None);
        value[16] ^= 1;
        value[0] = b'X';
        assert_eq!(EchoTag::read(&value), None);
    }

    #[test]
    fn counts_only_a_contiguous_run_and_accepts_a_new_run() {
        let first = tag(0, 1).acknowledge([0; 3]);
        assert_eq!(first, [0, 0, 1]);
        assert_eq!(tag(0, 2).acknowledge(first), [0, 0, 2]);
        assert_eq!(tag(1, 2).acknowledge(first), [1, 0, u32::MAX]);
        assert_eq!(tag(0, 1).acknowledge(first), [0, 0, u32::MAX]);
        let broken = tag(0, 3).acknowledge(first);
        assert_eq!(broken, [0, 0, u32::MAX]);
        assert_eq!(tag(0, 2).acknowledge(broken), broken);
        assert_eq!(tag(0, 1).acknowledge(broken), broken);
        assert_eq!(tag(9, 1).acknowledge(broken), [9, 0, 1]);
    }
}
