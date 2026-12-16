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
 target: string;
 connected: boolean;
 revision: number;
 prepare: () => void;
 inspect: () => void;
}) {
 const [rows, setRows] = useState<Installation[]>([]);
 const [error, setError] = useState('');
 const [pending, setPending] = useState(false);
 const [intent, setIntent] = useState<{id: string; identity: string; revision: number; key: string}>();
 useEffect(() => {
  if (!connected) return;
  let live = true;
  let timer: ReturnType<typeof setTimeout>;
  async function poll(first: boolean) {
   try {
    const result = first
     ? await request('POST', root + '/check', {force: false})
     : await request('GET', root + '/updates');
    if (live) {
     const rows = decode(result);
     if (rows.some(row => row.stale)) {
      const refreshed = decode(await request('POST', root + '/check', {force: false}));
      if (live) setRows(refreshed);
     } else setRows(rows);
    }
   } catch (e) {
    if (live && first) setError(String(e));
   } finally {
    if (live) timer = setTimeout(() => void poll(false), 1000);
   }
  }
  void poll(true);
  return () => { live = false; clearTimeout(timer); };
 }, [connected]);
 const row = rows.find(row => row.target === target);
 const presentation = row && updatePresentation(row);
 async function perform(action: () => Promise<void>) {
  setPending(true);
  setError('');
  try { await action(); } catch (e) { setError(String(e)); } finally { setPending(false); }
 }
 async function update() {
  if (!row?.id || !row.revision) return;
  const saved = intent?.id === row.id && intent.identity === row.revision && intent.revision === revision
   ? intent : {id: row.id, identity: row.revision, revision, key: crypto.randomUUID()};
  setIntent(saved);
  await request('POST', root + '/updates', {
   api: API, installation_id: saved.id, identity: saved.identity, expected_revision: saved.revision, idempotency_key: saved.key,
  });
  setRows(decode(await request('GET', root + '/updates')));
  setIntent(undefined);
 }
 const status = presentation?.status ?? 'unknown';
 const installed = row?.installed ?? (row?.blocked ? row.operation?.installed : undefined);
 return <>
  <p role="status">
   <strong>{installed || 'Installed version unavailable'}</strong>
   {' · '}{labels[status]}{status === 'available' && ` ${row?.installed} → ${row?.available}`}
   {row?.offline && ' · Check unavailable'}
   {row?.checked_ms != null && ` · Last checked ${new Date(row.checked_ms).toLocaleString()}`}
   {presentation?.action && <>{' '}<button className="quiet" disabled={!connected || pending} onClick={() => void perform(update)}>Update</button></>}
  </p>
  {row?.method === 'native' && status === 'unknown' && <p className="activity-meta">Version comparison unavailable for this installation.</p>}
  {status === 'qualification' && <p className="activity-meta">Deck requires OpenCode 1.19.1.</p>}
  {row?.operation?.detail && <p className="activity-meta">{row.operation.detail}</p>}
  {row?.operation?.output && <pre aria-label="Updater output" tabIndex={0}>{row.operation.output}</pre>}
  <button className="quiet" disabled={!connected || pending || status === 'checking'} onClick={() => void perform(async () => {
   setRows(decode(await request('POST', root + '/check', {force: true})));
  })}>Check now</button>
  {row?.method === 'terminal' && <>
   <button className="quiet" disabled={!connected || pending} onClick={prepare}>Prepare native update</button>
   <button className="quiet" disabled={!connected || pending} onClick={inspect}>Inspect installed version</button>
  </>}
  {error && <p role="alert" className="error">{error}</p>}
 </>;
}
