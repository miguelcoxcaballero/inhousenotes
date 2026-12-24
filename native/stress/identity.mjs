// Two synthetic users. Never print credentials, request bodies, account
// identifiers or URLs. A fresh copy of the owner's test store is mandatory.
import assert from 'node:assert/strict';
import { ANA, BEN } from '../../tests/v6/mock/fixtures.mjs';

export const identityModes = ['--worker', '--worker-control'].flatMap(prefix =>
  ['-switched', '-old-hint', '-old-profile', '-coeditor', '-coeditor-switched'].map(suffix => prefix + suffix));

export function identityScenario(mock, variant, session) {
  const owner = session(ANA);
  const peer = session(BEN);
  assert.notEqual(owner['drive-token-v1'], peer['drive-token-v1']);
  const entries = { ...peer };
  if (variant.endsWith('-old-hint')) entries['drive-hint-email'] = ANA;
  if (variant.endsWith('-old-profile') || variant.endsWith('-coeditor')) {
    entries['drive-hint-email'] = ANA;
    entries['drive-profile-v1'] = owner['drive-profile-v1'];
  }
  const shared = variant.includes('-coeditor');
  if (shared) {
    // Set up a shared PDF exclusively in the built-in Drive fixture. The
    // other editor may edit the PDF, but must never send the owner's queue.
    const id = 'scene-inline-images';
    const result = mock.drive.handle({ method: 'POST',
      url: 'https://www.googleapis.com/drive/v3/files/' + id + '/permissions',
      headers: { authorization: 'Bearer ' + mock.drive.accounts.get(ANA).token },
      body: Buffer.from(JSON.stringify({ type: 'user', role: 'writer', emailAddress: BEN })) });
    assert.equal(result.status, 200);
    assert.ok(mock.drive.rank(mock.drive.file(id), BEN) >= 3);
  }
  const calls = [];
  function record(headers, request, status) {
    const identity = mock.drive.tokens.get(headers.authorization?.replace(/^Bearer /, ''));
    const { pathname, search } = new URL(request.url);
    const decoded = decodeURIComponent(search.replaceAll('+', ' '));
    const document = /scene-inline-images|scene-template/.test(pathname + decoded);
    const write = !['GET', 'HEAD', 'OPTIONS'].includes(request.method);
    const body = write ? Buffer.from(request.body, 'base64') : Buffer.alloc(0);
    const payload = body.includes(Buffer.from('%PDF-')) ? 'PDF'
      : /scene-inline-images|scene-template/.test(body.toString('latin1')) ? 'document' : null;
    const c = { identity: identity === ANA ? 'owner' : identity === BEN ? 'other' : 'unknown',
      method: request.method, status, write, document, payload, bodyBytes: body.length };
    if (process.env.IHN_STRESS_DEBUG && calls.length < 20) console.error('identity', JSON.stringify(c));
    calls.push(c);
  }
  return { entries, owner, record, calls, shared };
}

export async function identityCheck({ scenario, restore, signals, native, wait, original, mock, started }) {
  // Start with a worker signed in as the other account. There is no work
  // for it in the owner's database. Even a denied cross-account write is
  // unsafe. In this isolated mock allow metadata discovery to settle to
  // distinguish a stale lookup from an attempted content transfer.
  const complete = () => signals.some(c => c.action === 2);
  const unsafe = c => c.write || c.document;
  const observed = Date.now();
  await wait('worker with another active account', async () => {
    await native();
    return complete() || scenario.calls.some(c => c.write && (c.document || c.payload))
      || (scenario.calls.length > 0 && Date.now() - observed >= 12_000);
  }, 210_000);
  const attempts = scenario.calls.slice();
  assert.ok(attempts.every(c => c.identity !== 'owner'), 'unexpected account in the first worker');
  const first = signals.filter(c => c.action === 2).map(c => JSON.parse(c.payload));
  const intact = [...original].every(([id, bytes]) => bytes.equals(Buffer.from(mock.drive.content(id))));
  const writes = [];
  for (const [id, before] of original) {
    const bytes = Buffer.from(mock.drive.content(id));
    if (before.equals(bytes)) continue;
    const by = mock.drive.file(id).revisions.at(-1).by;
    writes.push({ id, bytes, writer: by === BEN ? 'other' : by === ANA ? 'owner' : 'unknown' });
  }
  const initial = { shared: scenario.shared, ms: Date.now() - started, first, intact, calls: attempts.length,
    documentRequests: attempts.filter(c => c.document).length,
    writes: attempts.filter(c => c.write).length,
    firstWrite: attempts.find(c => c.write && (c.payload || c.document)) || null,
    firstUnexpected: attempts.find(unsafe) || null };
  if (process.env.IHN_STRESS_DEBUG) console.error('other account', JSON.stringify(initial));
  // Discard all outstanding callbacks. Restore the owner's synthetic
  // session in the private copy and repeat a normal cold worker scan.
  scenario.calls.length = 0;
  signals.length = 0;
  await restore(scenario.owner);
  return { initial, writes };
}
