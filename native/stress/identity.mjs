// Two synthetic users. Never print credentials, request bodies, account
// identifiers or URLs. A fresh copy of the owner's test store is mandatory.
import assert from 'node:assert/strict';
import { ANA, BEN } from '../../tests/v6/mock/fixtures.mjs';

export const identityModes = ['--worker', '--worker-control', '--home-now', '--home-late'].flatMap(prefix =>
  ['-switched', '-old-hint', '-old-profile', '-coeditor', '-coeditor-switched'].map(suffix => prefix + suffix))
  .concat(['--home-open-coeditor-switched', '--home-open-reader-switched']);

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
  const reader = variant.includes('-reader-');
  const shared = variant.includes('-coeditor') || reader;
  if (shared) {
    // Set up a shared PDF exclusively in the built-in Drive fixture. The
    // other editor may edit the PDF, but must never send the owner's queue.
    const id = 'scene-inline-images';
    const result = mock.drive.handle({ method: 'POST',
      url: 'https://www.googleapis.com/drive/v3/files/' + id + '/permissions',
      headers: { authorization: 'Bearer ' + mock.drive.accounts.get(ANA).token },
      body: Buffer.from(JSON.stringify({ type: 'user', role: reader ? 'reader' : 'writer', emailAddress: BEN })) });
    assert.equal(result.status, 200);
    assert.equal(mock.drive.rank(mock.drive.file(id), BEN), reader ? 1 : 3);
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
  return { entries, owner, record, calls, shared, reader, open: variant.startsWith('--home-open-') };
}

async function homeCheck({ scenario, native, wait, profileGate, enqueue }) {
  // The Android debug Activity uses APP | ONLINE | E2E, never HEADLESS.
  const start = Date.now();
  let held, delivered, confirmed;
  let previous, observedOtherProfile = false, ranWithOldProfile = false;
  await wait('second account on Android Home', async () => {
    const [auth, home, jobs, shell] = await native([
      ['auth.state', []], ['home.state', []], ['export.headless.state', []], ['shell.state', []]
    ]);
    const now = Date.now();
    const active = auth?.signedIn && auth.email === BEN && home?.account === BEN;
    if (active) {
      observedOtherProfile = true;
      confirmed ??= now;
    }
    if (!active && jobs?.running && home?.account === ANA) ranWithOldProfile = true;
    const state = [shell?.view, active, home?.account === ANA, jobs?.running, jobs?.runs].join('/');
    if (process.env.IHN_STRESS_DEBUG && state !== previous) console.error('Home profile', state);
    previous = state;
    if (profileGate?.hit()) held ??= now;
    if (held && !delivered && now - held >= 1600) {
      enqueue(await profileGate.release());
      delivered = now;
    }
    if (scenario.calls.some(c => c.write && (c.document || c.payload))) return true;
    return shell?.view === 'home' && active && (!profileGate || delivered) && now - (delivered || confirmed) >= 1200;
  }, 15_000);
  if (profileGate) assert.ok(held, 'test did not intercept a profile confirmation');
  return { observedOtherProfile, ranWithOldProfile,
    heldMs: held ? (delivered || Date.now()) - held : 0,
    delivered: !profileGate || !!delivered, elapsedMs: Date.now() - start };
}

// The second account has access to the shared version in the mock, with
// no local edits of its own. Opening the PDF is the only user action.
async function openShared({ scenario, native, wait, spec }) {
  const id = 'scene-inline-images';
  const doc = spec.documents.find(d => d.docId === id);
  const [before] = await native([['store.upgraded', []]]);
  assert.ok(before.firstAccount && before.pending && before.created);
  assert.equal(before.snapshot, doc.snapshot);
  const start = Date.now();
  const [submitted] = await native([['doc.open.open', { id, name: doc.name }]]);
  assert.equal(submitted, true);
  let opened, firstLocal, last, visibleLocal = false, writableLocal = false, otherAccount = false;
  await wait('second account opened the shared PDF', async () => {
    const [session, shell, opening, pages, auth] = await native([
      ['doc.session.state', []], ['shell.state', []], ['doc.open.state', []],
      ['editor.pages.state', []], ['auth.state', []]
    ]);
    assert.ok(auth.signedIn && auth.email === BEN);
    if (session?.docId !== id) return false;
    const exact = session.snapshot === doc.snapshot && session.live === doc.live;
    const visible = shell.view === 'editor' && !!pages?.rows?.some(row => row.drawn);
    const account = session.account === BEN;
    const elapsed = Date.now() - start;
    if (exact) firstLocal ??= elapsed;
    visibleLocal ||= exact && visible;
    writableLocal ||= exact && session.writable;
    otherAccount ||= account;
    if (visible && !opening?.busy) opened ??= elapsed;
    last = { exact, visible, account, live: session.live, writable: session.writable, canEdit: session.canEdit };
    return opened !== undefined && elapsed - opened > 1600;
  }, 18_000);
  const [after] = await native([['store.upgraded', []]]);
  const result = { reader: scenario.reader, before, after, opened, firstLocal, visibleLocal, writableLocal, otherAccount, last };
  if (process.env.IHN_STRESS_DEBUG) console.error('shared editor', JSON.stringify(result));
  return result;
}

export async function identityCheck({ scenario, restore, signals = [], native, wait, original, mock, started, activity, profileGate, enqueue, spec }) {
  // Start with a worker signed in as the other account. There is no work
  // for it in the owner's database. Even a denied cross-account write is
  // unsafe. In this isolated mock allow metadata discovery to settle to
  // distinguish a stale lookup from an attempted content transfer.
  const complete = () => signals.some(c => c.action === 2);
  // Home is allowed to list its own files and thumbnails, including
  // shared files. It must not probe a different user's private documents.
  const unsafe = c => activity
    ? c.write && (c.document || c.payload) ||
      !scenario.shared && c.identity === 'other' && c.document && c.status === 404
    : c.write || c.document;
  const observed = Date.now();
  const home = activity ? await homeCheck({ scenario, native, wait, profileGate, enqueue }) : undefined;
  if (!activity) await wait('worker with another active account', async () => {
    await native();
    return complete() || scenario.calls.some(c => c.write && (c.document || c.payload))
      || (scenario.calls.length > 0 && Date.now() - observed >= 12_000);
  }, 210_000);
  const editor = scenario.open ? await openShared({ scenario, native, wait, spec }) : undefined;
  const attempts = scenario.calls.slice();
  assert.ok(attempts.every(c => c.identity !== 'owner'), 'unexpected identity in the initial session');
  const first = signals.filter(c => c.action === 2).map(c => JSON.parse(c.payload));
  const intact = [...original].every(([id, bytes]) => bytes.equals(Buffer.from(mock.drive.content(id))));
  const writes = [];
  for (const [id, before] of original) {
    const bytes = Buffer.from(mock.drive.content(id));
    if (before.equals(bytes)) continue;
    const by = mock.drive.file(id).revisions.at(-1).by;
    writes.push({ id, bytes, writer: by === BEN ? 'other' : by === ANA ? 'owner' : 'unknown' });
  }
  const initial = { shared: scenario.shared, home, editor, ms: Date.now() - started, first, intact, calls: attempts.length,
    documentRequests: attempts.filter(c => c.document).length,
    writes: attempts.filter(c => c.write).length,
    firstWrite: attempts.find(c => c.write && (c.payload || c.document)) || null,
    firstUnexpected: attempts.find(unsafe) || null };
  if (process.env.IHN_STRESS_DEBUG) console.error('other account', JSON.stringify(initial));
  if (activity && profileGate && !home.delivered) {
    // Drop the stale response on shutdown. Restoring the owner starts
    // a separate engine whose profile response must not be intercepted.
    await profileGate.release();
  }
  // Discard all outstanding callbacks. Restore the owner's synthetic
  // session in the private copy and repeat a normal cold worker scan.
  scenario.calls.length = 0;
  signals.length = 0;
  await restore(scenario.owner);
  return { initial, writes };
}
