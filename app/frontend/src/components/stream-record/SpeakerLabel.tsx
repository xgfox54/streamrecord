import type {CSSProperties} from 'react';
import {participantLabel,participantOf,speakerNote,speakerNumbers,type Participants} from '../meeting-ko/speakers';
import type {TranscriptRow} from '../meeting-ko/core';
import layout from './dictation.module.css';
/** Eight fixed colours for the first participants, then evenly spread hues, so a meeting with more people keeps them apart. */
const PALETTE=['#1c64d1','#e8590c','#2b8a3e','#9c36b5','#c92a2a','#0b7285','#c2255c','#5c5f66'];
export function speakerColor(id:number):string{return id>=1&&id<=PALETTE.length?PALETTE[id-1]:`hsl(${Math.round((id*137.508)%360)} 62% 38%)`;}
export const speakerStyle=(id:number)=>({'--sr-speaker-color':speakerColor(id)}) as CSSProperties;
/** Each participant gets a coloured dot so speakers are easy to tell apart; the name stays in text for screen readers. */
export function SpeakerLabel({row,participants}:{readonly row:TranscriptRow;readonly participants?:Participants|null}){
 const ids=speakerNumbers(row);if(!ids.length)return null;
 return <span className={layout.speakers}>{ids.map(id=>{const named=Boolean(participantOf(id,participants)?.name);return <span key={id} className={layout.speaker} data-speaker={id} data-named={named} style={speakerStyle(id)}><span className={layout.speakerDot} aria-hidden="true"/>{participantLabel(id,participants)}</span>;})}<span>{speakerNote(row)}</span></span>;
}
