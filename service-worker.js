'use strict';
// Inhouse Notes 6 service worker (ARCHITECTURE §12): shell cache only. It stays a classic script at the URL every
// 5.x page registered, and keeps the VERSION line that boot.js reads to detect a published release.
const VERSION='6.2.103';
const CACHE=`inhouse-shell-${VERSION}`;
// One entry per window that announced itself as v6; survives worker restarts.
const CLIENTS='ihn6-clients';
importScripts('offline-assets.js');
// The local test build has two extra modules outside the release manifest.
const testModules = ['127.0.0.1', 'localhost', '[::1]'].includes(self.location.hostname)
    ? ['/wasm/ihn-test.wasm', '/wasm/ihn-test-2.wasm'] : [];
self.INHOUSE_OFFLINE_ASSETS.push(...testModules);
const shellPaths = new Set(self.INHOUSE_OFFLINE_ASSETS);

// index.html and sync.html carry the release's generated SHA-256 manifest.
async function releasePage(path) {
    const response = await fetch(new Request(path, {cache: 'reload'}));
    if (!response.ok) throw new Error(path);
    const html = await response.clone().text();
    const map = html.match(/<script type="application\/json" id="inhouse-native-assets">([^<]+)<\/script>/)?.[1];
    if (!html.includes(`const APP_VERSION = '${VERSION}'`) || !map) throw new Error('Mixed release: ' + path);
    return {path, response, map};
}

async function reuseStatic(cache, path, digest) {
    if (!cache || !digest) return null;
    try {
        const response = await cache.match(path);
        if (!response || response.status !== 200 || response.redirected || response.type !== 'basic') return null;
        const url = new URL(response.url);
        if (url.origin !== self.location.origin || url.pathname !== path) return null;
        const bytes = await response.clone().arrayBuffer();
        const actual = new Uint8Array(await crypto.subtle.digest('SHA-256', bytes));
        if (actual.every((byte, i) => byte === parseInt(digest.slice(2*i, 2*i+2), 16))) return response;
    } catch (_) { /* A missing or unreadable cache entry can be downloaded again. */ }
    return null;
}

async function storeStatic(cache, previous, path, digest) {
    if (!testModules.includes(path) && !/^[a-f0-9]{64}$/.test(digest)) throw new Error('Missing asset hash: ' + path);
    let response = await reuseStatic(previous, path, digest);
    if (!response) {
        const options = {cache: 'reload'};
        // Fetch checks SRI against the decoded bytes. The native map stores hex.
        if (digest) options.integrity = 'sha256-' + btoa(digest.replace(/../g, hex => String.fromCharCode(parseInt(hex, 16))));
        response = await fetch(new Request(path, options));
        if (!response.ok) throw new Error(path);
    }
    await cache.put(path, response);
}

async function installShell() {
    const [main, sync, keys] = await Promise.all([
        releasePage('/index.html'), releasePage('/sync.html'), caches.keys()
    ]);
    const hashes = JSON.parse(main.map);
    if (main.map !== sync.map || Object.keys(hashes).some(path => !shellPaths.has(path))) {
        throw new Error('Shell resources disagree');
    }
    const previousKey = keys.reverse().find(name => name !== CACHE && /^inhouse-shell-6\.\d+\.\d+$/.test(name));
    const previous = previousKey ? await caches.open(previousKey) : null;
    const cache = await caches.open(CACHE);
    const paths = [...shellPaths].filter(path => path !== main.path && path !== sync.path);
    // Bound response memory. Stop taking new work on failure and finish
    // outstanding writes before deleting the partial cache.
    let next = 0, failure;
    async function copy() {
        while (next < paths.length && !failure) {
            const path = paths[next++];
            try { await storeStatic(cache, previous, path, hashes[path]); }
            catch (error) { failure = error; }
        }
    }
    try {
        await Promise.all(Array.from({length: 8}, copy));
        if (failure) throw failure;
        await cache.put(main.path, main.response);
        await cache.put(sync.path, sync.response);
    } catch (error) {
        if (!keys.includes(CACHE)) await caches.delete(CACHE);
        throw error;
    }
    await self.skipWaiting();
}

self.addEventListener('install', event => event.waitUntil(installShell()));
self.addEventListener('activate',event=>event.waitUntil((async()=>{
    await dropOldShells();
    await self.clients.claim();
})()));
self.addEventListener('fetch',event=>{
    const url=new URL(event.request.url);
    // Never cache authenticated Drive responses, OAuth, arbitrary external URLs or mutations.
    if(event.request.method!=='GET'||url.origin!==self.location.origin)return;
    if(url.pathname.startsWith('/oauth-callback'))return;
    const path=url.pathname==='/'?'/index.html':url.pathname;
    if(url.searchParams.has('_')||url.searchParams.has('_v'))return;
    const requestedVersion=url.searchParams.get('v');
    // Installed Android workers still navigate to the original root URL.
    // Use a separate cache key so a worker can never replace the foreground shell.
    if(path==='/index.html'&&event.request.mode==='navigate'&&url.searchParams.has('offline-worker')&&url.searchParams.get('inhouse_app')==='1'){
        url.pathname='/sync.html';
        event.respondWith(shellPage(new Request(url),url.pathname,event));
        return;
    }
    if(!shellPaths.has(path))return;
    if(requestedVersion&&/^\d+\.\d+\.\d+$/.test(requestedVersion)&&requestedVersion!==VERSION)return;
    event.respondWith(path.endsWith('.html')?shellPage(event.request,path,event):(async()=>{
        const cache=await caches.open(CACHE);
        const cached=await cache.match(path);
        if(cached)return cached;
        const response=await fetch(event.request);
        if(response.ok)await cache.put(path,response.clone());
        return response;
    })());
});
// 6.1.1: the 5.x shells are no longer kept either (ARCHITECTURE §10.4); their files left the site with them. Also run
// when a v6 window starts, since a 5.x page that was still open may have written its cache again before reloading.
async function dropOldShells(legacyOnly=false){
    // Another release may be installing while a tab boots. Only activation
    // owns the removal of v6 shells. Late 5.x tabs can recreate legacy keys.
    const prefix=legacyOnly?'inhouse-shell-5.':'inhouse-shell-';
    for(const key of await caches.keys())if(key.startsWith(prefix)&&key!==CACHE)await caches.delete(key);
}
async function matchesRelease(response){
    return (await response.clone().text()).includes(`const APP_VERSION = '${VERSION}'`);
}
// A controlled launch already has an atomically installed shell. Home checks
// service-worker.js for releases after startup. A reload must still reach the
// server even when the previous worker controls the tab during an update.
async function shellPage(request,path,event){
    const navigation=event.request;
    const cache=await caches.open(CACHE);
    const cached=await cache.match(path);
    if(cached && navigation.mode==='navigate' && navigation.cache==='default')return cached;
    try{
        const response=await fetch(request,{cache:'no-store'});
        if(response.ok){
            // Repair only a missing entry belonging to this release. A new
            // worker installs updated pages together with their dependencies.
            if(!cached){
                const copy=response.clone();
                event.waitUntil(matchesRelease(copy).then(matches=>{
                    if(matches)return cache.put(path,copy);
                }).catch(()=>{}));
            }
            return response;
        }
        return cached||response;
    }catch(error){
        if(cached)return cached;
        throw error;
    }
}
// v6 client registry for the 5.x data migration (ARCHITECTURE §10.2): a v6 window posts 'ihn6-hello' at boot; the
// migration asks {type:'ihn6-clients'} (reply on the message port, else to the sender) and deletes 5.x data only
// when every open window is v6, i.e. windows === v6.
async function v6Clients(){
    const registry=await caches.open(CLIENTS);
    const windows=await self.clients.matchAll({type:'window',includeUncontrolled:true});
    const open=new Set(windows.map(client=>client.id));
    let v6=0;
    for(const request of await registry.keys()) {
        const id=new URL(request.url).pathname.split('/').pop();
        if(open.has(id))v6+=1;else await registry.delete(request);
    }
    return {type:'ihn6-clients',windows:windows.length,v6};
}
self.addEventListener('message',event=>{
    const id=event.source?.id;
    if(event.data==='ihn6-hello'&&id) {
        event.waitUntil(Promise.all([caches.open(CLIENTS).then(registry=>registry.put(`/__ihn6-client__/${id}`,new Response(''))),dropOldShells(true)]));
    } else if(event.data?.type==='ihn6-clients') {
        event.waitUntil(v6Clients().then(answer=>(event.ports[0]||event.source)?.postMessage(answer)));
    }
});
