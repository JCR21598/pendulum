// Small PDFs that need what other PDFs seldom do, without a TeX installation to make them. They are plain
// text, so `scripts/qa/qa.test.mjs` can have its fake compiler write them.

interface Page {
  /** Drawing operators. */
  content: string;
  /** The page's /Resources, which can refer to `objects`. */
  resources?: string;
  /** More entries of the page itself. */
  entries?: string;
}

const stream = (dictionary: string, data: string) => `<< ${dictionary} /Length ${data.length} >>\nstream\n${data}\nendstream`;

/** A PDF with pages of 200 by 200 points. `objects` are numbered from 10. */
export function makePdf(pages: Page[], objects: string[] = []): Uint8Array<ArrayBuffer> {
  const all = new Map<number, string>([[1, "<< /Type /Catalog /Pages 2 0 R >>"]]);
  objects.forEach((object, i) => all.set(10 + i, object));
  const kids = pages.map((page, i) => {
    const id = 100 + 2 * i;
    const { resources = "<< >>", entries = "" } = page;
    all.set(id, `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents ${id + 1} 0 R /Resources ${resources} ${entries} >>`);
    all.set(id + 1, stream("", page.content));
    return `${id} 0 R`;
  });
  all.set(2, `<< /Type /Pages /Kids [${kids.join(" ")}] /Count ${kids.length} >>`);

  let text = "%PDF-1.7\n";
  let table = "xref\n0 1\n0000000000 65535 f \n";
  for (const [id, object] of [...all].sort(([a], [b]) => a - b)) {
    table += `${id} 1\n${String(text.length).padStart(10, "0")} 00000 n \n`;
    text += `${id} 0 obj\n${object}\nendobj\n`;
  }
  const end = `${table}trailer\n<< /Root 1 0 R /Size ${100 + 2 * pages.length} >>\nstartxref\n${text.length}\n%%EOF\n`;
  return Uint8Array.from(text + end, (char) => char.charCodeAt(0));
}

/** Half of each is black, the left one. They are 64 pixels wide and high. */
const JPEG_2000 =
  "/0//UQApAAAAAABAAAAAQAAAAAAAAAAAAAAAQAAAAEAAAAAAAAAAAAABBwEB/1IADAAAAAEABQQEAAH/XAATQEBISFBISFBISFBISFBISFD/ZAAlAAFDcmVhdGVk" +
  "IGJ5IE9wZW5KUEVHIHZlcnNpb24gMi41LjL/kAAKAAAAAABmAAH/k9+AMAlPYFCoUMfaCgAIGJ94v8faEgAXKuE4Ln+i+1DPwEAhbgxkVwnCBC8GamDVc/9/z8Bk" +
  "NfI/433LysixWwccvG6+cevYNhsCskGw18faDABe+sU/m/z/2Q==";
const JBIG2 = "AAAAADAAAQAAABMAAABAAAAAQAAAAAAAAAAAAAAAAAAAAScAAQAAADAAAABAAAAAQAAAAAAAAAAAAAEmoNX///////////////////////////////gAgAg=";
const image = (filter: string, depth: number, base64: string) =>
  stream(
    `/Type /XObject /Subtype /Image /Width 64 /Height 64 /ColorSpace /DeviceGray /BitsPerComponent ${depth} /Filter [/ASCIIHexDecode /${filter}]`,
    `${Array.from(atob(base64), (char) => char.charCodeAt(0).toString(16).padStart(2, "0")).join("")}>`,
  );

/**
 * What the app has to bring along, a page each: a standard font that isn't in the PDF, a character map for
 * Japanese, and images in JPEG 2000 and JBIG2 with a black left half.
 */
export const needsAssets = () =>
  makePdf(
    [
      { content: "BT /F 40 Tf 20 100 Td (Offline) Tj ET", resources: "<< /Font << /F 10 0 R >> >>" },
      { content: "BT /F 40 Tf 20 100 Td <65E5672C8A9E> Tj ET", resources: "<< /Font << /F 11 0 R >> >>" },
      { content: "q 200 0 0 200 0 0 cm /I Do Q", resources: "<< /XObject << /I 14 0 R >> >>" },
      { content: "q 200 0 0 200 0 0 cm /I Do Q", resources: "<< /XObject << /I 15 0 R >> >>" },
    ],
    [
      "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>",
      "<< /Type /Font /Subtype /Type0 /BaseFont /Ryumin-Light /Encoding /UniJIS-UTF16-H /DescendantFonts [12 0 R] >>",
      "<< /Type /Font /Subtype /CIDFontType0 /BaseFont /Ryumin-Light /CIDSystemInfo << /Registry (Adobe) /Ordering (Japan1) /Supplement 6 >> /FontDescriptor 13 0 R >>",
      "<< /Type /FontDescriptor /FontName /Ryumin-Light /Flags 4 /FontBBox [0 -200 1000 900] /ItalicAngle 0 /Ascent 800 /Descent -200 /CapHeight 700 /StemV 80 >>",
      image("JPXDecode", 8, JPEG_2000),
      image("JBIG2Decode", 1, JBIG2),
    ],
  );
