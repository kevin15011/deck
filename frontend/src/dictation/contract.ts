export type DictationModel = {
 id:string; label:string; downloaded:boolean; downloading:boolean; languages:string[];
};
export type DictationState = 'disabled'|'missing'|'invalid'|'incompatible'|'dependencies'|'display'|
 'discovered'|'no-models'|'model-missing'|'unverified'|'verified'|'changed'|'error';
type Run = {modelId:string; audioMs:number; elapsedMs:number; backend?:string};
type Preferences = {enabled:boolean; selected:string|null};
export type DictationSummary = Preferences & {
 available:boolean; active:boolean; state:DictationState; models:DictationModel[];
 platform:'macos'|'linux'|'wsl'; arch:string; path?:string; source?:string; version?:string;
 checkedAt?:number; code?:string; legacyLanguage?:string; lastRun?:Run; cleanupWarning?:'dictation-unsafe-path';
};
export type DictationResult = Run & {ok:true; text:string; code?:'dictation-unsafe-path'};
export type SetupOptions = {canInstall:boolean;canOpen:boolean};
export type LegacyPreview = {bytes:number; items:{name:string;bytes:number}[]; token:string};

export class HostBusy extends Error {}
export class CleanupFailure extends Error {}

async function request<T>(path:string,signal:AbortSignal|null,method='POST',body?:Preferences|{confirm:true}|{token:string}|Uint8Array):Promise<T>{
 const wav=body instanceof Uint8Array;
 const setupAction=path==='/install'||path==='/open';
 const response=await fetch('/api/dictation'+path,{
  method,signal,redirect:setupAction?'error':'follow',
  headers:body?{'Content-Type':wav?'audio/wav':'application/json'}:undefined,
  body:wav?body as BodyInit:JSON.stringify(body),
 });
 const data=await response.json().catch(()=>null);
 if(!data)throw Error(response.status===413?'dictation-audio-too-large':'dictation-response');
 if(data.ok===false&&data.cleanupWarning==='dictation-unsafe-path')throw new CleanupFailure(data.code??'dictation-failed');
 if(response.status===429&&data.ok===false&&data.code==='dictation-busy')throw new HostBusy(data.code);
 if(!response.ok||data?.ok===false)throw Error(data?.code??'dictation-failed');
 if(path==='/setup'&&(typeof data.canInstall!=='boolean'||typeof data.canOpen!=='boolean'))throw Error('dictation-setup-invalid');
 if(setupAction&&data.ok!==true)throw Error('dictation-response');
 if(path==='/transcriptions'&&(data.ok!==true||typeof data.text!=='string'))throw Error('dictation-invalid-output');
 if(['','/settings','/refresh','/test'].includes(path)&&
   (!Array.isArray(data?.models)||!Object.hasOwn(guidance,data.state)||typeof data.enabled!=='boolean')){
  throw Error('dictation-unavailable');
 }
 return data as T;
}

export const dictation={
 setup:(signal:AbortSignal)=>request<SetupOptions>('/setup',signal,'GET'),
 // A confirmed install outlives the Settings card. Open remains cancellable.
 confirm:(signal:AbortSignal,action:'install'|'open')=>request<{ok:true}>('/'+action,action==='install'?null:signal,'POST',{confirm:true}),
 summary:(signal:AbortSignal)=>request<DictationSummary>('',signal,'GET'),
 refresh:(signal:AbortSignal)=>request<DictationSummary>('/refresh',signal),
 test:(signal:AbortSignal)=>request<DictationSummary>('/test',signal),
 save:(signal:AbortSignal,{enabled,selected}:Preferences)=>request<DictationSummary>('/settings',signal,'PUT',{enabled,selected}),
 transcribe:(signal:AbortSignal,wav:Uint8Array)=>request<DictationResult>('/transcriptions',signal,'POST',wav),
 preview:(signal:AbortSignal)=>request<LegacyPreview>('/legacy/preview',signal),
 cleanup:(signal:AbortSignal,token:string)=>request<LegacyPreview>('/legacy/cleanup',signal,'POST',{token}),
};

export const guidance:Record<DictationState,string>={
 disabled:'Enable Handy to check models and use dictation. Disabling it keeps Handy and its models installed.',
 missing:'Install Handy on the Deck host, then refresh.',
 invalid:'Check the Handy executable, its ownership and permissions on the host, then refresh.',
 incompatible:'Update Handy to a release with file transcription and JSON model listing, then refresh.',
 dependencies:'Install the dependencies required by Handy on the host, then refresh.',
 display:'Give the Deck service access to your graphical session, then refresh.',
 discovered:'Handy found. Enable it and refresh to check downloaded models.',
 'no-models':'Finish downloading a model in Handy on the host, then refresh.',
 'model-missing':'Download the selected model in Handy and refresh, or choose another model.',
 unverified:'Ready to try. Run Test or dictate to verify processing.',
 verified:'Handy processed audio successfully. This does not measure accuracy.',
 changed:'Handy changed. Refresh and test again.',
 error:'Check that Handy can load the model on the host, then refresh and retry.',
};
const messages:Record<string,string>={
 'dictation-setup-invalid':'Refresh to check the available Handy setup actions.',
 'dictation-install-unavailable':'Automatic installation is unavailable. Follow Host setup to install Handy manually.',
 'dictation-install-failed':'Homebrew could not finish installing Handy. Check ~/Applications and follow Host setup.',
 'dictation-open-unavailable':'Open Handy manually on the Deck host.',
 'dictation-open-failed':'Deck could not open Handy. Try opening it on the host and check its permissions.',
 'remote-control-required':'Use local Deck settings on the host or follow Host setup manually.',
 'dictation-response':'Unexpected response from the Deck host. Check the connection and proxy, then retry.',
 'dictation-upgrade-required':'Reload this browser to use the current dictation service.',
 'dictation-audio-format':'Unsupported recording format. Reload Deck and record again.',
 'dictation-model-not-installed':guidance['model-missing'],
 'dictation-invalid-output':guidance.incompatible,
 'dictation-unavailable':'Check the Deck host version and reload this browser.',
 'dictation-disk-full':'The Deck host does not have enough free disk space.',
 'dictation-audio-too-large':'This recording exceeds the upload limit. Try a shorter clip.',
 'dictation-audio-too-long':'This recording is too long. Try a shorter clip.',
 'dictation-audio-too-short':'Recording too short. Record at least 0.3 seconds.',
 'dictation-silence':'No speech detected. Try again.',
 'dictation-flush':'Recording interrupted. Try recording again.',
 'daemon-stopping':'Host maintenance is in progress. Try again after it finishes.',
 'dictation-busy':'Another dictation is running on this host. Try again shortly.',
 'dictation-model-invalid':guidance['model-missing'],
 'dictation-engine-invalid-output':guidance.incompatible,
 'dictation-engine-failed':guidance.error,
 'dictation-engine-signal':'Handy stopped unexpectedly. Check host resources and retry.',
 'dictation-engine-output-limit':'Handy returned too much data. Try a shorter recording.',
 'dictation-engine-unavailable':'Check Handy and its permissions on the host, then refresh.',
 'dictation-legacy-changed':'Legacy files changed. Preview again before deleting.',
 'dictation-legacy-token-invalid':'This preview is no longer valid. Preview again before deleting.',
 'dictation-unsafe-path':'Temporary audio may remain on the host. Check dictation directory permissions and restart Deck.',
 'dictation-settings-invalid':'Check the host dictation settings, then refresh.',
 'dictation-timeout':'Handy took too long. Try a shorter recording.',
 'dictation-cancelled':'Dictation cancelled.',
 'device-required':'Reconnect this device before dictating.',
};
export function dictationMessage(error:unknown){
 const code=error instanceof Error?error.message:String(error);
 const state=code.replace(/^dictation-/,'') as DictationState;
 if(Object.hasOwn(messages,code))return messages[code];
 return Object.hasOwn(guidance,state)?guidance[state]:'Check Handy in Agents & tools and try again.';
}
