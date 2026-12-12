// Shared by the service worker, Android resource map and production size check.
// The platform adapters are compiled into main.js. The worker imports the canvas replayer on demand.
export const hostAssets = ['host/main.js', 'host/export-worker.js', 'host/canvas.js', 'host/test-api.js'];
