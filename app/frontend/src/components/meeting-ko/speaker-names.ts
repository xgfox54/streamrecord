/** Name suggestions from what was said, ported from JC-LIVE src/final-speakers.mjs (2026-12-15, review v13) without its
 * official rosters. Only self-introductions and explicit calls to speak count: a name that is merely mentioned does not
 * show who spoke. Recognition can mishear names, so every suggestion waits for the user to accept or correct it. */
import type {TranscriptRow} from './core';
import {soleSpeaker} from './speakers';

const MEMBER_TITLE='(?:부위원장|위원장|부의장|의장|의원|위원)';
const OFFICIAL_TITLE='[가-힣·]{0,20}(?:실장|국장|과장|관장|기관장|사무관|주무관|장학관|장학사|교육장|교육감|단장|본부장|담당관|팀장|원장|센터장|감사관|대변인|지사|시장|구청장|군수|전문위원|읍장|면장|동장|소장|처장|청장)(?:\\s*직무대리)?';
// Words that stand before a title but are not names ("수석전문위원입니다", "존경하는 위원님").
const NOT_NAMES=new Set(['여러분','이상','감사','안녕','존경','사랑','우리','저희','오늘','다음','이번','해당','관련','담당','소속','전문','수석','수석전문','지역','행정','교육','복지','환경','도시','문화','관광','예산','결산','특별','의회','제주','위원','의원','부의','농수','경제','보건','안전','기획','정책','각','모든','여러','다른','본','저','제','그','이','위']);
// Without an official roster, verb forms and particles before a title ("질의하실 위원님", "말씀하신 국장님") are not names.
const NOT_NAME_ENDING=/(?:하실|하신|하는|하던|되실|되신|되는|이신|이실|계신|있는|께서|에서|으로|부터|까지|에게|님|들|분)$/;
const isName=(name:string)=>/^[가-힣]{2,4}$/.test(name)&&!NOT_NAMES.has(name)&&!/(?:전문|수석|위원|의원)$/.test(name)&&!NOT_NAME_ENDING.test(name);

export type NameEvidence={participant:number;name:string;title:string;kind:'self'|'call';row:number;quote:string};
export type NameSuggestion={participant:number;name:string;title:string;count:number;share:number;strong:boolean;evidence:NameEvidence[]};

const visible=(row:TranscriptRow)=>typeof row.reviewed_text==='string'?row.reviewed_text:row.ai_correction?.text??row.text;

/** Every self-introduction and call to speak, attributed to the participant who spoke (self) or who answered (call). */
export function nameEvidence(rows:readonly TranscriptRow[]):NameEvidence[]{
 const out:NameEvidence[]=[];
 const add=(row:number,participant:number|null,name:string,title:string,kind:NameEvidence['kind'],quote:string)=>{
  if(participant===null||!isName(name))return;
  if(out.some(item=>item.row===row&&item.name===name&&item.kind===kind))return;
  out.push({participant,name,title:title.replace(/\s+/g,' ').trim(),kind,row,quote:quote.trim().slice(0,80)});
 };
 // The participant who answers a call: the first of the next three sentences held by someone other than the caller.
 const answerer=(from:number,caller:number|null)=>{for(let next=from;next<Math.min(rows.length,from+3);next++){const speaker=soleSpeaker(rows[next]);if(speaker!==null&&speaker!==caller)return {row:next,speaker};}return null;};
 for(let index=0;index<rows.length;index++){
  const row=rows[index];if(row.is_partial)continue;
  const text=visible(row);const next=rows[index+1];const joined=next&&!next.is_partial?text+' '+visible(next).slice(0,40):text;
  const here=(match:RegExpMatchArray,name:string)=>(match.index??0)+match[0].lastIndexOf(name)<text.length;
  const speaker=soleSpeaker(row);
  for(const match of joined.matchAll(new RegExp('(?:^|[.!?,]\\s*|안녕하십니까[,.]?\\s*)(?:[가-힣]+당\\s+)?([가-힣]{2,4})\\s*('+MEMBER_TITLE+')(?:입니다|이라고 합니다)','g')))
   if(here(match,match[1]))add(index,speaker,match[1],match[2],'self',match[0]);
  for(const match of joined.matchAll(new RegExp('(?:^|[.!?,]\\s*)(?:[가-힣·]{2,20}위원(?:회|장)\\s+|(?:국민의힘|[가-힣]+당)\\s+(?:비례대표\\s+)?)([가-힣]{2,4})\\s*('+MEMBER_TITLE+')?(?:입니다|이라고 합니다)(?=[.!?]|$)','g')))
   if(here(match,match[1]))add(index,speaker,match[1],match[2]??'위원','self',match[0]);
  for(const match of joined.matchAll(/(?:지역구|선거구|비례대표)[^.!?]{0,30}?\s(?:(?:국민의힘|[가-힣]+당)\s+)?([가-힣]{2,4})\s*(의원|위원)입니다(?![가-힣])/g))
   if(here(match,match[1]))add(index,speaker,match[1],match[2],'self',match[0]);
  // Officials introduce themselves title first; three-syllable names only ("국장 김치입니다" was a recognition error).
  for(const match of joined.matchAll(new RegExp('('+OFFICIAL_TITLE+')\\s+([가-힣]{3})입니다','g')))
   if(here(match,match[2]))add(index,speaker,match[2],match[1],'self',match[0]);
  const calls:Array<{name:string;title:string;quote:string;end:number}>=[];
  for(const match of joined.matchAll(new RegExp('(?<![가-힣])([가-힣]{2,4})\\s*(위원|의원)(?!회)님?[^.!?]{0,35}(?:보충\\s*)?(?:질의|발언|답변|보고|질문)[^.!?]{0,15}(?:해\\s*주시|하여\\s*주시|하시|해\\s*주십|해\\s*주세요)','g')))
   if(here(match,match[1])&&!match[0].includes('서면'))calls.push({name:match[1],title:match[2],quote:match[0],end:(match.index??0)+match[0].length});
  for(const match of joined.matchAll(/(?<![가-힣])([가-힣]{2,4})\s*(위원|의원)님[,.]?\s*(?:시작하십시오|시작해\s*주십시오|질의하십시오|말씀하십시오|추가\s*질의(?:하시겠습니까|하십시오|해\s*주십시오))/g))
   if(here(match,match[1]))calls.push({name:match[1],title:match[2],quote:match[0],end:(match.index??0)+match[0].length});
  for(const match of joined.matchAll(new RegExp('(?<![가-힣])(?:([가-힣]{3})\\s+('+OFFICIAL_TITLE+')|('+OFFICIAL_TITLE+')\\s+([가-힣]{3}))(?:님|께서는?)[^.!?]{0,40}(?:나오셔서|나와\\s*주|발언대|답변해\\s*주|답변하여\\s*주|답변\\s*부탁|인사\\s*말씀)','g'))){
   const name=match[1]??match[4];const title=(match[2]??match[3]??'').trim();
   if(name&&here(match,name))calls.push({name,title,quote:match[0],end:(match.index??0)+match[0].length});
  }
  for(const call of calls){
   // A call that runs into the next sentence is answered after that sentence.
   const target=answerer(call.end>text.length?index+2:index+1,speaker);
   if(target)add(target.row,target.speaker,call.name,call.title,'call',call.quote);
  }
 }
 return out;
}

/** The most supported name per participant. Strong when two or more separate pieces of evidence agree and they are at
 * least 70% of that participant's evidence (JC-LIVE plan 5). */
export function nameSuggestions(rows:readonly TranscriptRow[]):NameSuggestion[]{
 const evidence=nameEvidence(rows);const byParticipant=new Map<number,NameEvidence[]>();
 for(const item of evidence)byParticipant.set(item.participant,[...(byParticipant.get(item.participant)??[]),item]);
 const out:NameSuggestion[]=[];
 for(const [participant,items] of byParticipant){
  const counts=new Map<string,NameEvidence[]>();for(const item of items)counts.set(item.name,[...(counts.get(item.name)??[]),item]);
  const [name,support]=[...counts].sort((a,b)=>b[1].length-a[1].length||a[1][0].row-b[1][0].row)[0];
  const titles=new Map<string,number>();for(const item of support)titles.set(item.title,(titles.get(item.title)??0)+1);
  const title=[...titles].sort((a,b)=>b[1]-a[1])[0]?.[0]??'';
  const share=support.length/items.length;
  out.push({participant,name,title,count:support.length,share:Math.round(share*100)/100,strong:support.length>=2&&share>=0.7,evidence:support});
 }
 return out.sort((a,b)=>a.participant-b.participant);
}
