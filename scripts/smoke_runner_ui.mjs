
import {writeFileSync} from 'node:fs';
const x=JSON.parse(await new Promise(resolve=>{let b='';process.stdin.setEncoding('utf8');process.stdin.on('data',v=>b+=v);process.stdin.on('end',()=>resolve(b));}));
const targets=await(await fetch('http://127.0.0.1:'+x.port+'/json/list')).json();
const tab=targets.find(t=>t.type==='page');
const ws=new WebSocket(tab.webSocketDebuggerUrl);
await new Promise((ok,no)=>{ws.onopen=ok;ws.onerror=no});
let seq=0,pending=new Map(),errors=[],checks=[];
function cmd(method,params={}){return new Promise((resolve,reject)=>{const id=++seq,timer=setTimeout(()=>reject(Error(method+' timed out')),15000);pending.set(id,{resolve,reject,timer});ws.send(JSON.stringify({id,method,params}))})}
ws.onmessage=event=>{const m=JSON.parse(event.data);if(m.id){const p=pending.get(m.id);if(!p)return;pending.delete(m.id);clearTimeout(p.timer);m.error?p.reject(Error(m.error.message)):p.resolve(m.result);return}if(m.method==='Runtime.exceptionThrown') errors.push(m.params.exceptionDetails.text);if(m.method==='Fetch.requestPaused'){const u=new URL(m.params.request.url);cmd(u.origin===x.origin||u.protocol==='data:'||u.protocol==='about:'?'Fetch.continueRequest':'Fetch.failRequest',u.origin===x.origin||u.protocol==='data:'||u.protocol==='about:'?{requestId:m.params.requestId}:{requestId:m.params.requestId,errorReason:'BlockedByClient'}).catch(()=>{})}};
const ev=async expression=>{const r=await cmd('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.text);return r.result.value};
const pause=ms=>new Promise(r=>setTimeout(r,ms));
async function wait(expr,label,limit=12000){for(let start=Date.now();Date.now()-start<limit;){try{if(await ev(expr)){checks.push(label);return}}catch{}await pause(100)}throw Error(label+' failed')}
const click=id=>ev('document.getElementById('+JSON.stringify(id)+').click()');
const change=(id,value)=>ev('(()=>{let e=document.getElementById('+JSON.stringify(id)+');e.value='+JSON.stringify(value)+';e.dispatchEvent(new Event("change"))})()');
try{
await cmd('Page.enable');await cmd('Runtime.enable');await cmd('Network.enable');await cmd('Fetch.enable',{patterns:[{urlPattern:'*',requestStage:'Request'}]});
await cmd('Emulation.setDeviceMetricsOverride',{width:1280,height:850,deviceScaleFactor:1,mobile:false});
await cmd('Page.navigate',{url:x.origin+'/#token='+('a'.repeat(43))});
await wait("document.getElementById('main')?.getAttribute('aria-busy')==='false'&&!document.getElementById('open-migration')?.disabled",'migration action available');
await wait("!document.getElementById('sync-check').hidden&&!document.getElementById('sync-check').disabled&&document.getElementById('sync-push').hidden&&document.getElementById('sync-pull').hidden&&/закрой игру|close the game/i.test(document.querySelector('.sync-reason')?.textContent)",'blocked verified-layout status gives safe retry without transfer');
await click('sync-check');
await wait("!document.getElementById('sync-check').hidden&&!document.querySelector('.sync-reason')",'retry rechecks current data without transfer');
await wait("!document.getElementById('recovery-panel').hidden&&document.getElementById('recovery-versions').textContent.includes('336')&&!document.querySelector('.recovery-restore').disabled",'automatic recovery search sorts verified candidates');
await ev("document.querySelector('.recovery-restore').click()");
await wait("document.getElementById('confirm').open&&document.getElementById('dlg-body').textContent.includes('336')",'recovery requires explicit confirmation');
await click('dlg-cancel');
await wait("!document.getElementById('confirm').open&&!document.querySelector('.recovery-restore').disabled",'cancel recovery leaves controls intact');
await ev("document.querySelector('.recovery-restore').click()");
await wait("document.getElementById('confirm').open&&!document.getElementById('dlg-ok').disabled",'verified automatic conversion confirmation shown');
await click('dlg-ok');
await wait("!document.getElementById('confirm').open&&document.getElementById('main').getAttribute('aria-busy')==='false'",'confirmed recovery returns to sync');
await click('open-migration');
await wait("document.getElementById('migration-dialog').open&&document.getElementById('migration-from').options.length===7&&!document.getElementById('migration-rescan').disabled",'six auto-detected candidates');
await wait("document.getElementById('migration-from').value==="+JSON.stringify(x.a)+"&&document.getElementById('migration-to').value===''&&document.getElementById('migration-transfer').disabled",'source selected, destination not auto-selected');
await change('migration-from',x.d);
await wait("/moved install|после переноса/i.test(document.getElementById('migration-from-note').textContent)&&document.getElementById('migration-transfer').disabled",'relocated target is clearly marked as backup only');
await change('migration-from',x.e);
await wait("/p2/.test(document.getElementById('migration-from-note').textContent)&&document.getElementById('migration-transfer').disabled",'secondary Tequila player is identified');
await change('migration-from',x.f);
await wait("/previous install|прежняя установка/i.test(document.getElementById('migration-from-note').textContent)&&document.getElementById('migration-transfer').disabled",'old installation is not an implicit destination');
await change('migration-from',x.a);
await click('migration-convert-three');
await wait("document.getElementById('migration-details').textContent.includes('legacy.zip')&&document.getElementById('migration-publish').hidden&&document.getElementById('migration-transfer').disabled",'legacy export cannot be published or restored');
await click('migration-convert-four');
await wait("document.getElementById('migration-details').textContent.includes('normalized.zip')&&!document.getElementById('migration-publish').hidden&&!document.getElementById('migration-publish').disabled",'normalized archive may be published explicitly');
await click('migration-publish');
await wait("document.getElementById('migration-details').textContent.includes('cloud.zip')&&document.getElementById('migration-publish').hidden",'publish only after explicit button');
await change('migration-to',x.c);await click('migration-check');
await wait("document.getElementById('migration-result').dataset.state==='unknown'&&document.getElementById('migration-transfer').disabled&&!document.getElementById('migration-backup').disabled",'unknown build blocked and backup offered');
await click('migration-backup');
await wait("document.getElementById('migration-result-title').textContent.length>0&&document.getElementById('migration-details').textContent.includes('demo-recovery.zip')&&!document.getElementById('migration-backup').disabled",'source backup received');
await change('migration-from',x.c);await change('migration-to',x.a);await click('migration-check');
await wait("document.getElementById('migration-result').dataset.state==='unknown'&&document.getElementById('migration-transfer').disabled&&!document.getElementById('migration-backup').disabled",'three-file source backup-only');
await click('migration-backup');
await wait("document.getElementById('migration-details').textContent.includes('raw-victory-demo.zip')&&document.getElementById('migration-transfer').disabled",'raw preservation ZIP not offered for import');
await change('migration-from',x.a);await change('migration-to',x.b);await click('migration-check');
await wait("document.getElementById('migration-result').dataset.state==='compatible'&&!document.getElementById('migration-consent-row').hidden&&document.getElementById('migration-transfer').disabled",'verified preflight requires explicit consent');
await click('migration-consent');
await wait("!document.getElementById('migration-transfer').disabled",'copy enabled only after consent');
await pause(250);
for(const [width,height] of [[760,720],[1280,850],[1920,1080],[3440,1440]]){
 await cmd('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});await pause(120);
 await wait("(()=>{const d=document.getElementById('migration-dialog'),r=d.getBoundingClientRect();return r.width<=innerWidth&&r.height<=innerHeight+1&&d.scrollWidth<=d.clientWidth+1&&r.left>=0&&r.right<=innerWidth+1})()",width+'px dialog fits');
 if(width===1280){const screenshot=await cmd('Page.captureScreenshot',{format:'png'});writeFileSync(x.screenshot,Buffer.from(screenshot.data,'base64'))}
}
await click('migration-transfer');
await wait("!document.getElementById('migration-config').hidden&&document.getElementById('migration-transfer').hidden&&!document.getElementById('migration-config').disabled",'verified copied result and separate source switch');
await click('migration-config');
await wait("!document.getElementById('v-setup').hidden&&document.getElementById('source').value==="+JSON.stringify(x.b)+"&&document.getElementById('manual').checked",'stages new source in manual mode without saving');
if(errors.length)throw Error(errors.join(';'));
console.log(JSON.stringify({passed:checks.length,checks}));
}catch(e){console.error(e.message);process.exitCode=1}finally{ws.close()}
