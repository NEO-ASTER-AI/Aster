//! Optional interoperability check. The readers are deliberately independent
//! of Aster's archive writer and preview parser.
use aster_artifact::{OfficeFormat, office_export};
use std::{
    io::Write,
    process::{Command, Stdio},
};

#[test]
#[ignore = "requires python-docx, openpyxl and python-pptx in ASTER_OFFICE_PYTHON"]
fn exported_documents_open_in_independent_readers() {
    let python = std::env::var_os("ASTER_OFFICE_PYTHON").unwrap_or_else(|| "python3".into());
    for (kind, source) in [
        (OfficeFormat::Docx, "第一行 <1> & 2\nNext page"),
        (OfficeFormat::Xlsx, "商品,数量\n\"A, B\",=1+1\n"),
        (OfficeFormat::Pptx, "第一张\n内容 & 1\n---\n第二张\n内容 2"),
    ] {
        let bytes = office_export(kind, "互操作测试", source).unwrap();
        let mut process = Command::new(&python)
            .args(["-c", include_str!("office_readers.py"), kind.extension()])
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        process.stdin.take().unwrap().write_all(&bytes).unwrap();
        assert!(process.wait().unwrap().success(), "{kind:?}");
    }
}
