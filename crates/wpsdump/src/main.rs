//! `wpsdump` — inspect WPS / MS Office compound files.
//!
//! Usage:
//!   wpsdump list <file>
//!   wpsdump stream <file> <stream-path>
//!   wpsdump detect <file>

use std::process::ExitCode;

use cfb_reader::CompoundFile;

const USAGE: &str = "\
wpsdump - compound document inspector

USAGE:
    wpsdump list <file>
    wpsdump stream <file> <stream-path> [bytes]
    wpsdump detect <file>
    wpsdump text <file> [--raw]
    wpsdump sheet <file> [sheet-index] [max-rows]
    wpsdump slides <file> [max-slides]
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || args[0] == "-h" || args[0] == "--help" {
        print!("{USAGE}");
        return ExitCode::SUCCESS;
    }

    match args[0].as_str() {
        "list" => with_file(&args[1..], |file| {
            for entry in file.entries() {
                println!(
                    "{:<8} {:>10}  {}",
                    entry.kind.as_str(),
                    entry.size,
                    entry.path
                );
            }
        }),
        "detect" => with_file(&args[1..], |file| {
            let names: Vec<String> = file
                .entries()
                .iter()
                .filter(|e| e.kind.as_str() == "stream")
                .map(|e| e.name.to_ascii_lowercase())
                .collect();
            let has = |needle: &str| names.iter().any(|n| n == needle);
            let kind = if has("worddocument") {
                "MS Word 97-2003 (.doc)"
            } else if has("workbook") || has("book") {
                "MS Excel 97-2003 (.xls)"
            } else if has("powerpoint document") {
                "MS PowerPoint 97-2003 (.ppt)"
            } else if has("wpsdoc") || has("kso") || has("content") {
                "WPS 专有格式"
            } else {
                "未知复合文档"
            };
            println!("{}: {}", args[1], kind);
            println!("  streams: {}", names.len());
        }),
        "stream" => {
            if args.len() < 3 {
                eprintln!("stream: need <file> <stream-path>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let Ok(file) = CompoundFile::parse(data) else {
                eprintln!("{}: not a compound file", args[1]);
                return ExitCode::from(2);
            };
            let limit = args
                .get(3)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(256);
            match file.stream_by_path(&args[2]) {
                Ok(stream) => {
                    println!("{}: {} bytes", args[2], stream.len());
                    print_hex(&stream, limit);
                }
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(2);
                }
            }
        }
        "text" => {
            if args.len() < 2 {
                eprintln!("text: need <file>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let raw = args.iter().any(|a| a == "--raw");
            match text_command(data, raw) {
                Ok(text) => println!("{text}"),
                Err(err) => {
                    eprintln!("{}: {err}", args[1]);
                    return ExitCode::from(2);
                }
            }
        }
        "fib" => {
            if args.len() < 2 {
                eprintln!("fib: need <file>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let file = match CompoundFile::parse(data) {
                Ok(file) => file,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(2);
                }
            };
            let word = match file.stream_by_path("WordDocument") {
                Ok(stream) => stream,
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::from(2);
                }
            };
            match msdoc_text::parse_fib(&word) {
                Ok(fib) => {
                    println!("ident      : 0x{:04x}", fib.ident);
                    println!("nFib       : {}", fib.n_fib);
                    println!("flags      : 0x{:04x} (1Table={})", fib.flags, fib.uses_1table());
                    println!("fcMin      : 0x{:x}", fib.fc_min);
                    println!("fcMac      : 0x{:x}", fib.fc_mac);
                    println!("fcClx      : 0x{:x}", fib.fc_clx);
                    println!("lcbClx     : {}", fib.lcb_clx);
                    let table_name = if fib.uses_1table() { "1Table" } else { "0Table" };
                    if let Ok(table) = file.stream_by_path(table_name) {
                        match msdoc_text::pieces(&word, &table, &fib) {
                            Ok(pieces) => {
                                println!("pieces     : {}", pieces.len());
                                for piece in pieces.iter().take(5) {
                                    println!(
                                        "  cp {}..{} fc 0x{:x} compressed={}",
                                        piece.cp_start, piece.cp_end, piece.file_offset, piece.compressed
                                    );
                                }
                            }
                            Err(err) => println!("pieces     : {err}"),
                        }
                    } else {
                        println!("table      : missing {table_name}");
                    }
                }
                Err(err) => eprintln!("{err}"),
            }
        }
        "sheet" => {
            if args.len() < 2 {
                eprintln!("sheet: need <file>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let index = args.get(2).and_then(|v| v.parse::<usize>().ok());
            let max_rows = args
                .get(3)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(40);
            match sheet_command(data, index, max_rows) {
                Ok(()) => {}
                Err(err) => {
                    eprintln!("{}: {err}", args[1]);
                    return ExitCode::from(2);
                }
            }
        }
        "slides" => {
            if args.len() < 2 {
                eprintln!("slides: need <file>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let max = args
                .get(2)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(50);
            match slides_command(data, max) {
                Ok(()) => {}
                Err(err) => {
                    eprintln!("{}: {err}", args[1]);
                    return ExitCode::from(2);
                }
            }
        }
        "records" => {
            if args.len() < 2 {
                eprintln!("records: need <file>");
                return ExitCode::from(2);
            }
            let Ok(data) = std::fs::read(&args[1]) else {
                eprintln!("cannot read {}", args[1]);
                return ExitCode::from(2);
            };
            let max_depth = args
                .get(2)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(3);
            match records_command(data, max_depth) {
                Ok(()) => {}
                Err(err) => {
                    eprintln!("{}: {err}", args[1]);
                    return ExitCode::from(2);
                }
            }
        }
        other => {
            eprintln!("unknown command: {other}");
            print!("{USAGE}");
            return ExitCode::from(2);
        }
    }

    ExitCode::SUCCESS
}

fn with_file(args: &[String], action: impl FnOnce(&CompoundFile)) {
    let Some(path) = args.first() else {
        eprintln!("missing file");
        return;
    };
    let Ok(data) = std::fs::read(path) else {
        eprintln!("cannot read {path}");
        return;
    };
    match CompoundFile::parse(data) {
        Ok(file) => action(&file),
        Err(err) => eprintln!("{path}: {err}"),
    }
}

fn text_command(data: Vec<u8>, raw: bool) -> Result<String, String> {
    let file = CompoundFile::parse(data).map_err(|e| e.to_string())?;
    let word = file
        .stream_by_path("WordDocument")
        .map_err(|_| "no WordDocument stream (not a .doc/.wps)".to_string())?;
    let fib = msdoc_text::parse_fib(&word).map_err(|e| e.to_string())?;
    let table_name = if fib.uses_1table() { "1Table" } else { "0Table" };
    let table = file
        .stream_by_path(table_name)
        .map_err(|_| format!("no {table_name} stream"))?;
    let text = msdoc_text::extract_text(&word, &table).map_err(|e| e.to_string())?;
    Ok(if raw {
        text
    } else {
        msdoc_text::normalize(&text)
    })
}

fn sheet_command(data: Vec<u8>, index: Option<usize>, max_rows: usize) -> Result<(), String> {
    let file = CompoundFile::parse(data).map_err(|e| e.to_string())?;
    let workbook = file
        .stream_by_path("Workbook")
        .or_else(|_| file.stream_by_path("Book"))
        .map_err(|_| "no Workbook stream (not a .xls/.et)".to_string())?;
    let sheets = biff8::read_workbook(&workbook).map_err(|e| e.to_string())?;

    match index {
        None => {
            println!("{} sheet(s):", sheets.len());
            for (i, sheet) in sheets.iter().enumerate() {
                println!(
                    "  [{i}] {:<24} {} cell(s), {} row(s) x {} col(s)",
                    sheet.name,
                    sheet.cells.len(),
                    sheet.rows(),
                    sheet.columns()
                );
            }
        }
        Some(i) => {
            let sheet = sheets
                .get(i)
                .ok_or_else(|| format!("sheet index {i} out of range (0..{})", sheets.len()))?;
            println!("# {} ({} cells)", sheet.name, sheet.cells.len());
            let rows = sheet.rows().min(max_rows as u32);
            let columns = sheet.columns();
            for row in 0..rows {
                let mut line = String::new();
                for column in 0..columns {
                    if column > 0 {
                        line.push('\t');
                    }
                    if let Some(value) = sheet.get(row, column) {
                        line.push_str(&value.as_text());
                    }
                }
                println!("{line}");
            }
            if sheet.rows() > rows {
                println!("... ({} more row(s))", sheet.rows() - rows);
            }
        }
    }
    Ok(())
}

fn slides_command(data: Vec<u8>, max_slides: usize) -> Result<(), String> {
    let file = CompoundFile::parse(data).map_err(|e| e.to_string())?;
    let stream = file
        .stream_by_path("PowerPoint Document")
        .map_err(|_| "no PowerPoint Document stream (not a .ppt/.dps)".to_string())?;
    let slides = msppt::extract_slides(&stream).map_err(|e| e.to_string())?;
    println!("{} slide(s):", slides.len());
    for slide in slides.iter().take(max_slides) {
        let outline = slide.outline();
        if outline.trim().is_empty() {
            println!("  [{}] (no text)", slide.index + 1);
        } else {
            println!("  [{}]", slide.index + 1);
            for line in outline.lines() {
                println!("      {line}");
            }
        }
    }
    if slides.len() > max_slides {
        println!("  ... {} more slide(s)", slides.len() - max_slides);
    }
    Ok(())
}

fn records_command(data: Vec<u8>, max_depth: usize) -> Result<(), String> {
    let file = CompoundFile::parse(data).map_err(|e| e.to_string())?;
    let stream = file
        .stream_by_path("PowerPoint Document")
        .map_err(|_| "no PowerPoint Document stream".to_string())?;
    let records = msppt::parse_records(&stream);
    fn walk(records: &[msppt::Record], depth: usize, max_depth: usize) {
        for record in records {
            if depth > max_depth {
                return;
            }
            println!(
                "{}{} instance={} ver=0x{:x} len={}",
                "  ".repeat(depth),
                record.rec_type,
                record.instance,
                record.version,
                record.data.len()
            );
            if record.is_container() {
                walk(&record.children, depth + 1, max_depth);
            }
        }
    }
    walk(&records, 0, max_depth);
    Ok(())
}

fn print_hex(data: &[u8], limit: usize) {
    for (row, chunk) in data.chunks(16).take(limit / 16 + 1).enumerate() {
        let hex: String = chunk.iter().map(|b| format!("{b:02x} ")).collect();
        let ascii: String = chunk
            .iter()
            .map(|b| {
                if b.is_ascii_graphic() || *b == b' ' {
                    *b as char
                } else {
                    '.'
                }
            })
            .collect();
        println!("{:08x}  {:<48} {}", row * 16, hex, ascii);
    }
}
