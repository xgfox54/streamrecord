'use client';
import {useEffect,useState,type RefObject} from 'react';
import {invoke} from '@tauri-apps/api/core';
import {z} from 'zod';
import {useStoredFlag} from './useStoredFlag';

const liveFaceSchema=z.object({
 status:z.enum(['talking','none','hidden']),
 seconds:z.number().finite().nonnegative().nullable(),
 thumbnail:z.string().startsWith('data:image/bmp;base64,').max(40000).nullable(),
 talking:z.number().finite().nullable(),
 suggestion:z.object({name:z.string().max(40),role:z.string().max(30).nullish(),by:z.literal('face'),similarity:z.number().finite()}).nullable(),
 observed:z.number().int().nonnegative(),
});
export type LiveFace=z.infer<typeof liveFaceSchema>;
/** Pause between the end of one two-second check and the start of the next. */
const INTERVAL_MS=5000;

/**
 * Live talking-face check for the in-app video player while recording. Each check captures two seconds of the player
 * area on screen and matches it with the recorded sound of the same moment (ko_live_face_check). Off by default.
 */
export function useLiveFaces(recording:boolean,target:RefObject<HTMLElement|null>){
 const [enabled,setEnabled]=useStoredFlag('live-faces',false);
 const [latest,setLatest]=useState<LiveFace|null>(null);
 const [talking,setTalking]=useState<LiveFace|null>(null);
 const [problem,setProblem]=useState('');
 useEffect(()=>{
  if(!recording||!enabled)return;
  let active=true;let timer=0;
  const tick=async()=>{
   if(!active)return;
   const box=target.current?.getBoundingClientRect();
   const whole=box&&box.width>=160&&box.height>=90&&box.left>=0&&box.top>=0&&box.right<=window.innerWidth&&box.bottom<=window.innerHeight;
   if(!box||!whole||document.visibilityState!=='visible')setProblem('영상 전체가 앱 화면에 보이도록 스크롤하면 얼굴을 확인합니다.');
   else{
    try{
     const result=liveFaceSchema.parse(await invoke('ko_live_face_check',{rect:{x:box.left,y:box.top,width:box.width,height:box.height}}));
     if(!active)return;
     setLatest(result);if(result.status==='talking')setTalking(result);
     setProblem(result.status==='hidden'?'다른 창이 영상을 가리고 있어 이번 장면은 건너뛰었습니다.':'');
    }catch(error){if(active)setProblem(error instanceof Error?error.message:String(error));}
   }
   if(active)timer=window.setTimeout(()=>void tick(),INTERVAL_MS);
  };
  timer=window.setTimeout(()=>void tick(),3000);
  return()=>{active=false;window.clearTimeout(timer);};
  // One loop per recording and toggle; the target element is read on every tick.
  // eslint-disable-next-line react-hooks/exhaustive-deps
 },[recording,enabled]);
 const toggle=(value:boolean)=>{setEnabled(value);setLatest(null);setTalking(null);setProblem('');};
 return {enabled,toggle,latest,talking,problem};
}

