import {LeadPersonality,MainSessionLimit} from './lead-personality';
import {RunnerUpdates} from './runner-updates';
import {focusSidebarOpener} from './drawer-motion';
import {CodexServerRestart} from './codex-server-restart';
import {AutoCompactToggle,type useAutoCompact} from './auto-compact';
import {useActiveIndicator,useDisclosureMotion} from './view-motion';
import {hostRequest,request} from './api';
import {ApplicationSettings} from './application-settings';
import {BrowserDeviceSettings,useBrowserDevice} from './browser-device';
import {ConnectPhoneSettings} from './remote-access';
import {MigrationSettings} from './migration-settings';
import {StorageSettings} from './storage-settings';
import {InstallSettings} from './install-settings';
import {RtkSettings} from './configuration';
import {TestNotificationControl, usePushNotifications} from './push-notifications';
import type {Workspace} from './api';
import {DictationSettings} from './dictation/settings';
import React,{useLayoutEffect,useRef,useState,useId,useEffect} from 'react';
import {gsap} from 'gsap';
import {FONTS,QUOTA_RUNNERS,TERMINAL_POSITIONS,THEMES,type Font,type Theme,type ChatWidth,type TerminalPosition} from './preferences';
import type {QuotaRunner} from './quota-types';
import {normalizeSearch,searchSettings,settingsSections,type SettingsSection} from './settings-search';
const themeMatches=(theme:{id:string;label:string},query:string)=>normalizeSearch(theme.label).includes(normalizeSearch(query))||normalizeSearch(theme.id).includes(normalizeSearch(query));
function ThemeSwatch({swatch}:{swatch:readonly[string,string]}){return <svg className="theme-swatch" viewBox="0 0 16 16" aria-hidden="true"><circle cx="8" cy="8" r="7" fill={swatch[0]} stroke="currentColor" strokeOpacity=".35"/><path d="M8 1a7 7 0 0 1 0 14z" fill={swatch[1]}/></svg>;}


/** Native modal owns keyboard containment and restores focus to Choose theme. */
function ThemePicker({value,onChange,onClose}:{value:Theme;onChange:(value:Theme,bounds:DOMRect)=>void;onClose:()=>void}){
 const dialog=useRef<HTMLDialogElement>(null),search=useRef<HTMLInputElement>(null),list=useRef<HTMLDivElement>(null);
 const [closing,setClosing]=useState(false),close=()=>setClosing(true);
 useLayoutEffect(()=>{if(!closing)return;const node=dialog.current!,media=matchMedia('(prefers-reduced-motion: reduce)');
  gsap.killTweensOf(node);const finish=()=>onClose();if(media.matches){finish();return;}
  gsap.to(node,{opacity:0,y:4,duration:.12,ease:'power2.out',overwrite:true,onComplete:finish});
  const settle=()=>{if(media.matches){gsap.killTweensOf(node);finish();}};media.addEventListener('change',settle);
  return()=>{media.removeEventListener('change',settle);gsap.killTweensOf(node);};
 },[closing]);
 useLayoutEffect(()=>{const node=dialog.current!;node.showModal();search.current?.focus({preventScroll:true});const media=matchMedia('(prefers-reduced-motion: reduce)');
  if(!media.matches)gsap.fromTo(node,{opacity:.6,y:6},{opacity:1,y:0,duration:.18,ease:'power2.out',clearProps:'opacity,transform'});
  const settle=()=>{if(media.matches){gsap.killTweensOf(node);gsap.set(node,{clearProps:'opacity,transform'});}};media.addEventListener('change',settle);
  return()=>{media.removeEventListener('change',settle);gsap.killTweensOf(node);node.close();};
 },[]);
    const id = useId(), [query, setQuery] = useState(''), [highlighted, setHighlighted] = useState<Theme>(value);
    const themes = THEMES.filter(theme => themeMatches(theme, query));
    const active = themes.find(theme => theme.id === highlighted)?.id ?? themes[0]?.id;
    useEffect(() => { list.current?.querySelector(`[data-theme-id="${active}"]`)?.scrollIntoView({ block: 'nearest' }); }, [active]);
    const navigate = (event: React.KeyboardEvent) => {
        if (event.nativeEvent.isComposing || event.altKey || event.ctrlKey || event.metaKey) return;
        if (event.currentTarget === search.current && ['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
        if (!['ArrowDown', 'ArrowUp', 'ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter'].includes(event.key) || !themes.length) return;
        event.preventDefault();
        if (event.key === 'Enter') {
            const option = list.current?.querySelector<HTMLElement>(`[data-theme-id="${active}"]`);
            if (active && option) onChange(active, option.getBoundingClientRect());
            return;
        }
        const index = themes.findIndex(theme => theme.id === active);
        const next = event.key === 'Home' ? 0 : event.key === 'End' ? themes.length - 1 :
            (index + (event.key === 'ArrowUp' || event.key === 'ArrowLeft' ? -1 : 1) + themes.length) % themes.length;
        setHighlighted(themes[next]!.id);
    };
    return <dialog ref={dialog} inert={closing} aria-hidden={closing||undefined} className="workspace-dialog theme-dialog" aria-labelledby={`${id}-title`}
        onKeyDownCapture={event => {
            // Search inputs otherwise consume the first Escape just to clear their value.
            if (event.key !== 'Escape' || event.nativeEvent.isComposing) return;
            event.preventDefault(); event.stopPropagation(); close();
        }}
        onCancel={event => { event.preventDefault(); event.stopPropagation(); close(); }}
        onClick={event => {
            if (event.target !== event.currentTarget) return;
            const bounds = event.currentTarget.getBoundingClientRect();
            if (event.clientX < bounds.left || event.clientX > bounds.right || event.clientY < bounds.top || event.clientY > bounds.bottom) close();
        }}>
        <div className="dialog-heading"><h2 id={`${id}-title`}>Theme</h2><button type="button" className="quiet" aria-label="Close theme picker" onClick={close}>✕</button></div>
        <input ref={search} autoFocus type="search" role="combobox" aria-label="Search themes" placeholder="Search themes"
            aria-autocomplete="list" aria-expanded="true" aria-controls={`${id}-list`} aria-activedescendant={active ? `${id}-${active}` : undefined}
            value={query} onChange={event => setQuery(event.currentTarget.value)} onKeyDown={navigate}/>
        <div ref={list} id={`${id}-list`} className="theme-picker-list" role="listbox" aria-label="Themes" tabIndex={0}
            aria-activedescendant={active ? `${id}-${active}` : undefined} onKeyDown={navigate}>
            {themes.map(theme => <button key={theme.id} id={`${id}-${theme.id}`} data-theme-id={theme.id} type="button" role="option"
                tabIndex={-1} aria-selected={theme.id === value} className={`quiet theme-picker-option${theme.id === active ? ' highlighted' : ''}`}
                onFocus={() => setHighlighted(theme.id)} onClick={event => {
                    setHighlighted(theme.id);
                    // Keep keyboard focus on the composite so active-descendant changes are announced.
                    list.current?.focus({ preventScroll: true });
                    onChange(theme.id, event.currentTarget.getBoundingClientRect());
                }}>
                <ThemeSwatch swatch={theme.swatch}/><span>{theme.label}</span>
                {theme.id === value && <svg className="theme-check" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d="m3.5 8.5 3 3 6-7"/></svg>}
            </button>)}
        </div>
        {!themes.length && <p role="status" className="muted">No themes match</p>}
        <div className="dialog-actions"><button type="button" onClick={close}>Done</button></div>
    </dialog>;
}

const claudeStatus = new Map<string, string>([
 ['not_installed', 'Claude Code was not found on the Deck host’s PATH. Install Claude Code on the host, then check again.'],
 ['signed_out', 'Claude Code is installed. Sign in with your Claude subscription, then check again.'],
 ['other_provider_or_billing', 'Claude Code reports a different provider or billing mode. Select your Claude subscription, then check again.'],
 ['environment_override', 'Deck detected a Claude authentication or provider override in the host environment. Review the environment Deck starts with, then check again.'],
 ['configuration_override', 'Claude Code project or managed settings are outside the supported Deck profile.'],
 ['subscription_signed_in', 'Claude Code reports an active Claude subscription sign-in.'],
 ['unknown', 'Claude Code sign-in could not be verified. Check it in a terminal on the Deck host.'],
]);

export function AgentSettings({w,connected,projectId,autoCompact}:{autoCompact:ReturnType<typeof useAutoCompact>;w:Workspace;connected:boolean;projectId?:string}){
 const [revision,setRevision]=useState<number>();
 const [agents,setAgents]=useState<{name:string;ready:boolean|null}[]>([{name:'Codex',ready:null}]),[loading,setLoading]=useState(false),[check,setCheck]=useState(0);
 const [claude,setClaude]=useState<{status:string;available:boolean}>();
 useEffect(()=>{
  if(!connected)return;
  const controller=new AbortController();
  setClaude(undefined);
  void hostRequest('GET','/api/runners/claude/readiness',undefined,controller.signal).then(value=>{
   const response=value as {status?:unknown;execution_available?:unknown}|null;
   if(!controller.signal.aborted)setClaude({
    status:typeof response?.status==='string'&&claudeStatus.has(response.status)?response.status:'unknown',
    available:response?.execution_available===true,
   });
  }).catch(()=>{if(!controller.signal.aborted)setClaude({status:'unknown',available:false});});
  return()=>controller.abort();
 },[w.host_id,connected,check]);
 useEffect(()=>{let live=true;if(!connected)return;setLoading(true);void(async()=>{
  let failed=false;try{await request('POST','/api/runners/refresh');}catch{failed=true;}
  try{const d=await request('GET','/api/runners') as {revision:number;historical:boolean;refresh_error:string|null;observation:{ready:boolean}|null;open_code:{assignment:{runner:string}|null;ready:boolean}};
   if(!live)return;setRevision(Number.isSafeInteger(d.revision)?d.revision:undefined);const rows=new Map<string,boolean|null>([['Codex',failed||d.refresh_error?false:d.historical?null:d.observation?d.observation.ready===true:null]]);
   const runner=d.open_code?.assignment?.runner;if(runner&&runner!=='codex')rows.set(runner==='claude'?'Claude via OpenCode':runner.charAt(0).toUpperCase()+runner.slice(1),d.open_code.ready===true);setAgents(Array.from(rows,([name,ready])=>({name,ready})));
  }catch{if(live)setRevision(undefined);if(live)setAgents([{name:'Codex',ready:failed?false:null}]);}
 })().finally(()=>{if(live)setLoading(false);});return()=>{live=false;};},[w.host_id,projectId,connected,check]);
 return <><RunnerUpdates key={w.host_id+":"+projectId} connected={connected} revision={loading?undefined:revision}/><RtkSettings w={w} connected={connected} projectId={projectId}/><div className="settings-card">
  <div className="settings-runner" data-setting-id="runner-claude"><div><div className="settings-runner-heading"><h3>Claude Code</h3>
   <span className="settings-badge" role="status" data-ready={connected&&claude?.available}>{!connected?'Not checked yet':claude===undefined?'Checking…':claudeStatus.get(claude.status)}</span></div>
   {connected&&(claude?.status==='signed_out'||claude?.status==='other_provider_or_billing')&&<p>On the Deck host, run <code>claude auth login --claudeai</code>.</p>}
   {connected&&claude?.status==='unknown'&&<p>On the Deck host, run <code>claude auth status --json</code>.</p>}
   {connected&&claude?.available&&<p>Choose Claude Code as Lead when creating a session. Deck verifies subscription limits before each turn. In trusted projects with supported settings, Claude loads project instructions, can edit and create workspace files directly, and can request one-time approval for Read, Glob, and Grep.</p>}
   {connected&&claude?.status==='subscription_signed_in'&&!claude.available&&<p>Execution requires the Deck Claude Agent SDK bridge and Node.js 22 or later on the host PATH.</p>}
   <p>Quota refresh is unavailable.</p>
  </div>
   <AutoCompactToggle runner="claude" name="Claude Code" state={autoCompact} connected={connected}/>
  </div>
  <div className="settings-runner" data-setting-id="runner-agy"><h3>Antigravity</h3>
   <AutoCompactToggle runner="agy" name="Antigravity" state={autoCompact} connected={connected}/>
  </div>
  {agents.map(a=><div className="settings-runner" key={a.name} data-setting-id={a.name==='Codex'?'runner-codex':undefined}><div className="settings-runner-heading"><h3>{a.name}</h3><span role="status" className="settings-badge" data-ready={connected&&!loading&&a.ready===true}>{!connected?'Not checked yet':loading?'Checking…':a.ready===null?'Not checked yet':a.ready?'Ready':'Unavailable'}</span></div>{a.name==='Codex'&&<><CodexServerRestart connected={connected} onRestart={()=>setCheck(v=>v+1)}/><AutoCompactToggle runner="codex" name="Codex" state={autoCompact} connected={connected}/></>}</div>)}
 <div className="settings-footer"><button type="button" className="quiet" disabled={!connected||loading||claude===undefined} onClick={()=>setCheck(v=>v+1)}>Check again</button></div></div></>;
}

function notificationDelivery(status:ReturnType<typeof usePushNotifications>['delivery']){
 if(!status)return '';
 switch(status.lastOutcome){
  case 'accepted':return 'The last alert was sent to your browser.';
  case 'viewed':return 'The last alert was received in your open conversation.';
  case 'waiting-for-storage':return 'Alerts are waiting because notification storage is unavailable.';
  case 'waiting-for-view':return 'Waiting for your open conversation to receive the alert.';
  case 'stale':return 'The last alert no longer needed your attention.';
  case 'rejected':return 'The last alert couldn’t be delivered — your browser’s push service rejected it.';
  case 'transport-error':return 'The last alert couldn’t be delivered — the push service couldn’t be reached.';
  case 'expired':return 'The last alert or this browser’s authorization expired.';
  default:return status.eligible?'The last alert couldn’t be delivered.':'No alerts have been sent to this browser yet.';
 }
}
function NotificationSettings({n}:{n:ReturnType<typeof usePushNotifications>}){
 return <section className="notification-settings" aria-label="Browser notifications"><div><p>Get a private alert when the Lead is ready or work needs your attention.</p><p>Alerts use your browser’s push service, even when this tab is closed. Enabling keeps this browser authorized for Deck for up to 180 days. Commands, paths and tool input stay in Deck.</p></div>{n.hint?<p role="status" data-setting-unavailable="browser-notifications answer-approvals">{n.hint}</p>:<><div className="settings-card"><div className="settings-row" data-setting-id="browser-notifications"><div><h3>Browser notifications</h3><p role="status">{n.statusLabel}</p></div><button type="button" className={n.enabled?'':'settings-primary'} disabled={n.busy||n.loading} onClick={()=>void (n.enabled?n.disable():n.enable())}>{n.busy&&!n.testing?'Saving…':n.enabled?'Disable notifications':'Enable notifications'}</button></div><div className="settings-row" data-setting-id="answer-approvals"><div><h3>Answer approvals</h3><p>Allow once or deny normal-risk requests from supported browsers. Other approvals open Deck.</p></div><button type="button" className="quiet settings-switch" role="switch" aria-label="Answer approvals from notifications" aria-checked={n.approvalActions} disabled={n.busy||n.loading} onClick={()=>void n.changeApprovalActions(!n.approvalActions)}>{n.approvalActions?'On':'Off'}</button></div></div>{n.registered&&!n.enabled&&<button type="button" disabled={n.busy} onClick={()=>void n.disable()}>Disable notifications</button>}{n.denied&&<p>Allow notifications in this site’s browser settings, then retry.</p>}<TestNotificationControl settings={n}/></>}{n.delivery&&<p role="status">{notificationDelivery(n.delivery)}</p>}{n.message&&<p role="status">{n.message}</p>}<button type="button" className="quiet" disabled={n.busy} onClick={()=>void n.refresh()}>Refresh status</button></section>;
}

function SettingsIcon({section}:{section:SettingsSection}){return <svg className="settings-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">{section==='Application'?<><rect x="2" y="3" width="12" height="9" rx="1.5"/><path d="M6 14h4m-2-2v2"/></>:section==='Appearance'?<><circle cx="8" cy="8" r="5.5"/><path d="M8 2.5v11M8 2.5a5.5 5.5 0 0 1 0 11"/></>:section==='Chat'?<><path d="M3 3h10v8H7l-4 3z"/><path d="M5.5 6h5M5.5 8h3"/></>:section==='Agents & tools'?<><path d="M3 4h10M3 8h10M3 12h10"/><circle cx="6" cy="4" r="1" fill="var(--surface, currentColor)"/><circle cx="10" cy="8" r="1" fill="var(--surface, currentColor)"/><circle cx="6" cy="12" r="1" fill="var(--surface, currentColor)"/></>:<><path d="M4 11h8l-1-1.5V7a3 3 0 0 0-6 0v2.5zM6.5 13a1.5 1.5 0 0 0 3 0"/></>}</svg>}
function BrowserAccessSettings({targetId}:{targetId?:string}){
 const device=useBrowserDevice();
 const unavailable=(targetId==='connect-phone'||targetId==='migrate-deck-1')&&
  ((device.status&&device.status.canManageRemoteAccess!==true)||!!device.error);
 return <><BrowserDeviceSettings device={device}/>{unavailable&&<p role="status" data-setting-unavailable={targetId}>This setting is available from the Deck host.</p>}{device.status?.canManageRemoteAccess===true&&<ConnectPhoneSettings/>}<StorageSettings/>{device.status?.canManageRemoteAccess===true&&<MigrationSettings/>}</>;
}

export function Appearance({applicationOnOpen,updates,installDeck,resources,notifications,dictation,open,narrow,theme,font,chatWidth,onChatWidth,terminalPosition,onTerminalPosition,quotaRunners,onQuotaRunners,onTheme,onFont,onBack}:{applicationOnOpen:boolean;updates:React.ReactNode;installDeck:React.ComponentProps<typeof InstallSettings>['install'];resources?:React.ReactNode;notifications:ReturnType<typeof usePushNotifications>;dictation:boolean;open:boolean;narrow:boolean;theme:Theme;font:Font;chatWidth:ChatWidth;onChatWidth:(value:ChatWidth)=>void;terminalPosition:TerminalPosition;onTerminalPosition:(value:TerminalPosition)=>void;quotaRunners:readonly QuotaRunner[];onQuotaRunners:(value:readonly QuotaRunner[])=>void;onTheme:(v:Theme,bounds:DOMRect)=>void;onFont:(v:Font)=>void;onBack:()=>void}){
 const dialog=useRef<HTMLDialogElement>(null), panel=useRef<HTMLDivElement>(null), settingsNav=useRef<HTMLElement>(null),returnFocus=useRef<HTMLElement|null>(null);
 const [picker,setPicker]=useState(false),[section,setSection]=useState<SettingsSection>('Appearance'),[drilled,setDrilled]=useState(false),[query,setQuery]=useState('');
 const [targetId,setTargetId]=useState<string>();
 const searchInput=useRef<HTMLInputElement>(null);
 const heading=useRef<HTMLHeadingElement>(null);
 const searching=query.trim().length>0;
 const matches=searching?searchSettings(query):[];
 const visible=searching?settingsSections.filter(value=>matches.some(match=>match.section===value)):settingsSections;
 const active=!narrow||drilled;
 const showNavigation=!narrow||!drilled||searching;
 const showMain=!narrow||drilled&&!searching;
 useActiveIndicator(settingsNav,section,'[aria-pressed="true"]',open&&(!narrow||!drilled));
 useLayoutEffect(()=>{const node=dialog.current;if(!node)return;const media=matchMedia('(prefers-reduced-motion: reduce)');
  const finish=()=>{node.close();const target=returnFocus.current;if(target?.isConnected&&target.getClientRects().length&&!target.closest('[inert]'))target.focus({preventScroll:true});else focusSidebarOpener();};
  gsap.killTweensOf(node);
  if(open){const firstOpen=!node.open;if(firstOpen){returnFocus.current=document.activeElement instanceof HTMLElement?document.activeElement:null;node.showModal();setSection(applicationOnOpen?'Application':dictation?'Agents & tools':'Appearance');setDrilled(narrow&&(applicationOnOpen||dictation));setQuery('');setTargetId(applicationOnOpen?'deck-updates':dictation?'handy':undefined);}node.inert=false;node.removeAttribute('aria-hidden');if(!media.matches){if(firstOpen)gsap.set(node,{opacity:.7,y:8,scale:.99});gsap.to(node,{opacity:1,y:0,scale:1,duration:.2,ease:'power2.out',overwrite:true});}else gsap.set(node,{clearProps:'opacity,transform'});}
  else if(node.open){node.inert=true;node.setAttribute('aria-hidden','true');if(media.matches)finish();else gsap.to(node,{opacity:0,y:6,scale:.99,duration:.14,ease:'power2.out',overwrite:true,onComplete:finish});setPicker(false);}
  const settle=()=>{if(media.matches){gsap.killTweensOf(node);if(!open&&node.open)finish();else gsap.set(node,{clearProps:'opacity,transform'});}};media.addEventListener('change',settle);
  return()=>{media.removeEventListener('change',settle);gsap.killTweensOf(node);};
 },[open]);
 useLayoutEffect(()=>{const node=panel.current;if(!node||!open||!active)return;const media=matchMedia('(prefers-reduced-motion: reduce)');if(!media.matches)gsap.fromTo(node,{opacity:.7,x:5},{opacity:1,x:0,duration:.18,ease:'power2.out',clearProps:'opacity,transform'});return()=>{gsap.killTweensOf(node);gsap.set(node,{clearProps:'opacity,transform'});};},[open,section,active]);
 useLayoutEffect(()=>{
  const node=panel.current;
  if(open&&showMain&&searching&&node)node.scrollTop=0;
 },[open,showMain,searching,query]);
 useLayoutEffect(()=>{
  const node=panel.current;
  if(!open||!active||searching||!targetId||!node)return;
  let target:HTMLElement|null=null;
  let timer:number|undefined;
  heading.current?.focus({preventScroll:true});
  const jump=()=>{
   target=node.querySelector<HTMLElement>(`[data-setting-id="${targetId}"], [data-setting-unavailable~="${targetId}"]`);
   if(!target)return;
   observer.disconnect();
   target.classList.add('settings-search-highlight');
   target.scrollIntoView({behavior:matchMedia('(prefers-reduced-motion: reduce)').matches?'auto':'smooth',block:'center'});
   if(document.activeElement===heading.current){
    target.tabIndex=-1;
    target.focus({preventScroll:true});
   }
   const highlighted=target;
   timer=window.setTimeout(()=>highlighted.classList.remove('settings-search-highlight'),1800);
  };
  const observer=new MutationObserver(jump);
  observer.observe(node,{childList:true,subtree:true});
  jump();
  return()=>{
   observer.disconnect();
   window.clearTimeout(timer);
   target?.classList.remove('settings-search-highlight');
  };
 },[open,active,section,searching,targetId]);
 const choose=(value:SettingsSection,id?:string)=>{
  setSection(value);
  setDrilled(true);
  setQuery('');
  setTargetId(id);
 };
 const clearSearch=()=>{
  setQuery('');
  searchInput.current?.focus();
 };
 const searchResults=<section className="settings-search-results" aria-labelledby="settings-search-results-title">
  <h2 id="settings-search-results-title">Search results</h2>
  {matches.length?<><p>Results for “{query.trim()}”</p><ul>
   {matches.map(({id,section,title,description})=><li key={id}>
    <button type="button" className="settings-search-result" onClick={()=>choose(section,id)}>
     <span className="settings-search-result-heading"><strong>{title}</strong><span className="settings-search-section">{section}</span></span>
     <span className="settings-search-description">{description}</span>
    </button>
   </li>)}
  </ul></>:<><p role="status">No settings match “{query.trim()}”.</p><button type="button" onClick={clearSearch}>Clear search</button></>}
 </section>;
 return <dialog ref={dialog} className="settings-modal" aria-labelledby="settings-title" onKeyDown={e=>{if(e.key!=='Tab'||(e.target as HTMLElement).closest('dialog')!==dialog.current)return;const controls=Array.from(e.currentTarget.querySelectorAll<HTMLElement>('a[href],button:not(:disabled),input:not(:disabled),select:not(:disabled),textarea:not(:disabled),[tabindex]:not([tabindex="-1"])')).filter(el=>el.getClientRects().length>0&&!el.closest('[inert]'));if(!controls.length){e.preventDefault();return;}const first=controls[0]!,last=controls[controls.length-1]!;if(e.shiftKey&&document.activeElement===first){e.preventDefault();last.focus();}else if(!e.shiftKey&&document.activeElement===last){e.preventDefault();first.focus();}}} onCancel={e=>{e.preventDefault();onBack();}} onClick={e=>{if(e.target!==e.currentTarget)return;const b=e.currentTarget.getBoundingClientRect();if(e.clientX<b.left||e.clientX>b.right||e.clientY<b.top||e.clientY>b.bottom)onBack();}}>
  <span id="settings-title" className="sr-only">Settings</span><div className="settings-shell"><nav ref={settingsNav} className="settings-nav" aria-label="Settings sections" hidden={!showNavigation}><h1>Settings</h1><input type="search" aria-label="Search settings" placeholder="Search settings" ref={searchInput} value={query} onChange={e=>{setTargetId(undefined);setQuery(e.currentTarget.value);}}
   onKeyDown={e=>{if(e.key==='Escape'&&query&&!e.nativeEvent.isComposing){e.preventDefault();clearSearch();}}}/>{visible.map(value=><button key={value} type="button" className="quiet" aria-pressed={!searching&&active&&section===value} onClick={()=>choose(value,matches.find(match=>match.section===value)?.id)}><SettingsIcon section={value}/>{value}</button>)}{!visible.length&&<p role="status">No sections match</p>}{narrow&&searching&&searchResults}</nav>
  <div className="settings-main" hidden={!showMain}><header className="settings-modal-header">{narrow&&<button type="button" className="quiet" aria-label="Back to settings" onClick={()=>{setTargetId(undefined);setDrilled(false);}}>←</button>}<span>Settings <span aria-hidden="true">/</span> <strong>{searching?'Search':section}</strong></span><button type="button" className="quiet settings-close" aria-label="Close settings" onClick={onBack}>×</button></header>
   <div ref={panel} className="settings-panel">{searching?!narrow&&searchResults:<><h2 ref={heading} tabIndex={-1}>{section}</h2>{section==='Application'?(open&&active?<>{updates}<InstallSettings install={installDeck}/><BrowserAccessSettings targetId={targetId}/><ApplicationSettings/></>:null):section==='Chat'?<div className="settings-card"><div className="settings-row" data-setting-id="conversation-width"><div><h3 id="chat-width-label">Conversation width</h3><p>Choose the width of the chat and message box in this session.</p></div><fieldset className="settings-fonts" aria-labelledby="chat-width-label"><label><input type="radio" name="chat-width" checked={chatWidth==='full'} onChange={()=>onChatWidth('full')}/>Full width</label><label><input type="radio" name="chat-width" checked={chatWidth==='compact'} onChange={()=>onChatWidth('compact')}/>Compact</label></fieldset></div><div className="settings-row" data-setting-id="terminal-position"><div><h3 id="terminal-position-label">Terminal position</h3><p>Choose where project terminals open in this session.</p></div><fieldset className="settings-fonts" aria-labelledby="terminal-position-label">{TERMINAL_POSITIONS.map(position=><label key={position.id}><input type="radio" name="terminal-position" value={position.id} checked={terminalPosition===position.id} onChange={()=>onTerminalPosition(position.id)}/>{position.label}</label>)}</fieldset></div><div className="settings-row" data-setting-id="subscription-usage"><div><h3 id="subscription-usage-label">Subscription usage</h3><p>Choose which subscription usage quotas to display.</p></div><fieldset className="settings-fonts" aria-labelledby="subscription-usage-label">{QUOTA_RUNNERS.map(runner=><label key={runner.id}><input type="checkbox" name="quota-runners" value={runner.id} checked={quotaRunners.includes(runner.id)} onChange={event=>{const checked=event.currentTarget.checked;onQuotaRunners(QUOTA_RUNNERS.filter(item=>item.id===runner.id?checked:quotaRunners.includes(item.id)).map(item=>item.id));}}/>{runner.label}</label>)}</fieldset></div></div>:section==='Notifications'?(open&&active?<NotificationSettings n={notifications}/>:null):section==='Agents & tools'?(open&&active?<><LeadPersonality/><MainSessionLimit/><DictationSettings/>{resources}</>:null):<div className="settings-card"><div className="settings-row" data-setting-id="theme"><div><h3>Theme</h3><p>Colors for this browser.</p></div><button type="button" className="quiet" onClick={()=>setPicker(true)}>Choose theme</button></div><div className="settings-row" data-setting-id="interface-font"><div><h3 id="interface-font-label">Interface font</h3><p>Choose the typeface for the interface.</p></div><fieldset className="settings-fonts" aria-labelledby="interface-font-label">{FONTS.map(f=><label key={f.id}><input type="radio" name="interface-font" checked={font===f.id} onChange={()=>onFont(f.id)}/>{f.label}</label>)}</fieldset></div></div>}</>}</div>
  </div>{narrow&&showNavigation&&<button type="button" className="quiet settings-mobile-close" aria-label="Close settings" onClick={onBack}>×</button>}</div>{picker&&<ThemePicker value={theme} onChange={onTheme} onClose={()=>setPicker(false)}/>}
 </dialog>;
}
