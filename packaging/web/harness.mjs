// For browser-test.mjs: a static server for a dist/ under /zalor/ (gzip as GitHub Pages does), a
// headless Chromium in a throwaway container, and the DevTools protocol. Needs node 22 and docker;
// ZALOR_CHROMIUM names another image with `chromium-browser` in it.
import http from 'node:http';import fs from 'node:fs';import path from 'node:path';import zlib from 'node:zlib';
import {spawn,execSync} from 'node:child_process';
export const sleep=ms=>new Promise(r=>setTimeout(r,ms));
const types={'.html':'text/html','.js':'text/javascript','.wasm':'application/wasm','.webmanifest':'application/manifest+json','.png':'image/png','.br':'application/octet-stream','.css':'text/css'};
export function serve(root,port=0){const state={root,down:false,log:[]};const cache=new Map();
 const s=http.createServer((q,r)=>{let p=q.url.split('?')[0];state.log.push(q.method+' '+q.url);
  if(state.down){q.socket.destroy();return}
  if(!p.startsWith('/zalor/')){r.writeHead(404);return r.end()}p=p.slice(7)||'index.html';
  const f=path.join(state.root,p);let d;try{d=fs.readFileSync(f)}catch{r.writeHead(404);return r.end()}
  const h={'content-type':types[path.extname(f)]||'application/octet-stream','cache-control':'max-age=600'};
  if(['.wasm','.js','.html'].includes(path.extname(f))){const k=f+fs.statSync(f).mtimeMs;if(!cache.has(k))cache.set(k,zlib.gzipSync(d,{level:9}));d=cache.get(k);h['content-encoding']='gzip'}
  h['content-length']=d.length;r.writeHead(200,h);r.end(d)});
 return new Promise(res=>s.listen(port,'127.0.0.1',()=>res({state,url:`http://127.0.0.1:${s.address().port}/zalor/`,close:()=>{s.closeAllConnections();s.close()}})))}
let n=0;
// ZALOR_SLOW=4 quadruples every wait, for a busy machine.
const SLOW=Number(process.env.ZALOR_SLOW??1);
export async function browser(extra=[]){const name=`zalor-web-plus-${process.pid}-${n++}`;
 const p=spawn('docker',['run','--rm','--network','host','--name',name,'--entrypoint','chromium-browser',process.env.ZALOR_CHROMIUM??'zenika/alpine-chrome:latest','--headless','--no-sandbox','--remote-debugging-port=0','--remote-allow-origins=*','--use-gl=angle','--use-angle=swiftshader','--enable-unsafe-swiftshader','--ignore-gpu-blocklist','--user-data-dir=/tmp/p',...extra,'about:blank'],{stdio:['ignore','ignore','pipe']});
 // A run that dies must not leave its container behind.
 const remove=()=>{try{execSync(`docker rm -f ${name}`,{stdio:'ignore'})}catch{}};process.on('exit',remove);
 let err='';p.stderr.on('data',d=>err+=d);let address;
 for(let i=0;i<1500*SLOW&&!address;i++){address=/DevTools listening on (ws:\S+)/.exec(err)?.[1];if(!address)await sleep(100)}
 if(!address)throw new Error('no chromium '+err);
 const ws=new WebSocket(address);await new Promise((a,b)=>{ws.onopen=a;ws.onerror=b});
 let id=0;const pend=new Map();const events=[];
 ws.onmessage=m=>{const d=JSON.parse(m.data);if(d.id){const[a,b]=pend.get(d.id);pend.delete(d.id);d.error?b(new Error(JSON.stringify(d.error))):a(d.result)}else events.push(d)};
 const call=(method,params={},sessionId)=>new Promise((a,b)=>{pend.set(++id,[a,b]);ws.send(JSON.stringify({id,method,params,sessionId}))});
 const page=async({url,w=1280,h=800,scale=1,mobile=false,init,media,throttle}={})=>{
  const{targetId}=await call('Target.createTarget',{url:'about:blank'});const{sessionId}=await call('Target.attachToTarget',{targetId,flatten:true});
  const pg={call:(m,q)=>call(m,q,sessionId),
   js:async e=>{const r=await call('Runtime.evaluate',{expression:e,returnByValue:true,awaitPromise:true},sessionId);if(r.exceptionDetails)throw new Error(JSON.stringify(r.exceptionDetails).slice(0,600));return r.result.value},
   wait:async(e,t=60000)=>{const end=Date.now()+t*SLOW;while(Date.now()<end){try{const v=await pg.js(e);if(v)return v}catch{}await sleep(50)}throw new Error('timeout '+e)},
   shot:async f=>fs.writeFileSync(f,Buffer.from((await pg.call('Page.captureScreenshot',{})).data,'base64')),
   click:async(x,y,button='left')=>{await pg.call('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});await sleep(60);for(const type of['mousePressed','mouseReleased']){await pg.call('Input.dispatchMouseEvent',{type,x,y,button,clickCount:1});await sleep(80)}},
   key:async(key,code,vk,mod=0)=>{for(const type of['keyDown','keyUp'])await pg.call('Input.dispatchKeyEvent',{type,key,code,windowsVirtualKeyCode:vk,modifiers:mod})},
   logs:()=>events.filter(e=>e.sessionId===sessionId).map(({method:m,params:q})=>m==='Runtime.consoleAPICalled'?q.type+' '+q.args.map(a=>a.value??a.description).join(' ').slice(0,300):m==='Runtime.exceptionThrown'?'EXC '+JSON.stringify(q.exceptionDetails).slice(0,400):m==='Log.entryAdded'?'LOG '+q.entry.level+' '+q.entry.text.slice(0,300):null).filter(Boolean)};
  for(const d of['Page','Runtime','Log','Network','DOM'])await pg.call(d+'.enable');
  await pg.call('Emulation.setDeviceMetricsOverride',{width:w,height:h,deviceScaleFactor:scale,mobile});
  if(mobile)await pg.call('Emulation.setTouchEmulationEnabled',{enabled:true});
  if(media)await pg.call('Emulation.setEmulatedMedia',{features:media});
  if(init)await pg.call('Page.addScriptToEvaluateOnNewDocument',{source:init});
  if(throttle)await pg.call('Network.emulateNetworkConditions',{offline:false,latency:40,downloadThroughput:throttle/8,uploadThroughput:throttle/32});
  if(url)await pg.call('Page.navigate',{url});return pg};
 return{page,call,events,close:async()=>{ws.close();remove();p.kill()}}}
