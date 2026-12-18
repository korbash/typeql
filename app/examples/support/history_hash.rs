//! Canonical v2 cell, row and multiset hashes for SQLite. A row is a
//! fixed-width lowercase ASCII digest. SQLite can sort these as BLOBs,
//! then stream them into a part without buffering the delivery in Rust.
use rusqlite::types::ValueRef;
use sha2::{Digest, Sha256};

// A NULL has no storage class of its own. Use the column's SQLite
// affinity, in SQLite's order of precedence, only for this case.
pub fn affinity_tag(declared: &str) -> char {
    let ty = declared.to_ascii_uppercase();
    if ty.trim() == "JSON" {
        'J'
    } else if ty.contains("INT") {
        'I'
    } else if ["CHAR", "CLOB", "TEXT"].iter().any(|t| ty.contains(t)) {
        'T'
    } else if ty.is_empty() || ty.contains("BLOB") {
        'B'
    } else if ["REAL", "FLOA", "DOUB"].iter().any(|t| ty.contains(t)) {
        'R'
    } else {
        'N'
    }
}

fn hex(bytes: &[u8], out: &mut [u8]) {
    const DIGITS: &[u8] = b"0123456789abcdef";
    for (&b, pair) in bytes.iter().zip(out.chunks_exact_mut(2)) {
        pair[0] = DIGITS[usize::from(b >> 4)];
        pair[1] = DIGITS[usize::from(b & 15)];
    }
}

fn finish(hash: Sha256) -> [u8; 64] {
    let mut out = [0; 64];
    hex(&hash.finalize(), &mut out);
    out
}

fn binary(bytes: &[u8]) -> Sha256 {
    let mut hash = Sha256::new();
    let mut encoded = [0; 64];
    for chunk in bytes.chunks(32) {
        hex(chunk, &mut encoded);
        hash.update(&encoded[..chunk.len() * 2]);
    }
    hash
}

pub fn row<'a>(tags: &str, values: impl Iterator<Item = ValueRef<'a>>) -> [u8; 64] {
    let mut hash = Sha256::new();
    for (declared, value) in tags.bytes().zip(values) {
        if declared == b'J' {
            continue;
        }
        // Preserve the actual class of a non-null SQLite value, even
        // in a dynamically typed or otherwise unused raw column.
        let (tag, payload) = match value {
            ValueRef::Null => (declared, None),
            ValueRef::Integer(n) => (b'I', Some(Sha256::new_with_prefix(n.to_string()))),
            ValueRef::Real(x) => (b'R', Some(binary(&x.to_be_bytes()))),
            ValueRef::Text(s) => (b'T', Some(Sha256::new_with_prefix(s))),
            ValueRef::Blob(b) => (b'B', Some(binary(b))),
        };
        let mut cell = Sha256::new_with_prefix(match tag {
            b'I' => "INTEGER:",
            b'T' => "TEXT:",
            b'R' => "REAL:",
            b'B' => "BLOB:",
            _ => "NUMERIC:",
        });
        if let Some(value) = payload {
            cell.update(finish(value));
        } else {
            cell.update(b"-");
        }
        hash.update(finish(cell));
    }
    finish(hash)
}

#[derive(Default)]
pub struct Part {
    part: Sha256,
    block: Sha256,
    rows: u16,
}

impl Part {
    // The caller supplies digests in ascending byte order with repeats.
    pub fn push(&mut self, digest: &[u8]) {
        self.block.update(digest);
        self.rows += 1;
        if self.rows == 4096 {
            self.flush();
        }
    }

    fn flush(&mut self) {
        self.part.update(finish(std::mem::take(&mut self.block)));
        self.rows = 0;
    }

    pub fn digest(mut self) -> String {
        if self.rows > 0 {
            self.flush();
        }
        format!("{:x}", self.part.finalize())
    }
}
