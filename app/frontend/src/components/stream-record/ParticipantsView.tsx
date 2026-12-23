'use client';
import {useMemo,useState} from 'react';
import {Brain,Mic,Play,ScanFace,UserRoundCheck,Users} from 'lucide-react';
import type {MeetingSession,RememberedPerson} from './useMeetingSession';
import {videoFile} from './useMeetingSession';
import {speakerProgressText} from './useDiarization';
import {nameSuggestions,type NameSuggestion} from '../meeting-ko/speaker-names';
import {participantName,speakerNumbers,type Participant} from '../meeting-ko/speakers';
import {segmentLabel,timestamp} from '../meeting-ko/core';
import {speakerStyle} from './SpeakerLabel';
import styles from '../meeting-ko/workspace.module.css';
import ui from './participants.module.css';

const sourceLabels={manual:'직접 입력',text:'발언 내용',voice:'기억한 목소리',face:'기억한 얼굴'} as const;
function duration(seconds:number|undefined){if(!seconds)return '0초';const m=Math.floor(seconds/60),s=Math.round(seconds%60);return m?`${m}분 ${s}초`:`${s}초`;}

function ParticipantCard({session:s,group,text,others,firstRow}:{readonly session:MeetingSession;readonly group:Participant;readonly text?:NameSuggestion;readonly others:readonly Participant[];readonly firstRow:number|null}){
 const [name,setName]=useState(group.name??'');const [role,setRole]=useState(group.role??'');const [mergeInto,setMergeInto]=useState('');
 const [consent,setConsent]=useState(false);const [message,setMessage]=useState('');
 // Show the saved name again when it changes outside this form (a new analysis, a merge or an applied suggestion).
 const [shown,setShown]=useState({id:group.id,name:group.name,role:group.role});
 if(shown.id!==group.id||shown.name!==group.name||shown.role!==group.role){setShown({id:group.id,name:group.name,role:group.role});setName(group.name??'');setRole(group.role??'');}
 const label=group.name?`${group.name}${group.role?` ${group.role}`:''}`:participantName(group.id);
 const save=async(next:string,nextRole:string,source:'manual'|'text'|'voice'|'face'='manual')=>{setMessage('');try{await s.nameParticipant(group.id,next,nextRole,source);setMessage(next.trim()?'이름을 저장했습니다. 받아쓰기와 회의록에 표시됩니다.':'번호 표시로 되돌렸습니다.');}catch(error){setMessage(s.messageOf(error));}};
 const remember=async()=>{setMessage('');try{await s.rememberParticipant(group.id);setMessage('이 PC에 기억했습니다. 다음 회의 분석에서 같은 목소리·얼굴이면 이름을 제안합니다.');setConsent(false);}catch(error){setMessage(s.messageOf(error));}};
 const sameFace=(group.sameFaceAs??[]).filter(id=>others.some(other=>other.id===id));
 return <li className={ui.card} style={speakerStyle(group.id)} aria-label={`${label} 카드`}>
  <div className={ui.cardHead}>
   {group.thumbnail?<img className={ui.face} src={group.thumbnail} alt={`${label}으로 연결된 말하는 얼굴`} width={64} height={64}/>:<span className={ui.badge} aria-hidden="true">{group.id}</span>}
   <div><h3>{label}</h3><p>{duration(group.seconds)} · 발언 {group.turns??0}회{group.source?` · ${sourceLabels[group.source]}`:''}</p></div>
  </div>
  <div className={ui.evidence}>
   {text&&!group.name&&<p className={ui.suggestion}><Brain size={16} aria-hidden="true"/><span>발언 내용에서 <strong>{text.name}{text.title?` ${text.title}`:''}</strong> 근거 {text.count}건{text.strong?'':' (확인 필요)'}: “{text.evidence[0]?.quote}”</span><button onClick={()=>void save(text.name,text.title,'text')}>이 이름 적용</button></p>}
   {(group.suggestions??[]).filter(item=>item.name!==group.name).map(item=><p key={item.by+item.name} className={ui.suggestion}>{item.by==='face'?<ScanFace size={16} aria-hidden="true"/>:<Mic size={16} aria-hidden="true"/>}<span>{item.by==='face'?'기억한 얼굴':'기억한 목소리'}과 비슷합니다: <strong>{item.name}{item.role?` ${item.role}`:''}</strong> (유사도 {item.similarity.toFixed(2)})</span><button onClick={()=>void save(item.name,item.role??'',item.by)}>이 이름 적용</button></p>)}
   {sameFace.length>0&&<p className={ui.suggestion}><ScanFace size={16} aria-hidden="true"/><span>{sameFace.map(id=>participantName(id)).join(', ')}과 같은 얼굴로 보입니다. 같은 사람이면 합치세요.</span></p>}
  </div>
  <form className={ui.nameForm} onSubmit={event=>{event.preventDefault();void save(name,role);}}>
   <label>이름<input value={name} maxLength={40} placeholder="예: 홍길동" onChange={event=>setName(event.target.value)}/></label>
   <label>직책<input value={role} maxLength={30} placeholder="예: 위원장" onChange={event=>setRole(event.target.value)}/></label>
   <div className={ui.formActions}><button className={styles.primary} type="submit" disabled={s.busy}>이름 저장</button>{group.name&&<button type="button" disabled={s.busy} onClick={()=>void save('','')}>번호로 되돌리기</button>}</div>
  </form>
  <div className={ui.cardActions}>
   <button disabled={s.busy||firstRow===null||!s.audioSource} onClick={()=>{if(firstRow!==null)void s.playRow(s.rows[firstRow]);}} title={!s.audioSource?'원음을 연결하면 들을 수 있습니다.':undefined}><Play size={16} aria-hidden="true"/>첫 발언 듣기{firstRow!==null?` (${segmentLabel(firstRow)})`:''}</button>
   {others.length>0&&<div className={ui.merge}><label>같은 사람과 합치기<select value={mergeInto} onChange={event=>setMergeInto(event.target.value)}><option value="">대상 선택</option>{others.map(other=><option key={other.id} value={other.id}>{other.name?`${other.name} (${participantName(other.id)})`:participantName(other.id)}</option>)}</select></label><button disabled={!mergeInto||s.busy} onClick={()=>void s.mergeParticipants(group.id,Number(mergeInto)).then(()=>setMergeInto('')).catch(error=>setMessage(s.messageOf(error)))}>합치기</button></div>}
  </div>
  {group.name&&(group.voice||group.face)&&<div className={ui.remember}>
   <label className={styles.check}><input type="checkbox" checked={consent} onChange={event=>setConsent(event.target.checked)}/>이 사람에게 목소리·얼굴 정보를 이 PC에 보관하는 데 동의를 받았습니다.</label>
   <button disabled={!consent||s.busy} onClick={()=>void remember()}><UserRoundCheck size={16} aria-hidden="true"/>다음 회의에서도 기억</button>
  </div>}
  {message&&<p role="status" className={styles.hint}>{message}</p>}
 </li>;
}

function RememberedPeople({session:s}:{readonly session:MeetingSession}){
 const [people,setPeople]=useState<RememberedPerson[]|null>(null);const [error,setError]=useState('');
 const load=()=>void s.listRemembered().then(list=>{setPeople(list);setError('');}).catch(reason=>setError(s.messageOf(reason)));
 return <details className={ui.remembered} onToggle={event=>{if((event.currentTarget as HTMLDetailsElement).open)load();}}>
  <summary>이 PC에 기억한 참여자</summary>
  <p className={styles.hint}>목소리·얼굴 정보는 이 PC에 암호화해 보관하고 외부로 보내지 않습니다. 비교 결과는 이름 제안일 뿐 신원 확인이 아닙니다. 필요 없거나 동의를 철회한 사람은 지우세요.</p>
  {error&&<p role="alert" className={styles.error}>{error}</p>}
  {people&&!people.length&&<p>기억한 참여자가 없습니다.</p>}
  {people&&people.length>0&&<ul>{people.map(person=><li key={person.id}>{person.thumbnail?<img src={person.thumbnail} alt="" width={32} height={32}/>:null}<span>{person.name}{person.role?` ${person.role}`:''} · 목소리 {person.voices} · 얼굴 {person.faces}</span><button onClick={()=>{if(window.confirm(`${person.name}의 목소리·얼굴 정보를 지울까요?`))void s.forgetRemembered(person.id).then(load).catch(reason=>setError(s.messageOf(reason)));}}>지우기</button></li>)}</ul>}
 </details>;
}

export function ParticipantsView({session:s}:{readonly session:MeetingSession}){
 // Longest speakers first; groups under 20 seconds (often one short remark or a split of a longer voice) are folded.
 const groups=[...s.participants?.groups.filter(group=>!group.mergedInto)??[]].sort((a,b)=>(b.seconds??0)-(a.seconds??0)||a.id-b.id);
 const brief=groups.filter(group=>(group.seconds??0)<20&&!group.name);const main=groups.filter(group=>!brief.includes(group));
 const suggestions=useMemo(()=>nameSuggestions(s.rows),[s.rows]);
 const firstRows=useMemo(()=>{const first=new Map<number,number>();s.rows.forEach((row,index)=>{for(const id of speakerNumbers(row))if(!first.has(id))first.set(id,index);});return first;},[s.rows]);
 const video=videoFile(s.audioSource?.filename);
 const running=s.diarization.running;
 const named=groups.filter(group=>group.name).length;
 return <section className={`${styles.panel} ${ui.view}`} aria-label="참여자 확인">
  <div className={ui.heading}><div><h2><Users size={20} aria-hidden="true"/>참여자 <span className={styles.badge}>{groups.length}명</span></h2><p>목소리로 나눈 참여자입니다. 이름은 발언 내용·기억한 목소리·영상 얼굴에서 찾은 후보를 확인한 뒤 저장하세요. 앱이 이름을 자동으로 저장하지 않습니다.</p></div>{groups.length>0&&<p className={ui.counts}>이름 확인 {named}/{groups.length}</p>}</div>
  <div className={ui.analysis}>
   <div className={styles.actions}>
    {!s.audioSource&&<button disabled={s.busy} onClick={()=>void s.prepareAudio(false)}>원음 연결</button>}
    <button className={styles.primary} disabled={s.busy||!s.audioSource||!s.rows.length} onClick={()=>void s.diarization.run(false)}><Users size={18} aria-hidden="true"/>{s.participants?'참여자 다시 분석':'참여자 분석'}</button>
    <button disabled={s.busy||!s.audioSource||!s.rows.length||!video} onClick={()=>void s.diarization.run(true)} title={video?undefined:'영상이 있는 MP4·MKV·WebM 파일을 원음으로 연결하면 사용할 수 있습니다.'}><ScanFace size={18} aria-hidden="true"/>영상 얼굴까지 확인</button>
    {running&&<button onClick={s.diarization.cancel}>분석 취소</button>}
   </div>
   {running&&s.diarization.progress&&<div className={ui.progress} role="status"><span>{speakerProgressText(s.diarization.progress)}</span>{s.diarization.progress.total>1&&<progress max={s.diarization.progress.total} value={s.diarization.progress.done}/>}</div>}
   <p role="status" className={styles.hint}>{s.diarization.status}</p>
   <p className={styles.hint}>{video?'연결한 파일에 영상이 있으면 각 참여자의 발언 장면에서 말하는 얼굴을 찾습니다. 화면에 여러 사람이 보여도 입 모양이 소리와 맞는 얼굴만 고릅니다.':'얼굴 확인은 영상 파일(MP4·MKV·WebM)을 받아쓴 기록과, YouTube 녹음 중 ‘말하는 얼굴 실시간 확인’을 켠 기록에서 동작합니다. 그 밖의 마이크·PC 소리 녹음은 목소리로만 나눕니다.'} 모든 분석은 이 PC에서 처리합니다.</p>
  </div>
  {!groups.length&&<div className={ui.empty}><Users size={36} aria-hidden="true"/><h3>아직 참여자 분석 결과가 없습니다</h3><p>녹음이나 파일 받아쓰기가 끝나면 원음을 연결하고 ‘참여자 분석’을 누르세요.<br/>8명이 넘는 회의도 목소리별로 나눕니다.</p></div>}
  {main.length>0&&<ul className={ui.cards}>{main.map(group=><ParticipantCard key={group.id} session={s} group={group} text={suggestions.find(item=>item.participant===group.id)} others={groups.filter(other=>other.id!==group.id)} firstRow={firstRows.get(group.id)??null}/>)}</ul>}
  {brief.length>0&&<details className={ui.brief} open={!main.length}><summary>짧게 말한 참여자 {brief.length}명 (20초 미만)</summary><p className={styles.hint}>한두 마디만 한 사람이거나 같은 사람의 목소리가 따로 묶인 경우입니다. 같은 사람이면 합치세요.</p><ul className={ui.cards}>{brief.map(group=><ParticipantCard key={group.id} session={s} group={group} text={suggestions.find(item=>item.participant===group.id)} others={groups.filter(other=>other.id!==group.id)} firstRow={firstRows.get(group.id)??null}/>)}</ul></details>}
  {s.participants?.analyzedAt&&<p className={styles.hint}>분석 시각 {new Date(s.participants.analyzedAt).toLocaleString('ko-KR')}{s.audioSource?` · 원음 ${timestamp(s.audioSource.duration_seconds)}`:''}{s.participants.faces?.video?` · 영상 장면 ${s.participants.faces.clips}개 확인`:''}</p>}
  <RememberedPeople session={s}/>
 </section>;
}
