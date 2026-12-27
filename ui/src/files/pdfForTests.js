// SPDX-License-Identifier: MPL-2.0

// For tests that run the real PDF.js, without a browser and its workers.
import { getDocument, PDFWorker, VerbosityLevel } from 'pdfjs-dist/legacy/build/pdf.min.mjs';
import { WorkerMessageHandler } from 'pdfjs-dist/legacy/build/pdf.worker.mjs';

/** Two ends of a connection, as between a page and its worker. */
export function connection() {
  const ends = [new EventTarget(), new EventTarget()];
  ends.forEach((end, i) => {
    end.sent = [];
    end.postMessage = (message) => {
      const data = structuredClone(message);
      end.sent.push(data);
      setTimeout(() => ends[1 - i].dispatchEvent(Object.assign(new Event('message'), { data })));
    };
    // In WebKit, a worker that has ended hears nothing at all, not even events of the page.
    end.terminate = () => ends.forEach((each) => (each.dispatchEvent = () => true));
  });
  return ends;
}
/**
 * A PDF of pages with these contents, and an image `/I`: one for all pages, or
 * one for every `each` pages. In the font `/T`, each letter is that image, too.
 * `damaged`: the image cannot be read.
 */
export function pdf(contents, [width, height, each = contents.length, damaged = false] = [2, 2]) {
  const images = Math.ceil(contents.length / each);
  const first = 5 + images;
  const stream = (dict, data) => `<<${dict}/Length ${data.length}>>stream\n${data}\nendstream`;
  const objects = [
    '<</Type/Catalog/Pages 2 0 R>>',
    `<</Type/Pages/Count ${contents.length}/Kids[${contents.map((_, i) => `${first + 2 * i} 0 R`).join(' ')}]>>`,
    ...Array.from({ length: images }, () => stream(`/Type/XObject/Subtype/Image/Width ${width}/Height ${height}/ColorSpace/DeviceRGB/BitsPerComponent 8${damaged ? '/Filter/DCTDecode' : ''}`, 'x'.repeat(width * height * 3))),
    `<</Type/Font/Subtype/Type3/FontBBox[0 0 10 10]/FontMatrix[.1 0 0 .1 0 0]/FirstChar 97/LastChar 97/Widths[10]/Encoding<</Differences[97/a]>>/CharProcs<</a ${4 + images} 0 R>>/Resources<</XObject<</I 3 0 R>>>>>>`,
    stream('', '10 0 d0 10 0 0 10 0 0 cm /I Do'),
    ...contents.flatMap((c, i) => [`<</Type/Page/Parent 2 0 R/MediaBox[0 0 100 100]/Contents ${first + 1 + 2 * i} 0 R/Resources<</Font<</T ${3 + images} 0 R>>/XObject<</I ${3 + Math.floor(i / each)} 0 R>>>>>>`, stream('', c)]),
  ];
  return new TextEncoder().encode(`%PDF-1.7\n${objects.map((o, i) => `${i + 1} 0 obj\n${o}\nendobj\n`).join('')}trailer<</Root 1 0 R/Size ${objects.length + 1}>>\n%%EOF`);
}

/** Open the PDF `data` over a `connection()`. */
export function openReal(data, [page, reader], options) {
  WorkerMessageHandler.initializeFromPort(reader);
  const verbosity = VerbosityLevel.ERRORS;
  return getDocument({ data, worker: PDFWorker.create({ port: page, verbosity }), verbosity, useWasm: false, ...options });
}
