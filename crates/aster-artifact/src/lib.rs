//! Artifact data limits and independent password verification for published snapshots.
use anyhow::{Result, ensure};
use aster_protocol::{Format, Shape};
use ring::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use std::io::{Cursor, Read, Write};
use std::num::NonZeroU32;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OfficeFormat {
    Docx,
    Xlsx,
    Pptx,
}

impl OfficeFormat {
    pub const fn extension(self) -> &'static str {
        match self {
            Self::Docx => "docx",
            Self::Xlsx => "xlsx",
            Self::Pptx => "pptx",
        }
    }
}

/// Build a small, standards-shaped OOXML package from the artifact's native content.
/// Spreadsheet values are inline strings, so user text is never interpreted as formulas.
pub fn office_export(format: OfficeFormat, title: &str, content: &str) -> Result<Vec<u8>> {
    ensure!(
        content.len() <= 1024 * 1024 && !content.contains('\0'),
        "invalid artifact content"
    );
    ensure!(
        format != OfficeFormat::Pptx || content.split("\n---\n").count() <= 256,
        "幻灯片最多导出 256 页"
    );
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let files = match format {
        OfficeFormat::Docx => docx_files(title, content)
            .into_iter()
            .map(|(path, body)| (path.to_owned(), body))
            .collect(),
        OfficeFormat::Xlsx => xlsx_files(title, content)?
            .into_iter()
            .map(|(path, body)| (path.to_owned(), body))
            .collect(),
        OfficeFormat::Pptx => pptx_files(title, content),
    };
    for (path, body) in files {
        writer.start_file(path, options)?;
        writer.write_all(body.as_bytes())?;
    }
    Ok(writer.finish()?.into_inner())
}

/// Package named byte entries into a deflated zip archive.
pub fn zip_entries(entries: &[(String, Vec<u8>)]) -> Result<Vec<u8>> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    let mut seen = std::collections::BTreeSet::new();
    for (path, body) in entries {
        ensure!(
            !path.is_empty()
                && !path.starts_with('/')
                && !path.contains('\\')
                && !path
                    .split('/')
                    .any(|part| part.is_empty() || part == "." || part == ".."),
            "invalid zip entry path"
        );
        ensure!(seen.insert(path.as_str()), "duplicate zip entry path");
        writer.start_file(path.as_str(), options)?;
        writer.write_all(body)?;
    }
    Ok(writer.finish()?.into_inner())
}

/// Extract bounded, inert text from an Office package for a read-only preview.
/// No relationship targets are followed, and macro or external-link packages are rejected.
pub fn office_preview(extension: &str, bytes: &[u8]) -> Result<String> {
    ensure!(
        bytes.len() <= 16 * 1024 * 1024,
        "Office 文件超过 16 MiB 预览上限"
    );
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    ensure!(archive.len() <= 512, "Office 文件包含过多归档成员");
    let mut names = Vec::with_capacity(archive.len());
    let mut total = 0u64;
    for index in 0..archive.len() {
        let file = archive.by_index(index)?;
        let name = file.name().to_owned();
        ensure!(
            !name.is_empty()
                && !name.starts_with('/')
                && !name.contains('\\')
                && !name.split('/').next().unwrap_or_default().contains(':')
                && !name
                    .trim_end_matches('/')
                    .split('/')
                    .any(|part| part == ".." || part == "." || part.is_empty()),
            "Office 文件包含不安全归档路径"
        );
        let lower = name.to_ascii_lowercase();
        ensure!(
            !lower.contains("vbaproject")
                && !lower.contains("/embeddings/")
                && !lower.contains("activex")
                && !lower.contains("externallinks"),
            "包含宏或外部嵌入内容的 Office 文件不能预览"
        );
        ensure!(file.size() <= 4 * 1024 * 1024, "Office XML 成员超过 4 MiB");
        total = total.saturating_add(file.size());
        names.push(name);
    }
    ensure!(total <= 16 * 1024 * 1024, "Office 解压后内容超过 16 MiB");
    for name in names.iter().filter(|name| name.ends_with(".rels")) {
        let relationship = read_member(&mut archive, name)?;
        ensure!(
            !has_external_target(&relationship)?,
            "包含外部链接的 Office 文件不能预览"
        );
    }
    let extension = extension.to_ascii_lowercase();
    let mut output = match extension.as_str() {
        "docx" => {
            let xml = read_member(&mut archive, "word/document.xml")?;
            format_xml_text(&xml, "w:t", "")?
        }
        "xlsx" => {
            let shared = if names.iter().any(|name| name == "xl/sharedStrings.xml") {
                let xml = read_member(&mut archive, "xl/sharedStrings.xml")?;
                shared_strings(&xml)?
            } else {
                Vec::new()
            };
            let mut sheets: Vec<_> = names
                .iter()
                .filter(|name| name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml"))
                .cloned()
                .collect();
            sheets.sort_by_key(|path| part_number(path, "xl/worksheets/sheet"));
            ensure!(
                !sheets.is_empty() && sheets.len() <= 32,
                "工作簿工作表数量无效"
            );
            let mut text = String::new();
            for (index, path) in sheets.iter().enumerate() {
                let xml = read_member(&mut archive, path)?;
                let cells = sheet_rows(&xml, &shared)?;
                text.push_str(&format!("工作表 {}\n", index + 1));
                text.push_str(&cells);
                text.push('\n');
                ensure!(text.len() <= 1024 * 1024, "工作簿预览超过 1 MiB");
            }
            text
        }
        "pptx" => {
            let mut slides: Vec<_> = names
                .iter()
                .filter(|name| name.starts_with("ppt/slides/slide") && name.ends_with(".xml"))
                .cloned()
                .collect();
            slides.sort_by_key(|path| part_number(path, "ppt/slides/slide"));
            ensure!(!slides.is_empty() && slides.len() <= 256, "幻灯片数量无效");
            let mut text = String::new();
            for (index, path) in slides.iter().enumerate() {
                let xml = read_member(&mut archive, path)?;
                text.push_str(&format!(
                    "第 {} 页\n{}\n",
                    index + 1,
                    format_xml_text(&xml, "a:t", "")?
                ));
                ensure!(text.len() <= 1024 * 1024, "幻灯片预览超过 1 MiB");
            }
            text
        }
        _ => anyhow::bail!("不支持此 Office 文件类型"),
    };
    output.truncate(output.floor_char_boundary(1024 * 1024));
    Ok(output)
}

fn part_number(path: &str, prefix: &str) -> u32 {
    path.strip_prefix(prefix)
        .and_then(|rest| rest.strip_suffix(".xml"))
        .and_then(|number| number.parse().ok())
        .unwrap_or(u32::MAX)
}

fn has_external_target(bytes: &[u8]) -> Result<bool> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(bytes);
    let mut buffer = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(element) | Event::Empty(element) => {
                for attribute in element.attributes().flatten() {
                    if attribute.key.as_ref().ends_with(b"TargetMode")
                        && attribute
                            .normalized_value(quick_xml::XmlVersion::Implicit1_0)?
                            .eq_ignore_ascii_case("external")
                    {
                        return Ok(true);
                    }
                }
            }
            Event::DocType(_) => anyhow::bail!("Office XML 不允许文档类型声明"),
            Event::Eof => return Ok(false),
            _ => (),
        }
        buffer.clear();
    }
}

fn read_member(archive: &mut ZipArchive<Cursor<&[u8]>>, name: &str) -> Result<Vec<u8>> {
    let file = archive.by_name(name)?;
    ensure!(file.size() <= 4 * 1024 * 1024, "Office XML 成员超过 4 MiB");
    let mut bytes = Vec::with_capacity(file.size() as usize);
    file.take(4 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 4 * 1024 * 1024, "Office XML 成员超过 4 MiB");
    Ok(bytes)
}

fn xml_text(bytes: &[u8]) -> Result<Vec<(String, String)>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut result = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(element) => {
                stack.push(String::from_utf8_lossy(element.name().as_ref()).into_owned())
            }
            Event::Empty(element) => {
                let name = String::from_utf8_lossy(element.name().as_ref()).into_owned();
                result.push((name, String::new()));
            }
            Event::Text(text) => {
                if let Some(name) = stack.last() {
                    let decoded = text.decode()?;
                    result.push((
                        name.clone(),
                        quick_xml::escape::unescape(&decoded)?.into_owned(),
                    ));
                }
            }
            Event::GeneralRef(reference) => {
                if let Some(name) = stack.last() {
                    result.push((name.clone(), decode_xml_reference(&reference)?));
                }
            }
            Event::End(_) => {
                stack.pop();
            }
            Event::Eof => break,
            Event::DocType(_) => anyhow::bail!("Office XML 不允许文档类型声明"),
            _ => (),
        }
        buffer.clear();
    }
    Ok(result)
}

fn decode_xml_reference(reference: &quick_xml::events::BytesRef<'_>) -> Result<String> {
    if let Some(character) = reference.resolve_char_ref()? {
        return Ok(character.to_string());
    }
    Ok(match reference.decode()?.as_ref() {
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "apos" => "'",
        "quot" => "\"",
        _ => anyhow::bail!("Office XML 包含未知实体引用"),
    }
    .to_owned())
}

fn format_xml_text(bytes: &[u8], node: &str, separator: &str) -> Result<String> {
    let mut output = String::new();
    for (name, value) in xml_text(bytes)? {
        if name.rsplit(':').next() == Some(node.rsplit(':').next().unwrap_or(node)) {
            output.push_str(&value);
            output.push_str(separator);
        }
    }
    Ok(output)
}

fn shared_strings(bytes: &[u8]) -> Result<Vec<String>> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut inside = false;
    let mut current = String::new();
    let mut strings = Vec::new();
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(element) if element.name().as_ref().ends_with(b"si") => {
                inside = true;
                current.clear();
            }
            Event::Text(text) if inside => {
                let decoded = text.decode()?;
                current.push_str(&quick_xml::escape::unescape(&decoded)?);
            }
            Event::GeneralRef(reference) if inside => {
                current.push_str(&decode_xml_reference(&reference)?);
            }
            Event::End(element) if element.name().as_ref().ends_with(b"si") => {
                strings.push(std::mem::take(&mut current));
                inside = false;
            }
            Event::DocType(_) => anyhow::bail!("Office XML 不允许文档类型声明"),
            Event::Eof => break,
            _ => (),
        }
        buffer.clear();
    }
    ensure!(strings.len() <= 1_000_000, "共享字符串数量过多");
    Ok(strings)
}

fn sheet_rows(bytes: &[u8], shared: &[String]) -> Result<String> {
    use quick_xml::events::Event;
    let mut reader = quick_xml::Reader::from_reader(bytes);
    reader.config_mut().trim_text(false);
    let mut buffer = Vec::new();
    let mut in_row = false;
    let mut in_cell = false;
    let mut kind = String::new();
    let mut value = String::new();
    let mut row = Vec::new();
    let mut output = String::new();
    let mut row_count = 0usize;
    loop {
        match reader.read_event_into(&mut buffer)? {
            Event::Start(element) if element.name().as_ref().ends_with(b"row") => {
                in_row = true;
                row.clear();
            }
            Event::Start(element) if element.name().as_ref().ends_with(b"c") => {
                in_cell = true;
                kind.clear();
                value.clear();
                for attribute in element.attributes().flatten() {
                    if attribute.key.as_ref() == b"t" {
                        kind = String::from_utf8_lossy(attribute.value.as_ref()).into_owned();
                    }
                }
            }
            Event::Text(text) if in_cell => {
                let decoded = text.decode()?;
                value.push_str(&quick_xml::escape::unescape(&decoded)?);
            }
            Event::GeneralRef(reference) if in_cell => {
                value.push_str(&decode_xml_reference(&reference)?);
            }
            Event::End(element) if element.name().as_ref().ends_with(b"c") && in_cell => {
                let cell = if kind == "s" {
                    value
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| shared.get(index))
                        .cloned()
                        .unwrap_or_default()
                } else {
                    value.clone()
                };
                ensure!(cell.len() <= 64 * 1024, "单元格超过 64 KiB");
                row.push(cell);
                in_cell = false;
            }
            Event::End(element) if element.name().as_ref().ends_with(b"row") && in_row => {
                ensure!(row.len() <= 256, "行列数超过预览上限");
                output.push_str(&row.join("\t"));
                output.push('\n');
                row_count += 1;
                ensure!(row_count <= 10_000, "工作表超过 10000 行");
                in_row = false;
            }
            Event::DocType(_) => anyhow::bail!("Office XML 不允许文档类型声明"),
            Event::Eof => break,
            _ => (),
        }
        buffer.clear();
    }
    Ok(output)
}

fn xml(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c == '\n' || c == '\r' || c == '\t' || !c.is_control() => out.push(c),
            _ => out.push('\u{fffd}'),
        }
    }
    out
}

fn docx_files(title: &str, content: &str) -> Vec<(&'static str, String)> {
    let paragraphs = std::iter::once(title)
        .chain(content.lines())
        .map(|line| {
            format!(
                "<w:p><w:r><w:t xml:space=\"preserve\">{}</w:t></w:r></w:p>",
                xml(line)
            )
        })
        .collect::<String>();
    vec![
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>".into()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"word/document.xml\"/></Relationships>".into()),
        ("word/document.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><w:document xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"><w:body>{paragraphs}<w:sectPr/></w:body></w:document>")),
    ]
}

fn xlsx_files(_title: &str, content: &str) -> Result<Vec<(&'static str, String)>> {
    let mut reader = csv::ReaderBuilder::new()
        .has_headers(false)
        .flexible(true)
        .from_reader(content.as_bytes());
    let mut rows = String::new();
    for (ri, row) in reader.records().enumerate() {
        ensure!(ri < 10_000, "sheet row limit exceeded");
        rows.push_str(&format!("<row r=\"{}\">", ri + 1));
        for (ci, cell) in row?.iter().enumerate() {
            ensure!(ci < 256, "sheet column limit exceeded");
            let mut n = ci + 1;
            let mut col = String::new();
            while n > 0 {
                n -= 1;
                col.insert(0, (b'A' + (n % 26) as u8) as char);
                n /= 26;
            }
            rows.push_str(&format!(
                "<c r=\"{col}{}\" t=\"inlineStr\"><is><t xml:space=\"preserve\">{}</t></is></c>",
                ri + 1,
                xml(cell)
            ));
        }
        rows.push_str("</row>");
    }
    Ok(vec![
        ("[Content_Types].xml", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/xl/workbook.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml\"/><Override PartName=\"/xl/worksheets/sheet1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/></Types>".into()),
        ("_rels/.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"xl/workbook.xml\"/></Relationships>".into()),
        ("xl/workbook.xml", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><workbook xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><sheets><sheet name=\"Sheet1\" sheetId=\"1\" r:id=\"rId1\"/></sheets></workbook>".into()),
        ("xl/_rels/workbook.xml.rels", "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet1.xml\"/></Relationships>".into()),
        ("xl/worksheets/sheet1.xml", format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><worksheet xmlns=\"http://schemas.openxmlformats.org/spreadsheetml/2006/main\"><sheetData>{rows}</sheetData></worksheet>")),
    ])
}

fn pptx_files(title: &str, content: &str) -> Vec<(String, String)> {
    let pages: Vec<_> = content.split("\n---\n").take(256).collect();
    let slides = pages.iter().enumerate().map(|(i, _)| format!("<Override PartName=\"/ppt/slides/slide{}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>", i + 1)).collect::<String>();
    let rels = pages.iter().enumerate().map(|(i, _)| format!("<Relationship Id=\"rId{}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide\" Target=\"slides/slide{}.xml\"/>", i + 1, i + 1)).collect::<String>();
    let slide_ids = pages
        .iter()
        .enumerate()
        .map(|(i, _)| format!("<p:sldId id=\"{}\" r:id=\"rId{}\"/>", i + 256, i + 1))
        .collect::<String>();
    let mut files = vec![
        ("[Content_Types].xml".into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Default Extension=\"rels\" ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/><Default Extension=\"xml\" ContentType=\"application/xml\"/><Override PartName=\"/ppt/presentation.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml\"/><Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideMaster+xml\"/><Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slideLayout+xml\"/>{slides}</Types>")),
        ("_rels/.rels".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument\" Target=\"ppt/presentation.xml\"/></Relationships>".into()),
        ("ppt/presentation.xml".into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:presentation xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:sldIdLst>{slide_ids}</p:sldIdLst><p:sldSz cx=\"9144000\" cy=\"5143500\"/><p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>")),
        ("ppt/_rels/presentation.xml.rels".into(), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId999\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"slideMasters/slideMaster1.xml\"/>{rels}</Relationships>")),
        ("ppt/slideMasters/slideMaster1.xml".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sldMaster xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld><p:clrMap bg1=\"lt1\" tx1=\"dk1\" bg2=\"lt2\" tx2=\"dk2\" accent1=\"accent1\" accent2=\"accent2\" accent3=\"accent3\" accent4=\"accent4\" accent5=\"accent5\" accent6=\"accent6\" hlink=\"hlink\" folHlink=\"folHlink\"/><p:sldLayoutIdLst><p:sldLayoutId id=\"1\" r:id=\"rId1\"/></p:sldLayoutIdLst></p:sldMaster>".into()),
        ("ppt/slideMasters/_rels/slideMaster1.xml.rels".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideLayout\" Target=\"../slideLayouts/slideLayout1.xml\"/></Relationships>".into()),
        ("ppt/slideLayouts/slideLayout1.xml".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sldLayout xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" type=\"blank\" preserve=\"1\"><p:cSld name=\"Blank\"><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/></p:spTree></p:cSld><p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sldLayout>".into()),
        ("ppt/slideLayouts/_rels/slideLayout1.xml.rels".into(), "<?xml version=\"1.0\" encoding=\"UTF-8\"?><Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/slideMaster\" Target=\"../slideMasters/slideMaster1.xml\"/></Relationships>".into()),
    ];
    for (i, page) in pages.iter().enumerate() {
        let lines = std::iter::once(if i == 0 && !title.is_empty() { title } else { "" }).chain(page.lines()).map(|line| format!("<a:p><a:r><a:rPr lang=\"en-US\"/><a:t>{}</a:t></a:r><a:endParaRPr lang=\"en-US\"/></a:p>", xml(line))).collect::<String>();
        files.push((format!("ppt/slides/slide{}.xml", i + 1), format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><p:sld xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\" xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr/><p:sp><p:nvSpPr><p:cNvPr id=\"2\" name=\"TextBox 1\"/><p:cNvSpPr txBox=\"1\"/><p:nvPr/></p:nvSpPr><p:spPr/><p:txBody><a:bodyPr/><a:lstStyle/>{lines}</p:txBody></p:sp></p:spTree></p:cSld></p:sld>")));
    }
    files
}

pub fn validate(format: Format, content: &str) -> Result<()> {
    ensure!(
        content.len() <= 1024 * 1024 && !content.contains('\0'),
        "expected UTF-8 artifact up to 1 MiB"
    );
    match format {
        Format::Sheet => {
            let mut reader = csv::ReaderBuilder::new()
                .has_headers(false)
                .from_reader(content.as_bytes());
            for (i, row) in reader.records().enumerate() {
                ensure!(i < 10000 && row?.len() <= 256, "sheet limit exceeded");
            }
        }
        Format::Canvas => {
            let shapes: Vec<Shape> = serde_json::from_str(content)?;
            ensure!(shapes.len() <= 1000, "too many shapes");
            for s in shapes {
                ensure!(
                    s.x >= 0.
                        && s.y >= 0.
                        && s.w > 0.
                        && s.h > 0.
                        && s.x + s.w <= 1.
                        && s.y + s.h <= 1.
                        && s.color <= 0xffffff,
                    "invalid normalized rectangle"
                );
            }
        }
        Format::Slides => ensure!(content.split("\n---\n").count() <= 256, "too many slides"),
        _ => (),
    }
    Ok(())
}

const ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();
pub fn derive(salt: &str, password: &str) -> Result<Vec<u8>> {
    ensure!(
        (12..=256).contains(&password.len()),
        "use a password of 12 to 256 bytes"
    );
    let mut result = vec![0; 32];
    pbkdf2::derive(
        PBKDF2_HMAC_SHA256,
        ITERATIONS,
        salt.as_bytes(),
        password.as_bytes(),
        &mut result,
    );
    Ok(result)
}
pub fn verify(salt: &str, password: &str, stored: &[u8]) -> Result<()> {
    ensure!(
        password.len() <= 256
            && pbkdf2::verify(
                PBKDF2_HMAC_SHA256,
                ITERATIONS,
                salt.as_bytes(),
                password.as_bytes(),
                stored
            )
            .is_ok(),
        "access denied"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use zip::ZipArchive;
    #[test]
    fn reject_invalid_documents() {
        validate(Format::Sheet, "a,b\n1,2").unwrap();
        assert!(validate(Format::Sheet, "a,b\n1").is_err());
        assert!(
            validate(
                Format::Canvas,
                r#"[{"x":0.2,"y":0.1,"w":1,"h":1,"color":0}]"#
            )
            .is_err()
        );
        validate(
            Format::Canvas,
            r#"[{"x":0,"y":0,"w":0.8,"h":1,"color":123}]"#,
        )
        .unwrap();
        assert!(validate(Format::Text, &"x".repeat(1_048_577)).is_err());
    }

    #[test]
    fn zip_entries_round_trip_members_and_reject_unsafe_paths() {
        let entries = vec![
            ("bot.json".to_string(), br#"{"id":"b1"}"#.to_vec()),
            ("ROLE.md".to_string(), "角色职责".as_bytes().to_vec()),
            ("workspace/notes/a.txt".to_string(), b"hello".to_vec()),
        ];
        let bytes = zip_entries(&entries).unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        assert_eq!(archive.len(), 3);
        for (name, expected) in &entries {
            let mut body = Vec::new();
            archive
                .by_name(name)
                .unwrap()
                .read_to_end(&mut body)
                .unwrap();
            assert_eq!(&body, expected);
        }
        assert!(zip_entries(&[("../escape".into(), vec![1])]).is_err());
        assert!(zip_entries(&[("/abs".into(), vec![1])]).is_err());
        assert!(zip_entries(&[("same".into(), vec![1]), ("same".into(), vec![2])]).is_err());
    }

    #[test]
    fn office_exports_are_readable_ooxml_packages_and_escape_cells() {
        for (kind, member, marker) in [
            (OfficeFormat::Docx, "word/document.xml", "&lt;unsafe&gt;"),
            (
                OfficeFormat::Xlsx,
                "xl/worksheets/sheet1.xml",
                "&lt;unsafe&gt;",
            ),
            (
                OfficeFormat::Pptx,
                "ppt/slides/slide1.xml",
                "&lt;unsafe&gt;",
            ),
        ] {
            let bytes = office_export(kind, "Report", "<unsafe>").unwrap();
            let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
            let mut xml = String::new();
            archive
                .by_name(member)
                .unwrap()
                .read_to_string(&mut xml)
                .unwrap();
            assert!(xml.contains(marker));
            assert!(archive.by_name("[Content_Types].xml").is_ok());
        }
        let bytes = office_export(OfficeFormat::Xlsx, "Sheet", "=1+1,https://x\n2,ok").unwrap();
        let mut archive = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        archive
            .by_name("xl/worksheets/sheet1.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        assert!(xml.contains("t=\"inlineStr\""));
        assert!(xml.contains("=1+1"));
    }

    #[test]
    fn office_preview_extracts_readable_content_without_following_external_links() {
        for (kind, extension, content, expected) in [
            (OfficeFormat::Docx, "docx", "Heading\nbody", "body"),
            (OfficeFormat::Xlsx, "xlsx", "a,b\n=1+1,ok", "=1+1\tok"),
            (
                OfficeFormat::Pptx,
                "pptx",
                "First\n---\nSecond",
                "第 2 页\nSecond",
            ),
        ] {
            let bytes = office_export(kind, "Preview", content).unwrap();
            assert!(
                office_preview(extension, &bytes)
                    .unwrap()
                    .contains(expected)
            );
        }

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        writer.start_file("_rels/.rels", options).unwrap();
        writer.write_all(br#"<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Target="https://example.invalid" TargetMode="External"/></Relationships>"#).unwrap();
        writer.start_file("word/document.xml", options).unwrap();
        writer
            .write_all(b"<w:document xmlns:w=\"x\"><w:t>hello</w:t></w:document>")
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!(office_preview("docx", &bytes).is_err());

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("../word/document.xml", options).unwrap();
        writer.write_all(b"bad").unwrap();
        assert!(office_preview("docx", &writer.finish().unwrap().into_inner()).is_err());

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (number, word) in [(10, "第十页 &amp; 文本"), (2, "第二页"), (1, "第一页")] {
            writer
                .start_file(format!("ppt/slides/slide{number}.xml"), options)
                .unwrap();
            writer
                .write_all(format!("<p:sld><a:t>{word}</a:t></p:sld>").as_bytes())
                .unwrap();
        }
        let ordered = office_preview("pptx", &writer.finish().unwrap().into_inner()).unwrap();
        assert!(ordered.find("第一页").unwrap() < ordered.find("第二页").unwrap());
        assert!(
            ordered.find("第二页").unwrap() < ordered.find("第十页 & 文本").unwrap_or(usize::MAX),
            "{ordered}"
        );

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (number, word) in [(10, "SheetTen"), (2, "SheetTwo"), (1, "中文 &amp; one")] {
            writer
                .start_file(format!("xl/worksheets/sheet{number}.xml"), options)
                .unwrap();
            writer
                .write_all(format!("<worksheet><sheetData><row><c t=\"inlineStr\"><is><t>{word}</t></is></c></row></sheetData></worksheet>").as_bytes())
                .unwrap();
        }
        let ordered = office_preview("xlsx", &writer.finish().unwrap().into_inner()).unwrap();
        assert!(
            ordered.find("中文 & one").unwrap_or(usize::MAX)
                < ordered.find("SheetTwo").unwrap_or(usize::MAX),
            "{ordered}"
        );
        assert!(ordered.find("SheetTwo").unwrap() < ordered.find("SheetTen").unwrap());
        assert!(
            office_export(OfficeFormat::Pptx, "Too many", &"slide\n---\n".repeat(256)).is_err()
        );

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer.start_file("ppt/vbaProject.bin", options).unwrap();
        writer.write_all(b"macro").unwrap();
        assert!(office_preview("pptx", &writer.finish().unwrap().into_inner()).is_err());
    }
}
