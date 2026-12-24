// The Drive / OAuth mock as an HTTP server, for clients that are not a Playwright page: the native app on an emulator
// (http://10.0.2.2:4460) or on this machine.
//   node tests/v6/mock/http.mjs [--port 4460] [--scene library] [--scene dense-20]...
// The client sends the request it would send to Google with the origin replaced and the original host in `X-Mock-Host`.
// Control, for the test driver:
//   GET  /__mock/session?email=ana@example.test   the stored session of a signed-in user (localStorage entries)
//   GET  /__mock/files                            [{id, name, trashed, parents, version, size, sha256, modifiedTime}]
//   GET  /__mock/content?id=<file>                the current bytes of a file
//   GET  /__mock/calls                            every request seen: method, host, path, status, bytes, at
//   POST /__mock/set   {"offline":true, "latency":300}   |   POST /__mock/inject  {"path":"/upload/","status":503,"times":2}
//   POST /__mock/clear                            no injected failures, online, no latency
import { createHash } from 'node:crypto';
import http from 'node:http';
import { pathToFileURL } from 'node:url';
import { createMock, serve } from './google.mjs';
import { addAccounts, addScene, fixtures } from './fixtures.mjs';

const read = async request => { const parts = []; for await (const part of request) parts.push(part); return Buffer.concat(parts); };

export async function startMock({ port = 4460, host = '0.0.0.0', scenes = ['library'] } = {}) {
  const mock = createMock({ drive: { now: () => Date.now() } });
  addAccounts(mock);
  for (const name of scenes) if (name === 'library' || name === 'long') fixtures[name](mock); else addScene(mock, name);

  const control = {
    session: q => mock.session(q.get('email') || 'ana@example.test'),
    files: () => [...mock.drive.files.values()].map(file => {
      const head = file.revisions?.at(-1);
      return { id: file.id, name: file.name, trashed: !!file.trashed, parents: file.parents, version: file.version, size: head?.data?.length || 0,
        sha256: head?.data ? createHash('sha256').update(head.data).digest('hex') : null, modifiedTime: file.modifiedTime };
    }),
    calls: () => mock.calls,
    set: (q, body) => { for (const key of ['offline', 'latency']) if (key in body) mock[key] = body[key]; return { offline: mock.offline, latency: mock.latency }; },
    inject: (q, body) => { mock.inject({ ...body, times: body.times ?? 1 }); return { rules: mock.rules.length }; },
    clear: () => { mock.clearInjections(); mock.offline = false; mock.latency = 0; return {}; }
  };

  const server = http.createServer(async (request, response) => {
    const url = new URL(request.url, 'http://mock'), body = await read(request);
    if (url.pathname.startsWith('/__mock/') && !request.headers['x-mock-host']) {
      const name = url.pathname.slice(8);
      if (name === 'content') {
        const data = mock.drive.file(url.searchParams.get('id') || '')?.revisions?.at(-1)?.data;
        return response.writeHead(data ? 200 : 404).end(data || '');
      }
      try {
        const out = control[name]?.(url.searchParams, body.length ? JSON.parse(body.toString('utf8')) : {});
        return response.writeHead(out === undefined ? 404 : 200, { 'Content-Type': 'application/json' }).end(JSON.stringify(out ?? {}));
      } catch (error) { return response.writeHead(400).end(String(error)); }
    }
    const origin = `https://${request.headers['x-mock-host'] || 'www.googleapis.com'}`;
    const headers = { ...request.headers }; delete headers['x-mock-host']; delete headers.host;
    await serve(mock, {
      request: () => ({ method: () => request.method, url: () => origin + request.url, headers: () => headers, postDataBuffer: () => body, resourceType: () => 'fetch' }),
      fulfill: async out => { response.writeHead(out.status, { ...out.headers, 'Content-Length': Buffer.byteLength(out.body || '') }); response.end(request.method === 'HEAD' ? undefined : out.body || ''); },
      abort: async () => { request.socket.destroy(); }
    });
  });
  await new Promise((resolve, reject) => { server.once('error', reject); server.listen(port, host, resolve); });
  return { mock, port: server.address().port, close: () => new Promise(done => { server.closeAllConnections?.(); server.close(done); }) };
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2), all = name => args.flatMap((arg, i) => arg === `--${name}` ? [args[i + 1]] : []);
  const { port } = await startMock({ port: Number(all('port')[0] || 4460), scenes: all('scene').length ? all('scene') : ['library'] });
  console.log(`Google mock on http://127.0.0.1:${port} (emulator: http://10.0.2.2:${port})`);
}
