'use client';
import {useRef} from 'react';
import {Link2,ScanFace,Youtube} from 'lucide-react';
import type {MeetingSession} from './useMeetingSession';
import {CaptureActions} from './RecordToolbar';
import {useLiveFaces,type LiveFace} from './useLiveFaces';
import {participantLabel,speakerNumbers} from '../meeting-ko/speakers';
import {timestamp} from '../meeting-ko/core';
import layout from './record-controls.module.css';

/** Participant shown for the transcript sentence that started last before the middle of the clip. */
function speakerAt(s:MeetingSession,face:LiveFace){
 if(face.seconds===null)return '';
 const middle=face.seconds+1;let found:number[]=[];
 for(const row of s.rows){if((row.audio_start_time??Infinity)<=middle)found=speakerNumbers(row);}
 return found.map(id=>participantLabel(id,s.participants)).join(', ');
}

function LiveFaces({session:s,target}:{readonly session:MeetingSession;readonly target:React.RefObject<HTMLDivElement|null>}){
 const faces=useLiveFaces(s.mode==='recording',target);
 const face=faces.talking;const speaker=face?speakerAt(s,face):'';
 return <div className={layout.liveFaces} aria-label="라이브 얼굴 확인">
  <label className={layout.liveFacesToggle}><input type="checkbox" checked={faces.enabled} onChange={event=>faces.toggle(event.target.checked)}/><ScanFace size={16} aria-hidden="true"/>녹음 중 말하는 얼굴 실시간 확인</label>
  {faces.enabled&&<>
   {face&&face.thumbnail&&<div className={layout.liveFace} role="status"><img src={face.thumbnail} alt="지금 말하는 것으로 확인한 얼굴" width={48} height={48}/><p><strong>{timestamp(face.seconds??0)} 말하는 얼굴</strong>{speaker?<span>받아쓰기 참여자: {speaker}</span>:null}{face.suggestion?<span>기억한 얼굴과 비슷합니다: {face.suggestion.name}{face.suggestion.role?` ${face.suggestion.role}`:''} (유사도 {face.suggestion.similarity.toFixed(2)})</span>:null}</p></div>}
   <p className={layout.liveFacesStatus} role="status">{s.mode!=='recording'?'녹음을 시작하면 영상의 말하는 얼굴을 확인합니다.':faces.problem||(faces.latest?(faces.latest.status==='none'?`${timestamp(faces.latest.seconds??0)} 장면에서는 말하는 얼굴을 찾지 못했습니다.`:''):'첫 장면을 확인하고 있습니다.')}{faces.latest?` 확인한 장면 ${faces.latest.observed}개.`:''}</p>
   <p className={layout.liveFacesHint}>앱 화면에 보이는 영상을 5초마다 2초씩 캡처해 같은 시각의 녹음 소리와 비교합니다. 영상이 가려지거나 화면 밖에 있으면 건너뜁니다. 얼굴 정보는 이 PC의 녹음 폴더에 암호화해 두고, 녹음 후 ‘참여자 분석’에서 목소리 참여자와 연결합니다. 비교 결과는 이름 제안이며 신원 확인에 쓰지 않습니다.</p>
  </>}
 </div>;
}

export function RecordVideo({session:s}:{readonly session:MeetingSession}){
 const player=useRef<HTMLDivElement>(null);
 return <section className={layout.video} aria-label="YouTube 영상">
  <div className={layout.videoLink}><label><span><Youtube size={18} aria-hidden="true"/>YouTube 링크</span><input id="record-video-url" type="url" value={s.videoUrl} maxLength={500} disabled={s.busy} placeholder="https://www.youtube.com/watch?v=…" onChange={event=>s.setVideoUrl(event.target.value)}/></label><button disabled={s.busy||!s.videoUrl.trim()} onClick={()=>void s.prepareVideo()}><Link2 size={18} aria-hidden="true"/>영상 불러오기</button></div>
  <div ref={player} className={layout.player}>{s.videoEmbedUrl?<iframe width="1280" height="720" src={s.videoEmbedUrl} title="받아쓰기할 YouTube 영상" allow="autoplay; encrypted-media; picture-in-picture" allowFullScreen referrerPolicy="strict-origin-when-cross-origin"/>:<div className={layout.placeholder}><Youtube size={32} aria-hidden="true"/><p>링크를 불러오면 영상이 표시됩니다.</p><p>녹음을 시작한 뒤 영상의 재생 버튼을 눌러 주세요.</p></div>}</div>
  {s.videoEmbedUrl&&<LiveFaces session={s} target={player}/>}
  <div className={layout.videoActions}><CaptureActions session={s} input="youtube"/></div>
 </section>;
}

