use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::time::{SystemTime, UNIX_EPOCH};

/// A new id for a history entry: a UUIDv7 as 32 lowercase
/// hex digits. It starts with the time, so ids sort by when they were made.
pub fn new() -> String {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    from_parts(millis, random(), random())
}

fn from_parts(millis: u64, a: u64, b: u64) -> String {
    let mut bytes = [0u8; 16];
    bytes[..6].copy_from_slice(&millis.to_be_bytes()[2..]);
    bytes[6..8].copy_from_slice(&a.to_be_bytes()[..2]);
    bytes[8..].copy_from_slice(&b.to_be_bytes());
    bytes[6] = 0x70 | (bytes[6] & 0x0f); // version 7
    bytes[8] = 0x80 | (bytes[8] & 0x3f); // RFC 9562 variant
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// std seeds every `RandomState` from the operating system's random source,
/// which is all the randomness an id needs, without a crate for it.
fn random() -> u64 {
    RandomState::new().build_hasher().finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn is_a_uuid_v7_in_plain_hex() {
        let id = from_parts(0x0123_4567_89ab, u64::MAX, u64::MAX);
        assert_eq!(id, "0123456789ab7fffbfffffffffffffff");
        let id = from_parts(0x0123_4567_89ab, 0, 0);
        assert_eq!(id, "0123456789ab70008000000000000000");
    }

    #[test]
    fn ids_differ_and_sort_by_time() {
        let ids: Vec<String> = (0..1000).map(|_| new()).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), 1000);
        assert!(ids.iter().all(|id| id.len() == 32));
        assert!(from_parts(1, u64::MAX, 0) < from_parts(2, 0, 0));
    }
}
