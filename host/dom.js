// DOM op applier (ARCHITECTURE §3.3 family 1): node handles, listeners and event encoding. A dumb executor of
// rust/crates/ihn-app/src/dom.rs; ops on a missing node are ignored, like 5.18.0's `element?.…`.

const DOM = 1 << 8;
const KIND_DOM = 1, KIND_POINTER = 2;
const BARREL_START = 16, VIEWPORT_MOVE = 32, PEN_SURFACE = 64, SKIP_SURFACE_PEN = 128; // abi::listen
const POINTER_TYPE = { mouse: 1, pen: 2, touch: 3 };
export default function install(host) {
  // Handles are chosen by Rust: 1..4 fixed, 16.. the ids of index.html, 1024.. dynamic.
  const nodes = [null, document, window, document.documentElement, document.body];
  let longStyle = null; // the last long STYLE value (see the STYLE op)
  // listener id → Map(event type → entry): one id may serve several event types of one node (the document title's
  // focus/blur/keydown/pointerdown/click); listening again with an id and type replaces that pair only.
  const listeners = new Map();
  let penSurface = null;
  const observers = new Map();
  // node → its handle, or an array when Rust holds several handles to one node (a `Ui` id that is also queried).
  const handles = new WeakMap();
  const forget = h => {
    const node = nodes[h], known = node && handles.get(node);
    if (known === h) handles.delete(node);
    else if (Array.isArray(known)) handles.set(node, known.filter(other => other !== h));
    nodes[h] = null;
  };
  const set = (h, node) => {
    if (!h) return;
    forget(h);
    if (!node) return;
    nodes[h] = node;
    const known = handles.get(node);
    handles.set(node, known === undefined ? h : [].concat(known, h));
  };
  host.node = h => nodes[h] || null;
  // Only the pointer-transparent tip is replaced on context loss.
  // Its input listeners live on the page wrapper.
  host.resetCanvas = h => {
    const node = nodes[h], fresh = node.cloneNode(false);
    node.replaceWith(fresh);
    set(h, fresh);
    return fresh;
  };
  for (let h = 1; h < nodes.length; h += 1) handles.set(nodes[h], h);

  // Known handles from the event target upwards, nearest first.
  const path = target => {
    const found = [];
    for (let node = target; node; node = node.parentNode || node.host) {
      const known = handles.get(node);
      if (typeof known === 'number') found.push(known);
      else if (known) found.push(...known);
    }
    return found;
  };
  const flags = (event, found) => (event.ctrlKey ? 1 : 0) | (event.shiftKey ? 2 : 0) | (event.altKey ? 4 : 0)
    | (event.metaKey ? 8 : 0) | (event.isComposing ? 16 : 0) | (event.repeat ? 32 : 0)
    | (event.target?.checked === true ? 64 : 0) | (event.isTrusted ? 128 : 0) | (event.isPrimary ? 256 : 0)
    | (found.length && nodes[found[0]] === event.target ? 512 : 0)
    | ((event.dataTransfer || event.clipboardData) && Array.from((event.dataTransfer || event.clipboardData).types || []).includes('Files') ? 1024 : 0);
  const sample = (w, e) => w.f64(e.clientX).f64(e.clientY).f64(e.timeStamp).f32(e.pressure).f32(e.tiltX).f32(e.tiltY).u32(e.buttons);
  const touches = (w, list) => {
    w.u32(list ? list.length : 0);
    for (let i = 0; list && i < list.length; i += 1) w.i32(list[i].identifier).f64(list[i].clientX).f64(list[i].clientY);
  };

  // The next pointermove can replay several accepted raw updates. Different
  // positions may share a timestamp, so compare every sample in order.
  // Keep the latest second at 240 Hz. Even a raw-only contact with
  // thousands of points can finish with a short coalesced replay.
  const RAW_LIMIT = 256;
  const rawSamples = [];
  let raw = null, rawNode = 0, rawResult = 0, rawCount = 0, rawDrained = false;
  // Raw input owns the pressure at an accepted position. A move can
  // repeat the same path with rounded pressure or tilt, even across a
  // capture target change within the same drawing listener.
  const samePosition = (a, b) => a.timeStamp === b.timeStamp && a.clientX === b.clientX && a.clientY === b.clientY && a.buttons === b.buttons;
  const sameSample = (a, b) => samePosition(a, b) && a.pressure === b.pressure && a.tiltX === b.tiltX && a.tiltY === b.tiltY;

  function resetRaw() {
    raw = null;
    rawDrained = false;
    rawCount = rawSamples.length = 0;
  }

  function rememberRaw(h, event, batch, result) {
    if (rawDrained || (raw && (raw.pointerId !== event.pointerId || rawNode !== h))) resetRaw();
    // In the usual one-to-one case just retain the event.
    if (raw || batch?.length) {
      if (!rawCount && raw) rawSamples[rawCount++] = raw;
      const n = batch?.length || 0;
      for (let i = 0; i < n; i++) rawSamples[rawCount++ % RAW_LIMIT] = batch[i];
      // Mirror PointerBatch::samples. A same-time aggregate is not an
      // additional raw position and must not break the next replay match.
      if (!n || event.timeStamp > batch[n - 1].timeStamp || event.buttons !== batch[n - 1].buttons) {
        rawSamples[rawCount++ % RAW_LIMIT] = event;
      }
    }
    raw = event;
    rawNode = h;
    rawResult = result;
  }

  function rawEndpoint() {
    return rawCount ? rawSamples[(rawCount - 1) % RAW_LIMIT] : raw;
  }

  // Moves can repeat overlapping parts of a raw batch before a final
  // replay ending at its tip. Keep the entire bounded history until then.
  // A single interior point could be a genuine reversal on a coarse clock.
  function rawSegment(batch) {
    if (batch.length < 2 || batch.length >= Math.min(rawCount, RAW_LIMIT)) return false;
    const end = rawCount - batch.length;
    for (let start = Math.max(0, rawCount - RAW_LIMIT); start < end; start++) {
      if (!samePosition(rawSamples[start % RAW_LIMIT], batch[0])) continue;
      let i = 1;
      while (i < batch.length && samePosition(rawSamples[(start + i) % RAW_LIMIT], batch[i])) i++;
      if (i === batch.length) return true;
    }
    return false;
  }

  function replayLength(batch) {
    if (!rawCount) return samePosition(raw, batch[0]) ? 1 : 0;
    const endpoint = rawEndpoint();
    // The Rust pen rejects samples older than the last point anyway.
    // After wraparound, match only the remaining, possibly same-time,
    // prefix. Never skip a new point on timestamp alone.
    let start = 0;
    if (rawCount > RAW_LIMIT) {
      while (start < batch.length && batch[start].timeStamp < endpoint.timeStamp) start++;
    }
    for (let len = Math.min(rawCount, RAW_LIMIT, batch.length - start); len > 0; len--) {
      if (!samePosition(endpoint, batch[start + len - 1])) continue;
      let i = 0;
      while (i < len - 1 && samePosition(rawSamples[(rawCount - len + i) % RAW_LIMIT], batch[start + i])) i++;
      if (i === len - 1) return start + len;
    }
    return 0;
  }

  function encodePointer(id, h, kind, event, coalesced) {
    const count = coalesced ? coalesced.length : 0;
    // Moves carry no target path, except a pen move with its side button held: with the button pressed in the air
    // first, touching the page arrives as a move (chorded buttons), and Rust starts the eraser contact from it.
    const found = (kind === 2 || kind === 9) && !(event.pointerType === 'pen' && event.buttons & 2) ? [] : path(event.target);
    const w = host.writer.begin(76 + count * 40 + found.length * 4);
    w.u32(id).u32(h).u8(kind).u8(POINTER_TYPE[event.pointerType] || 0).i32(event.pointerId).i32(event.button).u32(flags(event, found));
    sample(w, event);
    w.u32(count);
    for (let i = 0; i < count; i += 1) sample(w, coalesced[i]);
    w.u32(found.length);
    for (const handle of found) w.u32(handle);
    return w;
  }

  // `ty` = the `abi::ety` code Rust sent with the listen (or observe) for this event type.
  function encodeDom(id, h, event, ty) {
    const found = path(event.target), related = path(event.relatedTarget);
    const target = event.target;
    const key = event.key || '', code = event.code || '';
    // A contenteditable target (the document title) reports its text: it has no `value`.
    const raw = target && typeof target.value === 'string' ? target.value : target?.isContentEditable ? target.textContent : event.animationName || event.propertyName || '';
    const value = typeof raw === 'string' ? raw : '';
    const data = event.dataTransfer?.files?.length ? event.dataTransfer.files
      : event.clipboardData || (target?.files?.length ? target.files : null);
    const count = (event.touches?.length || 0) + (event.changedTouches?.length || 0);
    const w = host.writer.begin(112 + (key.length + code.length + value.length) * 3 + (found.length + related.length) * 4 + count * 20);
    w.u32(id).u32(h).u8(ty).u32(flags(event, found)).f64(event.timeStamp ?? performance.now())
      .i32(event.button ?? 0).u32(event.buttons || 0)
      .f64(event.clientX || 0).f64(event.clientY || 0).f64(event.deltaX || 0).f64(event.deltaY || 0)
      .u32(event.deltaMode || 0).i32(event.detail | 0).u8(POINTER_TYPE[event.pointerType] || 0).u32(host.hold(data))
      .str(key).str(code).str(value).u32(found.length);
    for (const handle of found) w.u32(handle);
    w.u32(related.length);
    for (const handle of related) w.u32(handle);
    touches(w, event.touches);
    touches(w, event.changedTouches);
    return w;
  }

  function dispatch(id, h, kind, event, code, latestOnly = false) {
    let coalesced;
    if (!latestOnly && (kind === 2 || (kind === 9 && event.pointerType === 'pen' && event.buttons & 1))) {
      try { coalesced = event.getCoalescedEvents?.(); } catch (_) { /* synthetic input */ }
      // While matching a raw batch, even one original sample is evidence
      // that this position is real, rather than a repeated display summary.
      if (coalesced?.length === 1 && !(kind === 2 && rawCount) && sameSample(coalesced[0], event)) coalesced = null;
    }
    if (raw && kind && kind !== 9 && event.pointerId === raw.pointerId) {
      const match = kind === 2 && rawNode === h && event.pointerType === 'pen'
        && event.buttons === 1;
      const count = coalesced?.length || 0;
      const skip = match && count ? replayLength(coalesced) : 0;
      if (match && count && !skip && rawSegment(coalesced)) return rawResult;
      // Like PointerBatch::samples, use either the original samples or
      // the display event. The latter can contain a resampled position.
      // With no originals a move may echo the raw summary (including
      // its timestamp) instead of the accepted endpoint. Never append
      // that summary, even when the move rounds the pressure or tilt.
      const handled = match && (count ? skip === count
        : sameSample(rawEndpoint(), event) || (rawEndpoint() !== raw && samePosition(raw, event)));
      // A display batch can end at the tip, then appear again at the
      // start of the next move. Retain the ordered samples until the
      // next raw update or a genuinely new move. No copy or new buffer.
      if (handled && rawCount > 1) {
        rawDrained = true;
        return rawResult;
      }
      resetRaw();
      if (handled) return rawResult;
      // Preserve every additional hardware sample, even at the same timestamp.
      if (skip) coalesced = coalesced.slice(skip);
    }
    const result = host.enter(() => {
      const w = kind ? encodePointer(id, h, kind, event, coalesced) : encodeDom(id, h, event, code);
      return host.ex.ihn_event(kind ? KIND_POINTER : KIND_DOM, w.base, w.length);
    });
    if (kind === 9) {
      if (result && event.pointerType === 'pen' && event.buttons === 1) rememberRaw(h, event, coalesced, result);
      else resetRaw();
    }
    return result;
  }

  // `code` > 128: a pointer type (`abi::ptr` kind + 128), encoded as a pointer batch.
  function listen(h, type, id, bits, code) {
    const node = nodes[h];
    if (!node) return;
    let byType = listeners.get(id);
    if (!byType) listeners.set(id, byType = new Map());
    const old = byType.get(type);
    // A stroke toggles only the idle filter. Preserve registration order
    // and avoid allocating two new handlers for every letter.
    if (old?.node === node && old.h === h && old.code === code && (old.bits ^ bits) === BARREL_START) {
      old.bits = bits;
      return;
    }
    const kind = code > 128 ? code - 128 : 0;
    const viewport = !!(bits & VIEWPORT_MOVE);
    const options = { capture: !!(bits & 1), once: !!(bits & 4) };
    if (bits & 2) options.passive = true;
    else if (bits & 8) options.passive = false;
    const registration = { node, h, code, bits, capture: options.capture, fn: null };
    const fn = event => {
      if (options.once) {
        listeners.get(id)?.delete(type);
        if (registration === penSurface) penSurface = null;
      }
      // A surface press already records activity in the editor. Avoid
      // serializing the same pointer batch and target path in capture.
      if ((bits & SKIP_SURFACE_PEN) && event.pointerType === 'pen' && penSurface?.node.contains(event.target)) return;
      // abi::listen. Filter before asking the browser for coalesced events
      // or crossing into wasm. The active drawing listener has neither flag.
      if ((registration.bits & BARREL_START) && (event.pointerType !== 'pen' || !(event.buttons & 2))) return;
      if (viewport && event.pointerType === 'pen') return;
      const result = dispatch(id, h, kind, event, code, viewport);
      if (!result) return;
      if (result & 1) event.preventDefault();
      if (result & 2) event.stopPropagation();
      if (result & 4) event.stopImmediatePropagation();
      if (result & 8 && event.dataTransfer) event.dataTransfer.dropEffect = 'copy';
    };
    if (type === 'ready') {
      // An Animation's `ready` promise (there is no event): one dispatch when it resolves, unless unlistened before.
      const entry = { node, fn: null, capture: false };
      byType.set(type, entry);
      node.ready?.then(() => {
        if (listeners.get(id)?.get(type) !== entry) return;
        listeners.get(id).delete(type);
        dispatch(id, h, 0, { timeStamp: performance.now() }, code);
      }, () => {});
      return;
    }
    if (old) old.node.removeEventListener(type, old.fn, { capture: old.capture });
    if (old === penSurface) penSurface = null;
    if (bits & PEN_SURFACE) penSurface = registration;
    registration.fn = fn;
    byType.set(type, registration);
    node.addEventListener(type, fn, options);
  }
  function unlisten(id) {
    const byType = listeners.get(id);
    if (!byType) return;
    for (const [type, entry] of byType) {
      if (entry === penSurface) penSurface = null;
      entry.node.removeEventListener(type, entry.fn, { capture: entry.capture });
    }
    listeners.delete(id);
  }
  // One observer per listener id; further `observe` ops with that id add nodes to it. Each callback is one event.
  function observe(h, id, what, filter, code) {
    const node = nodes[h];
    if (!node) return;
    let observer = observers.get(id);
    if (!observer) {
      const Observer = what ? window.MutationObserver : window.ResizeObserver;
      if (!Observer) return; // v5: `typeof ResizeObserver !== 'undefined'`
      observer = new Observer(entries => dispatch(id, h, 0, { target: entries[0]?.target }, code));
      observers.set(id, observer);
    }
    if (!what) return observer.observe(node);
    const options = { attributes: !!(what & 1), childList: !!(what & 2), subtree: !!(what & 4), characterData: !!(what & 8) };
    if (filter) options.attributeFilter = filter.split(',');
    observer.observe(node, options);
  }
  function unobserve(id) {
    observers.get(id)?.disconnect();
    observers.delete(id);
  }
  // `Host::ask` (ops 16.. of the `host_intl` import): synchronous platform reads answered as text.
  host.ask = (op, fields) => {
    switch (op) {
      case 16: {
        const node = nodes[fields[0]];
        if (!(node instanceof Element)) return '';
        const style = getComputedStyle(node);
        return fields[1].includes('-') ? style.getPropertyValue(fields[1]) : String(style[fields[1]] ?? '');
      }
      case 17: return matchMedia(fields[0]).matches ? '1' : '0';
      case 18: return path(document.elementFromPoint(Number(fields[0]), Number(fields[1]))).join(',');
      case 19: return path(document.activeElement).join(',');
      case 20: return nodes[fields[0]]?.hasPointerCapture?.(Number(fields[1])) ? '1' : '0';
      default: return null;
    }
  };
  function insertHtml(h, parent, before, html) {
    if (!parent) return set(h, null);
    const template = document.createElement('template');
    template.innerHTML = html;
    const first = template.content.firstElementChild;
    parent.insertBefore(template.content, before);
    set(h, first);
  }
  function style(node, name, value) {
    if (!node) return;
    if (name.includes('-')) {
      if (value === null) node.style.removeProperty(name);
      else node.style.setProperty(name, value);
    } else node.style[name] = value === null ? '' : value;
  }
  function scrollTo(node, x, y, behavior) {
    const options = {};
    if (!Number.isNaN(x)) options.left = x;
    if (!Number.isNaN(y)) options.top = y;
    if (behavior) options.behavior = behavior === 1 ? 'smooth' : 'instant';
    node?.scrollTo?.(options);
  }
  const quiet = fn => { try { fn(); } catch (_) { /* v5 swallows these too */ } };
  const prop = r => {
    const tag = r.u8();
    return tag === 0 ? r.str() : tag === 1 ? r.f64() : r.u8() !== 0;
  };

  return {
    [DOM | 1]: r => set(r.u32(), document.getElementById(r.str())),
    [DOM | 2]: r => { const h = r.u32(), root = nodes[r.u32()]; set(h, root?.querySelector?.(r.str())); },
    [DOM | 3]: r => set(r.u32(), document.createElement(r.str())),
    [DOM | 4]: r => insertHtml(r.u32(), nodes[r.u32()], nodes[r.u32()] || null, r.str()),
    [DOM | 5]: r => {
      const h = r.u32();
      let node = nodes[r.u32()];
      for (const index of r.bytes()) node = node?.children[index];
      set(h, node);
    },
    [DOM | 6]: r => { const parent = nodes[r.u32()], before = nodes[r.u32()] || null, node = nodes[r.u32()]; if (parent && node) parent.insertBefore(node, before); },
    [DOM | 7]: r => nodes[r.u32()]?.remove?.(),
    [DOM | 8]: r => forget(r.u32()),
    [DOM | 9]: r => {
      const node = nodes[r.u32()], name = r.str(), value = r.ostr();
      if (value === null) node?.removeAttribute(name);
      else node?.setAttribute(name, value);
    },
    [DOM | 10]: r => { const node = nodes[r.u32()], name = r.str(), value = prop(r); if (node) node[name] = value; },
    [DOM | 11]: r => { const node = nodes[r.u32()], text = r.str(); if (node) node.textContent = text; },
    [DOM | 12]: r => { const node = nodes[r.u32()], name = r.str(); node?.classList.toggle(name, r.u8() !== 0); },
    [DOM | 13]: r => { const node = nodes[r.u32()], value = r.str(); if (node) node.className = value; },
    [DOM | 14]: r => {
      const node = nodes[r.u32()], name = r.str(), len = r.host.view().getUint32(r.p, true);
      // abi.rs SAME_LONG_STYLE: the last value of at least LONG_STYLE (16 KiB) bytes again.
      if (len === 0xfffffffe) { r.p += 4; return style(node, name, longStyle); }
      const value = r.ostr();
      if (value !== null && len >= 16384) longStyle = value;
      style(node, name, value);
    },
    [DOM | 15]: r => listen(r.u32(), r.str(), r.u32(), r.u8(), r.u8()),
    [DOM | 16]: r => unlisten(r.u32()),
    [DOM | 17]: r => { const node = nodes[r.u32()], preventScroll = r.u8() !== 0; node?.focus?.({ preventScroll }); },
    [DOM | 18]: r => nodes[r.u32()]?.blur?.(),
    [DOM | 19]: r => scrollTo(nodes[r.u32()], r.f64(), r.f64(), r.u8()),
    [DOM | 20]: r => {
      const h = r.u32(), node = nodes[r.u32()];
      const keyframes = JSON.parse(r.str()), options = JSON.parse(r.str());
      set(h, node?.animate?.(keyframes, options));
    },
    [DOM | 21]: r => { const animation = nodes[r.u32()]; quiet(() => animation?.cancel()); },
    [DOM | 22]: r => { const animation = nodes[r.u32()]; quiet(() => animation?.finish()); },
    [DOM | 23]: r => {
      const node = nodes[r.u32()], id = r.i32(), on = r.u8() !== 0;
      if (raw?.pointerId === id) resetRaw();
      quiet(() => (on ? node?.setPointerCapture(id) : node?.releasePointerCapture(id)));
    },
    [DOM | 24]: r => {
      const node = nodes[r.u32()], action = r.u8();
      quiet(() => (action === 0 ? node?.show() : action === 1 ? node?.showModal() : node?.close()));
    },
    [DOM | 25]: r => nodes[r.u32()]?.click?.(),
    [DOM | 26]: r => { const node = nodes[r.u32()], html = r.str(); if (node) node.innerHTML = html; },
    [DOM | 27]: r => nodes[r.u32()]?.select?.(),
    [DOM | 28]: r => observe(r.u32(), r.u32(), r.u8(), r.str(), r.u8()),
    [DOM | 29]: r => unobserve(r.u32()),
    [DOM | 30]: r => {
      const animation = nodes[r.u32()], play = r.u8(), keyframes = r.ostr(), sync = nodes[r.u32()];
      quiet(() => {
        if (keyframes !== null) animation?.effect?.setKeyframes(JSON.parse(keyframes));
        if (play === 1) animation?.play();
        else if (play === 2) animation?.pause();
        else if (play === 3 && animation) {
          // WAAPI reverse() at time zero rewinds from the far endpoint.
          // An immediate Back should finish here without showing the far end.
          if (animation.currentTime > 0) animation.reverse();
          else {
            animation.playbackRate = -1;
            animation.finish();
          }
        }
        if (sync && animation) animation.startTime = sync.startTime;
      });
    }
  };
}
