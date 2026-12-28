"""Builds the sample files the eval cases ask about (run: py -3 -I make_fixtures.py; macOS/Linux: python3). Files are committed, so this is
only needed to change them. Standard library only."""
import os, zipfile

HERE = os.path.dirname(os.path.abspath(__file__))
FX = os.path.join(HERE, "fixtures")


def put(path, data):
    full = os.path.join(FX, path)
    os.makedirs(os.path.dirname(full), exist_ok=True)
    with open(full, "wb") as f:
        f.write(data if isinstance(data, bytes) else data.encode("utf-8"))


def zipped(parts):
    import io
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
        for n, b in parts:
            z.writestr(n, b)
    return buf.getvalue()


def esc(s):
    return s.replace("&", "&amp;").replace("<", "&lt;")


# orders.xlsx: Acme = 1200 + 800 + 450 = 2450; North = 4 rows, 1200 + 950 + 700 + 450 = 3300
rows = [("Customer", "Region", "Amount"), ("Acme", "North", 1200), ("Globex", "South", 300), ("Acme", "South", 800), ("Initech", "North", 950), ("Globex", "North", 700), ("Acme", "North", 450)]
sheet = "".join(
    f'<row r="{i}">' + "".join(
        (f'<c r="{chr(65 + j)}{i}" t="inlineStr"><is><t>{esc(v)}</t></is></c>' if isinstance(v, str) else f'<c r="{chr(65 + j)}{i}"><v>{v}</v></c>')
        for j, v in enumerate(r)) + "</row>"
    for i, r in enumerate(rows, 1))
put("docs/orders.xlsx", zipped([
    ("xl/workbook.xml", '<workbook xmlns="x" xmlns:r="r"><sheets><sheet name="Orders" sheetId="1" r:id="rId1"/></sheets></workbook>'),
    ("xl/_rels/workbook.xml.rels", '<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>'),
    ("xl/worksheets/sheet1.xml", f"<worksheet><sheetData>{sheet}</sheetData></worksheet>"),
]))

# jp.csv in Shift_JIS: 120 + 80 + 450 = 650
put("docs/jp.csv", "品名,金額\nりんご,120\nみかん,80\nぶどう,450\n".encode("shift_jis"))

# spec.docx
paras = [("h", "Refund rules"), ("p", "Refunds are paid within 14 days of the return."), ("h", "Shipping"), ("p", "Orders ship within 3 business days.")]
body = "".join(
    (f'<w:p><w:pPr><w:outlineLvl w:val="0"/></w:pPr><w:r><w:t>{esc(t)}</w:t></w:r></w:p>' if k == "h" else f"<w:p><w:r><w:t>{esc(t)}</w:t></w:r></w:p>")
    for k, t in paras)
put("docs/spec.docx", zipped([("word/document.xml", f'<w:document xmlns:w="w"><w:body>{body}</w:body></w:document>')]))

# deck.pptx: two slides, notes on slide 2
def slide(lines):
    return '<p:sld xmlns:p="p" xmlns:a="a"><p:txBody>' + "".join(f"<a:p><a:r><a:t>{esc(l)}</a:t></a:r></a:p>" for l in lines) + "</p:txBody></p:sld>"

put("docs/deck.pptx", zipped([
    ("ppt/presentation.xml", '<p:presentation xmlns:p="p" xmlns:r="r"><p:sldIdLst><p:sldId id="256" r:id="rId1"/><p:sldId id="257" r:id="rId2"/></p:sldIdLst></p:presentation>'),
    ("ppt/_rels/presentation.xml.rels", '<Relationships><Relationship Id="rId1" Target="slides/slide1.xml"/><Relationship Id="rId2" Target="slides/slide2.xml"/></Relationships>'),
    ("ppt/slides/slide1.xml", slide(["Q3 plan"])),
    ("ppt/slides/slide2.xml", slide(["Launch date: 2025-03-15"])),
    ("ppt/slides/_rels/slide2.xml.rels", '<Relationships><Relationship Id="r1" Type="http://x/relationships/notesSlide" Target="../notesSlides/notesSlide2.xml"/></Relationships>'),
    ("ppt/notesSlides/notesSlide2.xml", '<p:notes xmlns:p="p" xmlns:a="a"><a:p><a:r><a:t>Ask legal about the Vietnam entity</a:t></a:r></a:p></p:notes>'),
]))


# invoice.pdf with a text layer: total 5,400
def pdf(lines):
    content = "BT /F1 12 Tf 14 TL 50 700 Td " + " T* ".join(f"({l}) Tj" for l in lines) + " ET"
    objs = [
        "<< /Type /Catalog /Pages 2 0 R >>",
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>",
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595 842] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>",
        f"<< /Length {len(content)} >>\nstream\n{content}\nendstream",
        "<< /Type /Font /Subtype /Type1 /BaseFont /Courier >>",
    ]
    out = b"%PDF-1.4\n"
    offs = []
    for i, o in enumerate(objs, 1):
        offs.append(len(out))
        out += f"{i} 0 obj\n{o}\nendobj\n".encode()
    xref = len(out)
    out += f"xref\n0 {len(objs) + 1}\n0000000000 65535 f \n".encode()
    for o in offs:
        out += f"{o:010d} 00000 n \n".encode()
    out += f"trailer\n<< /Size {len(objs) + 1} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n".encode()
    return out

put("docs/invoice.pdf", pdf(["Invoice INV-2025-0042", "Customer: Acme Ltd", "Subtotal 5000 JPY", "Tax 400 JPY", "Total 5400 JPY"]))

# shop: a small Python project with a spec that disagrees with the code
put("shop/src/tax.py", '''"""Tax rules."""

STANDARD_RATE = 0.10


def calculate_tax(amount, rate=STANDARD_RATE):
    return round(amount * rate)
''')
put("shop/src/cart.py", '''from src.tax import calculate_tax


def checkout(items):
    subtotal = sum(price * qty for price, qty in items)
    return subtotal + calculate_tax(subtotal)
''')
put("shop/src/report.py", '''from src.tax import calculate_tax


def tax_report(orders):
    return sum(calculate_tax(o) for o in orders)
''')
put("shop/src/main.py", '''from src.cart import checkout

if __name__ == "__main__":
    print(checkout([(100, 2)]))
''')
put("shop/tests/test_tax.py", '''from src.tax import calculate_tax


def test_standard():
    assert calculate_tax(1000) == 100
''')
put("shop/docs/spec.md", """# Tax specification

- Standard rate is 10%.
- Food and drink use the reduced rate of 8%.
- Tax is rounded to the nearest yen.
""")
