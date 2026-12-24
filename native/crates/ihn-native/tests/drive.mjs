// The Drive mock of the e2e suite (tests/v6/mock) behind plain HTTP, for the desktop driver in app.rs. It prints its
// port, and ends when its standard input closes.
//   POST /       the request to answer: headers x-method, x-url, x-head (JSON), body → x-status, x-head, body;
//                a network failure closes the connection
//   POST /eval   runs the body with `mock` in scope, answers JSON
import http from 'node:http';
import { createMock } from '../../../../tests/v6/mock/google.mjs';

const mock = createMock({ drive: { now: Date.now } });
let serve;
await mock.install({ route: async (_, handler) => { serve = handler; } });
const read = async stream => { const parts = []; for await (const p of stream) parts.push(p); return Buffer.concat(parts); };

const server = http.createServer(async (req, res) => {
  const body = await read(req);
  res.setHeader('Connection', 'close');
  if (req.url === '/eval') {
    let out;
    try { out = JSON.stringify(await new Function('mock', `return (async () => { ${body.toString('utf8')} })()`)(mock)) ?? 'null'; } catch (e) { res.statusCode = 500; out = String(e?.stack || e); }
    res.setHeader('Content-Length', Buffer.byteLength(out));
    return res.end(out);
  }
  const { 'x-method': method, 'x-url': url, 'x-head': head } = req.headers;
  const headers = JSON.parse(head);
  serve({
    request: () => ({ method: () => method, url: () => url, headers: () => headers, postDataBuffer: () => body, resourceType: () => 'fetch' }),
    async fulfill({ status, headers, body }) {
      const bytes = Buffer.from(body);
      res.setHeader('x-status', status);
      res.setHeader('x-head', JSON.stringify(headers));
      res.setHeader('Content-Length', bytes.length);
      res.end(bytes);
    },
    async abort() { req.socket.destroy(); }
  });
});
server.listen(0, '127.0.0.1', () => console.log(server.address().port));
process.stdin.resume().on('end', () => process.exit(0));
