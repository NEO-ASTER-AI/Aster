"""Read an Aster export from stdin. Called by office.rs in the optional interoperability test."""
import io
import sys

data = io.BytesIO(sys.stdin.buffer.read())
kind = sys.argv[1]
if kind == "docx":
    from docx import Document

    text = [p.text for p in Document(data).paragraphs]
    assert "第一行 <1> & 2" in text and "Next page" in text, text
elif kind == "xlsx":
    from openpyxl import load_workbook

    sheet = load_workbook(data).active
    assert sheet["A1"].value == "商品"
    assert sheet["A2"].value == "A, B"
    assert sheet["B2"].value == "=1+1" and sheet["B2"].data_type == "s"
elif kind == "pptx":
    from pptx import Presentation

    slides = Presentation(data).slides
    assert len(slides) == 2
    text = [" ".join(shape.text for shape in slide.shapes if shape.has_text_frame) for slide in slides]
    assert "内容 & 1" in text[0] and "第二张" in text[1], text
else:
    raise ValueError(kind)
