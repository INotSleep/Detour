//! Pack files: what Git sends when fetching and expects when pushing.
//!
//! Reading resolves deltas against objects in the same pack (no thin packs:
//! the client never asks for them). Writing stores every object whole.

use std::collections::HashMap;
use std::io::Write;

use flate2::write::ZlibEncoder;
use flate2::{Compression, Decompress, FlushDecompress, Status};
use sha1::{Digest, Sha1};

use super::bad;
use super::object::{self, Kind, Oid};
use crate::Result;

/// Objects of a pack by id.
pub type Objects = HashMap<Oid, (Kind, Vec<u8>)>;

/// No single object in a team vault comes anywhere near this.
const MAX_OBJECT: usize = 64 << 20;

/// All of a pack's objects together, inflated and with deltas applied. A team vault's whole
/// history is a small fraction of this.
const MAX_TOTAL: usize = 256 << 20;

/// Objects in one pack.
const MAX_OBJECTS: usize = 1 << 20;

enum Raw {
    Whole(Kind, Vec<u8>),
    OfsDelta(usize, Vec<u8>),
    RefDelta(Oid, Vec<u8>),
}

/// Counts what a pack makes, against `MAX_TOTAL`.
struct Budget(usize);

impl Budget {
    fn take(&mut self, n: usize) -> Result<()> {
        self.0 = self.0.checked_sub(n).ok_or_else(|| bad("pack too large"))?;
        Ok(())
    }
}

pub fn read(pack: &[u8]) -> Result<Objects> {
    if pack.len() < 32 || &pack[..4] != b"PACK" {
        return Err(bad("pack header"));
    }
    let version = u32::from_be_bytes(pack[4..8].try_into().unwrap());
    if version != 2 && version != 3 {
        return Err(bad("pack version"));
    }
    let count = u32::from_be_bytes(pack[8..12].try_into().unwrap()) as usize;
    if count > MAX_OBJECTS {
        return Err(bad("pack too large"));
    }
    let body = &pack[..pack.len() - 20];
    if Sha1::digest(body).as_slice() != &pack[pack.len() - 20..] {
        return Err(bad("pack checksum"));
    }

    let mut budget = Budget(MAX_TOTAL);
    let mut pos = 12;
    let mut raws: Vec<(usize, Raw)> = Vec::with_capacity(count.min(1 << 16));
    for _ in 0..count {
        let start = pos;
        let mut byte = *body.get(pos).ok_or_else(|| bad("pack truncated"))?;
        pos += 1;
        let code = (byte >> 4) & 7;
        let mut size = (byte & 15) as usize;
        let mut shift = 4;
        while byte & 0x80 != 0 {
            byte = *body.get(pos).ok_or_else(|| bad("pack truncated"))?;
            pos += 1;
            size |= ((byte & 0x7f) as usize).checked_shl(shift).ok_or_else(|| bad("pack size"))?;
            shift += 7;
        }
        if size > MAX_OBJECT {
            return Err(bad("object too large"));
        }
        // Counted before inflating: the size is the pack's word for it.
        budget.take(size)?;
        let raw = match code {
            1..=4 => {
                let (data, used) = inflate(&body[pos..], size)?;
                pos += used;
                Raw::Whole(Kind::from_code(code).unwrap(), data)
            }
            6 => {
                // Offset of the base, counted back from this object.
                let mut byte = *body.get(pos).ok_or_else(|| bad("pack truncated"))?;
                pos += 1;
                let mut off = (byte & 0x7f) as usize;
                while byte & 0x80 != 0 {
                    byte = *body.get(pos).ok_or_else(|| bad("pack truncated"))?;
                    pos += 1;
                    off = off.checked_add(1).and_then(|o| o.checked_mul(128)).ok_or_else(|| bad("delta base"))? | (byte & 0x7f) as usize;
                }
                let base = start.checked_sub(off).filter(|b| *b < start).ok_or_else(|| bad("delta base"))?;
                let (data, used) = inflate(&body[pos..], size)?;
                pos += used;
                Raw::OfsDelta(base, data)
            }
            7 => {
                let base = Oid::from_bytes(body.get(pos..pos + 20).ok_or_else(|| bad("pack truncated"))?).unwrap();
                pos += 20;
                let (data, used) = inflate(&body[pos..], size)?;
                pos += used;
                Raw::RefDelta(base, data)
            }
            _ => return Err(bad("pack object type")),
        };
        raws.push((start, raw));
    }

    // Resolve deltas from their bases outwards: each object, once known, resolves the deltas
    // waiting for it, so every delta is applied once whatever order the pack has them in.
    let mut objects = Objects::new();
    let mut at_offset: HashMap<usize, Oid> = HashMap::new();
    let mut by_offset: HashMap<usize, Vec<(usize, Vec<u8>)>> = HashMap::new();
    let mut by_id: HashMap<Oid, Vec<(usize, Vec<u8>)>> = HashMap::new();
    let mut ready: Vec<(usize, Oid)> = Vec::new();
    let mut waiting = 0usize;
    for (off, raw) in raws {
        match raw {
            Raw::Whole(kind, data) => {
                let id = object::hash(kind, &data);
                objects.insert(id, (kind, data));
                at_offset.insert(off, id);
                ready.push((off, id));
            }
            Raw::OfsDelta(base, delta) => {
                by_offset.entry(base).or_default().push((off, delta));
                waiting += 1;
            }
            Raw::RefDelta(base, delta) => {
                by_id.entry(base).or_default().push((off, delta));
                waiting += 1;
            }
        }
    }
    while let Some((off, id)) = ready.pop() {
        let deltas: Vec<(usize, Vec<u8>)> = by_offset.remove(&off).into_iter().flatten().chain(by_id.remove(&id).into_iter().flatten()).collect();
        if deltas.is_empty() {
            continue;
        }
        let kind = objects[&id].0;
        for (delta_off, delta) in deltas {
            let data = apply_delta(&objects[&id].1, &delta)?;
            budget.take(data.len())?;
            let new = object::hash(kind, &data);
            objects.insert(new, (kind, data));
            at_offset.insert(delta_off, new);
            ready.push((delta_off, new));
            waiting -= 1;
        }
    }
    if waiting > 0 {
        return Err(bad("delta against an object the pack does not contain"));
    }
    Ok(objects)
}

/// Inflates one zlib stream whose output is `size` bytes; returns it and the input used.
fn inflate(input: &[u8], size: usize) -> Result<(Vec<u8>, usize)> {
    let mut d = Decompress::new(true);
    let mut out = Vec::with_capacity(size);
    loop {
        let (consumed, produced) = (d.total_in(), d.total_out());
        let status = d.decompress_vec(&input[consumed as usize..], &mut out, FlushDecompress::None).map_err(|_| bad("pack data"))?;
        match status {
            Status::StreamEnd => break,
            _ if out.len() == out.capacity() => out.reserve(1),
            _ if d.total_in() as usize == input.len() => return Err(bad("pack truncated")),
            _ if d.total_in() == consumed && d.total_out() == produced => return Err(bad("pack data")),
            _ => {}
        }
        if out.len() > size {
            return Err(bad("pack object size"));
        }
    }
    if out.len() != size {
        return Err(bad("pack object size"));
    }
    Ok((out, d.total_in() as usize))
}

fn delta_size(d: &[u8], pos: &mut usize) -> Result<usize> {
    let mut size = 0usize;
    let mut shift = 0;
    loop {
        let b = *d.get(*pos).ok_or_else(|| bad("delta"))?;
        *pos += 1;
        size |= ((b & 0x7f) as usize).checked_shl(shift).ok_or_else(|| bad("delta"))?;
        shift += 7;
        if b & 0x80 == 0 {
            return Ok(size);
        }
    }
}

pub fn apply_delta(base: &[u8], delta: &[u8]) -> Result<Vec<u8>> {
    let mut pos = 0;
    if delta_size(delta, &mut pos)? != base.len() {
        return Err(bad("delta base size"));
    }
    let target = delta_size(delta, &mut pos)?;
    if target > MAX_OBJECT {
        return Err(bad("object too large"));
    }
    let mut out = Vec::with_capacity(target);
    // Nothing is written past the size the delta declared.
    let room = |out: &Vec<u8>, n: usize| if out.len().checked_add(n).is_some_and(|end| end <= target) { Ok(()) } else { Err(bad("delta result size")) };
    while pos < delta.len() {
        let op = delta[pos];
        pos += 1;
        if op & 0x80 != 0 {
            // Copy from the base: offset and size bytes are present per flag bit.
            let mut off = 0usize;
            let mut len = 0usize;
            for i in 0..4 {
                if op & (1 << i) != 0 {
                    off |= (*delta.get(pos).ok_or_else(|| bad("delta"))? as usize) << (8 * i);
                    pos += 1;
                }
            }
            for i in 0..3 {
                if op & (0x10 << i) != 0 {
                    len |= (*delta.get(pos).ok_or_else(|| bad("delta"))? as usize) << (8 * i);
                    pos += 1;
                }
            }
            if len == 0 {
                len = 0x10000;
            }
            room(&out, len)?;
            out.extend_from_slice(off.checked_add(len).and_then(|end| base.get(off..end)).ok_or_else(|| bad("delta copy"))?);
        } else if op != 0 {
            let n = op as usize;
            room(&out, n)?;
            out.extend_from_slice(delta.get(pos..pos + n).ok_or_else(|| bad("delta insert"))?);
            pos += n;
        } else {
            return Err(bad("delta opcode"));
        }
    }
    if out.len() != target {
        return Err(bad("delta result size"));
    }
    Ok(out)
}

/// A pack of whole objects.
pub fn write(objects: &[(Kind, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"PACK");
    out.extend_from_slice(&2u32.to_be_bytes());
    out.extend_from_slice(&(objects.len() as u32).to_be_bytes());
    for (kind, data) in objects {
        let mut size = data.len();
        let mut byte = (kind.code() << 4) | (size & 15) as u8;
        size >>= 4;
        while size > 0 {
            out.push(byte | 0x80);
            byte = (size & 0x7f) as u8;
            size >>= 7;
        }
        out.push(byte);
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(data).expect("writing to memory");
        out.extend_from_slice(&z.finish().expect("writing to memory"));
    }
    let sum = Sha1::digest(&out);
    out.extend_from_slice(&sum);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn written_packs_read_back() {
        let objs = vec![(Kind::Blob, b"hello\n".to_vec()), (Kind::Blob, vec![7u8; 100_000])];
        let read = read(&write(&objs)).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[&object::hash(Kind::Blob, b"hello\n")].1, b"hello\n");
    }

    #[test]
    fn deltas_apply() {
        let base = b"0123456789abcdef".to_vec();
        // Target size 9: copy 4 bytes at offset 2, then insert "xyz", then copy 2 at offset 14.
        let delta = vec![16, 9, 0x80 | 0x01 | 0x10, 2, 4, 3, b'x', b'y', b'z', 0x80 | 0x01 | 0x10, 14, 2];
        assert_eq!(apply_delta(&base, &delta).unwrap(), b"2345xyzef");
        assert!(apply_delta(b"short", &delta).is_err());
    }

    fn varint(mut n: usize, out: &mut Vec<u8>) {
        loop {
            let b = (n & 0x7f) as u8;
            n >>= 7;
            if n == 0 {
                out.push(b);
                return;
            }
            out.push(b | 0x80);
        }
    }

    fn header(code: u8, mut size: usize, out: &mut Vec<u8>) {
        let mut byte = (code << 4) | (size & 15) as u8;
        size >>= 4;
        while size > 0 {
            out.push(byte | 0x80);
            byte = (size & 0x7f) as u8;
            size >>= 7;
        }
        out.push(byte);
    }

    fn zlib(d: &[u8]) -> Vec<u8> {
        let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
        z.write_all(d).unwrap();
        z.finish().unwrap()
    }

    /// A pack of a blob, then `deltas` (each against the object before it), in `order`.
    fn pack_with(base: &[u8], deltas: &[Vec<u8>]) -> Vec<u8> {
        let mut p = b"PACK".to_vec();
        p.extend_from_slice(&2u32.to_be_bytes());
        p.extend_from_slice(&(1 + deltas.len() as u32).to_be_bytes());
        header(3, base.len(), &mut p);
        p.extend_from_slice(&zlib(base));
        let mut prev = object::hash(Kind::Blob, base);
        let mut data = base.to_vec();
        for d in deltas {
            header(7, d.len(), &mut p);
            p.extend_from_slice(&prev.0);
            p.extend_from_slice(&zlib(d));
            if let Ok(next) = apply_delta(&data, d) {
                prev = object::hash(Kind::Blob, &next);
                data = next;
            }
        }
        let sum = Sha1::digest(&p);
        p.extend_from_slice(&sum);
        p
    }

    #[test]
    fn deltas_stop_at_their_declared_size() {
        let base = vec![0u8; 0x10000];
        let mut delta = Vec::new();
        varint(base.len(), &mut delta);
        varint(1, &mut delta);
        delta.extend(std::iter::repeat_n(0x80u8, 4096));
        assert!(apply_delta(&base, &delta).is_err());
        assert!(read(&pack_with(&base, &[delta])).is_err());
        // An offset that would wrap around is refused, not wrapped.
        let mut far = Vec::new();
        varint(4, &mut far);
        varint(1, &mut far);
        far.extend_from_slice(&[0x80 | 0x0f | 0x10, 0xff, 0xff, 0xff, 0xff, 1]);
        assert!(apply_delta(b"abcd", &far).is_err());
    }

    #[test]
    fn what_a_pack_makes_is_bounded() {
        // Six deltas, each making a 64 MiB object out of the same 1 MiB base.
        let size = 1 << 20;
        let base = vec![1u8; size];
        let mut delta = Vec::new();
        varint(size, &mut delta);
        varint(MAX_OBJECT, &mut delta);
        for _ in 0..MAX_OBJECT / size {
            let mut off = 0;
            while off < size {
                let len = (size - off).min(0xffff);
                delta.extend_from_slice(&[0x80 | 0x0f | 0x30, off as u8, (off >> 8) as u8, (off >> 16) as u8, (off >> 24) as u8, len as u8, (len >> 8) as u8]);
                off += len;
            }
        }
        assert_eq!(apply_delta(&base, &delta).unwrap().len(), MAX_OBJECT);
        let mut p = b"PACK".to_vec();
        p.extend_from_slice(&2u32.to_be_bytes());
        p.extend_from_slice(&7u32.to_be_bytes());
        header(3, size, &mut p);
        p.extend_from_slice(&zlib(&base));
        for _ in 0..6 {
            header(7, delta.len(), &mut p);
            p.extend_from_slice(&object::hash(Kind::Blob, &base).0);
            p.extend_from_slice(&zlib(&delta));
        }
        let sum = Sha1::digest(&p);
        p.extend_from_slice(&sum);
        let err = read(&p).unwrap_err();
        assert!(err.to_string().contains("pack too large"), "{err}");
    }

    #[test]
    fn delta_chains_resolve_in_one_pass() {
        // A long chain, each delta adding a byte to the one before.
        let mut deltas = Vec::new();
        let mut len = 4;
        for i in 0..2000u32 {
            let mut d = Vec::new();
            varint(len, &mut d);
            varint(len + 1, &mut d);
            d.extend_from_slice(&[0x80 | 0x01 | 0x10 | 0x20, 0, (len & 0xff) as u8, (len >> 8) as u8, 1, i as u8]);
            deltas.push(d);
            len += 1;
        }
        let objects = read(&pack_with(b"base", &deltas)).unwrap();
        assert_eq!(objects.len(), 2001);
        assert!(objects.values().any(|(_, d)| d.len() == 2004));
    }

    #[test]
    fn corrupted_pack_is_rejected() {
        let mut p = write(&[(Kind::Blob, b"x".to_vec())]);
        let n = p.len();
        p[n - 25] ^= 1;
        assert!(read(&p).is_err());
    }
}
