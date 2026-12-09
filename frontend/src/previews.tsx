import {useEffect, useId, useRef, useState, type FormEvent} from 'react';
import {hostRequest} from './api';
import {copyText} from './clipboard';
import {useDismissLayer} from './dismiss-layer';
import './previews.css';

type PreviewStatus = 'ready' | 'stopping' | 'error';
type Preview = {
 id: string;
 projectId: string | null;
 url: string;
 label: string;
 targetPort: number;
 status: PreviewStatus;
 qrSvgDataUrl: string;
};
type Inventory = {previews: Preview[]; transportReady: boolean};

export function previewDraft(form: FormData, projectId: string) {
 const port = String(form.get('port') ?? '').trim();
 const targetPort = Number(port);
 if (!/^\d+$/.test(port) || targetPort < 1024 || targetPort > 65535) {
  throw Error('Enter a port from 1024 to 65535.');
 }
 const label = String(form.get('label') ?? '').trim();
 const path = String(form.get('path') ?? '').trim();
 if (path && (!path.startsWith('/') || path.startsWith('//') || /[\\#\s]/.test(path))) {
  throw Error('Enter a path starting with /, such as /docs.');
 }
 return {projectId, targetPort, label: label || undefined, path: path || undefined, rewriteHost: form.has('rewriteHost')};
}

const statusLabels: Record<PreviewStatus, string> = {
 ready: 'Ready',
 stopping: 'Stopping',
 error: 'Cleanup pending',
};

export function PreviewControl({projectId, connected, previewRevision, onOpenSettings, embedded, onCount}: {
 projectId: string;
 connected: boolean;
 previewRevision?: number;
 onOpenSettings: () => void;
 embedded?: { active: boolean };
 onCount?: (value: { projectId: string; count: number }) => void;
}) {
 const [open, setOpen] = useState(false);
 const [all, setAll] = useState(false);
 const [inventory, setInventory] = useState<{scope: string; data: Inventory}>();
 const [error, setError] = useState('');
 const [loadError, setLoadError] = useState('');
 const [notice, setNotice] = useState('');
 const [pending, setPending] = useState('');
 const [refresh, setRefresh] = useState(0);
 const [qr, setQr] = useState<string>();
 const root = useRef<HTMLDivElement>(null);
 const trigger = useRef<HTMLButtonElement>(null);
 const heading = useRef<HTMLHeadingElement>(null);
 const operation = useRef(false);
 const dialogId = useId();
 const visible = embedded ? embedded.active : open;
 const scope = all ? '' : projectId;
 const data = inventory?.scope === scope ? inventory.data : undefined;
 const count = inventory?.data.previews.filter(item => item.projectId === projectId && item.status === 'ready').length ?? 0;

 function close(restore: boolean) {
  setOpen(false);
  setQr(undefined);
  if (restore) trigger.current?.focus({preventScroll: true});
 }

 useEffect(() => { onCount?.({projectId, count}); }, [onCount, projectId, count]);
 useDismissLayer({open: !embedded && open, roots: [root], onDismiss: reason => close(reason === 'escape')});
 useEffect(() => {
  if (open) heading.current?.focus({preventScroll: true});
 }, [open]);

 useEffect(() => {
  if (!connected || pending) return;
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout> | undefined;
  setLoadError('');
  async function load() {
   try {
    const query = scope ? '?projectId=' + encodeURIComponent(scope) : '';
    const data = await hostRequest('GET', '/api/previews' + query, undefined, controller.signal) as Inventory;
    if (!controller.signal.aborted) {
     setInventory({scope, data});
     setLoadError('');
    }
   } catch (err) {
    if (!controller.signal.aborted) setLoadError(err instanceof Error ? err.message : String(err));
   } finally {
    if (visible && previewRevision === undefined && !controller.signal.aborted) timer = setTimeout(load, 3000);
   }
  }
  void load();
  return () => {
   controller.abort();
   clearTimeout(timer);
  };
 }, [connected, scope, visible, pending, refresh, previewRevision]);

 async function perform(action: string, work: () => Promise<unknown>, success?: string) {
  if (!connected || operation.current) return;
  operation.current = true;
  setPending(action);
  setError('');
  setNotice('');
  try {
   await work();
   if (success) setNotice(success);
  } catch (err) {
   setError(err instanceof Error ? err.message : String(err));
  } finally {
   operation.current = false;
   setPending('');
  }
 }

 function expose(event: FormEvent<HTMLFormElement>) {
  event.preventDefault();
  const form = event.currentTarget;
  void perform('create', async () => {
   await hostRequest('POST', '/api/previews', previewDraft(new FormData(form), projectId));
   form.reset();
  }, 'Preview ready.');
 }

 return <div className={embedded ? "preview-control mobile-previews" : "preview-control"} hidden={!!embedded && !visible} ref={root}>
  {!embedded && <button
   className="quiet session-terminal-toggle preview-trigger" type="button" ref={trigger}
   aria-label={`Previews · ${count} active`} title="Previews"
   aria-haspopup="dialog" aria-expanded={open} aria-controls={open ? dialogId : undefined}
   onClick={() => open ? close(false) : setOpen(true)}
  >
   <svg aria-hidden="true" width="18" height="18" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.25">
    <circle cx="8" cy="8" r="6.2"/>
    <ellipse cx="8" cy="8" rx="2.8" ry="6.2"/>
    <path d="M2 8h12"/>
   </svg>
   <small aria-hidden="true">{count}</small>
  </button>}
  {(embedded || open) && <section className="preview-panel" id={dialogId} role={embedded ? 'region' : 'dialog'} aria-labelledby={dialogId + '-title'}>
   <header className="preview-panel-header">
    <h2 id={dialogId + '-title'} ref={heading} tabIndex={-1}>Previews</h2>
    {!embedded && <button type="button" className="quiet" onClick={() => close(true)}>Close</button>}
   </header>

   {!connected ? <p role="status">Reconnect to Deck to manage previews.</p>
    : data?.transportReady === false ? <p role="status">Remote Access must be ready.{' '}
     <button type="button" className="quiet" onClick={() => { close(false); onOpenSettings(); }}>Open Settings</button>
    </p> : null}
   {loadError && <p className="error" role="alert">{loadError}{' '}
    <button type="button" className="quiet" onClick={() => setRefresh(value => value + 1)}>Retry</button>
   </p>}

   <form className="preview-form" onSubmit={expose}>
    <fieldset disabled={!connected || !data?.transportReady || !!pending}>
     <label>Local port<input name="port" inputMode="numeric" type="number" required min={1024} max={65535} placeholder="5173"/></label>
     <label>Label <small>optional</small><input name="label" maxLength={64} placeholder="Web app"/></label>
     <label>Path <small>optional</small><input name="path" maxLength={512} placeholder="/"/></label>
     <label className="preview-rewrite"><input name="rewriteHost" type="checkbox" defaultChecked/> Use localhost as Host</label>
     <button type="submit">{pending === 'create' ? 'Exposing…' : 'Expose port'}</button>
    </fieldset>
   </form>

   <label className="preview-scope"><input type="checkbox" checked={all} onChange={event => {
    setAll(event.currentTarget.checked);
    setQr(undefined);
   }}/> All projects</label>
   {error && <p className="error" role="alert">{error}</p>}
   {notice && <p role="status">{notice}</p>}
   {connected && !data && !loadError && <p role="status">Loading previews…</p>}
   {data && (data.previews.length ? <ul className="preview-list">
    {data.previews.map(item => <li key={item.id}>
     <div className="preview-entry-heading">
      <strong>{item.label}</strong>
      <small>{statusLabels[item.status]} · 127.0.0.1:{item.targetPort}</small>
     </div>
     <code>{item.url}</code>
     <div className="preview-entry-actions">
      {item.status === 'ready' && connected && data.transportReady && <>
       <a href={item.url} target="_blank" rel="noopener noreferrer">Open</a>
       <button type="button" className="quiet" disabled={!!pending} onClick={() => void perform('copy', () => copyText(item.url), 'URL copied.')}>Copy URL</button>
       <button type="button" className="quiet" aria-expanded={qr === item.id} onClick={() => setQr(qr === item.id ? undefined : item.id)}>QR</button>
      </>}
      <button type="button" className="quiet" disabled={!connected || !!pending || item.status === 'stopping'} onClick={() => {
       void perform(item.id, () => hostRequest('DELETE', '/api/previews/' + encodeURIComponent(item.id)), 'Preview stopped.');
      }}>{pending === item.id ? 'Stopping…' : 'Stop'}</button>
     </div>
     {qr === item.id && item.status === 'ready' && <img src={item.qrSvgDataUrl} alt={`QR code for ${item.label}`} width={144} height={144}/>}
    </li>)}
   </ul> : <p>No active previews.</p>)}
  </section>}
 </div>;
}
