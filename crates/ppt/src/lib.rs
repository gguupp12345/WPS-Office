//! Text extraction for PowerPoint 97-2003 (.ppt) and WPS (.dps) files,
//! following [MS-PPT].
//!
//! The slide outline lives in the `SlideListWithText` containers inside the
//! main `Document` record: each `SlidePersistAtom` starts a slide, and the
//! `TextCharsAtom` / `TextBytesAtom` records that follow it carry that slide's
//! text runs.

#[derive(Debug)]
pub enum PptError {
    TooShort,
    NoDocument,
}

impl std::fmt::Display for PptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PptError::TooShort => write!(f, "record stream is truncated"),
            PptError::NoDocument => write!(f, "no Document record found"),
        }
    }
}

impl std::error::Error for PptError {}

const RT_DOCUMENT: u16 = 1000;
const RT_SLIDE: u16 = 1006;
const RT_SLIDE_LIST_WITH_TEXT: u16 = 4080;
const RT_SLIDE_PERSIST_ATOM: u16 = 1011;
const RT_TEXT_CHARS_ATOM: u16 = 4000;
const RT_TEXT_BYTES_ATOM: u16 = 4008;

#[derive(Debug, Clone)]
pub struct Record {
    pub version: u8,
    pub instance: u16,
    pub rec_type: u16,
    pub data: Vec<u8>,
    pub children: Vec<Record>,
}

impl Record {
    pub fn is_container(&self) -> bool {
        self.version == 0x0f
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

/// Parse a flat byte range into records, recursing into containers.
pub fn parse_records(data: &[u8]) -> Vec<Record> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    let mut guard = 0usize;

    while cursor + 8 <= data.len() && guard < 200_000 {
        guard += 1;
        let Some(ver_inst) = u16_at(data, cursor) else {
            break;
        };
        let Some(rec_type) = u16_at(data, cursor + 2) else {
            break;
        };
        let Some(len) = u32_at(data, cursor + 4) else {
            break;
        };
        let body_start = cursor + 8;
        let body_end = body_start.saturating_add(len as usize);
        if body_end > data.len() {
            break;
        }
        let body = &data[body_start..body_end];
        let version = (ver_inst & 0x000f) as u8;
        let instance = ver_inst >> 4;

        let children = if version == 0x0f {
            parse_records(body)
        } else {
            Vec::new()
        };

        out.push(Record {
            version,
            instance,
            rec_type,
            data: body.to_vec(),
            children,
        });
        cursor = body_end;
    }

    out
}

fn decode_text(record: &Record) -> Option<String> {
    match record.rec_type {
        RT_TEXT_CHARS_ATOM => {
            let units: Vec<u16> = record
                .data
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            Some(String::from_utf16_lossy(&units))
        }
        RT_TEXT_BYTES_ATOM => Some(
            record
                .data
                .iter()
                .map(|b| *b as char)
                .collect::<String>(),
        ),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct Slide {
    pub index: usize,
    pub texts: Vec<String>,
}

impl Slide {
    pub fn outline(&self) -> String {
        self.texts
            .iter()
            .map(|t| normalize(t))
            .filter(|t| !t.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub fn normalize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' | '\u{000b}' => out.push('\n'),
            '\u{0000}' => {}
            other => out.push(other),
        }
    }
    out
}

fn collect_slides_from_list(record: &Record, slides: &mut Vec<Slide>) {
    let mut current: Option<Slide> = None;
    for child in &record.children {
        match child.rec_type {
            RT_SLIDE_PERSIST_ATOM => {
                if let Some(slide) = current.take() {
                    slides.push(slide);
                }
                current = Some(Slide {
                    index: slides.len(),
                    texts: Vec::new(),
                });
            }
            RT_TEXT_CHARS_ATOM | RT_TEXT_BYTES_ATOM => {
                if let (Some(slide), Some(text)) = (current.as_mut(), decode_text(child)) {
                    slide.texts.push(text);
                }
            }
            _ => {
                // Text may sit inside a nested container.
                for grandchild in &child.children {
                    if matches!(grandchild.rec_type, RT_TEXT_CHARS_ATOM | RT_TEXT_BYTES_ATOM) {
                        if let (Some(slide), Some(text)) = (current.as_mut(), decode_text(grandchild))
                        {
                            slide.texts.push(text);
                        }
                    }
                }
            }
        }
    }
    if let Some(slide) = current.take() {
        slides.push(slide);
    }
}

fn find_document(records: &[Record]) -> Option<&Record> {
    for record in records {
        if record.rec_type == RT_DOCUMENT {
            return Some(record);
        }
        if let Some(found) = find_document(&record.children) {
            return Some(found);
        }
    }
    None
}

/// Collect `Slide` containers in document order.
fn collect_slide_records<'a>(records: &'a [Record], out: &mut Vec<&'a Record>) {
    for record in records {
        if record.rec_type == RT_SLIDE {
            out.push(record);
        }
        if record.is_container() {
            collect_slide_records(&record.children, out);
        }
    }
}

/// Collect every text atom inside a container, depth first, in stream order.
fn collect_text_atoms(record: &Record, out: &mut Vec<String>) {
    for child in &record.children {
        if let Some(text) = decode_text(child) {
            out.push(text);
        }
        if child.is_container() {
            collect_text_atoms(child, out);
        }
    }
}

pub fn extract_slides(stream: &[u8]) -> Result<Vec<Slide>, PptError> {
    if stream.len() < 8 {
        return Err(PptError::TooShort);
    }
    let records = parse_records(stream);
    let document = find_document(&records).ok_or(PptError::NoDocument)?;

    let mut slides = Vec::new();
    for record in &document.children {
        if record.rec_type == RT_SLIDE_LIST_WITH_TEXT && record.instance == 0 {
            collect_slides_from_list(record, &mut slides);
        }
    }

    // Fallback 1: some writers keep the text inside each Slide container
    // instead of the outline, so fill blanks from there.
    if slides.iter().any(|s| s.texts.is_empty()) {
        let mut slide_records = Vec::new();
        collect_slide_records(&document.children, &mut slide_records);
        for (index, record) in slide_records.iter().enumerate() {
            let Some(slide) = slides.get_mut(index) else {
                break;
            };
            if !slide.texts.is_empty() {
                continue;
            }
            let mut texts = Vec::new();
            collect_text_atoms(record, &mut texts);
            slide.texts = texts;
        }
    }

    // Fallback 2: no slide list at all — treat the document's own atom
    // sequence as a single slide.
    if slides.is_empty() {
        let mut slide = Slide::default();
        for record in &document.children {
            if let Some(text) = decode_text(record) {
                slide.texts.push(text);
            }
        }
        if !slide.texts.is_empty() {
            slides.push(slide);
        }
    }

    Ok(slides)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(rec_type: u16, instance: u16, version: u8, body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let ver_inst = ((instance << 4) | version as u16).to_le_bytes();
        out.extend_from_slice(&ver_inst);
        out.extend_from_slice(&rec_type.to_le_bytes());
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn parses_simple_record() {
        let bytes = record(1, 0, 0, b"abcd");
        let records = parse_records(&bytes);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].rec_type, 1);
        assert_eq!(records[0].data, b"abcd");
    }

    #[test]
    fn decodes_utf16_text_atom() {
        let body: Vec<u8> = "标题"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        let bytes = record(RT_TEXT_CHARS_ATOM, 0, 0, &body);
        let records = parse_records(&bytes);
        assert_eq!(decode_text(&records[0]).unwrap(), "标题");
    }

    #[test]
    fn rejects_short_stream() {
        assert!(matches!(extract_slides(&[0u8; 2]), Err(PptError::TooShort)));
    }
}
