//! The binary form of a column's saved lines, format 1. Little-endian:
//!
//! - `b"KB"`, the format byte;
//! - the string table, shared by item keys and assembly ids: varint count, then each as varint
//!   length and UTF-8 bytes;
//! - varint line count; each line: its controller as three zigzag varints, a flags byte (bit 0
//!   `positive`), varint item count;
//! - each item: varint key index, count byte, `pos` and `side` as `f32` bits, a flags byte, then
//!   only the fields the flags name: bit 0 `locked` (no field), bit 1 `angle` (zigzag varint),
//!   bit 2 `inserted_at` (zigzag varint), bit 3 `inserted_from` (byte, `Dir` order), bit 4
//!   `assembly` (varint string index, varint step).
//!
//! The decoder checks every declared length against what is left of the input, so a damaged
//! record is refused without a large allocation, and refuses bytes after the end.

use rustc_hash::FxHashMap;

use super::{Assembly, SavedItem, SavedLine};
use crate::ids::Dir;

/// The format this build writes and reads.
pub const FORMAT: u8 = 1;
const MAGIC: [u8; 2] = *b"KB";

const POSITIVE: u8 = 1;
const LOCKED: u8 = 1;
const ANGLE: u8 = 1 << 1;
const INSERTED_AT: u8 = 1 << 2;
const INSERTED_FROM: u8 = 1 << 3;
const ASSEMBLY: u8 = 1 << 4;

/// Why saved lines were refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// Not a saved belt column.
    Magic,
    /// A format this build does not know.
    Version(u8),
    /// The input ends inside a record.
    Truncated,
    /// A string index outside the table, or a string that is not UTF-8.
    BadKey,
    /// A direction index out of range.
    BadDir,
    /// Bytes after the last line.
    Trailing,
    /// A count or length larger than the rest of the input could hold.
    TooLarge,
}

const DIRS: [Dir; 6] = [
    Dir::Down,
    Dir::Up,
    Dir::North,
    Dir::South,
    Dir::West,
    Dir::East,
];

fn dir_index(d: Dir) -> u8 {
    DIRS.iter().position(|x| *x == d).unwrap_or(0) as u8
}

struct Writer {
    out: Vec<u8>,
}

impl Writer {
    fn varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.out.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.out.push(v as u8);
    }

    fn zigzag(&mut self, v: i64) {
        self.varint(((v << 1) ^ (v >> 63)) as u64);
    }

    fn f32(&mut self, v: f32) {
        self.out.extend(v.to_bits().to_le_bytes());
    }
}

/// The binary form of `lines`.
pub fn encode(lines: &[SavedLine]) -> Vec<u8> {
    let mut strings: Vec<&str> = Vec::new();
    let mut index: FxHashMap<&str, u64> = FxHashMap::default();
    for item in lines.iter().flat_map(|l| &l.items) {
        let assembly = item.assembly.as_ref().map(|a| a.id.as_str());
        for s in std::iter::once(item.key.as_str()).chain(assembly) {
            if !index.contains_key(s) {
                index.insert(s, strings.len() as u64);
                strings.push(s);
            }
        }
    }
    let mut w = Writer { out: Vec::new() };
    w.out.extend(MAGIC);
    w.out.push(FORMAT);
    w.varint(strings.len() as u64);
    for s in &strings {
        w.varint(s.len() as u64);
        w.out.extend(s.as_bytes());
    }
    w.varint(lines.len() as u64);
    for line in lines {
        for c in line.controller {
            w.zigzag(i64::from(c));
        }
        w.out.push(if line.positive { POSITIVE } else { 0 });
        w.varint(line.items.len() as u64);
        for item in &line.items {
            w.varint(index[item.key.as_str()]);
            w.out.push(item.count);
            w.f32(item.pos);
            w.f32(item.side);
            let mut flags = 0;
            if item.locked {
                flags |= LOCKED;
            }
            if item.angle != 0 {
                flags |= ANGLE;
            }
            if item.inserted_at != 0 {
                flags |= INSERTED_AT;
            }
            if item.inserted_from.is_some() {
                flags |= INSERTED_FROM;
            }
            if item.assembly.is_some() {
                flags |= ASSEMBLY;
            }
            w.out.push(flags);
            if item.angle != 0 {
                w.zigzag(i64::from(item.angle));
            }
            if item.inserted_at != 0 {
                w.zigzag(i64::from(item.inserted_at));
            }
            if let Some(d) = item.inserted_from {
                w.out.push(dir_index(d));
            }
            if let Some(a) = &item.assembly {
                w.varint(index[a.id.as_str()]);
                w.varint(u64::from(a.step));
            }
        }
    }
    w.out
}

struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    fn byte(&mut self) -> Result<u8, DecodeError> {
        let (&b, rest) = self.rest.split_first().ok_or(DecodeError::Truncated)?;
        self.rest = rest;
        Ok(b)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], DecodeError> {
        if n > self.rest.len() {
            return Err(DecodeError::TooLarge);
        }
        let (head, rest) = self.rest.split_at(n);
        self.rest = rest;
        Ok(head)
    }

    fn varint(&mut self) -> Result<u64, DecodeError> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(DecodeError::TooLarge)
    }

    fn zigzag(&mut self) -> Result<i64, DecodeError> {
        let v = self.varint()?;
        Ok(((v >> 1) as i64) ^ -((v & 1) as i64))
    }

    fn i32(&mut self) -> Result<i32, DecodeError> {
        i32::try_from(self.zigzag()?).map_err(|_| DecodeError::TooLarge)
    }

    /// A count of records each at least `min_bytes` long: refused when the rest cannot hold them.
    fn count(&mut self, min_bytes: usize) -> Result<usize, DecodeError> {
        let n = self.varint()?;
        if n > (self.rest.len() / min_bytes) as u64 {
            return Err(DecodeError::TooLarge);
        }
        Ok(n as usize)
    }

    fn f32(&mut self) -> Result<f32, DecodeError> {
        let b = self.bytes(4).map_err(|_| DecodeError::Truncated)?;
        Ok(f32::from_bits(u32::from_le_bytes([b[0], b[1], b[2], b[3]])))
    }
}

/// The lines [`encode`] wrote.
pub fn decode(bytes: &[u8]) -> Result<Vec<SavedLine>, DecodeError> {
    let mut r = Reader { rest: bytes };
    if r.bytes(2).map_err(|_| DecodeError::Magic)? != MAGIC {
        return Err(DecodeError::Magic);
    }
    let version = r.byte().map_err(|_| DecodeError::Magic)?;
    if version != FORMAT {
        return Err(DecodeError::Version(version));
    }
    let n = r.count(1)?;
    let mut strings = Vec::with_capacity(n);
    for _ in 0..n {
        let len = usize::try_from(r.varint()?).map_err(|_| DecodeError::TooLarge)?;
        let s = std::str::from_utf8(r.bytes(len)?).map_err(|_| DecodeError::BadKey)?;
        strings.push(s);
    }
    let string = |i: u64| -> Result<String, DecodeError> {
        usize::try_from(i)
            .ok()
            .and_then(|i| strings.get(i))
            .map(|s| (*s).to_owned())
            .ok_or(DecodeError::BadKey)
    };
    // A line takes at least 5 bytes (three coordinates, flags, item count), an item 11.
    let n = r.count(5)?;
    let mut lines = Vec::with_capacity(n);
    for _ in 0..n {
        let controller = [r.i32()?, r.i32()?, r.i32()?];
        let positive = r.byte()? & POSITIVE != 0;
        let n = r.count(11)?;
        let mut items = Vec::with_capacity(n);
        for _ in 0..n {
            let key = string(r.varint()?)?;
            let count = r.byte()?;
            let pos = r.f32()?;
            let side = r.f32()?;
            let flags = r.byte()?;
            let angle = if flags & ANGLE != 0 { r.i32()? } else { 0 };
            let inserted_at = if flags & INSERTED_AT != 0 {
                r.i32()?
            } else {
                0
            };
            let inserted_from = if flags & INSERTED_FROM != 0 {
                Some(
                    *DIRS
                        .get(usize::from(r.byte()?))
                        .ok_or(DecodeError::BadDir)?,
                )
            } else {
                None
            };
            let assembly = if flags & ASSEMBLY != 0 {
                let id = string(r.varint()?)?;
                let step = u32::try_from(r.varint()?).map_err(|_| DecodeError::TooLarge)?;
                Some(Assembly { id, step })
            } else {
                None
            };
            items.push(SavedItem {
                key,
                count,
                pos,
                side,
                locked: flags & LOCKED != 0,
                angle,
                inserted_at,
                inserted_from,
                assembly,
            });
        }
        lines.push(SavedLine {
            controller,
            positive,
            items,
        });
    }
    if !r.rest.is_empty() {
        return Err(DecodeError::Trailing);
    }
    Ok(lines)
}
