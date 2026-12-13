// A synthetic contact shared by the pressure regression and performance tests.
// Run inside the page. A pause at the end lets the test inspect the live pixels.
export async function holdLongPen(node) {
  const rect = node.getBoundingClientRect();
  const point = (type, n) => new PointerEvent(type, {
    pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
    buttons: type === 'pointerup' ? 0 : 1, pressure: n < 128 ? 0.5 : 0.5 + 0.35 * Math.sin(n / 23),
    clientX: rect.left + (120 + n / 8) * rect.width / 794,
    clientY: rect.top + (356 + Math.sin(n / 12) * 11) * rect.height / 1123
  });
  node.dispatchEvent(point('pointerdown', 0));
  for (let i = 1; i <= 4096; i += 32) {
    const group = Array.from({ length: 32 }, (_, k) => point('pointerrawupdate', i + k));
    const raw = group.at(-1);
    Object.defineProperty(raw, 'getCoalescedEvents', { value: () => group });
    node.dispatchEvent(raw);
    await new Promise(requestAnimationFrame);
  }
}

export function liftLongPen(node) {
  const rect = node.getBoundingClientRect();
  node.dispatchEvent(new PointerEvent('pointerup', {
    pointerId: 7, pointerType: 'pen', isPrimary: true, bubbles: true,
    clientX: rect.left + 632 * rect.width / 794,
    clientY: rect.top + (356 + Math.sin(4096 / 12) * 11) * rect.height / 1123
  }));
}

// Observe the sender without opening a second channel or acknowledging Hello.
// The 0x10–0x13 range is InkBegin through InkCancel in ihn-sync/src/wire.rs.
export function trackInkBroadcasts() {
  const send = BroadcastChannel.prototype.postMessage;
  window.inkFrames = [];
  window.inkSync = { presence: 0, batches: 0 };
  BroadcastChannel.prototype.postMessage = function (bytes) {
    if (this.name.startsWith('ihn6:') && bytes instanceof ArrayBuffer) {
      const kind = new Uint8Array(bytes)[0];
      if (kind === 0x18) window.inkSync.presence++;
      if (kind === 0x03) window.inkSync.batches++;
      if (kind >= 0x10 && kind <= 0x13) window.inkFrames.push(kind);
    }
    return send.apply(this, arguments);
  };
}

export const repeatReplayModes = ['repeat5', 'repeat4', 'repeat3', 'repeat2', 'endpoint', 'twice'];
export const splitReplayModes = ['split2', 'split3', 'split4', 'overlap2', 'overlap4', 'middle'];
export const replayModes = ['pressure', 'tilt', 'target', 'raw parent', 'raw centroid', 'summary only'];

// Each arc has seven positions including contact and the new point after the replay.
// Sample the active canvas before lifting. The production build has no point counter.
export async function replayPenArcs(el, { modes, rows, y }) {
  const rect = el.getBoundingClientRect();
  const counts = [];
  const tile = el.parentElement.querySelector('.pen-tile');
  const ink = (i, y) => {
    const area = tile.getBoundingClientRect();
    const p = { x: rect.x + (150 + i * 110) * rect.width / 794, y: rect.y + y * rect.height / 1123 };
    const data = tile.getContext('2d').getImageData((p.x - area.x) * tile.width / area.width - 3,
      (p.y - area.y) * tile.height / area.height - 8, 6, 16).data;
    return data.some((v, j) => j % 4 === 3 && v > 100);
  };
  for (let k = 0; k < rows * modes.length; k++) {
    const i = k % modes.length, mode = modes[i];
    const top = y + Math.floor(k / modes.length) * 65;
    const t = performance.now();
    const point = (type, x, y = 0, extra = {}, time = t) => {
      const e = new PointerEvent(type, { bubbles: true, pointerId: 7, pointerType: 'pen', isPrimary: true,
        clientX: rect.x + (130 + i * 110 + x) * rect.width / 794, clientY: rect.y + (top + y) * rect.height / 1123,
        buttons: type === 'pointerup' ? 0 : 1, pressure: type === 'pointerup' ? 0 : 0.6, ...extra });
      Object.defineProperty(e, 'timeStamp', { value: time });
      return e;
    };
    const path = [[4, 0], [12, -24], [20, -32], [28, -24], [36, 0]];
    el.dispatchEvent(point('pointerdown', 0));
    // The aggregate event can land inside the curve even though every
    // original sample lies on the arc. Check before the next move as well.
    const summary = mode === 'summary only' || mode === 'single original' || mode === 'newer move';
    const raw = point('pointerrawupdate', mode === 'raw centroid' || summary ? 20 : 36, 0, mode === 'raw parent' ? { tiltX: 1 } : {});
    Object.defineProperty(raw, 'getCoalescedEvents', { value: () => path.map(([x, y]) => point('pointerrawupdate', x, y)) });
    (mode === 'target' ? el.parentElement : el).dispatchEvent(raw);
    let rawChord = false;
    const time = mode === 'newer move' ? t + 1 : t;
    if (summary) {
      // The unbundled same-time move repeats the raw summary. A new
      // timestamp or an actual original at this position must survive.
      const centre = point('pointermove', 20, 0, { tiltX: 1 }, time);
      if (mode === 'single original') Object.defineProperty(centre, 'getCoalescedEvents', { value: () => [centre] });
      el.dispatchEvent(centre);
    }
    if (mode === 'raw centroid' || summary) {
      await new Promise(requestAnimationFrame);
      rawChord = ink(i, top);
    }
    if (mode.startsWith('repeat') || mode === 'endpoint' || mode === 'twice') {
      // One display event reaches the tip. The next contains a repeated
      // run ending at the same tip followed by a genuinely new sample.
      for (let n = 0; n < (mode === 'twice' ? 2 : 1); n++) {
        const echo = point('pointermove', ...path.at(-1));
        if (mode !== 'endpoint') {
          Object.defineProperty(echo, 'getCoalescedEvents', { value: () =>
            path.map(([x, y]) => point('pointermove', x, y)) });
        }
        el.dispatchEvent(echo);
        await new Promise(requestAnimationFrame);
        rawChord ||= ink(i, top);
      }
      if (mode.startsWith('repeat')) path.splice(0, path.length - Number(mode.at(-1)));
    }
    if (mode.startsWith('split') || mode.startsWith('overlap') || mode === 'middle') {
      // The second move can include originals already seen in the first.
      // Check between moves too, when a temporary chord would be visible.
      const prefix = mode === 'middle' ? path.splice(0, 4).slice(1)
        : mode.startsWith('overlap') ? path.slice(0, Number(mode.at(-1)))
        : path.splice(0, Number(mode.slice(5)));
      const partial = point('pointermove', ...prefix.at(-1));
      Object.defineProperty(partial, 'getCoalescedEvents', { value: () =>
        prefix.map(([x, y]) => point('pointermove', x, y)) });
      el.dispatchEvent(partial);
      await new Promise(requestAnimationFrame);
      rawChord = ink(i, top);
    }
    const move = point('pointermove', 40, 0, {}, time);
    const extra = mode === 'pressure' ? { pressure: 0.601 } : mode === 'tilt' ? { tiltX: 1 } : {};
    if (!summary) {
      Object.defineProperty(move, 'getCoalescedEvents', { value: () => [...path, [40, 0]].map(([x, y]) => point('pointermove', x, y, extra)) });
    }
    el.dispatchEvent(move);
    await new Promise(requestAnimationFrame);
    counts.push({ points: window.__IHN_TEST_API__?.cmd('editor.pen.state').points, arc: ink(i, top - 32), chord: rawChord || ink(i, top) });
    el.dispatchEvent(point('pointerup', 40, 0, {}, time));
  }
  return counts;
}
