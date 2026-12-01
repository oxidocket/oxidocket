//! Ranks for drag-and-drop ordering: fixed-width (12 characters), lowercase
//! base-36 strings. Because every rank has the same width and the digits are
//! in ASCII order, plain string comparison orders them (`COLLATE "C"` in
//! Postgres, `<` in JavaScript). Clients should treat ranks as opaque.
//!
//! [`between`] picks a rank strictly between two neighbours; when two
//! neighbours are adjacent there is no room and the caller rebalances the
//! list with [`spread`] (evenly spaced ranks) and retries. Appends advance by
//! a fixed [`STEP`], so a list can grow by about a billion appends between
//! rebalances, while repeated inserts into one gap get about 32-60 bisections.
//!
//! These functions are pure so other orderings (e.g. per-board ranks) can
//! reuse them with their own storage.

/// Characters per rank.
pub const WIDTH: usize = 12;
/// Number of distinct ranks: 36^12.
pub const SPACE: u64 = 36u64.pow(12);
/// Gap left after the last rank when appending (and before the first when prepending).
pub const STEP: u64 = 1 << 32;
const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";

pub fn encode(mut n: u64) -> String {
    debug_assert!(n < SPACE);
    let mut out = [b'0'; WIDTH];
    for slot in out.iter_mut().rev() {
        *slot = DIGITS[usize::try_from(n % 36).unwrap_or(0)];
        n /= 36;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn decode(s: &str) -> Option<u64> {
    if s.len() != WIDTH {
        return None;
    }
    s.bytes().try_fold(0u64, |acc, b| {
        let d = match b {
            b'0'..=b'9' => b - b'0',
            b'a'..=b'z' => b - b'a' + 10,
            _ => return None,
        };
        Some(acc * 36 + u64::from(d))
    })
}

pub fn is_valid(s: &str) -> bool {
    decode(s).is_some()
}

/// A rank strictly between `lo` and `hi` (`None` = open end), or `None` when
/// they are adjacent and the list needs rebalancing. Invalid ranks count as
/// "no room" too, which also triggers a rebalance.
pub fn between(lo: Option<&str>, hi: Option<&str>) -> Option<String> {
    let lo: i128 = match lo {
        Some(s) => i128::from(decode(s)?),
        None => -1,
    };
    let hi: i128 = match hi {
        Some(s) => i128::from(decode(s)?),
        None => i128::from(SPACE),
    };
    let step = i128::from(STEP);
    let n = if lo < 0 && hi == i128::from(SPACE) {
        i128::from(SPACE / 2)
    } else if hi == i128::from(SPACE) && lo + step < hi {
        lo + step
    } else if lo < 0 && hi - step > lo {
        hi - step
    } else if hi - lo >= 2 {
        lo + (hi - lo) / 2
    } else {
        return None;
    };
    u64::try_from(n).ok().map(encode)
}

/// `n` evenly spaced ranks, in order.
pub fn spread(n: usize) -> Vec<String> {
    let count = u64::try_from(n).unwrap_or(u64::MAX - 1);
    let step = SPACE / (count + 1);
    (1..=count).map(|i| encode(i * step)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_round_trips_and_sorts_as_strings() {
        for n in [0, 1, 35, 36, STEP, SPACE / 2, SPACE - 1] {
            let s = encode(n);
            assert_eq!(s.len(), WIDTH);
            assert_eq!(decode(&s), Some(n));
        }
        assert!(encode(9) < encode(10));
        assert!(encode(35) < encode(36));
        assert_eq!(decode("short"), None);
        assert_eq!(decode("ZZZZZZZZZZZZ"), None);
    }

    #[test]
    fn between_orders_and_reports_no_room() {
        let first = between(None, None).unwrap();
        let next = between(Some(&first), None).unwrap();
        let prev = between(None, Some(&first)).unwrap();
        assert!(prev < first && first < next);
        let mid = between(Some(&first), Some(&next)).unwrap();
        assert!(first < mid && mid < next);
        assert_eq!(between(Some(&encode(5)), Some(&encode(6))), None);
        assert_eq!(between(Some(&encode(SPACE - 1)), None), None);
        assert_eq!(between(None, Some(&encode(0))), None);
        assert_eq!(between(Some("bad"), None), None);
    }

    #[test]
    fn repeated_bisection_eventually_needs_a_rebalance() {
        let (lo, mut hi) = (encode(0), encode(STEP));
        let mut moves = 0;
        while let Some(r) = between(Some(&lo), Some(&hi)) {
            hi = r;
            moves += 1;
        }
        assert_eq!(moves, 32);
    }

    #[test]
    fn spread_is_ordered_and_leaves_gaps() {
        let ranks = spread(1000);
        assert!(ranks.windows(2).all(|w| w[0] < w[1]));
        assert!(between(None, Some(&ranks[0])).is_some());
        assert!(between(Some(&ranks[999]), None).is_some());
        assert_eq!(spread(0), Vec::<String>::new());
    }
}
