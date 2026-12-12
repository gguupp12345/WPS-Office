//! Text extraction for Word 97-2003 documents (.doc) and their WPS
//! equivalents (.wps), following [MS-DOC].
//!
//! Pipeline: FIB -> Clx (piece table) -> per-piece text run. Only the parts
//! needed to recover the main document text are implemented.

pub const FIB_IDENT: u16 = 0xa5ec;

#[derive(Debug)]
pub enum DocError {
    ShortFib,
    BadIdent(u16),
    UnsupportedFib(u16),
    NoClx,
    BadClx,
    PieceOutOfRange,
}

impl std::fmt::Display for DocError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DocError::ShortFib => write!(f, "WordDocument stream is too short for a FIB"),
            DocError::BadIdent(v) => write!(f, "unexpected FIB identifier 0x{v:04x}"),
            DocError::UnsupportedFib(v) => write!(f, "unsupported nFib {v} (need Word 97+)"),
            DocError::NoClx => write!(f, "no piece table (Clx) in the table stream"),
            DocError::BadClx => write!(f, "malformed Clx / PlcPcd"),
            DocError::PieceOutOfRange => write!(f, "piece points past the text stream"),
        }
    }
}

impl std::error::Error for DocError {}

#[derive(Debug, Clone, Copy)]
pub struct Fib {
    pub ident: u16,
    pub n_fib: u16,
    pub flags: u16,
    pub fc_min: u32,
    pub fc_mac: u32,
    pub fc_clx: u32,
    pub lcb_clx: u32,
}

impl Fib {
    /// True when the piece table lives in `1Table` rather than `0Table`.
    pub fn uses_1table(&self) -> bool {
        self.flags & 0x0200 != 0
    }
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

pub fn parse_fib(word: &[u8]) -> Result<Fib, DocError> {
    if word.len() < 0x01aa {
        return Err(DocError::ShortFib);
    }
    let ident = u16_at(word, 0).ok_or(DocError::ShortFib)?;
    if ident != FIB_IDENT {
        return Err(DocError::BadIdent(ident));
    }
    let n_fib = u16_at(word, 2).ok_or(DocError::ShortFib)?;
    if n_fib < 193 {
        return Err(DocError::UnsupportedFib(n_fib));
    }
    // FibRgFcLcb97 keeps fcClx/lcbClx at a fixed offset for Word 97 and later.
    let fc_clx = u32_at(word, 0x01a2).ok_or(DocError::ShortFib)?;
    let lcb_clx = u32_at(word, 0x01a6).ok_or(DocError::ShortFib)?;
    Ok(Fib {
        ident,
        n_fib,
        flags: u16_at(word, 0x0a).ok_or(DocError::ShortFib)?,
        fc_min: u32_at(word, 0x18).ok_or(DocError::ShortFib)?,
        fc_mac: u32_at(word, 0x1c).ok_or(DocError::ShortFib)?,
        fc_clx,
        lcb_clx,
    })
}

#[derive(Debug, Clone, Copy)]
pub struct Piece {
    pub cp_start: u32,
    pub cp_end: u32,
    pub file_offset: u32,
    pub compressed: bool,
}

pub fn pieces(_word: &[u8], table: &[u8], fib: &Fib) -> Result<Vec<Piece>, DocError> {
    if fib.lcb_clx == 0 {
        return Err(DocError::NoClx);
    }
    let start = fib.fc_clx as usize;
    let end = start
        .checked_add(fib.lcb_clx as usize)
        .ok_or(DocError::BadClx)?;
    let clx = table.get(start..end).ok_or(DocError::BadClx)?;

    // Clx := *(Prc) Pcdt ; Prc starts with 0x01, Pcdt with 0x02.
    let mut cursor = 0usize;
    loop {
        let tag = *clx.get(cursor).ok_or(DocError::BadClx)?;
        cursor += 1;
        match tag {
            0x01 => {
                let cb = u16_at(clx, cursor).ok_or(DocError::BadClx)? as usize;
                cursor = cursor.checked_add(2 + cb).ok_or(DocError::BadClx)?;
            }
            0x02 => {
                let lcb = u32_at(clx, cursor).ok_or(DocError::BadClx)? as usize;
                cursor += 4;
                let plc = clx.get(cursor..cursor + lcb).ok_or(DocError::BadClx)?;
                return parse_plcpcd(plc);
            }
            _ => return Err(DocError::BadClx),
        }
    }
}

fn parse_plcpcd(plc: &[u8]) -> Result<Vec<Piece>, DocError> {
    // PlcPcd: (n+1) CPs then n PCDs (8 bytes each). n = (len - 4) / 12.
    if plc.len() < 16 {
        return Err(DocError::BadClx);
    }
    let n = (plc.len() - 4) / 12;
    let mut pieces = Vec::with_capacity(n);
    for i in 0..n {
        let cp_start = u32_at(plc, i * 4).ok_or(DocError::BadClx)?;
        let cp_end = u32_at(plc, (i + 1) * 4).ok_or(DocError::BadClx)?;
        let pcd_base = (n + 1) * 4 + i * 8;
        let raw_fc = u32_at(plc, pcd_base + 2).ok_or(DocError::BadClx)?;
        let compressed = raw_fc & 0x4000_0000 != 0;
        let file_offset = if compressed {
            (raw_fc & 0x3fff_ffff) / 2
        } else {
            raw_fc
        };
        pieces.push(Piece {
            cp_start,
            cp_end,
            file_offset,
            compressed,
        });
    }
    Ok(pieces)
}

/// Decode one Windows-1252 byte, falling back to the byte value.
fn cp1252(byte: u8) -> char {
    const HIGH: [char; 32] = [
        '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}',
        '\u{2021}', '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}',
        '\u{17d}', '\u{8f}', '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}',
        '\u{2022}', '\u{2013}', '\u{2014}', '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}',
        '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
    ];
    match byte {
        0x80..=0x9f => HIGH[(byte - 0x80) as usize],
        _ => byte as char,
    }
}

pub fn extract_text(word: &[u8], table: &[u8]) -> Result<String, DocError> {
    let fib = parse_fib(word)?;
    let pieces = pieces(word, table, &fib)?;
    let mut text = String::new();

    for piece in pieces {
        let count = piece.cp_end.saturating_sub(piece.cp_start) as usize;
        if count == 0 {
            continue;
        }
        let start = piece.file_offset as usize;
        if piece.compressed {
            let slice = word.get(start..start + count).ok_or(DocError::PieceOutOfRange)?;
            for byte in slice {
                text.push(cp1252(*byte));
            }
        } else {
            let byte_len = count * 2;
            let slice = word
                .get(start..start + byte_len)
                .ok_or(DocError::PieceOutOfRange)?;
            let units: Vec<u16> = slice
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            text.push_str(&String::from_utf16_lossy(&units));
        }
    }

    Ok(text)
}

/// Replace Word's in-text control characters with readable placeholders.
pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' => out.push('\n'),
            '\u{0007}' => out.push('\t'),   // cell / row mark
            '\u{000b}' => out.push('\n'),   // line break
            '\u{000c}' => out.push('\n'),   // page break
            '\u{0013}'..='\u{0015}' => {}   // field begin/separator/end
            '\u{0001}' => out.push('*'),    // inline picture
            '\u{0008}' => out.push('^'),    // drawn object
            '\u{0000}' => {}
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fib_ident_is_checked() {
        let mut data = vec![0u8; 0x400];
        data[0] = 0xff;
        assert!(matches!(parse_fib(&data), Err(DocError::BadIdent(_))));
    }

    #[test]
    fn short_stream_is_rejected() {
        assert!(matches!(parse_fib(&[0u8; 4]), Err(DocError::ShortFib)));
    }

    #[test]
    fn normalize_maps_paragraph_marks() {
        assert_eq!(normalize("a\rb"), "a\nb");
    }
}
