'use strict';
// Inhouse Notes 6 service worker (ARCHITECTURE §12): shell cache only. It stays a classic script at the URL every
// 5.x page registered, and keeps the VERSION line that boot.js reads to detect a published release.
const VERSION='6.2.100';
const CACHE=`inhouse-shell-${VERSION}`;
// One entry per window that announced itself as v6; survives worker restarts.
const CLIENTS='ihn6-clients';
importScripts('offline-assets.js');
// On localhost `?e2e=1` boots the test build (host/main.js): keep it in the shell there so offline tests match production.
if(['127.0.0.1','localhost','[::1]'].includes(self.location.hostname))self.INHOUSE_OFFLINE_ASSETS.push('/wasm/ihn-test.wasm','/wasm/ihn-test-2.wasm');
self.addEventListener('install',event=>event.waitUntil((async()=>{
    const cache=await caches.open(CACHE);
    // Installation is atomic: an incomplete shell never displaces a working one.
    // Bypass the browser's HTTP disk cache so a new shell never inherits stale JS/CSS from an earlier release.
    await Promise.all(self.INHOUSE_OFFLINE_ASSETS.map(async path=>{
        const response=await fetch(new Request(path,{cache:'reload'}));
        if(!response.ok)throw new Error(path);
        if((path==='/index.html'||path==='/sync.html')&&!await matchesRelease(response))throw new Error('Mixed release: '+path);
        await cache.put(path,response);
    }));
    // Take over right away instead of waiting for every tab to close, so a
    // reload shows the release that was just published.
    await self.skipWaiting();
})()));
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
    if(!self.INHOUSE_OFFLINE_ASSETS.includes(path))return;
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
