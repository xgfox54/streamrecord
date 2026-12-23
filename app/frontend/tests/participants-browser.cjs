'use strict';
// Production browser QA for the participants tab (v0.9.0): voice groups, talking-face thumbnails, name suggestions,
// merging, remembering with consent and names in the transcript. Synthetic record, simulated native commands.
const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path'),http=require('node:http');
const {chromium}=require('playwright-core');
const fixture=require('./jeju-browser-fixture.cjs');
const root=path.resolve(__dirname,'../out');
const evidence=path.resolve(process.env.STREAM_RECORD_QA_OUTPUT||path.join(__dirname,'../test-results/participants-ui'));
fs.mkdirSync(evidence,{recursive:true});
const hash='f'.repeat(64);
// A 64x64 BMP face placeholder (solid colour) so no real person's image is used in tests.
const bmp=(()=>{const w=64,h=64,row=w*3,size=54+row*h;const b=Buffer.alloc(size);b.write('BM',0);b.writeUInt32LE(size,2);b.writeUInt32LE(54,10);b.writeUInt32LE(40,14);b.writeInt32LE(w,18);b.writeInt32LE(h,22);b.writeUInt16LE(1,26);b.writeUInt16LE(24,28);for(let i=54;i<size;i+=3){b[i]=180;b[i+1]=140;b[i+2]=110;}return 'data:image/bmp;base64,'+b.toString('base64');})();
const unit=i=>{const v=Array.from({length:256},(_,k)=>k===i?1:0.01);const n=Math.hypot(...v);return v.map(x=>Math.round(x/n*1e5)/1e5);};
const face=i=>{const v=Array.from({length:128},(_,k)=>k===i?1:0.01);const n=Math.hypot(...v);return v.map(x=>Math.round(x/n*1e5)/1e5);};
const texts=['다음은 송창권 위원님 질의해 주시기 바랍니다.','제주시 외도동 지역구의 송창권 위원입니다. 보조금 평가 기준을 묻겠습니다.','보조금관리위원회 심의 기준을 설명해 주시기 바랍니다.','조상범 안전건강실장님 답변해 주시기 바랍니다.','안전건강실장 조상범입니다. 기준은 어제 확인했습니다.','전년도 집행 실적이 없어도 대상이 됩니다.','네, 송창권 위원입니다. 추가로 질의하겠습니다.','감사합니다. 다음 질의하실 위원님 계십니까?'];
const speakersOf=[1,2,2,2,3,3,2,1];
const rows=texts.map((text,i)=>({sequence_id:i+1,text,is_partial:false,audio_start_time:i*8,audio_end_time:i*8+7,speaker_assignment:{sourceText:text,audioSha256:hash,modelId:'stream-record-voice-groups-v1',speakers:[speakersOf[i]]}}));
const groups=[{id:1,seconds:140,turns:2,described:2,voice:unit(1),suggestions:[],sameFaceAs:[]},{id:2,seconds:280,turns:4,described:4,voice:unit(2),face:{thumbnail:bmp,observations:3,share:1,talking:1.4,vector:face(2)},suggestions:[],sameFaceAs:[4]},{id:3,seconds:90,turns:2,described:2,voice:unit(3),suggestions:[{name:'조상범',role:'안전건강실장',by:'voice',similarity:0.82}],sameFaceAs:[]},{id:4,seconds:6,turns:1,described:1,voice:unit(4),face:{thumbnail:bmp,observations:2,share:1,talking:0.9,vector:face(2)},suggestions:[],sameFaceAs:[2]}];
const participants={version:1,audioSha256:hash,method:'stream-record-voice-groups-v1',faces:{video:true,clips:12,observed:9,people:3,elapsedSeconds:41.2},analyzedAt:'2026-12-23T01:00:00.000Z',groups:groups.map(g=>({id:g.id,seconds:g.seconds,turns:g.turns,voice:g.voice,...(g.face?{face:g.face.vector,thumbnail:g.face.thumbnail}:{}),...(g.sameFaceAs.length?{sameFaceAs:g.sameFaceAs}:{}),...(g.suggestions.length?{suggestions:g.suggestions}:{})}))};
const scenario={models:[{id:'검증용 AI',provider:'local'}],snapshot:{version:1,title:'제454회 보건복지안전위원회',minutes:'',startedAt:null,rows,participants,audioPath:'/qa-meeting.mp4',audioSha256:hash}};
const extra=(groupsJson,hashValue)=>{
 const original=window.__TAURI_INTERNALS__.invoke;const remembered=[];
 try{localStorage.setItem('stream-record.option.ai-correction','false');localStorage.setItem('stream-record.option.live-summary','false');localStorage.setItem('stream-record.option.live-diarization','false');}catch{}
 window.__TAURI_INTERNALS__.invoke=async(command,args={})=>{
  if(command==='ko_open_review_audio'){window.__qa.calls.push({command,args});return {path:'/qa-meeting.mp4',filename:'보건복지안전위원회.mp4',duration_seconds:80,sha256:hashValue};}
  if(command==='ko_run_diarization'){window.__qa.calls.push({command,args});window.__qa.emit('ko-speaker-progress',{stage:'face',done:3,total:12});await new Promise(r=>setTimeout(r,400));return {modelId:'nvidia/Nemotron-3-Diarization',modelRevision:'r',engineRevision:'e',audioSha256:hashValue,segments:[{start:0,end:60,speaker:1}],voiceGroups:{method:'stream-record-voice-groups-v1',modelId:'wespeaker/voxceleb-resnet34',distance:0.18,turns:JSON.parse(groupsJson).turns,groups:JSON.parse(groupsJson).groups,faces:{video:true,clips:12,observed:9,people:3,elapsedSeconds:41.2}}};}
  if(command==='ko_list_remembered_speakers'){window.__qa.calls.push({command,args});return remembered;}
  if(command==='ko_remember_speaker'){window.__qa.calls.push({command,args});const r=args.request;const p={id:'p'+(remembered.length+1),name:r.name,role:r.role,voices:r.voice?1:0,faces:r.face?1:0,thumbnail:r.thumbnail,updatedAt:'2026-12-23T01:00:00Z'};remembered.push(p);return p;}
  if(command==='ko_forget_speaker'){window.__qa.calls.push({command,args});const i=remembered.findIndex(p=>p.id===args.id);if(i>=0)remembered.splice(i,1);return;}
  if(command==='ko_cancel_diarization')return;
  return original(command,args);
 };
};
const turns=rows.map((row,i)=>({start:row.audio_start_time,end:row.audio_end_time,group:speakersOf[i]}));
const types={'.html':'text/html; charset=utf-8','.js':'text/javascript','.css':'text/css','.png':'image/png','.svg':'image/svg+xml'};
// One second of silence stands in for the meeting file the player loads.
const silence=(()=>{const data=16000*2;const b=Buffer.alloc(44+data);b.write('RIFF',0);b.writeUInt32LE(36+data,4);b.write('WAVEfmt ',8);b.writeUInt32LE(16,16);b.writeUInt16LE(1,20);b.writeUInt16LE(1,22);b.writeUInt32LE(16000,24);b.writeUInt32LE(32000,28);b.writeUInt16LE(2,32);b.writeUInt16LE(16,34);b.write('data',36);b.writeUInt32LE(data,40);return b;})();
const server=http.createServer((req,res)=>{
 const name=decodeURIComponent(new URL(req.url,'http://localhost').pathname);
 if(name==='/qa-meeting.mp4'){res.setHeader('Content-Type','audio/wav');return res.end(silence);}
 const file=path.resolve(root,'.'+(name==='/'?'/index.html':name));
 if(!file.startsWith(root+path.sep))return res.writeHead(403).end();
 fs.readFile(file,(err,bytes)=>{if(err)return res.writeHead(404).end();res.setHeader('Content-Type',types[path.extname(file)]||'application/octet-stream');res.end(file.endsWith('index.html')?bytes.toString().replace('<head>','<head><script>('+fixture.toString()+')('+JSON.stringify(scenario)+');('+extra.toString()+')('+JSON.stringify(JSON.stringify({turns,groups}))+','+JSON.stringify(hash)+');</script>'):bytes);});
});
(async()=>{
 await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
 const browser=await chromium.launch({channel:'chrome',headless:true});
 const page=await browser.newPage({viewport:{width:1280,height:1000}});page.setDefaultTimeout(12000);
 const errors=[],checks=[],accessibility=[];page.on('pageerror',error=>errors.push(error.message));
 const capture=async name=>{await page.screenshot({path:path.join(evidence,name+'.png'),fullPage:false});};
 const axe=async state=>{const violations=await page.evaluate(async()=>{const result=await axe.run(document,{runOnly:{type:'tag',values:['wcag2a','wcag2aa','wcag21aa']}});return result.violations.map(item=>({id:item.id,targets:item.nodes.map(node=>node.target)}));});accessibility.push({state,violations});assert.deepEqual(violations,[],state);};
 try{
  await page.goto('http://127.0.0.1:'+server.address().port+'/#dictation');
  await page.getByRole('log').getByText(texts[1],{exact:false}).waitFor();
  await page.addScriptTag({path:require.resolve('axe-core')});
  // Transcript: one colour bar per participant run, numbers before names are given.
  const runs=await page.locator('[data-speaker-run]').evaluateAll(nodes=>nodes.map(node=>node.dataset.speakerRun));
  assert.deepEqual(runs,['start','start','continue','continue','start','continue','start','start']);checks.push('consecutive sentences of one participant are marked as one turn');
  await capture('transcript-before-names');
  await page.getByRole('link',{name:/^참여자/}).click();
  const view=page.getByRole('region',{name:'참여자 확인'});await view.waitFor();
  assert.equal(await view.getByRole('listitem').filter({has:page.getByRole('heading')}).count(),3,'a six-second voice is folded');
  await view.getByText('짧게 말한 참여자 1명 (20초 미만)').click();
  assert.equal(await view.getByRole('listitem').filter({has:page.getByRole('heading')}).count(),4);
  await capture('participants-1280');await axe('participants-1280');
  // Text evidence suggests 송창권 for participant 2 and 조상범 for participant 3.
  const card2=view.getByRole('listitem',{name:'참여자2 카드'});
  assert.ok((await card2.innerText()).includes('송창권'));
  assert.equal(await card2.getByRole('img').getAttribute('alt'),'참여자2으로 연결된 말하는 얼굴');
  assert.ok((await card2.innerText()).includes('참여자4과 같은 얼굴로 보입니다'));
  await card2.getByRole('button',{name:'이 이름 적용'}).first().click();
  await view.getByRole('listitem',{name:'송창권 위원 카드'}).waitFor();checks.push('a text suggestion names participant 2');
  const card3=view.getByRole('listitem',{name:'참여자3 카드'});
  assert.ok((await card3.innerText()).includes('기억한 목소리과 비슷합니다'));
  await card3.getByRole('textbox',{name:'이름'}).fill('조상범');await card3.getByRole('textbox',{name:'직책'}).fill('안전건강실장');await card3.getByRole('button',{name:'이름 저장'}).click();
  await view.getByRole('listitem',{name:'조상범 안전건강실장 카드'}).waitFor();checks.push('a typed name and role are saved');
  // Participant 4 has the same face as participant 2: merge it.
  const card4=view.getByRole('listitem',{name:'참여자4 카드'});
  await card4.getByRole('combobox',{name:'같은 사람과 합치기'}).selectOption('2');await card4.getByRole('button',{name:'합치기'}).click();
  await page.waitForFunction(()=>!document.querySelector('[aria-label="참여자4 카드"]'));checks.push('a split voice is merged into the named participant');
  const snapshot=await page.evaluate(()=>window.__qa.calls.filter(c=>c.command==='ko_save_snapshot').map(c=>JSON.parse(c.args.content)).at(-1));
  assert.equal(snapshot.participants.groups.find(g=>g.id===2).name,'송창권');assert.equal(snapshot.participants.groups.find(g=>g.id===4).mergedInto,2);
  assert.deepEqual(snapshot.rows.map(r=>r.text),texts,'original sentences unchanged');
  // Remembering needs the person's consent.
  const named2=view.getByRole('listitem',{name:'송창권 위원 카드'});
  const remember=named2.getByRole('button',{name:'다음 회의에서도 기억'});assert.equal(await remember.isDisabled(),true);
  await named2.getByRole('checkbox',{name:/동의를 받았습니다/}).check();await remember.click();
  await named2.getByText(/이 PC에 기억했습니다/).waitFor();
  const call=await page.evaluate(()=>window.__qa.calls.find(c=>c.command==='ko_remember_speaker'));
  assert.equal(call.args.request.name,'송창권');assert.equal(call.args.request.voice.length,256);assert.equal(call.args.request.face.length,128);checks.push('remembering sends only the confirmed name with vectors after consent');
  await view.getByText('이 PC에 기억한 참여자').click();await view.getByText(/송창권 위원 · 목소리 1 · 얼굴 1/).waitFor();
  await capture('participants-named');await axe('participants-named');
  // Names appear in the transcript and the participant filter.
  await page.getByRole('link',{name:/^받아쓰기/}).click();
  await page.getByRole('log').getByText('송창권 위원').first().waitFor();
  await page.getByRole('combobox',{name:'참여자'}).selectOption({label:'조상범 안전건강실장'});
  assert.equal(await page.getByRole('log').locator('article').count(),2);checks.push('participant filter shows one participant');
  await capture('transcript-named');
  await page.getByRole('button',{name:'필터 해제'}).click();
  // A new analysis keeps names by voice and shows progress.
  await page.getByRole('link',{name:/^참여자/}).click();
  await view.getByRole('button',{name:'원음 연결'}).click();
  await view.getByRole('button',{name:'영상 얼굴까지 확인'}).click();
  await view.getByText(/영상 속 말하는 얼굴 확인 3\/12/).waitFor();checks.push('analysis progress is shown');
  await view.getByText(/참여자 4명으로 나눴습니다 · 영상 장면 12개에서 말하는 얼굴을 참여자 2명에 연결/).waitFor();
  const run=await page.evaluate(()=>window.__qa.calls.find(c=>c.command==='ko_run_diarization'));assert.equal(run.args.faces,true);
  await view.getByRole('listitem',{name:'송창권 위원 카드'}).waitFor();checks.push('names survive a new analysis');
  for(const width of [375,768]){await page.setViewportSize({width,height:1000});await capture('participants-'+width);await axe('participants-'+width);const overflow=await page.evaluate(()=>document.documentElement.scrollWidth>innerWidth);assert.equal(overflow,false,'no horizontal scroll at '+width);}
  const alerts=await page.getByRole('alert').allInnerTexts();
  assert.deepEqual(alerts.filter(text=>text.trim()),[],'no error message is shown');
  assert.deepEqual(errors,[]);
  console.log(JSON.stringify({passed:checks.length,checks,errors}));
 }finally{fs.writeFileSync(path.join(evidence,'qa.json'),JSON.stringify({scope:'Production static build in Chrome; native commands simulated; synthetic faces and names.',checks,accessibility,errors},null,2));await browser.close();await new Promise(resolve=>server.close(resolve));}
})().catch(error=>{console.error(error);server.close();process.exitCode=1;});
