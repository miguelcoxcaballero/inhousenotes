// What scenarios of the e2e suite put into the mock: `lib` in `Net::eval`.
import zlib from 'node:zlib';
export * from '../../../../../tests/v6/mock/fixtures.mjs';
export { FOLDER } from '../../../../../tests/v6/mock/drive.mjs';
import { fixtures, ANA } from '../../../../../tests/v6/mock/fixtures.mjs';
import { FOLDER } from '../../../../../tests/v6/mock/drive.mjs';

export const ASSET = '6a'.repeat(32);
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
export const perms = (mock, id) => mock.drive.file(id).permissions.map(p => `${p.type}:${p.role}:${p.emailAddress || ''}`);
