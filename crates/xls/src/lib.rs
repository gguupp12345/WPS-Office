//! BIFF8 reader for Excel 97-2003 workbooks and their WPS equivalents
//! (.xls / .et / .ett), following [MS-XLS].
//!
//! Implemented: BOF/BOUNDSHEET, SST (+CONTINUE), LABELSST, LABEL, NUMBER, RK,
//! MULRK, BOOLERR, FORMULA with cached value and STRING.

#[derive(Debug)]
pub enum BiffError {
    TooShort,
    BadBof,
    MissingWorkbook,
    BadSst,
}

impl std::fmt::Display for BiffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BiffError::TooShort => write!(f, "workbook stream is truncated"),
            BiffError::BadBof => write!(f, "expected a BOF record"),
            BiffError::MissingWorkbook => write!(f, "global substream not found"),
            BiffError::BadSst => write!(f, "malformed shared string table"),
        }
    }
}

impl std::error::Error for BiffError {}

const BO_EOF: u16 = 0x000a;
const BO_BOF: u16 = 0x0809;
const BO_BOUNDSHEET: u16 = 0x0085;
const BO_SST: u16 = 0x00fc;
const BO_CONTINUE: u16 = 0x003c;
const BO_LABELSST: u16 = 0x00fd;
const BO_LABEL: u16 = 0x0204;
const BO_NUMBER: u16 = 0x0203;
const BO_RK: u16 = 0x027e;
const BO_MULRK: u16 = 0x00bd;
const BO_BOOLERR: u16 = 0x0205;
const BO_FORMULA: u16 = 0x0006;
const BO_STRING: u16 = 0x0207;

#[derive(Debug, Clone, PartialEq)]
pub enum CellValue {
    Text(String),
    Number(f64),
    Bool(bool),
    Error(u8),
}

impl CellValue {
    pub fn as_text(&self) -> String {
        match self {
            CellValue::Text(s) => s.clone(),
            CellValue::Number(n) => {
                if n.fract() == 0.0 && n.abs() < 1e15 {
                    format!("{}", *n as i64)
                } else {
                    format!("{n}")
                }
            }
            CellValue::Bool(b) => (if *b { "TRUE" } else { "FALSE" }).to_string(),
            CellValue::Error(code) => format!("#ERR{code}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Sheet {
    pub name: String,
    pub cells: Vec<(u32, u16, CellValue)>,
}

impl Sheet {
    pub fn rows(&self) -> u32 {
        self.cells.iter().map(|(r, _, _)| *r + 1).max().unwrap_or(0)
    }

    pub fn columns(&self) -> u16 {
        self.cells.iter().map(|(_, c, _)| *c + 1).max().unwrap_or(0)
    }

    pub fn get(&self, row: u32, column: u16) -> Option<&CellValue> {
        self.cells
            .iter()
            .find(|(r, c, _)| *r == row && *c == column)
            .map(|(_, _, v)| v)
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

fn f64_at(data: &[u8], offset: usize) -> Option<f64> {
    data.get(offset..offset + 8)
        .map(|b| f64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

struct Record<'a> {
    id: u16,
    data: &'a [u8],
}

fn records(data: &[u8], start: usize) -> impl Iterator<Item = Record<'_>> {
    let mut cursor = start;
    std::iter::from_fn(move || {
        if cursor + 4 > data.len() {
            return None;
        }
        let id = u16::from_le_bytes([data[cursor], data[cursor + 1]]);
        let len = u16::from_le_bytes([data[cursor + 2], data[cursor + 3]]) as usize;
        let body_start = cursor + 4;
        let body_end = body_start + len;
        if body_end > data.len() {
            cursor = data.len();
            return None;
        }
        cursor = body_end;
        Some(Record {
            id,
            data: &data[body_start..body_end],
        })
    })
}

/// Segment-aware reader for the shared string table, where strings may be
/// split across SST and CONTINUE records.
struct SstReader<'a> {
    segments: Vec<&'a [u8]>,
    segment: usize,
    offset: usize,
}

impl<'a> SstReader<'a> {
    fn new(first: &'a [u8]) -> SstReader<'a> {
        SstReader {
            segments: vec![first],
            segment: 0,
            offset: 0,
        }
    }

    fn push(&mut self, data: &'a [u8]) {
        self.segments.push(data);
    }

    fn byte(&mut self) -> Option<u8> {
        loop {
            if self.segment >= self.segments.len() {
                return None;
            }
            if self.offset < self.segments[self.segment].len() {
                let value = self.segments[self.segment][self.offset];
                self.offset += 1;
                return Some(value);
            }
            self.segment += 1;
            self.offset = 0;
        }
    }

    fn u16(&mut self) -> Option<u16> {
        let lo = self.byte()? as u16;
        let hi = self.byte()? as u16;
        Some(lo | (hi << 8))
    }

    fn u32(&mut self) -> Option<u32> {
        let a = self.u16()? as u32;
        let b = self.u16()? as u32;
        Some(a | (b << 16))
    }

    fn skip(&mut self, mut count: usize) {
        while count > 0 {
            if self.byte().is_none() {
                return;
            }
            count -= 1;
        }
    }

    fn at_segment_start(&self) -> bool {
        self.offset == 0
    }

    fn advance_segment(&mut self) -> bool {
        if self.segment + 1 >= self.segments.len() {
            return false;
        }
        self.segment += 1;
        self.offset = 0;
        true
    }

    /// XLUnicodeRichExtendedString.
    fn string(&mut self) -> Option<String> {
        let cch = self.u16()? as usize;
        let grbit = self.byte()?;
        let mut compressed = grbit & 0x01 == 0;
        let has_runs = grbit & 0x08 != 0;
        let has_ext = grbit & 0x04 != 0;
        let runs = if has_runs { self.u16()? as usize } else { 0 };
        let ext = if has_ext { self.u32()? as usize } else { 0 };

        let mut units: Vec<u16> = Vec::with_capacity(cch);
        while units.len() < cch {
            if self.segment >= self.segments.len() {
                return None;
            }
            if self.offset >= self.segments[self.segment].len() {
                // Character data continues in the next record, which starts
                // with a fresh compression flag.
                if !self.advance_segment() {
                    return None;
                }
                compressed = self.byte()? & 0x01 == 0;
                continue;
            }
            if compressed {
                let byte = self.byte()?;
                units.push(byte as u16);
            } else {
                units.push(self.u16()?);
            }
        }

        self.skip(runs * 4 + ext);
        Some(String::from_utf16_lossy(&units))
    }
}

fn read_sst(segments: &[&[u8]]) -> Result<Vec<String>, BiffError> {
    if segments.is_empty() {
        return Ok(Vec::new());
    }
    let mut reader = SstReader::new(segments[0]);
    let _total = reader.u32().ok_or(BiffError::BadSst)?;
    let unique = reader.u32().ok_or(BiffError::BadSst)? as usize;
    for segment in &segments[1..] {
        reader.push(segment);
    }
    let mut strings = Vec::with_capacity(unique);
    for _ in 0..unique {
        match reader.string() {
            Some(text) => strings.push(text),
            None => break,
        }
    }
    Ok(strings)
}

fn decode_rk(raw: u32) -> f64 {
    let mut value = if raw & 0x02 != 0 {
        // 30-bit signed integer
        let int = (raw as i32) >> 2;
        int as f64
    } else {
        let bits = ((raw & 0xffff_fffc) as u64) << 32;
        f64::from_bits(bits)
    };
    if raw & 0x01 != 0 {
        value /= 100.0;
    }
    value
}

fn formula_result(data: &[u8]) -> Option<CellValue> {
    if data.len() < 14 {
        return None;
    }
    let marker = u16_at(data, 12)?;
    match marker {
        0xffff => {
            let kind = data[6];
            match kind {
                0 => Some(CellValue::Text(String::new())), // string follows in STRING
                1 => Some(CellValue::Bool(data[8] != 0)),
                2 => Some(CellValue::Error(data[8])),
                3 => None, // empty string
                _ => None,
            }
        }
        _ => f64_at(data, 6).map(CellValue::Number),
    }
}

pub fn read_workbook(data: &[u8]) -> Result<Vec<Sheet>, BiffError> {
    if data.len() < 8 {
        return Err(BiffError::TooShort);
    }
    if u16_at(data, 0) != Some(BO_BOF) {
        return Err(BiffError::BadBof);
    }

    // --- global substream: sheet directory + shared strings ----------------
    let mut boundsheets: Vec<(String, usize)> = Vec::new();
    let mut sst_segments: Vec<&[u8]> = Vec::new();
    let mut in_sst = false;

    for record in records(data, 0) {
        match record.id {
            BO_EOF => break,
            BO_BOUNDSHEET => {
                let position = u32_at(record.data, 0).unwrap_or(0) as usize;
                let name_len = record.data.get(6).copied().unwrap_or(0) as usize;
                let flags = record.data.get(7).copied().unwrap_or(0);
                let name = if flags & 0x01 == 0 {
                    let bytes = record.data.get(8..8 + name_len).unwrap_or(&[]);
                    String::from_utf8_lossy(bytes).to_string()
                } else {
                    let mut units = Vec::with_capacity(name_len);
                    for i in 0..name_len {
                        if let Some(v) = u16_at(record.data, 8 + i * 2) {
                            units.push(v);
                        }
                    }
                    String::from_utf16_lossy(&units)
                };
                boundsheets.push((name, position));
            }
            BO_SST => {
                in_sst = true;
                sst_segments.push(record.data);
            }
            BO_CONTINUE if in_sst => sst_segments.push(record.data),
            _ => {}
        }
    }

    if boundsheets.is_empty() {
        return Err(BiffError::MissingWorkbook);
    }
    let shared = read_sst(&sst_segments)?;
    let mut sheets = Vec::with_capacity(boundsheets.len());

    for (name, position) in boundsheets {
        let mut cells = Vec::new();
        let mut pending_formula: Option<(u32, u16)> = None;
        for record in records(data, position) {
            match record.id {
                BO_EOF => break,
                BO_LABELSST => {
                    if record.data.len() >= 10 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        let index = u32_at(record.data, 6).unwrap_or(0) as usize;
                        let text = shared.get(index).cloned().unwrap_or_default();
                        cells.push((row, col, CellValue::Text(text)));
                    }
                }
                BO_LABEL => {
                    if record.data.len() >= 9 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        let cch = u16_at(record.data, 6).unwrap_or(0) as usize;
                        let flags = record.data.get(8).copied().unwrap_or(0);
                        let text = if flags & 0x01 == 0 {
                            String::from_utf8_lossy(record.data.get(9..9 + cch).unwrap_or(&[]))
                                .to_string()
                        } else {
                            let mut units = Vec::new();
                            for i in 0..cch {
                                if let Some(v) = u16_at(record.data, 9 + i * 2) {
                                    units.push(v);
                                }
                            }
                            String::from_utf16_lossy(&units)
                        };
                        cells.push((row, col, CellValue::Text(text)));
                    }
                }
                BO_NUMBER => {
                    if record.data.len() >= 14 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        if let Some(value) = f64_at(record.data, 6) {
                            cells.push((row, col, CellValue::Number(value)));
                        }
                    }
                }
                BO_RK => {
                    if record.data.len() >= 10 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        let raw = u32_at(record.data, 6).unwrap_or(0);
                        cells.push((row, col, CellValue::Number(decode_rk(raw))));
                    }
                }
                BO_MULRK => {
                    let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                    let first = u16_at(record.data, 2).unwrap_or(0);
                    let count = (record.data.len().saturating_sub(6)) / 6;
                    for i in 0..count {
                        let raw = u32_at(record.data, 4 + i * 6 + 2).unwrap_or(0);
                        cells.push((row, first + i as u16, CellValue::Number(decode_rk(raw))));
                    }
                }
                BO_BOOLERR => {
                    if record.data.len() >= 8 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        let value = record.data[6];
                        let is_error = record.data[7] != 0;
                        cells.push((
                            row,
                            col,
                            if is_error {
                                CellValue::Error(value)
                            } else {
                                CellValue::Bool(value != 0)
                            },
                        ));
                    }
                }
                BO_FORMULA => {
                    if record.data.len() >= 16 {
                        let row = u16_at(record.data, 0).unwrap_or(0) as u32;
                        let col = u16_at(record.data, 2).unwrap_or(0);
                        match formula_result(record.data) {
                            Some(CellValue::Text(_)) => pending_formula = Some((row, col)),
                            Some(value) => cells.push((row, col, value)),
                            None => {}
                        }
                    }
                }
                BO_STRING => {
                    if let Some((row, col)) = pending_formula.take() {
                        let cch = u16_at(record.data, 0).unwrap_or(0) as usize;
                        let flags = record.data.get(2).copied().unwrap_or(0);
                        let text = if flags & 0x01 == 0 {
                            String::from_utf8_lossy(record.data.get(3..3 + cch).unwrap_or(&[]))
                                .to_string()
                        } else {
                            let mut units = Vec::new();
                            for i in 0..cch {
                                if let Some(v) = u16_at(record.data, 3 + i * 2) {
                                    units.push(v);
                                }
                            }
                            String::from_utf16_lossy(&units)
                        };
                        cells.push((row, col, CellValue::Text(text)));
                    }
                }
                _ => {}
            }
        }
        sheets.push(Sheet { name, cells });
    }

    Ok(sheets)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rk_integer_decoding() {
        // 0x0000003E: integer 15 (bits 2..), no scaling
        assert_eq!(decode_rk(0x0000_003e), 15.0);
    }

    #[test]
    fn rk_scaled_decoding() {
        // integer 15 with /100 flag
        assert_eq!(decode_rk(0x0000_003f), 0.15);
    }

    #[test]
    fn rejects_non_biff() {
        assert!(matches!(
            read_workbook(&[0u8; 32]),
            Err(BiffError::BadBof)
        ));
    }
}
