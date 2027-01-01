//! Bytes for the private state of a WM that outlives a crashed engine process.
//! Hosts keep them without reading them. A WM checks every value again,
//! because the bytes may be damaged or come from another version.

/// The most a host keeps for one WM.
pub const LIMIT: usize = 16 * 1024;

/// Append a number in at most ten bytes. Small numbers take one.
#[inline]
pub fn put(out: &mut Vec<u8>, mut n: u64) {
    while n > 127 {
        out.push(n as u8 | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

/// Append a signed number, short for values near zero of either sign.
#[inline]
pub fn put_signed(out: &mut Vec<u8>, n: i64) {
    put(out, ((n << 1) ^ (n >> 63)) as u64);
}

pub fn put_bytes(out: &mut Vec<u8>, bytes: &[u8]) {
    put(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

/// Every method returns `None` on damaged input and never panics.
pub struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Self(bytes)
    }
    pub fn number(&mut self) -> Option<u64> {
        let mut n = 0;
        for shift in (0..64).step_by(7) {
            let (&byte, rest) = self.0.split_first()?;
            self.0 = rest;
            let part = u64::from(byte & 127);
            if part << shift >> shift != part {
                return None;
            }
            n |= part << shift;
            if byte < 128 {
                return Some(n);
            }
        }
        None
    }
    pub fn signed(&mut self) -> Option<i64> {
        let n = self.number()?;
        Some((n >> 1) as i64 ^ -((n & 1) as i64))
    }
    pub fn flag(&mut self) -> Option<bool> {
        match self.number()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }
    /// A number of items that follow. Each takes at least one byte, so a
    /// damaged count cannot reserve more memory than the input holds.
    pub fn count(&mut self) -> Option<usize> {
        let n = usize::try_from(self.number()?).ok()?;
        (n <= self.0.len()).then_some(n)
    }
    pub fn bytes(&mut self) -> Option<&'a [u8]> {
        let n = self.count()?;
        let (bytes, rest) = self.0.split_at(n);
        self.0 = rest;
        Some(bytes)
    }
    /// Everything that is left.
    pub fn rest(self) -> &'a [u8] {
        self.0
    }
    pub fn finished(&self) -> bool {
        self.0.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_round_trip_and_damage_is_refused() {
        let mut out = vec![];
        let signed = [0, -1, 1, -64, 64, i64::MIN, i64::MAX];
        let plain = [0, 127, 128, u64::MAX];
        signed.iter().for_each(|&n| put_signed(&mut out, n));
        plain.iter().for_each(|&n| put(&mut out, n));
        put_bytes(&mut out, b"name");
        let mut r = Reader::new(&out);
        signed.iter().for_each(|&n| assert_eq!(r.signed(), Some(n)));
        plain.iter().for_each(|&n| assert_eq!(r.number(), Some(n)));
        assert_eq!(r.bytes(), Some(&b"name"[..]));
        assert!(r.finished());
        for bad in [&[][..], &[128], &[255; 11], &[5, 1, 2]] {
            assert_eq!(Reader::new(bad).bytes(), None);
        }
        // One bit too many for 64.
        let mut wide = [255; 10];
        wide[9] = 2;
        assert_eq!(Reader::new(&wide).number(), None);
    }
}
