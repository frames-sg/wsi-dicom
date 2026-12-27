//! Reads of caller-named inputs under a byte limit.

use std::io::Read;

/// Reads `reader` to its end when it yields at most `limit` bytes, and
/// `Ok(None)` when it yields more. No more than `limit + 1` bytes are read,
/// so an oversized or growing input cannot exhaust memory.
pub(crate) fn read_at_most(reader: impl Read, limit: u64) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    let within_limit = u64::try_from(bytes.len()).unwrap_or(u64::MAX) <= limit;
    Ok(within_limit.then_some(bytes))
}

#[cfg(test)]
mod tests {
    use super::read_at_most;

    #[test]
    fn input_up_to_the_limit_is_returned_and_longer_input_is_refused() {
        let input = [7u8; 4];
        assert_eq!(read_at_most(&input[..], 5).unwrap(), Some(input.to_vec()));
        assert_eq!(read_at_most(&input[..], 4).unwrap(), Some(input.to_vec()));
        assert_eq!(read_at_most(&input[..], 3).unwrap(), None);
        assert_eq!(read_at_most(&input[..0], 0).unwrap(), Some(Vec::new()));
        assert_eq!(
            read_at_most(&input[..], u64::MAX).unwrap(),
            Some(input.to_vec())
        );
    }
}
