use std::{fmt, iter, ops::RangeInclusive};

/// A set of UIDs that is never empty, because IMAP has no way to write an empty one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UidSet(Vec<RangeInclusive<u32>>);

impl UidSet {
    /// Returns `None` if the range is empty. 0 is not a UID and is left out.
    pub fn range(uids: RangeInclusive<u32>) -> Option<Self> {
        let uids = (*uids.start()).max(1)..=*uids.end();
        (!uids.is_empty()).then(|| Self(vec![uids]))
    }

    /// `uid` and everything after it.
    ///
    /// Unlike `uid:*` in IMAP, this does not include the last message of the folder if its UID is
    /// smaller than `uid`.
    pub fn starting_at(uid: u32) -> Self {
        Self(iter::once(uid.max(1)..=u32::MAX).collect())
    }

    /// Returns `None` if there are no UIDs.
    pub fn from_uids(uids: impl IntoIterator<Item = u32>) -> Option<Self> {
        let mut uids: Vec<_> = uids.into_iter().filter(|&uid| uid != 0).collect();
        uids.sort_unstable();
        let mut ranges: Vec<RangeInclusive<u32>> = Vec::new();
        for uid in uids {
            match ranges.last_mut() {
                Some(last) if uid - last.end() <= 1 => *last = *last.start()..=uid,
                _ => ranges.push(uid..=uid),
            }
        }
        (!ranges.is_empty()).then_some(Self(ranges))
    }

    pub fn contains(&self, uid: u32) -> bool {
        // The ranges are in ascending order and do not overlap.
        let index = self.0.partition_point(|range| *range.end() < uid);
        self.0.get(index).is_some_and(|range| range.contains(&uid))
    }
}

/// The notation of IMAP.
impl fmt::Display for UidSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, range) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(",")?;
            }
            if range.start() == range.end() {
                write!(f, "{}", range.start())?;
            } else {
                write!(f, "{}:{}", range.start(), range.end())?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uids_are_combined_into_ranges() {
        let set = UidSet::from_uids([9, 3, 1, 2, 3, 0, 7, 8, 12]).unwrap();
        assert_eq!(set.to_string(), "1:3,7:9,12");
        let contained: Vec<_> = (0..15).filter(|&uid| set.contains(uid)).collect();
        assert_eq!(contained, [1, 2, 3, 7, 8, 9, 12]);
        let last = UidSet::from_uids([u32::MAX, u32::MAX - 1]).unwrap();
        assert_eq!(last.to_string(), "4294967294:4294967295");
    }

    #[test]
    fn empty_sets_do_not_exist() {
        assert_eq!(UidSet::from_uids([]), None);
        assert_eq!(UidSet::from_uids([0]), None);
        #[allow(clippy::reversed_empty_ranges)]
        let reversed = UidSet::range(5..=4);
        assert_eq!(reversed, None);
        assert_eq!(UidSet::range(0..=0), None);
        assert_eq!(UidSet::range(0..=4).unwrap().to_string(), "1:4");
    }

    #[test]
    fn open_ranges_do_not_use_the_star() {
        assert_eq!(UidSet::starting_at(8).to_string(), "8:4294967295");
        assert!(!UidSet::starting_at(8).contains(7));
    }
}
