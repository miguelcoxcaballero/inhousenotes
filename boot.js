(function bootInhouseNotes(root, documentRef) {
    'use strict';

    let nativeAssets={};
    try {nativeAssets=JSON.parse(documentRef.getElementById('inhouse-native-assets')?.textContent||'{}');}catch(_){}
    root.InhouseAssetUrl=path=>{
        const url=new URL(path,root.location.href),digest=nativeAssets[url.pathname];
        if(url.origin===root.location.origin&&digest)url.searchParams.set('native',digest);
        return url.href;
    };

    function applySavedTheme() {
        let dark = false;
        try {
            const storedTheme = localStorage.getItem('inhouse-theme');
            dark = storedTheme === 'dark'
                || (!storedTheme && root.matchMedia('(prefers-color-scheme: dark)').matches);
        } catch (error) {
            dark = !!(root.matchMedia && root.matchMedia('(prefers-color-scheme: dark)').matches);
        }
        const theme = dark ? 'dark' : 'light';
        const color = dark ? '#151515' : '#f5f5f0';
        documentRef.documentElement.dataset.theme = theme;
        documentRef.documentElement.style.backgroundColor = color;
        documentRef.getElementById('app-theme-color')?.setAttribute('content', color);
    }

    function selectBootDestination() {
        try {
            const raw = localStorage.getItem('drive-token-v1');
            let hasToken = false;
            if (raw) {
                const parsed = JSON.parse(raw);
                hasToken = !!(parsed?.token && parsed?.expiry
                    && String(parsed.grantedScopes || '').split(/\s+/)
                        .includes('https://www.googleapis.com/auth/drive')
                    && Date.now() < parsed.expiry - 60000);
            }
            const hasRefresh = !!localStorage.getItem('drive-refresh-token-v1');
            const returning = localStorage.getItem('drive-remember-v1') === '1' || !!localStorage.getItem('drive-hint-email');
            root.__INHOUSE_BOOT_SIGNED_IN__ = hasToken || hasRefresh || returning;
        } catch (error) {
            root.__INHOUSE_BOOT_SIGNED_IN__ = false;
        }
        documentRef.documentElement.dataset.bootDestination = root.__INHOUSE_BOOT_SIGNED_IN__
            ? 'drive'
            : 'welcome';
    }

    function revealInitialView() {
        const welcome = documentRef.getElementById('welcome-view');
        const home = documentRef.getElementById('drive-home');
        if (!root.__INHOUSE_BOOT_SIGNED_IN__) {
            if (!welcome) return;
            const reveal = () => welcome.classList.add('fonts-ready');
            if (documentRef.fonts?.load) {
                const fallback = setTimeout(reveal, 3000);
                const ready = () => { clearTimeout(fallback); reveal(); };
                documentRef.fonts.load('600 2.25rem Comfortaa').then(ready, ready);
            } else reveal();
            return;
        }
        // On logout CSS loads the logo font when Welcome becomes visible.
        welcome?.classList.add('hidden', 'fonts-ready');
        home?.classList.remove('hidden');

        const cardMarkup = '<div class="drive-card-skeleton" aria-hidden="true"><div class="skeleton-bar title"></div><div class="skeleton-preview"></div></div>';
        const folderMarkup = '<div class="drive-folder-card-skeleton" aria-hidden="true"><div class="skeleton-icon"></div><div class="skeleton-bar"></div></div>';
        const fill = (id, markup, count) => {
            const container = documentRef.getElementById(id);
            if (container) container.innerHTML = new Array(count + 1).join(markup);
        };
        fill('drive-recents', cardMarkup, 6);
        fill('drive-starred', cardMarkup, 6);
        fill('drive-shared', cardMarkup, 6);
        fill('drive-folders', folderMarkup, 4);
        fill('drive-folder-files', cardMarkup, 8);
        const status = documentRef.getElementById('drive-status');
        if (status) {
            status.innerHTML = '<span class="drive-status-skeleton" aria-hidden="true"></span>';
            status.setAttribute('aria-label', 'Loading your Drive');
        }
    }

    // ── Published release check ──
    // The browser can keep showing an older release after a reload: GitHub
    // Pages answers with HTTP caching, and an older service worker serves the
    // page from its offline copy. Ask the live site which release is
    // published (service-worker.js carries it), bypassing every cache. When
    // it is newer than the running one, refresh the registration and
    // reload, once per release per tab, and never while a document
    // is open in the editor (that waits until the tab is next shown).
    function readAppVersion() {
        const source = documentRef.getElementById('inhouse-app-version')?.textContent || '';
        return source.match(/APP_VERSION\s*=\s*['"](\d+\.\d+\.\d+)['"]/)?.[1] || '';
    }
    root.InhouseAppVersion = readAppVersion();

    // Start the first module while the browser is still parsing the shell.
    // The full editor stays deferred until Home has initialised.
    const local = ['127.0.0.1', 'localhost', '[::1]'].includes(root.location.hostname);
    const testBuild = local && new URLSearchParams(root.location.search).get('e2e') === '1';
    if (root.WebAssembly && root.InhouseAppVersion && root.fetch) {
        const path = testBuild ? 'wasm/ihn-test.wasm' : 'wasm/ihn.wasm';
        const url = root.InhouseAssetUrl(path + '?v=' + root.InhouseAppVersion);
        const pending = root.fetch(url).then(async response => {
            if (!response.ok) throw new Error(path + ': HTTP ' + response.status);
            if (WebAssembly.compileStreaming && response.headers.get('content-type') === 'application/wasm') {
                return WebAssembly.compileStreaming(response);
            }
            return WebAssembly.compile(await response.arrayBuffer());
        });
        // The host can retry a failed speculative load when it starts.
        root.InhouseBootModule = { url, pending: pending.catch(() => null) };
    }

    function compareVersions(a, b) {
        const x = a.split('.').map(Number);
        const y = b.split('.').map(Number);
        for (let i = 0; i < 3; i += 1) {
            if (x[i] !== y[i]) return x[i] - y[i];
        }
        return 0;
    }

    function watchPublishedVersion() {
        const running = readAppVersion();
        if (!running || typeof root.fetch !== 'function') return;
        // A hidden document processor finishes its run with the code it
        // loaded; the visible app owns release checks and reloads.
        if (new URLSearchParams(root.location.search || '').has('offline-worker')) return;
        const RELOAD_KEY = 'ihn-release-reload';
        let checking = false;
        let lastCheck = 0;
        // Opened straight into a notebook, the new release may still take
        // over while nobody has touched anything.
        let touched = false;
        for (const type of ['pointerdown', 'keydown']) {
            root.addEventListener(type, () => { touched = true; }, { once: true, capture: true });
        }

        const isEditing = () => {
            const editor = documentRef.getElementById('editor-view');
            return !!editor && !editor.classList.contains('hidden');
        };
        const isBusy = () => isEditing() && touched;

        // The app objects to closing while the document just left is still on
        // its way to Drive. Ask it the way the browser does, without a dialog.
        const isSaving = () => {
            const leaving = new Event('beforeunload', { cancelable: true });
            root.dispatchEvent(leaving);
            return leaving.defaultPrevented;
        };

        const reloadInto = async (published) => {
            try {
                if (root.sessionStorage.getItem(RELOAD_KEY) === published) return;
            } catch (error) {
                return; // Without a guard against reload loops, do nothing.
            }
            try {
                const registration = await root.navigator.serviceWorker?.getRegistration();
                await registration?.update();
            } catch (error) { /* the reload below still revalidates the page */ }
            while (isSaving()) await new Promise(resolve => setTimeout(resolve, 2000));
            // The registration can take seconds. Never discard an offline
            // fallback or interrupt a document opened during that wait.
            // A manual or programmatic reload revalidates the HTML anyway.
            if (isBusy() || root.navigator.onLine === false) return;
            try {
                root.sessionStorage.setItem(RELOAD_KEY, published);
            } catch (error) {
                return;
            }
            root.location.reload();
        };

        const check = async () => {
            if (checking || root.navigator.onLine === false) return;
            checking = true;
            lastCheck = Date.now();
            try {
                const response = await root.fetch(`/service-worker.js?release-check=${Date.now()}`, { cache: 'no-store' });
                if (!response.ok) return;
                const published = (await response.text()).match(/const VERSION='(\d+\.\d+\.\d+)'/)?.[1] || '';
                if (published && compareVersions(published, running) > 0 && !isBusy()) await reloadInto(published);
            } catch (error) {
                // Offline or blocked: keep the running release.
            } finally {
                checking = false;
            }
        };

        // Whoever stays in one notebook after another hears of a release on
        // the way back Home, once what they wrote has had time to be saved.
        const watchEditor = () => {
            const editor = documentRef.getElementById('editor-view');
            let wasEditing = isEditing();
            if (editor) new MutationObserver(() => {
                const now = isEditing();
                if (wasEditing && !now) setTimeout(check, 4000);
                wasEditing = now;
            }).observe(editor, { attributes: true, attributeFilter: ['class'] });
        };
        const start = () => { watchEditor(); setTimeout(check, 300); };
        if (documentRef.readyState === 'complete') start();
        else root.addEventListener('load', start, { once: true });
        documentRef.addEventListener('visibilitychange', () => {
            if (documentRef.visibilityState === 'visible' && Date.now() - lastCheck > 60000) void check();
        });
        root.addEventListener('pageshow', (event) => {
            if (event.persisted) void check();
        });
    }

    if (root.InhouseBackgroundChannel?.postMessage) {
        const send = (type, result) => root.InhouseBackgroundChannel.postMessage(JSON.stringify({type,result}));
        root.InhouseBackground = Object.freeze({schedule:()=>send('schedule'),cancel:()=>send('cancel'),complete:value=>send('complete',JSON.parse(value))});
    }
    if (root.location.pathname === '/sync.html' || new URLSearchParams(root.location.search).has('offline-worker')) return;
    applySavedTheme();
    selectBootDestination();
    watchPublishedVersion();
    if (documentRef.readyState === 'loading') {
        let revealed = false;
        const observer = new MutationObserver(() => {
            if (!revealed && documentRef.getElementById('drive-folder-files')) {
                revealed = true; revealInitialView(); observer.disconnect();
            }
        });
        observer.observe(documentRef.documentElement,{childList:true,subtree:true});
        documentRef.addEventListener('DOMContentLoaded', () => { observer.disconnect(); if (!revealed) revealInitialView(); }, { once: true });
    } else {
        revealInitialView();
    }
})(window, document);
