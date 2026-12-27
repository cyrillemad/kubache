//! Bytes of the `create:belt2` messages: LEB128 varints, zigzag for signed numbers,
//! little-endian `f32`, strings with a varint length.

/// Appends `v` as an unsigned LEB128 varint.
pub fn put_var(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

/// Appends `v` zigzagged, so small negatives stay short.
pub fn put_zig(out: &mut Vec<u8>, v: i32) {
    put_var(out, u64::from(((v << 1) ^ (v >> 31)) as u32));
}

pub fn put_f32(out: &mut Vec<u8>, v: f32) {
    out.extend_from_slice(&v.to_le_bytes());
}

pub fn put_str(out: &mut Vec<u8>, s: &str) {
    put_var(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

/// Reads what the `put_*` functions wrote; every read is None past the end or on a malformed
/// value.
pub struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub fn new(bytes: &'a [u8]) -> Self {
        Reader { rest: bytes }
    }

    pub fn is_empty(&self) -> bool {
        self.rest.is_empty()
    }

    /// Bytes not read yet.
    pub fn left(&self) -> usize {
        self.rest.len()
    }

    pub fn u8(&mut self) -> Option<u8> {
        let (&b, rest) = self.rest.split_first()?;
        self.rest = rest;
        Some(b)
    }

    /// A varint of at most 10 bytes that fits in a `u64`.
    pub fn var(&mut self) -> Option<u64> {
        let mut v = 0u64;
        for i in 0..10 {
            let b = self.u8()?;
            let bits = u64::from(b & 0x7f);
            if i == 9 && bits > 1 {
                return None;
            }
            v |= bits << (7 * i);
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }

    pub fn var_u32(&mut self) -> Option<u32> {
        u32::try_from(self.var()?).ok()
    }

    pub fn zig(&mut self) -> Option<i32> {
        let u = self.var_u32()?;
        Some(((u >> 1) as i32) ^ -((u & 1) as i32))
    }

    pub fn f32(&mut self) -> Option<f32> {
        let (head, rest) = self.rest.split_first_chunk::<4>()?;
        self.rest = rest;
        Some(f32::from_le_bytes(*head))
    }

    pub fn str(&mut self) -> Option<&'a str> {
        let len = usize::try_from(self.var()?).ok()?;
        let (s, rest) = self.rest.split_at_checked(len)?;
        self.rest = rest;
        std::str::from_utf8(s).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_round_trip() {
        let mut out = Vec::new();
        for v in [0, 1, 127, 128, 16_383, 16_384, u64::from(u32::MAX), u64::MAX] {
            put_var(&mut out, v);
        }
        for v in [0, -1, 1, i32::MIN, i32::MAX, -30_000_000] {
            put_zig(&mut out, v);
        }
        put_f32(&mut out, -0.25);
        put_str(&mut out, "минерал");
        let mut r = Reader::new(&out);
        for v in [0, 1, 127, 128, 16_383, 16_384, u64::from(u32::MAX), u64::MAX] {
            assert_eq!(r.var(), Some(v));
        }
        for v in [0, -1, 1, i32::MIN, i32::MAX, -30_000_000] {
            assert_eq!(r.zig(), Some(v));
        }
        assert_eq!(r.f32(), Some(-0.25));
        assert_eq!(r.str(), Some("минерал"));
        assert!(r.is_empty());
    }

    #[test]
    fn small_numbers_are_short_and_overlong_varints_fail() {
        let mut out = Vec::new();
        put_var(&mut out, 127);
        assert_eq!(out.len(), 1);
        put_zig(&mut out, -64);
        assert_eq!(out.len(), 2);
        assert_eq!(Reader::new(&[0xff; 11]).var(), None);
        assert_eq!(Reader::new(&[0x80]).var(), None);
        assert_eq!(Reader::new(&[0xff, 0xff, 0xff, 0xff, 0x7f]).var_u32(), None);
    }
}
