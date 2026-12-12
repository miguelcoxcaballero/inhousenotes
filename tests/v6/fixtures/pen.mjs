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
