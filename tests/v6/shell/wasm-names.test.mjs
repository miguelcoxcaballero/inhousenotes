import assert from 'node:assert/strict';
import test from 'node:test';
import { stableName } from '../../../scripts/split-wasm.mjs';

test('Home keeps the same startup functions when LLVM renumbers Rust symbols', () => {
  const format = '_ZN5alloc3fmt6format17h6271d792841e3aecE';
  for (const suffix of ['', '.74', '.543', '.555']) {
    assert.equal(stableName(format + suffix), '_ZN5alloc3fmt6formatE');
  }
  assert.equal(stableName('unrelated.74'), 'unrelated.74');
  assert.equal(stableName(format + '.other'), format + '.other');
});
