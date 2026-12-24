// Exports of two builds of the app, compared (exports.record.mjs, exports.compare.mjs). From the repository root:
//   IHN_TREE=<built checkout> IHN_OUT=<dir>/old IHN_PDFS="a.pdf b.pdf" npx playwright test -c tests/v6/pdf/exports.config.mjs
//   IHN_OLD=<dir>/old IHN_OUT=<dir>/new npx playwright test -c tests/v6/pdf/exports.config.mjs compare
import { defineConfig, devices } from '@playwright/test';
import { join, resolve } from 'node:path';

const port = Number(process.env.IHN_E2E_PORT) || 4310, tree = resolve(process.env.IHN_TREE || '.');
export default defineConfig({
  testDir: '.',
  testMatch: process.env.IHN_OLD ? /exports\.compare\.mjs/ : /exports\.record\.mjs/,
  timeout: 180_000,
  workers: 1,
  reporter: 'line',
  use: { ...devices['Desktop Chrome'], baseURL: `http://127.0.0.1:${port}`, launchOptions: process.env.IHN_CHROMIUM ? { executablePath: process.env.IHN_CHROMIUM } : {} },
  webServer: { command: `node ../server.mjs --root "${tree}" --overlay "${join(tree, 'build')}" --port ${port}`, url: `http://127.0.0.1:${port}/`, reuseExistingServer: false }
});
