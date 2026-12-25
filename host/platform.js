// Effect family 3.6 (0xa0..0xdf): Google Identity Services, the Android `InhouseNative` bridges and the callbacks
// Android evaluates, the shared updater, file lists, clipboard, share, download, fullscreen and history. A dumb
// executor of rust/crates/ihn-app/src/shell/fx.rs; app mode is the one thing decided here, because it must be
// known before the wasm starts (ARCHITECTURE §3.7).
//
// Results: host.io(req, status, obj, bytes) with status 0 done, -1 not available, -2 failed (bytes = message),
// -3 cancelled by the user. `req` 0 means "no answer wanted".

import { writeAndroidPdf } from './pdf-channel.js';

const FX = 3 << 8;
const CHAN = { OAUTH: 1, PDF_EXPORT: 2, SPEECH: 7, POPSTATE: 0x10 };
const MODE_APP = 1, BOOT_SIGNED_IN = 256;
const encoder = new TextEncoder();

// v5: app-v5.js:detectInhouseApp
function detectApp(params) {
  const flag = params.get('inhouse_app');
  const store = fn => { try { return fn(); } catch (_) { return null; } };
  if (flag === '0' || flag === 'false') {
    store(() => localStorage.removeItem('inhouseNotesAppMode'));
    return false;
  }
  if (flag === '1' || flag === 'true' || /\bInhouseNotesApp\/\d+(?:\.\d+)?\b/i.test(navigator.userAgent || '')) {
    store(() => localStorage.setItem('inhouseNotesAppMode', '1'));
    return true;
  }
  return store(() => localStorage.getItem('inhouseNotesAppMode')) === '1';
}

// AndroidX delivers a committed Back gesture only while a child screen owns
// navigation. The same buttons as a tap invoke the Rust transition / save
// barrier. No history entries, repeated polling or native page reloads.
function bindAndroidBack(channel) {
  const home = document.getElementById('drive-home');
  const editor = document.getElementById('editor-view');
  if (!channel || !home || !editor) return;
  const editing = () => !editor.classList.contains('hidden');
  const inFolder = () => !home.classList.contains('hidden') && home.classList.contains('folder-open');
  let active = false;
  const update = () => {
    const next = editing() || inFolder();
    if (active !== next) {
      channel.postMessage(next ? 'enter' : 'leave');
      active = next;
    }
  };
  channel.onmessage = ({ data }) => {
    if (data !== 'back' || !(editing() || inFolder())) return;
    // A modal must never turn Back into a confirmation or a document exit.
    const modal = document.querySelector('.modal-overlay.visible');
    if (modal) {
      modal.querySelector('[id$="-cancel"], .panel-close, #btn-close-share-modal, #drive-bin-close')?.click();
      return;
    }
    const close = document.querySelector('.save-debug-backdrop.visible .save-debug-close, #presence-popup:not(.hidden) .presence-popup-close, #pages-panel.visible #panel-close, #timeline-panel.visible #btn-close-timeline');
    if (close) return close.click();
    if (document.querySelector('.drive-profile-menu:not(.hidden), .drive-card-dropdown:not(.hidden), .drive-color-popup')) {
      document.body.click();
      return;
    }
    if (document.querySelector('#drive-create-menu:not([hidden])')) return document.getElementById('btn-drive-new').click();
    if (editing() && document.activeElement?.id === 'doc-title') document.activeElement.blur();
    document.getElementById(editing() ? 'btn-drive-home' : 'btn-folder-view-back').click();
  };
  const observer = new MutationObserver(update);
  for (const root of [home, editor]) observer.observe(root, {attributes:true, attributeFilter:['class']});
  window.addEventListener('pageshow', update);
  window.addEventListener('pagehide', () => {
    if (active) channel.postMessage('leave');
    active = false;
  });
  update();
}

export default function install(host) {
  const app = detectApp(host.config.params);
  if (app) bindAndroidBack(window.InhouseNavigation);
  document.documentElement.dataset.inhouseApp = app ? 'true' : 'false';
  window.INHOUSE_NOTES_APP = app;
  host.config.flags |= (app ? MODE_APP : 0) | (window.__INHOUSE_BOOT_SIGNED_IN__ === true ? BOOT_SIGNED_IN : 0);

  const text = value => encoder.encode(String(value ?? ''));
  const done = (req, status = 0, value = '') => { if (req) host.io(req, status, 0, text(value)); };
  const failed = (req, error) => done(req, error?.name === 'AbortError' ? -3 : -2, error?.message || error);
  const strings = r => { const list = []; for (let n = r.u32(); n > 0; n -= 1) list.push(r.str()); return list; };
  let updates = null, ear = null;
  const auth = window.InhouseGoogleOAuth.create({
    clientId: '435784295430-cmug30o42f1vu4ijgor9sjb0ro4oo37o.apps.googleusercontent.com',
    androidClientId: app ? '435784295430-9ta7t92s33r25bamvrnbmgt65iihqpfo.apps.googleusercontent.com' : undefined,
    redirectUri: 'com.local.inhousenotes:/oauth2redirect',
    scope: 'https://www.googleapis.com/auth/drive',
    sessionKey: 'inhouse-notes-oauth-v1', refreshKey: 'drive-refresh-token-v1',
    hint: () => localStorage.getItem('drive-hint-email'),
    openAuthUrl: app ? url => window.InhouseNative.openAuthUrl(url) : undefined
  });
  window.handleInhouseNativeOAuth = payload => {
    const waiting = auth.hasPendingRequest();
    auth.handleCallback(payload).then(session => {
      if (session && !waiting) host.message(CHAN.OAUTH, JSON.stringify(session));
    }).catch(() => { if (!waiting) host.message(CHAN.OAUTH, ''); });
    return true;
  };
  // v5: app-v5.js:handleInhousePdfExportResult
  window.handleInhousePdfExportResult = payload => {
    host.message(CHAN.PDF_EXPORT, typeof payload === 'string' ? payload : JSON.stringify(payload ?? null));
  };
  window.addEventListener('popstate', () => host.message(CHAN.POPSTATE, location.href));

  return {
    [FX | 0xa0]: r => done(r.u32(), window.google?.accounts?.oauth2 ? 0 : -1),
    [FX | 0xa1]: r => {
      const req = r.u32(), interactive = r.u8() !== 0;
      auth.request(interactive).then(session => done(req, 0, JSON.stringify(session)), error => failed(req, error));
    },
    [FX | 0xa2]: () => auth.signOut(),
    [FX | 0xa3]: () => auth.invalidate(),
    // native_call(u32 req, str method, u32 n, n × str) → 0 and String(result); -1 when the bridge lacks the method.
    [FX | 0xa4]: r => {
      const req = r.u32(), method = r.str(), args = strings(r), native = window.InhouseNative;
      if (typeof native?.[method] !== 'function') return done(req, -1);
      try { done(req, 0, native[method](...args)); } catch (error) { failed(req, error); }
    },
    // Status 1 means Android published the entire binary stream. Status 0
    // starts the original chunk protocol for installed APKs. Once a transfer
    // starts, never retry it via another channel on an ambiguous failure.
    [FX | 0xa6]: r => {
      const req = r.u32(), blob = host.obj(r.u32()), name = r.str(), limit = r.u32();
      const channel = window.InhousePdfChannel;
      if (typeof channel?.postMessage === 'function') {
        writeAndroidPdf(channel, req, blob, name, limit).then(() => done(req, 1), error => failed(req, error));
        return;
      }
      const native = window.InhouseNative;
      if (typeof native?.beginPdfExport !== 'function') return done(req, -1);
      try { native.beginPdfExport(name); } catch (error) { return failed(req, error); }
      done(req);
    },
    // Encode just one slice in the browser. The legacy Android bridge
    // accepts base64 and writes synchronously. Acknowledge only after
    // the write returns, so storage failures never publish a partial PDF.
    [FX | 0xa5]: r => {
      const req = r.u32(), blob = host.obj(r.u32()), start = r.f64(), end = r.f64();
      try {
        const part = blob.slice(start, end);
        if (!part.size) throw new Error('Empty PDF chunk');
        const reader = new FileReader();
        reader.onloadend = () => {
          try {
            if (reader.error) throw reader.error;
            const data = reader.result, offset = data.indexOf(',') + 1;
            if (!offset || data.length - offset !== 4 * Math.ceil(part.size / 3)) throw new Error('Incomplete PDF chunk');
            window.InhouseNative.appendPdfExportChunk(data.slice(offset));
          } catch (error) { return failed(req, error); }
          done(req, end < blob.size ? 1 : 0);
        };
        reader.readAsDataURL(part);
      } catch (error) { failed(req, error); }
    },
    // updater_create(u32 req) → 0, or -1 when the shared updater script is missing. Verbatim from 5.18.0.
    // v5: app-v5.js § 4.1 "Inhouse services updater"
    [FX | 0xa8]: r => {
      const req = r.u32();
      if (!window.InhouseServicesUpdater) return done(req, -1);
      updates = window.InhouseServicesUpdater.create({
        appId: 'notes', appName: 'Inhouse Notes', repository: 'miguelcoxcaballero/inhousenotes',
        installedVersion: '1.0.2',
        install: release => {
          // Update stays inside the Android installer. GitHub is an
          // explicit recovery option, never an automatic redirect.
          if (window.InhouseNative?.installInhouseUpdate) window.InhouseNative.installInhouseUpdate(release.apkUrl, release.apkSha256);
          else if (window.InhouseNative?.installAppUpdate) window.InhouseNative.installAppUpdate(release.apkUrl);
          else throw new Error('Abre la app Android para instalar.');
        }
      });
      window.InhouseUpdater = updates;
      updates.start();
      done(req);
    },
    [FX | 0xa9]: () => updates?.settings(),
    // boot_signed_in(u8 value): the flag boot.js computed for the first paint.
    [FX | 0xaa]: r => { window.__INHOUSE_BOOT_SIGNED_IN__ = r.u8() !== 0; },
    // background(u32 req, u8 op, str json): InhouseBackground.schedule() / cancel() / complete(json) (boot.js).
    [FX | 0xab]: r => {
      const req = r.u32(), name = ['schedule', 'cancel', 'complete'][r.u8()], json = r.str(), bridge = window.InhouseBackground;
      if (typeof bridge?.[name] !== 'function') return done(req, -1);
      try { bridge[name](...(name === 'complete' ? [json] : [])); done(req); } catch (error) { failed(req, error); }
    },
    // files_take(u32 req, u32 src, u32 base, u8 images_only): `src` is the `obj` of a change, drop or paste event
    // (FileList or DataTransfer). The files become objects base, base+1, … → status = their count,
    // JSON `[{name, type, size, lastModified}]`. During a paste or drop it must run inside the event.
    // v5: app-v5.js:extractImageBlobsFromPasteEvent
    [FX | 0xb0]: r => {
      const req = r.u32(), src = host.obj(r.u32()), base = r.u32(), images = r.u8() !== 0;
      const wanted = file => !!file && (!images || String(file.type || '').startsWith('image/'));
      let files = [];
      if (images && src?.items) {
        files = Array.from(src.items).filter(wanted).map(item => item.getAsFile?.()).filter(Boolean);
      }
      if (!files.length) files = Array.from(src?.files || (src && src.length !== undefined ? src : [])).filter(wanted);
      files.forEach((file, i) => host.objs.set(base + i, file));
      if (req) host.io(req, files.length, 0, text(JSON.stringify(files.map(file => ({
        name: file.name || '', type: file.type || '', size: file.size, lastModified: file.lastModified || 0
      })))));
    },
    // clipboard_write(u32 req, str text)
    [FX | 0xb4]: r => {
      const req = r.u32(), value = r.str();
      if (!navigator.clipboard?.writeText) return done(req, -1);
      navigator.clipboard.writeText(value).then(() => done(req), error => failed(req, error));
    },
    // share(u32 req, u32 blob, str name, str type, str title) → -1 when the file cannot be shared here.
    [FX | 0xb8]: r => {
      const req = r.u32(), blob = host.obj(r.u32()), name = r.str(), type = r.str(), title = r.str();
      let file = null;
      try { file = blob && new File([blob], name, { type }); } catch (_) {}
      if (!file || !navigator.canShare || !navigator.share || !navigator.canShare({ files: [file] })) return done(req, -1);
      navigator.share({ files: [file], title }).then(() => done(req), error => failed(req, error));
    },
    // download(u32 blob, str name, f64 open_ms, f64 revoke_ms): `<a download>`; `open_ms` > 0 also opens the
    // object URL in a new window after that delay (Android WebView fallback).
    [FX | 0xb9]: r => {
      const blob = host.obj(r.u32()), name = r.str(), openMs = r.f64(), revokeMs = r.f64();
      if (!blob) return;
      const url = URL.createObjectURL(blob);
      try {
        const link = document.createElement('a');
        link.href = url;
        link.download = name;
        document.body.appendChild(link);
        link.click();
        link.remove();
        if (openMs > 0) setTimeout(() => { try { window.open(url, '_blank'); } catch (_) {} }, openMs);
      } finally {
        setTimeout(() => URL.revokeObjectURL(url), revokeMs);
      }
    },
    // listen(u32 req, str lang): one utterance, as text, from the browser's own recogniser → messages [u32 req][u8 what]:
    // 0 the microphone is open, 1 [text of this sentence so far], 3 the sentence ended and it goes on listening and, once,
    // 2 [why it stopped listening]. hush(): closes the microphone.
    [FX | 0xba]: r => {
      const req = r.u32(), lang = r.str(), media = navigator.mediaDevices;
      // The WebView of the Android app has the interface, but nothing behind it: there the app listens (InhouseSpeech.java).
      const Recognition = window.SpeechRecognition || window.webkitSpeechRecognition;
      const own = { abort() {} };
      let opening = 0;
      const tell = (what, value) => {
        if (ear !== own) return;
        const words = text(value), data = new Uint8Array(5 + words.length);
        new DataView(data.buffer).setUint32(0, req, true);
        data[4] = what;
        data.set(words, 5);
        host.message(CHAN.SPEECH, data);
      };
      const end = why => { clearTimeout(opening); tell(2, why); if (ear === own) ear = null; };
      const opened = () => { if (opening) { clearTimeout(opening); opening = 0; tell(0, ''); } };
      const start = () => {
        if (ear !== own) return;
        const it = new Recognition();
        let why = '', done = 0;
        own.abort = () => { clearTimeout(opening); it.abort(); };
        it.lang = lang || navigator.language;
        it.interimResults = true;
        // Without a pause between sentences, where that works: Chromium on Android repeats itself, and Safari never ends one.
        it.continuous = !!navigator.userAgentData && navigator.userAgentData.platform !== 'Android';
        it.onaudiostart = opened;
        it.onresult = event => {
          opened();
          const all = [...event.results];
          while (it.continuous && all[done]?.isFinal) { tell(1, all[done++][0].transcript); tell(3, ''); }
          if (all.length > done) tell(1, all.slice(done).map(result => result[0].transcript).join(''));
        };
        it.onerror = event => { why = event.error; };
        it.onend = () => end(why || (opening ? 'silent' : ''));
        // Some browsers never start, and never say so.
        opening = setTimeout(() => { end('silent'); it.abort(); }, 6000);
        try { it.start(); } catch (_) { end('unsupported'); }
      };
      ear?.abort();
      ear = own;
      // The sound itself, 16 kHz in one channel, message 4: what is said in it is found by the app.
      if (lang === '*') {
        const Sound = window.AudioContext || window.webkitAudioContext;
        if (app || !media?.getUserMedia || !Sound) return void Promise.resolve().then(() => end('no-recording'));
        const context = new Sound();
        let stream = null;
        own.abort = () => { clearTimeout(opening); stream?.getTracks().forEach(track => track.stop()); context.close().catch(() => {}); };
        media.getUserMedia({ audio: { channelCount: 1, echoCancellation: true, noiseSuppression: true, autoGainControl: true } }).then(it => {
          stream = it;
          if (ear !== own) return own.abort();
          const from = context.createMediaStreamSource(it), cut = context.createScriptProcessor(4096, 1, 1), step = context.sampleRate / 16000;
          let at = 0, sum = 0, n = 0;
          cut.onaudioprocess = event => {
            if (ear !== own) return;
            opened();
            const input = event.inputBuffer.getChannelData(0), out = [];
            for (const v of input) {
              sum += v; n++;
              if (++at >= step) { out.push(sum / n); at -= step; sum = n = 0; }
            }
            const data = new DataView(new ArrayBuffer(5 + out.length * 2));
            data.setUint32(0, req, true);
            data.setUint8(4, 4);
            out.forEach((v, i) => data.setInt16(5 + i * 2, Math.max(-1, Math.min(1, v)) * 32767, true));
            host.message(CHAN.SPEECH, new Uint8Array(data.buffer));
          };
          from.connect(cut);
          cut.connect(context.destination);
          it.getTracks()[0].onended = () => { own.abort(); end('aborted'); };
          opening = setTimeout(() => { own.abort(); end('silent'); }, 6000);
          return context.resume();
        }).catch(error => { own.abort(); end(error?.name === 'NotFoundError' ? 'audio-capture' : 'not-allowed'); });
        return;
      }
      if (app) {
        const device = window.InhouseSpeech;
        if (!device) return void Promise.resolve().then(() => end('outdated'));
        own.abort = () => device.postMessage('hush');
        device.onmessage = ({ data }) => {
          const [, id, what, words] = /^(\d+) (\d) ([^]*)$/.exec(data) || [];
          if (id !== String(req)) return;
          if (what === '2') end(words); else tell(+what, words);
        };
        return device.postMessage(`listen ${req} ${lang || navigator.language}`);
      }
      if (!Recognition) return void Promise.resolve().then(() => end('unsupported'));
      if (!media?.getUserMedia) return start();
      // Asked for here, so that a refusal is an answer; the recogniser opens a microphone of its own.
      Promise.resolve(navigator.permissions?.query({ name: 'microphone' })).then(it => it?.state === 'granted', () => false)
        .then(granted => granted || media.getUserMedia({ audio: true }).then(stream => stream.getTracks().forEach(track => track.stop())))
        .then(start, error => end(error?.name === 'NotFoundError' ? 'audio-capture' : 'not-allowed'));
    },
    [FX | 0xbb]: () => { ear?.abort(); ear = null; },
    // fullscreen(u8 on). v5: app-v5.js:toggleFullscreen
    [FX | 0xbc]: r => {
      const root = document.documentElement;
      const result = r.u8()
        ? (root.requestFullscreen || root.webkitRequestFullscreen)?.call(root)
        : (document.exitFullscreen || document.webkitExitFullscreen)?.call(document);
      result?.catch?.(() => {});
    },
    // dispatch_resize(): `window.dispatchEvent(new Event('resize'))`.
    [FX | 0xbd]: () => window.dispatchEvent(new Event('resize')),
    // navigate(u8 op, str url): 0 pushState, 1 replaceState, 2 back, 3 location.assign, 4 location.replace,
    // 5 reload, 6 window.open(url, '_blank').
    [FX | 0xc0]: r => {
      const op = r.u8(), url = r.str();
      if (op === 0) history.pushState(null, '', url);
      else if (op === 1) history.replaceState(null, '', url);
      else if (op === 2) history.back();
      else if (op === 3) location.assign(url);
      else if (op === 4) location.replace(url);
      else if (op === 5) location.reload();
      else if (op === 6) window.open(url, '_blank');
    }
  };
}
