//! Compound File Binary (CFB / OLE2) reader.
//!
//! Implements the container described by [MS-CFB]: header, DIFAT, FAT,
//! directory tree, mini stream and mini FAT. Format-internal streams are left
//! to the caller; this crate only knows about the container.

use std::collections::HashMap;

use serde::Serialize;

pub const SIGNATURE: [u8; 8] = [0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1];
const END_OF_CHAIN: u32 = 0xffff_fffe;
const FREE_SECTOR: u32 = 0xffff_ffff;

#[derive(Debug)]
pub enum CfbError {
    TooSmall,
    BadSignature,
    BadSectorSize,
    MissingFat,
    CyclicChain,
    TruncatedSector(u32),
    NoSuchStream(String),
}

impl std::fmt::Display for CfbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CfbError::TooSmall => write!(f, "file is smaller than a CFB header"),
            CfbError::BadSignature => write!(f, "not a compound file (bad signature)"),
            CfbError::BadSectorSize => write!(f, "unsupported sector size"),
            CfbError::MissingFat => write!(f, "missing FAT sectors"),
            CfbError::CyclicChain => write!(f, "cyclic sector chain"),
            CfbError::TruncatedSector(id) => write!(f, "sector {id} lies past end of file"),
            CfbError::NoSuchStream(name) => write!(f, "no such stream: {name}"),
        }
    }
}

impl std::error::Error for CfbError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum EntryType {
    Storage,
    Stream,
    Root,
}

impl EntryType {
    fn from_raw(value: u8) -> Option<EntryType> {
        match value {
            1 => Some(EntryType::Storage),
            2 => Some(EntryType::Stream),
            5 => Some(EntryType::Root),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            EntryType::Storage => "storage",
            EntryType::Stream => "stream",
            EntryType::Root => "root",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub index: usize,
    pub name: String,
    pub kind: EntryType,
    /// Full path such as `Root Entry/WordDocument`.
    pub path: String,
    pub size: u64,
    pub start_sector: u32,
    pub left: u32,
    pub right: u32,
    pub child: u32,
}

#[derive(Debug)]
pub struct CompoundFile {
    data: Vec<u8>,
    sector_size: usize,
    mini_sector_size: usize,
    mini_cutoff: u64,
    fat: Vec<u32>,
    mini_fat: Vec<u32>,
    entries: Vec<Entry>,
    root: Entry,
}

fn u16_at(data: &[u8], offset: usize) -> Option<u16> {
    data.get(offset..offset + 2)
        .map(|b| u16::from_le_bytes([b[0], b[1]]))
}

fn u32_at(data: &[u8], offset: usize) -> Option<u32> {
    data.get(offset..offset + 4)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

fn u64_at(data: &[u8], offset: usize) -> Option<u64> {
    data.get(offset..offset + 8)
        .map(|b| u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]))
}

impl CompoundFile {
    pub fn parse(data: Vec<u8>) -> Result<CompoundFile, CfbError> {
        if data.len() < 512 {
            return Err(CfbError::TooSmall);
        }
        if data[0..8] != SIGNATURE {
            return Err(CfbError::BadSignature);
        }

        let sector_shift = u16_at(&data, 0x1e).ok_or(CfbError::TooSmall)? as usize;
        let mini_shift = u16_at(&data, 0x20).ok_or(CfbError::TooSmall)? as usize;
        if sector_shift != 9 && sector_shift != 12 {
            return Err(CfbError::BadSectorSize);
        }
        let sector_size = 1usize << sector_shift;
        let mini_sector_size = 1usize << mini_shift;

        let fat_sector_count = u32_at(&data, 0x2c).ok_or(CfbError::TooSmall)?;
        let first_dir_sector = u32_at(&data, 0x30).ok_or(CfbError::TooSmall)?;
        let mini_cutoff = u32_at(&data, 0x38).ok_or(CfbError::TooSmall)? as u64;
        let first_mini_fat = u32_at(&data, 0x3c).ok_or(CfbError::TooSmall)?;
        let mini_fat_count = u32_at(&data, 0x40).ok_or(CfbError::TooSmall)?;
        let first_difat = u32_at(&data, 0x44).ok_or(CfbError::TooSmall)?;
        let difat_count = u32_at(&data, 0x48).ok_or(CfbError::TooSmall)?;

        let mut file = CompoundFile {
            data,
            sector_size,
            mini_sector_size,
            mini_cutoff,
            fat: Vec::new(),
            mini_fat: Vec::new(),
            entries: Vec::new(),
            root: Entry {
                index: 0,
                name: String::new(),
                kind: EntryType::Root,
                path: String::new(),
                size: 0,
                start_sector: END_OF_CHAIN,
                left: 0,
                right: 0,
                child: 0,
            },
        };

        // --- DIFAT -------------------------------------------------------
        let entries_per_sector = sector_size / 4;
        let mut difat: Vec<u32> = Vec::new();
        for i in 0..109usize {
            if let Some(value) = u32_at(&file.data, 0x4c + i * 4) {
                if value != FREE_SECTOR && value != END_OF_CHAIN {
                    difat.push(value);
                }
            }
        }
        let mut difat_sector = first_difat;
        let mut guard = 0;
        while difat_sector != END_OF_CHAIN && difat_sector != FREE_SECTOR && guard < difat_count {
            let body = file.sector(difat_sector)?;
            for i in 0..entries_per_sector - 1 {
                let value = u32_at(body, i * 4).unwrap_or(FREE_SECTOR);
                if value != FREE_SECTOR && value != END_OF_CHAIN {
                    difat.push(value);
                }
            }
            difat_sector = u32_at(body, (entries_per_sector - 1) * 4).unwrap_or(END_OF_CHAIN);
            guard += 1;
        }

        // --- FAT ---------------------------------------------------------
        if difat.is_empty() && fat_sector_count > 0 {
            return Err(CfbError::MissingFat);
        }
        for sector in difat.iter().take(fat_sector_count as usize) {
            let mut values = Vec::with_capacity(entries_per_sector);
            {
                let body = file.sector(*sector)?;
                for i in 0..entries_per_sector {
                    values.push(u32_at(body, i * 4).unwrap_or(FREE_SECTOR));
                }
            }
            file.fat.extend(values);
        }

        // --- directory ---------------------------------------------------
        let chain = file.chain(first_dir_sector)?;
        let mut dir_bytes = Vec::new();
        for sector in chain {
            dir_bytes.extend_from_slice(file.sector(sector)?);
        }
        file.read_directory(&dir_bytes)?;

        // --- mini FAT ----------------------------------------------------
        if first_mini_fat != END_OF_CHAIN && first_mini_fat != FREE_SECTOR {
            let chain = file.chain(first_mini_fat)?;
            for sector in chain.iter().take(mini_fat_count as usize) {
                let mut values = Vec::with_capacity(entries_per_sector);
                {
                    let body = file.sector(*sector)?;
                    for i in 0..entries_per_sector {
                        values.push(u32_at(body, i * 4).unwrap_or(FREE_SECTOR));
                    }
                }
                file.mini_fat.extend(values);
            }
        }

        Ok(file)
    }

    fn sector(&self, id: u32) -> Result<&[u8], CfbError> {
        let offset = (id as usize + 1) * self.sector_size;
        self.data
            .get(offset..offset + self.sector_size)
            .ok_or(CfbError::TruncatedSector(id))
    }

    fn chain(&self, start: u32) -> Result<Vec<u32>, CfbError> {
        let mut result = Vec::new();
        let mut current = start;
        let mut guard = 0usize;
        while current != END_OF_CHAIN && current != FREE_SECTOR {
            result.push(current);
            let next = *self
                .fat
                .get(current as usize)
                .ok_or(CfbError::CyclicChain)?;
            if next == current || result.len() > self.fat.len() + 1 {
                return Err(CfbError::CyclicChain);
            }
            current = next;
            guard += 1;
            if guard > 1_000_000 {
                return Err(CfbError::CyclicChain);
            }
        }
        Ok(result)
    }

    fn mini_chain(&self, start: u32) -> Result<Vec<u32>, CfbError> {
        let mut result = Vec::new();
        let mut current = start;
        while current != END_OF_CHAIN && current != FREE_SECTOR {
            result.push(current);
            let next = *self
                .mini_fat
                .get(current as usize)
                .ok_or(CfbError::CyclicChain)?;
            if next == current {
                return Err(CfbError::CyclicChain);
            }
            current = next;
            if result.len() > 1_000_000 {
                return Err(CfbError::CyclicChain);
            }
        }
        Ok(result)
    }

    fn read_directory(&mut self, bytes: &[u8]) -> Result<(), CfbError> {
        let count = bytes.len() / 128;
        let mut raw: Vec<(String, EntryType, u64, u32, u32, u32, u32)> = Vec::with_capacity(count);

        for index in 0..count {
            let base = index * 128;
            let name_len = u16_at(bytes, base + 0x40).unwrap_or(0) as usize;
            let mut name = String::new();
            if name_len >= 2 {
                let chars = (name_len / 2).saturating_sub(1).min(31);
                let mut buffer = Vec::with_capacity(chars);
                for i in 0..chars {
                    let lo = bytes[base + i * 2];
                    let hi = bytes[base + i * 2 + 1];
                    let code = u16::from_le_bytes([lo, hi]);
                    if code == 0 {
                        break;
                    }
                    buffer.push(code);
                }
                name = String::from_utf16_lossy(&buffer);
            }
            let kind = EntryType::from_raw(bytes[base + 0x42]).unwrap_or(EntryType::Storage);
            let left = u32_at(bytes, base + 0x44).unwrap_or(FREE_SECTOR);
            let right = u32_at(bytes, base + 0x48).unwrap_or(FREE_SECTOR);
            let child = u32_at(bytes, base + 0x4c).unwrap_or(FREE_SECTOR);
            let start_sector = u32_at(bytes, base + 0x74).unwrap_or(END_OF_CHAIN);
            let size = u64_at(bytes, base + 0x78).unwrap_or(0);
            raw.push((name, kind, size, start_sector, left, right, child));
        }

        let mut entries = Vec::new();
        for (index, (name, kind, size, start_sector, left, right, child)) in
            raw.iter().enumerate()
        {
            entries.push(Entry {
                index,
                name: name.clone(),
                kind: *kind,
                path: String::new(),
                size: *size,
                start_sector: *start_sector,
                left: *left,
                right: *right,
                child: *child,
            });
        }

        if let Some(root) = entries.first().cloned() {
            self.root = root;
        }

        // Walk the red-black sibling trees to build stable paths.
        let mut paths: HashMap<usize, String> = HashMap::new();
        paths.insert(0, String::new());
        let mut stack = vec![(self.root.child, String::new())];
        let mut guard = 0;
        while let Some((id, prefix)) = stack.pop() {
            guard += 1;
            if guard > entries.len() * 4 || id == FREE_SECTOR || (id as usize) >= entries.len() {
                continue;
            }
            let entry = &entries[id as usize];
            let path = if prefix.is_empty() {
                entry.name.clone()
            } else {
                format!("{prefix}/{}", entry.name)
            };
            paths.insert(id as usize, path.clone());
            stack.push((entry.left, prefix.clone()));
            stack.push((entry.right, prefix));
            if entry.child != FREE_SECTOR {
                stack.push((entry.child, path));
            }
        }
        for (index, path) in paths {
            if let Some(entry) = entries.get_mut(index) {
                entry.path = path;
            }
        }

        self.entries = entries;
        Ok(())
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn root(&self) -> &Entry {
        &self.root
    }

    pub fn mini_stream(&self, entry: &Entry) -> Result<Vec<u8>, CfbError> {
        let chain = self.chain(self.root.start_sector)?;
        let mut mini = Vec::new();
        for sector in chain {
            mini.extend_from_slice(self.sector(sector)?);
        }
        let mut out = Vec::new();
        if entry.size == 0 {
            return Ok(out);
        }
        for id in self.mini_chain(entry.start_sector)? {
            let offset = id as usize * self.mini_sector_size;
            if offset + self.mini_sector_size <= mini.len() {
                out.extend_from_slice(&mini[offset..offset + self.mini_sector_size]);
            }
            if out.len() as u64 >= entry.size {
                break;
            }
        }
        out.truncate(entry.size as usize);
        Ok(out)
    }

    pub fn read_stream(&self, entry: &Entry) -> Result<Vec<u8>, CfbError> {
        if entry.size < self.mini_cutoff && entry.kind == EntryType::Stream {
            return self.mini_stream(entry);
        }
        let mut out = Vec::new();
        for sector in self.chain(entry.start_sector)? {
            out.extend_from_slice(self.sector(sector)?);
        }
        out.truncate(entry.size as usize);
        Ok(out)
    }

    pub fn stream_by_path(&self, path: &str) -> Result<Vec<u8>, CfbError> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.path.eq_ignore_ascii_case(path))
            .ok_or_else(|| CfbError::NoSuchStream(path.to_string()))?;
        self.read_stream(entry)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_plain_bytes() {
        assert!(CompoundFile::parse(vec![0u8; 600]).is_err());
    }

    #[test]
    fn detects_signature() {
        let mut data = vec![0u8; 600];
        data[0..8].copy_from_slice(&SIGNATURE);
        data[0x1e..0x20].copy_from_slice(&9u16.to_le_bytes());
        data[0x20..0x22].copy_from_slice(&6u16.to_le_bytes());
        let result = CompoundFile::parse(data);
        assert!(!matches!(result, Err(CfbError::BadSignature)));
    }
}
