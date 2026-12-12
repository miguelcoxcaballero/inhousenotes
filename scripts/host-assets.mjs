// Shared by the service worker, Android resource map and production size check.
// The platform adapters are compiled into main.js. Only the worker and test API load separately.
export const hostAssets = ['host/main.js', 'host/export-worker.js', 'host/test-api.js'];
