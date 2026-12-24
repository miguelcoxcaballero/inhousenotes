// An accepted upload and the file actually delivered to the user are
// independent observations. Inject only the next media response in the
// local Drive fixture, after validating the exact canonical upload.
import assert from 'node:assert/strict';
import fs from 'node:fs/promises';
import { seedSession } from '../../tests/v6/mock/fixtures.mjs';
import { revision } from './pair.mjs';

export const deliveryModes = ['current','stale','short','empty'].map(s => '--download-' + s);

export async function delivery({ variant, mock, url, browser, native, delivered, settle,
    wait, id, remote, original, expected, readPdf, reader }) {
  const shape = variant.slice('--download-'.length);
  // A stale body remains a valid editable document. A length-only guard
  // cannot distinguish it from the just-uploaded head.
  const body = () => {
    switch (shape) {
      case 'current': return Buffer.from(mock.drive.content(id));
      case 'stale': return Buffer.from(original);
      case 'short': return remote.subarray(0,64);
      case 'empty': return Buffer.alloc(0);
      default: throw Error('unknown delivery case');
    }
  };
  async function one(name, command, bytes) {
    const doc = await command('doc.session.state');
    assert.equal(doc.snapshot,expected);
    assert.ok(doc.live === 3 && !doc.uncommitted && !doc.failed && !doc.missing);
    const before = (await command('export.user.state')).log.length;
    const injected = mock.inject({ method:'GET', times:1,
      // A writer asks for the revision it wrote, a reader for the file.
      when:req => (req.url.pathname === '/drive/v3/files/' + id || req.url.pathname.startsWith('/drive/v3/files/' + id + '/revisions/')) && req.url.searchParams.get('alt') === 'media',
      respond:() => ({ status:200, headers:{'Content-Type':'application/pdf'}, body:body() })
    });
    let outcome;
    const start = Date.now();
    await command('export.user.export',{name:doc.name});
    await wait(name + ' delivery or explicit failure',async () => {
      const current = await command('export.user.state');
      if (current.running || current.log.length === before) return false;
      outcome = current.log.at(-1).split(':')[0];
      if (outcome === 'error' && process.env.IHN_STRESS_DEBUG) {
        const cause = current.log.at(-1).slice(6);
        const permitted = ['Drive autosave is not available','Drive returned an empty PDF','PDF export failed'];
        console.error('export rejection', name, permitted.includes(cause) ? cause : 'other');
      }
      return outcome === 'error' || !!bytes();
    },25_000);
    const data = bytes();
    const file = { outcome, triggered:injected.hits, ms:Date.now()-start, bytes:data?.length || 0,
      inputBytes:body().length, sameAsCurrent:!!data && Buffer.from(mock.drive.content(id)).equals(data),
      sameAsPrior:!!data && original.equals(data),
      sameAsShort:!!data && remote.subarray(0,64).equals(data) };
    mock.clearInjections();
    if (data && !file.sameAsShort) {
      file.decoded=await revision({ reader,readPdf,native,durable:[doc.vv] },data);
    }
    file.protected = !data && outcome === 'error' && shape !== 'current';
    file.correct = !!file.decoded?.coverage[0] && file.decoded.strokes.join(',') === '2,1,0' &&
      file.decoded.live === 3 && file.decoded.dark > 5 && file.decoded.pages === 1;
    return file;
  }
  await settle();
  const android = await one('native',async (n,a=[]) => (await native([[n,a]]))[0],delivered);
  // Never reuse a browser cache or native store. The browser only sees
  // the simulated file version that is actually in Drive.
  const ctx = await browser.newContext({serviceWorkers:'block'});
  try {
    await mock.install(ctx);
    await seedSession(ctx,mock);
    const page = await ctx.newPage();
    let data, failure;
    page.on('download', file => {
      file.path().then(p => fs.readFile(p)).then(bytes => { data = bytes; }).catch(e => { failure = e; });
    });
    await page.goto(url + '/?drive=' + id + '&e2e=1');
    await page.waitForFunction(({id, expected}) => {
      const api = window.__IHN_TEST_API__;
      if (!api?.ready()) return false;
      const s = api.cmd('doc.session.state');
      return s.docId === id && s.writable && !s.missing && s.snapshot === expected &&
        !api.cmd('doc.open.state').busy && api.cmd('collab.state').active &&
        api.cmd('doc.save_state.state').phase === 'saved';
    },{id,expected},{timeout:25_000});
    const web = await one('web', (n,a=[])=>page.evaluate(([k,v])=>window.__IHN_TEST_API__.cmd(k,v),[n,a]),
      () => { if (failure) throw failure; return data; });
    const final = await revision({reader,readPdf,native,durable:[]},Buffer.from(mock.drive.content(id)));
    return {shape, android, web, final,
      scope:'One response on local Drive after a confirmed automatic save. Rust Android export bridge and isolated Chromium browser, synthetic data.'};
  } finally { await ctx.close(); }
}
