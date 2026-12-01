//! Bounded, local text extraction. PDF page numbers are physical pages;
//! flow documents deliberately use sections, never invented print pagination.
use super::{check_cancel, Page, MAX_BYTES, MAX_PAGES, MAX_TEXT_BYTES};
use quick_xml::{events::Event, Reader};
use std::{fs, io::Read, path::Path, sync::atomic::AtomicBool};

pub fn extract(
    path: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(usize, usize),
) -> Result<(String, Vec<Page>, Vec<u8>), String> {
    check_cancel(cancel)?;
    let meta = fs::metadata(path).map_err(|_| "The file could not be read.".to_string())?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return Err("Use a file of 25 MB or less.".into());
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(|e| e.to_string())?
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Use a file of 25 MB or less.".into());
    }
    check_cancel(cancel)?;
    let kind = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let pages = match kind.as_str() {
        "pdf" => {
            let doc = lopdf::Document::load_mem(&bytes).map_err(|_| {
                "This PDF could not be read. Try an unencrypted, text-based PDF.".to_string()
            })?;
            if doc.is_encrypted() {
                return Err(
                    "Password-protected PDFs are not supported. Save an unlocked copy.".into(),
                );
            }
            let page_ids = doc.get_pages();
            if page_ids.len() > MAX_PAGES {
                return Err(
                    "This PDF has more than 200 pages. Split it into smaller files.".into(),
                );
            }
            let mut pages = Vec::new();
            let mut total = 0;
            for n in page_ids.keys() {
                check_cancel(cancel)?;
                let text = match doc.extract_text_with_limit(&[*n], MAX_TEXT_BYTES) {
                    Ok(text) => text,
                    Err(lopdf::Error::Decompress(lopdf::DecompressError::MemoryLimitExceeded { .. })) => return Err("PDF page content exceeds the size limit. Split this file.".into()),
                    Err(_) => { progress(*n as usize, page_ids.len()); continue; }
                };
                total += text.len();
                if total > MAX_TEXT_BYTES {
                    return Err("Extracted text exceeds 4 MB. Split this file.".into());
                }
                pages.push(Page {
                    number: *n as usize,
                    text,
                });
                progress(*n as usize, page_ids.len());
            }
            pages
        }
        "docx" => {
            let mut zip = zip::ZipArchive::new(std::io::Cursor::new(&bytes)).map_err(|_| {
                "This Word file could not be read. Use an unencrypted .docx file.".to_string()
            })?;
            let mut xml = String::new();
            let file = zip
                .by_name("word/document.xml")
                .map_err(|_| "This file has no Word document text.".to_string())?;
            file.take((MAX_TEXT_BYTES + 1) as u64)
                .read_to_string(&mut xml)
                .map_err(|_| "The Word text could not be read.".to_string())?;
            if xml.len() > MAX_TEXT_BYTES {
                return Err("Word document text exceeds 4 MB. Split this file.".into());
            }
            sections(&word_text(&xml, cancel)?, cancel, &mut progress)?
        }
        kind if super::text_extension(kind) => {
            let text = std::str::from_utf8(&bytes)
                .map_err(|_| "Save this text file as UTF-8 and try again.".to_string())?;
            if text.contains('\0') {
                return Err("This is a binary file. Use UTF-8 text.".into());
            }
            if bytes.len() > MAX_TEXT_BYTES {
                return Err("Text exceeds 4 MB. Split this file.".into());
            }
            sections(text, cancel, &mut progress)?
        }
        "doc" => return Err("Save older .doc files as Word .docx, then add them again.".into()),
        _ => return Err("Use PDF, Word (.docx), CSV, text, code, or PNG/JPEG/WebP images.".into()),
    };
    if !pages.iter().any(|p| !p.text.trim().is_empty()) {
        return Err("No readable text found. Scanned PDFs need OCR before you add them.".into());
    }
    Ok((kind, pages, bytes))
}

fn sections(
    text: &str,
    cancel: &AtomicBool,
    progress: &mut impl FnMut(usize, usize),
) -> Result<Vec<Page>, String> {
    // 80 lines or 4,000 characters per section; explicit page breaks kept.
    let mut pages = Vec::new();
    let mut current = String::new();
    let mut lines = 0;
    for part in text.split_inclusive(['\n', '\u{c}']) {
        check_cancel(cancel)?;
        for ch in part.chars() {
            if ch == '\u{c}' || current.len() >= 4_000 && ch.is_whitespace() || lines >= 80 {
                pages.push(Page {
                    number: pages.len() + 1,
                    text: std::mem::take(&mut current),
                });
                lines = 0;
                if pages.len() >= MAX_PAGES {
                    return Err(
                        "This file has more than 200 text sections. Split it into smaller files."
                            .into(),
                    );
                }
            }
            if ch != '\u{c}' {
                current.push(ch);
            }
            if ch == '\n' {
                lines += 1;
            }
        }
    }
    if !current.is_empty() {
        pages.push(Page {
            number: pages.len() + 1,
            text: current,
        });
    }
    progress(pages.len(), pages.len());
    Ok(pages)
}

fn word_text(xml: &str, cancel: &AtomicBool) -> Result<String, String> {
    let mut reader = Reader::from_str(xml);
    let mut out = String::new();
    let mut in_text = false;
    loop {
        check_cancel(cancel)?;
        match reader
            .read_event()
            .map_err(|_| "The Word document XML is damaged.".to_string())?
        {
            Event::Start(e) => {
                if e.local_name().as_ref() == b"t" {
                    in_text = true;
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                b"t" => in_text = false,
                b"p" => out.push('\n'),
                b"tc" => out.push('\t'),
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                b"tab" => out.push('\t'),
                b"br" => out.push('\n'),
                _ => {}
            },
            Event::Text(e) if in_text => out.push_str(
                &quick_xml::escape::unescape(&e.decode().map_err(|e| e.to_string())?)
                    .map_err(|e| e.to_string())?,
            ),
            Event::GeneralRef(e) if in_text => {
                let name = e.decode().map_err(|e| e.to_string())?;
                out.push_str(
                    &quick_xml::escape::unescape(&format!("&{name};"))
                        .map_err(|e| e.to_string())?,
                );
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(out)
}
