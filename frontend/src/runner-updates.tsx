import React, {useEffect, useState} from 'react';
import {API, request} from './api';

const methods = ['npm', 'native', 'chatgpt', 'qualification', 'catalog', 'terminal', 'unknown'] as const;
const states = ['checking', 'available', 'current', 'unknown', 'waiting', 'updating', 'failed'] as const;
type Method = typeof methods[number];
type State = typeof states[number];
type Operation = {id: string; detail: string; output: string; installed: string | null};
type Installation = {
 target: string;
 method: Method;
 state: State;
 id?: string;
 revision?: string | null;
 installed?: string | null;
 available?: string | null;
 checked_ms?: number | null;
 offline?: boolean;
 operation?: Operation | null;
 blocked?: boolean;
 stale?: boolean;
 has_update?: boolean;
};

const root = '/api/runners/maintenance';
const object = (value: unknown): value is Record<string, unknown> =>
 typeof value === 'object' && value !== null && !Array.isArray(value);
const optionalText = (value: unknown) => value == null || typeof value === 'string';
function decode(rows: unknown): Installation[] {
 if (!Array.isArray(rows) || !rows.every(row =>
  object(row) && typeof row.target === 'string' && methods.includes(row.method as Method)
  && states.includes(row.state as State) && ['id', 'revision', 'installed', 'available'].every(key => optionalText(row[key]))
  && (row.checked_ms == null || Number.isSafeInteger(row.checked_ms))
  && ['blocked', 'stale', 'has_update'].every(key => row[key] === undefined || typeof row[key] === 'boolean')
  && (row.offline === undefined || typeof row.offline === 'boolean')
  && (row.operation == null || object(row.operation)
   && ['id', 'detail', 'output'].every(key => typeof (row.operation as Record<string, unknown>)[key] === 'string')
   && optionalText(row.operation.installed)))) {
  throw Error('Invalid runner maintenance response');
 }
 return rows;
}

export function updatePresentation(row: Pick<Installation, 'method' | 'state' | 'blocked' | 'has_update'>) {
 const status = row.method === 'chatgpt' || row.method === 'qualification' || row.method === 'catalog'
  ? row.method : row.state;
 const action = row.method === 'native' || row.method === 'npm' && (row.state === 'available' || row.state === 'failed' && row.has_update === true);
 return {status, action: action && !row.blocked && row.state !== 'checking' && row.state !== 'updating' && row.state !== 'waiting'};
}

const labels: Record<ReturnType<typeof updatePresentation>['status'], string> = {
 available: 'Update available',
 current: 'Up to date',
 checking: 'Checking',
 waiting: 'Waiting for active turn',
 updating: 'Updating',
 failed: 'Failed',
 unknown: 'Unknown',
 chatgpt: 'Update in ChatGPT',
 qualification: 'Requires Deck qualification',
 catalog: 'Managed by Deck',
};

export function RunnerUpdates({target, connected, revision, prepare, inspect}: {
 target?: string;
 connected: boolean;
 revision?: number;
 prepare?: () => void;
 inspect?: () => void;
}) {
 const [manual,setManual]=useState<{target:string;revision:number;text:string}>();
 const [rows, setRows] = useState<Installation[]>([]);
 const [error, setError] = useState('');
 const [pollError, setPollError] = useState('');
 const busy = rows.some(row => row.stale || ['checking','waiting','updating'].includes(row.state));
 const [pending, setPending] = useState(false);
 const [intent, setIntent] = useState<{id: string; identity: string; revision: number; key: string}>();
 useEffect(() => {
  if (!connected) return;
  let live = true;
  void request('POST', root + '/check', {force: false}).then(response => {
   if (live) { setRows(decode(response)); setPollError(''); }
  }).catch(e => { if (live) setPollError(String(e)); });
  return () => { live = false; };
 }, [connected]);
 useEffect(() => {
  if (!connected || pending) return;
  let live = true;
  let timer: ReturnType<typeof setTimeout>;
  async function poll() {
   try {
    let next = decode(await request('GET', root + '/updates'));
    if (live && next.some(row => row.stale)) {
     next = decode(await request('POST', root + '/check', {force: false}));
    }
    if (live) { setRows(next); setPollError(''); }
   } catch (e) {
    if (live) setPollError(String(e));
   } finally {
    if (live) schedule();
   }
  }
  function schedule() { timer = setTimeout(() => void poll(), busy ? 1000 : 15000); }
  schedule();
  return () => { live = false; clearTimeout(timer); };
 }, [connected, pending, busy]);
 async function perform(action: () => Promise<void>) {
  setPending(true);
  setError('');
  try { await action(); setPollError(''); } catch (e) { setError(String(e)); } finally { setPending(false); }
 }
 async function update(row: Installation) {
  if (!row.id || !row.revision || revision===undefined) return;
  const saved = intent?.id === row.id && intent.identity === row.revision && intent.revision === revision
   ? intent : {id: row.id, identity: row.revision, revision, key: crypto.randomUUID()};
  setIntent(saved);
  await request('POST', root + '/updates', {
   api: API, installation_id: saved.id, identity: saved.identity, expected_revision: saved.revision, idempotency_key: saved.key,
  });
  setRows(decode(await request('GET', root + '/updates')));
  setIntent(undefined);
 }
 async function handoff(name:string, observe:boolean) {
  if(revision===undefined)return;
  setManual(undefined);
  const result=await request('POST',root+(observe?'/inspect':''),{api:API,target:name,expected_revision:revision});
  if(!object(result)||typeof result.executable!=='string'||result.revision!==revision
     ||(result.target!==name&&!(name==='codex'&&!observe&&result.target===undefined)))throw Error('Invalid runner maintenance response');
  if(observe && typeof result.version==='string' && typeof result.state==='string'){
   setManual({target:name,revision,text:[result.executable,result.version,result.state].join(' · ')});
  } else if(!observe && result.api===API && result.updated===false && result.phase==='terminal_handoff'
     && typeof result.command==='string' && typeof result.detail==='string'){
   setManual({target:name,revision,text:result.command+' — '+result.detail});
  } else throw Error('Invalid runner maintenance response');
 }
 const names:Record<string,string>={codex:'Codex',claude:'Claude Code',agy:'Antigravity',pi:'Pi',opencode:'OpenCode'};
 const disabled=!connected||pending;
 const check=<button type="button" className="quiet" disabled={disabled||rows.some(r=>r.state==='checking')} onClick={()=>void perform(async()=>{
  setManual(undefined);
  setRows(decode(await request('POST',root+'/check',{force:true})));
 })}>Check now</button>;
 const items=(target?[target]:Object.keys(names)).map(id=>{
  const row=rows.find(item=>item.target===id);
  const presentation=row && updatePresentation(row);
  const status=presentation?.status??'unknown';
  const installed=row?.installed??(row?.blocked?row.operation?.installed:undefined);
  const label=names[id]??id;
  const terminal=row?.id && !row.stale && !row.blocked && row.state!=='checking' && (row.method==='terminal'||(id==='codex'&&row.method==='unknown'&&row.id));
  return <div className="settings-row settings-tool-row" key={id}><div>
   {!target&&<h4>{label}</h4>}
   <p role="status">{!connected?'Waiting for connection':!row?'Checking…':<>
    {installed&&<strong>{installed} · </strong>}{labels[status]}{status==='available'&&' · '+row.available}
    {row.offline&&' · Check unavailable'}
    {row.checked_ms!=null&&' · Last checked '+new Date(row.checked_ms).toLocaleString()}
   </>}</p>
   {row&&(!row.id||row.method==='unknown')&&status==='unknown'&&!row.blocked&&<p>{row.id?'Use the installer that manages this copy.':'No installation detected.'}</p>}
   {status==='qualification'&&<p>Deck requires OpenCode 2.x. If you use 1.x, upgrade with your installer or run <code>opencode upgrade</code>. Verify with <code>opencode --version</code>, then refresh readiness in Deck.</p>}
   {row?.operation?.detail&&<p>{row.operation.detail}</p>}
   {row?.operation?.output&&<pre aria-label="Updater output" tabIndex={0}>{row.operation.output}</pre>}
   {manual?.target===id&&manual.revision===revision&&<p className="settings-path" role="status">{manual.text}</p>}
  </div><div className="settings-row-actions">
   {row&&!row.stale&&presentation?.action&&<button type="button" aria-label={target?undefined:'Update '+label} className="quiet settings-primary"
    disabled={disabled||!!pollError||revision===undefined||!row.id||!row.revision} onClick={()=>void perform(()=>update(row))}>Update</button>}
   {terminal&&<>
    <button type="button" className="quiet" disabled={disabled||!!pollError||revision===undefined} onClick={prepare??(()=>void perform(()=>handoff(id,false)))}>Prepare native update</button>
    <button type="button" className="quiet" disabled={disabled||!!pollError||revision===undefined} onClick={inspect??(()=>void perform(()=>handoff(id,true)))}>Inspect installed version</button>
   </>}
  </div></div>;
 });
 return <section className={target?undefined:'settings-card'} data-setting-id={target?undefined:'runner-updates'}>
  <div className="settings-row">{!target&&<h3>Runner updates</h3>}{check}</div>
  {(error||pollError)&&<p role="alert" className="error">{error||pollError}</p>}
  {connected&&revision===undefined&&<p>Waiting for the runner configuration. Refresh readiness if this persists.</p>}
  {items}
 </section>;
}
