import {z} from 'zod';
import type {TranscriptRow} from './core';
const segmentSchema=z.object({start:z.number().finite().nonnegative(),end:z.number().finite().positive(),speaker:z.number().int().min(1).max(8)}).refine(segment=>segment.end>segment.start);
const vector=(length:number)=>z.array(z.number().finite()).length(length);
const thumbnail=z.string().max(32_768).regex(/^data:image\/bmp;base64,[A-Za-z0-9+/=]+$/);
export const suggestionSchema=z.object({name:z.string().min(1).max(40),role:z.string().max(30).nullish(),by:z.enum(['voice','face']),similarity:z.number().finite()});
export type RememberedSuggestion=z.infer<typeof suggestionSchema>;
const groupFaceSchema=z.object({thumbnail,observations:z.number().int().nonnegative(),share:z.number().finite(),talking:z.number().finite(),vector:vector(128)});
export const voiceGroupSchema=z.object({id:z.number().int().min(1).max(999),seconds:z.number().finite().nonnegative(),turns:z.number().int().nonnegative(),described:z.number().int().nonnegative(),voice:vector(256).nullish(),face:groupFaceSchema.nullish(),suggestions:z.array(suggestionSchema).max(10),sameFaceAs:z.array(z.number().int().min(1).max(999)).max(999)});
export const faceSummarySchema=z.object({video:z.boolean(),clips:z.number().int().nonnegative(),live:z.number().int().nonnegative().optional(),observed:z.number().int().nonnegative(),people:z.number().int().nonnegative(),elapsedSeconds:z.number().finite()});
export const voiceGroupsSchema=z.object({method:z.string().min(1).max(80),modelId:z.string().max(120),distance:z.number().finite(),
 turns:z.array(z.object({start:z.number().finite().nonnegative(),end:z.number().finite().positive(),group:z.number().int().min(1).max(999)}).refine(turn=>turn.end>turn.start)).max(200_000),
 groups:z.array(voiceGroupSchema).max(999),faces:faceSummarySchema.nullish()});
export type VoiceGroups=z.infer<typeof voiceGroupsSchema>;
export const diarizationSchema=z.object({modelId:z.string(),modelRevision:z.string(),engineRevision:z.string(),audioSha256:z.string().regex(/^[a-f0-9]{64}$/),segments:z.array(segmentSchema),voiceGroups:voiceGroupsSchema.optional(),voiceGroupsError:z.string().max(2000).optional()});
export type DiarizationResult=z.infer<typeof diarizationSchema>;
const assignmentSchema=z.object({sourceText:z.string(),audioSha256:z.string(),modelId:z.string(),speakers:z.array(z.number().int().min(1).max(999)).min(1),provisional:z.boolean().optional()});

/** A participant of the current record. Names are what the user typed or accepted; nothing is inferred silently. */
export const participantSchema=z.object({id:z.number().int().min(1).max(999),name:z.string().max(40).optional(),role:z.string().max(30).optional(),
 source:z.enum(['manual','text','voice','face']).optional(),thumbnail:thumbnail.optional(),voice:vector(256).optional(),face:vector(128).optional(),
 seconds:z.number().finite().nonnegative().optional(),turns:z.number().int().nonnegative().optional(),sameFaceAs:z.array(z.number().int()).max(999).optional(),
 suggestions:z.array(suggestionSchema).max(10).optional(),mergedInto:z.number().int().min(1).max(999).optional()});
export type Participant=z.infer<typeof participantSchema>;
export const participantsSchema=z.object({version:z.literal(1),audioSha256:z.string(),method:z.string(),groups:z.array(participantSchema).max(999),faces:faceSummarySchema.nullish(),analyzedAt:z.string()});
export type Participants=z.infer<typeof participantsSchema>;
export function readParticipants(value:unknown):Participants|null{const parsed=participantsSchema.safeParse(value);return parsed.success?parsed.data:null;}

export function speakerNumbers(row:TranscriptRow):number[]{const parsed=assignmentSchema.safeParse(row.speaker_assignment);return !row.is_partial&&parsed.success&&parsed.data.sourceText===row.text?parsed.data.speakers:[];}
export const participantName=(id:number)=>`참여자${id}`;
export function participantOf(id:number,participants?:Participants|null):Participant|undefined{return participants?.groups.find(group=>group.id===id);}
/** "송창권 위원" when named, otherwise the numbered label. */
export function participantLabel(id:number,participants?:Participants|null):string{const p=participantOf(id,participants);const name=p?.name?.trim();return name?(p?.role?.trim()?`${name} ${p.role.trim()}`:name):participantName(id);}
/** Qualifiers shown after the participant names, e.g. "(실시간 임시) · 추정". Named participants are still estimates. */
export function speakerNote(row:TranscriptRow):string{const ids=speakerNumbers(row);if(!ids.length)return '';const parsed=assignmentSchema.safeParse(row.speaker_assignment);return `${ids.length>1?'(구간 내 복수 참여자) ':''}${parsed.success&&parsed.data.provisional?'(실시간 임시) ':''}· 추정`;}
export function speakerLabel(row:TranscriptRow,participants?:Participants|null):string{const ids=speakerNumbers(row);return ids.length?`${ids.map(id=>participantLabel(id,participants)).join(' · ')} ${speakerNote(row)}`:'';}
/** The participant holding the sentence, when only one is assigned. */
export function soleSpeaker(row:TranscriptRow):number|null{const ids=speakerNumbers(row);return ids.length===1?ids[0]:null;}

type Interval={start:number;end:number;speaker:number};
/** Speakers overlapping a row, largest share first. Overlaps shorter than half a second and under a quarter of the row
 * are boundary spill-over and are not listed, so one sentence does not read as a crowd. */
export function speakersInRange(intervals:readonly Interval[],start:number,end:number):number[]{
 const time=new Map<number,number>();
 for(const item of intervals){const overlap=Math.min(item.end,end)-Math.max(item.start,start);if(overlap>0)time.set(item.speaker,(time.get(item.speaker)??0)+overlap);}
 const span=end-start;const ranked=[...time].sort((a,b)=>b[1]-a[1]||a[0]-b[0]);
 const kept=ranked.filter(([,seconds],index)=>index===0||seconds>=0.5||seconds>=span*0.25);
 return kept.map(([speaker])=>speaker);
}
export function assignSpeakers(rows:readonly TranscriptRow[],input:unknown,duration:number):TranscriptRow[]{
 const result=diarizationSchema.parse(input);
 const groups=result.voiceGroups;
 const intervals:Interval[]=groups?groups.turns.map(turn=>({start:turn.start,end:turn.end,speaker:turn.group})):result.segments;
 const modelId=groups?groups.method:result.modelId;
 if(!Number.isFinite(duration)||duration<=0||intervals.some(segment=>segment.end>duration+.1))throw new Error('참여자 구분 시간정보가 원음 길이와 다릅니다.');
 return rows.map((row,index)=>{
  const {speaker_assignment:previous,...original}=row;
  const start=row.audio_start_time??row.chunk_start_time;
  const next=rows[index+1]?.audio_start_time??rows[index+1]?.chunk_start_time;
  const explicitEnd=typeof row.audio_end_time==='number'?row.audio_end_time:undefined;
  const end=explicitEnd??next;
  // Without a measured end (or following boundary), assigning the rest of the file would invent a speaker.
  if(row.is_partial||typeof start!=='number'||typeof end!=='number'||start<0||end<=start||end>duration+.1)return original;
  const speakers=speakersInRange(intervals,start,end);
  return speakers.length?{...original,speaker_assignment:{sourceText:row.text,audioSha256:result.audioSha256,modelId,speakers}}:original;
 });
}

const voiceSimilarity=(a?:readonly number[],b?:readonly number[])=>a&&b&&a.length===b.length?a.reduce((sum,value,index)=>sum+value*b[index],0):-1;
/** Participants from a new analysis. Names, roles and merges from an earlier analysis of the same audio carry over to
 * the group whose voice matches best (cosine 0.85 or more), because group numbers can change between runs. */
export function buildParticipants(result:DiarizationResult,previous:Participants|null,now=new Date()):Participants|null{
 const groups=result.voiceGroups;if(!groups)return null;
 const earlier=previous?.audioSha256===result.audioSha256?previous.groups.filter(group=>group.name&&group.voice):[];
 const claimed=new Set<number>();
 return {version:1,audioSha256:result.audioSha256,method:groups.method,faces:groups.faces??null,analyzedAt:now.toISOString(),groups:groups.groups.map(group=>{
  const match=earlier.map(old=>({old,score:voiceSimilarity(old.voice,group.voice??undefined)})).filter(item=>item.score>=0.85&&!claimed.has(item.old.id)).sort((a,b)=>b.score-a.score)[0]?.old;
  if(match)claimed.add(match.id);
  return {id:group.id,seconds:group.seconds,turns:group.turns,...(group.voice?{voice:group.voice}:{}),...(group.face?{face:group.face.vector,thumbnail:group.face.thumbnail}:{}),
   ...(group.sameFaceAs.length?{sameFaceAs:group.sameFaceAs}:{}),...(group.suggestions.length?{suggestions:group.suggestions}:{}),
   ...(match?.name?{name:match.name,source:match.source??'manual'}:{}),...(match?.role?{role:match.role}:{})};
 })};
}
/** Moves every sentence of one participant to another (the same person split into two voice groups). */
export function mergeParticipant(rows:readonly TranscriptRow[],participants:Participants,from:number,into:number):{rows:TranscriptRow[];participants:Participants}{
 if(from===into||!participantOf(from,participants)||!participantOf(into,participants))throw new Error('합칠 참여자를 다시 선택하세요.');
 const next=rows.map(row=>{const parsed=assignmentSchema.safeParse(row.speaker_assignment);if(!parsed.success||!parsed.data.speakers.includes(from))return row;
  const speakers=[...new Set(parsed.data.speakers.map(id=>id===from?into:id))];return {...row,speaker_assignment:{...parsed.data,speakers}};});
 const target=participantOf(into,participants)!;const source=participantOf(from,participants)!;
 return {rows:next,participants:{...participants,groups:participants.groups.map(group=>group.id===from?{...group,mergedInto:into}:group.id===into?{...group,seconds:(target.seconds??0)+(source.seconds??0),turns:(target.turns??0)+(source.turns??0),...(!target.thumbnail&&source.thumbnail?{thumbnail:source.thumbnail,face:source.face}:{})}:group)}};
}
