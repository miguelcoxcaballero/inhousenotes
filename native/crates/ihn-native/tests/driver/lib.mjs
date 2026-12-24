// What scenarios of the e2e suite put into the mock: `lib` in `Net::eval`.
import zlib from 'node:zlib';
export * from '../../../../../tests/v6/mock/fixtures.mjs';
export { FOLDER } from '../../../../../tests/v6/mock/drive.mjs';
import { fixtures, ANA } from '../../../../../tests/v6/mock/fixtures.mjs';
import { FOLDER } from '../../../../../tests/v6/mock/drive.mjs';

/** The web app in a browser (driver/web.mjs). */
export const web = () => import('./web.mjs');

/** SHA-256 of the image below. */
export const ASSET = 'c414cd0e204de974f73753c7e28d7638e7b3691bb8b1a2bab6b25bb7fed7ce77';
/** A 1×1 PNG: the bytes of the photo asset. */
export const PNG = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==', 'base64');

/** A PDF of blank pages with `/Keywords` and embedded files (tests/v6/e2e/04-ink.spec.mjs). */
export function containerPdf({ keywords, attachments = [], pages = 3 }) {
  const chunks = [Buffer.from('%PDF-1.7\n%\xe2\xe3\xcf\xd3\n', 'latin1')], offsets = [];
  let size = chunks[0].length;
  const push = buffer => { chunks.push(buffer); size += buffer.length; };
  const object = (number, body, stream) => {
    offsets[number] = size;
    push(Buffer.from(`${number} 0 obj\n${body}\n`, 'latin1'));
    if (stream) { push(Buffer.from('stream\n', 'latin1')); push(stream); push(Buffer.from('\nendstream\n', 'latin1')); }
    push(Buffer.from('endobj\n', 'latin1'));
  };
  const first = 4, files = first + pages;
  const names = attachments.map((a, i) => `(${a.name}) ${files + i * 2} 0 R`).join(' ');
  object(1, `<< /Type /Catalog /Pages 2 0 R${attachments.length ? ` /Names << /EmbeddedFiles << /Names [${names}] >> >>` : ''} >>`);
  object(2, `<< /Type /Pages /Kids [${Array.from({ length: pages }, (_, i) => `${first + i} 0 R`).join(' ')}] /Count ${pages} >>`);
  object(3, `<< /Title (Cuaderno Digital) /Subject (Notas con S-Pen) /Creator (Cuaderno Digital App) /Keywords (${keywords}) >>`);
  for (let i = 0; i < pages; i++) object(first + i, '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 595.5 842.25] >>');
  attachments.forEach((a, i) => {
    object(files + i * 2, `<< /Type /Filespec /F (${a.name}) /UF (${a.name}) /EF << /F ${files + i * 2 + 1} 0 R >> >>`);
    object(files + i * 2 + 1, `<< /Type /EmbeddedFile /Length ${a.data.length} >>`, a.data);
  });
  const count = files + attachments.length * 2, xref = size;
  let table = `xref\n0 ${count}\n0000000000 65535 f \n`;
  for (let n = 1; n < count; n++) table += `${String(offsets[n]).padStart(10, '0')} 00000 n \n`;
  push(Buffer.from(`${table}trailer\n<< /Size ${count} /Root 1 0 R /Info 3 0 R >>\nstartxref\n${xref}\n%%EOF\n`, 'latin1'));
  return Buffer.concat(chunks);
}

/** The document of `doc.session.fixture` (base64) as a v6 container in Ana's Drive. */
export function container(mock, snapshot, { id = 'v6-doc', permissions = [] } = {}) {
  const data = containerPdf({ keywords: `STROKES_Z:!;IHN6:${zlib.deflateSync(Buffer.from(snapshot, 'base64')).toString('base64')}`, attachments: [{ name: `IHN6-${ASSET}`, data: PNG }] });
  mock.drive.addFile({ id, name: 'Fixture.pdf', owner: ANA, data, permissions, modifiedTime: '2026-10-29T09:00:00.000Z' });
}

/** A second revision of the same PDF whose picture was replaced by other bytes under its name. */
export function impostor(mock, id = 'v6-doc') {
  const at = mock.drive.content(id), key = at.indexOf(PNG);
  const data = Buffer.from(at);
  data.fill(0x5a, key + 8, key + PNG.length);
  mock.drive.handle({ method: 'PATCH', url: `https://www.googleapis.com/upload/drive/v3/files/${id}?uploadType=media`,
    headers: { authorization: `Bearer ${mock.drive.issueToken(ANA)}`, 'content-type': 'application/pdf' }, body: data });
}

/** The library plus sync files as SYNC §6 creates them: none of them is ever listed. */
export function library(mock) {
  fixtures.library(mock);
  const d = mock.drive, modifiedTime = '2026-10-29T08:00:00.000Z', data = Buffer.from('%PDF-1.4\n');
  d.addFile({ id: 'sync-folder', name: 'Inhouse Notes sync', mimeType: FOLDER, owner: ANA, appProperties: { ihn6Kind: 'folder' }, modifiedTime });
  d.addFile({ id: 'sync-relay', name: 'Ideas relay.pdf', owner: ANA, parents: ['sync-folder'], appProperties: { ihn6Kind: 'relay' }, data, starred: true, modifiedTime });
  d.addFile({ id: 'sync-stray', name: 'Ideas stray.pdf', owner: ANA, appProperties: { ihn6Kind: 'asset' }, data, modifiedTime });
}

/** Requests for lists (not the enumeration, the probe or `about`), as `q`. */
export const lists = mock => mock.calls.filter(c => c.host === 'www.googleapis.com' && c.path === '/drive/v3/files' && /[?&]orderBy=/.test(c.url)).map(c => new URL(c.url).searchParams.get('q'));
/** Whether the current revision of the file has the whole picture. */
export const picture = (mock, id = 'v6-doc') => mock.drive.content(id).includes(PNG);
export const perms = (mock, id) => mock.drive.file(id).permissions.map(p => `${p.type}:${p.role}:${p.emailAddress || ''}`);

/** A `w × h` PNG of one colour. */
export function png(w, h, rgb) {
  const chunk = (type, data) => {
    const b = Buffer.alloc(12 + data.length);
    b.writeUInt32BE(data.length, 0);
    b.write(type, 4, 'latin1');
    data.copy(b, 8);
    b.writeUInt32BE(zlib.crc32(b.subarray(4, 8 + data.length)), 8 + data.length);
    return b;
  };
  const head = Buffer.alloc(13);
  head.writeUInt32BE(w, 0);
  head.writeUInt32BE(h, 4);
  head.set([8, 2], 8);
  const row = Buffer.concat([Buffer.from([0]), Buffer.concat(Array(w).fill(Buffer.from(rgb)))]);
  return Buffer.concat([Buffer.from('\x89PNG\r\n\x1a\n', 'latin1'), chunk('IHDR', head), chunk('IDAT', zlib.deflateSync(Buffer.concat(Array(h).fill(row)))), chunk('IEND', Buffer.alloc(0))]);
}

/** The same PDF, as long as before, whose snapshot of the document lacks its end. */
export function cutSnapshot(pdf) {
  for (let at = pdf.indexOf('stream\n'); at >= 0; at = pdf.indexOf('stream\n', at + 7)) {
    const from = at + 7, end = pdf.indexOf('endstream', from);
    let text;
    try { text = zlib.inflateSync(pdf.subarray(from, end)).toString('latin1'); } catch { continue; }
    const found = /IHN6:([A-Za-z0-9+/]+=*)/.exec(text);
    if (!found) continue;
    const whole = zlib.inflateSync(Buffer.from(found[1], 'base64'));
    for (let cut = 1; cut < whole.length; cut++) {
      const packed = zlib.deflateSync(Buffer.from(text.replace(found[1], zlib.deflateSync(whole.subarray(0, -cut)).toString('base64')), 'latin1'));
      if (packed.length > end - from) continue;
      const out = Buffer.from(pdf);
      out.fill(0, from, end);
      packed.copy(out, from);
      return out;
    }
  }
  throw Error('there is no snapshot in this PDF');
}
