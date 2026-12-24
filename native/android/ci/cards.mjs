// The Google mock with a library of N documents and N/10 folders: `node native/android/ci/cards.mjs <count> <port>`.
import { fixtures } from '../../../tests/v6/mock/fixtures.mjs';
import { startMock } from '../../../tests/v6/mock/http.mjs';
const [count, port] = process.argv.slice(2).map(Number);
const { mock } = await startMock({ port, scenes: [] });
fixtures.long(mock, { count, folders: Math.round(count / 10) });
console.log(`${count} documents on ${port}`);
