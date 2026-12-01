import {useCallback, useEffect, useId, useRef, useState} from 'react';
import {hostRequest, HttpError} from './api';

const endpoint = '/api/storage';
const categoryLabels = {
 chats: 'Chats & sessions',
 attachments: 'Attachments & images',
 tools: 'Dictation & managed tools',
 logs: 'Logs & notifications',
 databaseOverhead: 'Database overhead / WAL',
 other: 'Other host data',
} as const;

type Category = {
 id: keyof typeof categoryLabels | 'stateDatabase' | 'importedHistory';
 allocatedBytes: number | null;
 storedContentBytes: number | null;
 reusableBytes: number | null;
};
type Summary = {
 generation: string | null;
 measuredAt: number | null;
 status: 'measuring' | 'indexing' | 'partial' | 'ready';
 refreshing: boolean;
 stale: boolean;
 complete: boolean;
 remainingTables: number | null;
 skippedLocations: number | null;
 totalAllocatedBytes: number | null;
 categories: Category[];
 importedHistory: {
  allocatedBytes: number;
  storedContentBytes: number | null;
  stateStoredContentBytes: number | null;
 } | null;
 legacyDeck1: {allocatedBytes: number} | null;
 canViewDetails: boolean;
};
type Rank = {id: string; name: string | null; projectId: string | null; storedContentBytes: number};
type DatabaseFiles = {
 path: string;
 allocatedBytes: number;
 walAllocatedBytes: number;
 shmAllocatedBytes: number;
 journalAllocatedBytes: number;
 pageSize: number | null;
 pageCount: number | null;
 reusableBytes: number | null;
 storedContentBytes: number | null;
};
type Details = {
 generation: string;
 paths: {state: string | null; managed: string | null; legacyDeck1: string[]; skipped: string[]};
 databaseComponents: Record<string, DatabaseFiles>;
 unassignedStoredContentBytes: number | null;
 topProjects: Rank[];
 topSessions: Rank[];
 eligibleLogArchives: {path: string; allocatedBytes: number}[];
};
type Refresh = {jobId: string | null; status: 'clearing' | 'refreshing' | 'finished'; generation: string | null};
type Cleared = {releasedBytes: number; deletedCount: number; skippedCount: number};

function formatBytes(bytes: number) {
 const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB', 'PiB', 'EiB'];
 let unit = 0;
 while (bytes >= 1024 && unit < units.length - 1) {
  bytes /= 1024;
  unit++;
 }
 return `${bytes.toLocaleString(undefined, {maximumFractionDigits: 2})} ${units[unit]}`;
}

function measurementStatus(summary: Summary | null) {
 if (!summary || summary.status === 'measuring') return 'Measuring';
 if (summary.status === 'indexing') return 'Indexing';
 if (summary.refreshing) return 'Refreshing';
 if (summary.status === 'partial') return 'Partial measurement';
 return null;
}

function Breakdown({categories}: {categories: Category[]}) {
 return <dl className="storage-values">
  {Object.entries(categoryLabels).map(([id, label]) => {
   const category = categories.find(entry => entry.id === id);
   const disk = category?.allocatedBytes ?? null;
   const content = category?.storedContentBytes ?? null;
   if (id === 'other' && !disk && !content) return null;
   return <div key={id}>
    <dt>{label}</dt>
    <dd>
     {disk !== null && <span className="storage-allocated">{formatBytes(disk)} allocated</span>}
     {content !== null && <span className="storage-badge">{formatBytes(content)} SQLite content</span>}
     {disk === null && content === null && 'Unavailable'}
    </dd>
   </div>;
  })}
 </dl>;
}

function Ranking({title, items}: {title: string; items: Rank[]}) {
 return <section className="storage-detail-group">
  <h4>{title}</h4>
  {items.length === 0 ? <p>No SQLite content measured.</p> : <dl className="storage-values">
   {items.slice(0, 10).map(item => <div key={item.id}>
    <dt>{item.name || item.id}</dt>
    <dd>{formatBytes(item.storedContentBytes)} SQLite content</dd>
   </div>)}
  </dl>}
 </section>;
}

const databaseLabels: Record<string, string> = {state: 'State database', originalHistory: 'Imported history database'};

function DiskDetails({details}: {details: Details}) {
 const {paths} = details;
 return <section className="storage-detail-group">
  <h4>Database components &amp; disk paths</h4>
  <dl className="storage-values storage-paths">
   {paths.state && <div><dt>State</dt><dd><code>{paths.state}</code></dd></div>}
   {paths.managed && <div><dt>Managed tools</dt><dd><code>{paths.managed}</code></dd></div>}
   {paths.legacyDeck1.map(path => <div key={path}><dt>Legacy Deck 1</dt><dd><code>{path}</code></dd></div>)}
   {paths.skipped.map(path => <div key={path}><dt>Skipped</dt><dd><code>{path}</code></dd></div>)}
  </dl>
  {Object.entries(details.databaseComponents).map(([id, db]) => <div key={id} className="storage-database">
   <strong>{databaseLabels[id] ?? id}</strong>
   <code>{db.path}</code>
   <dl className="storage-values">
    <div><dt>Main file</dt><dd>{formatBytes(db.allocatedBytes)} allocated</dd></div>
    <div><dt>WAL</dt><dd>{formatBytes(db.walAllocatedBytes)} allocated</dd></div>
    <div><dt>Shared memory</dt><dd>{formatBytes(db.shmAllocatedBytes)} allocated</dd></div>
    <div><dt>Rollback journal</dt><dd>{formatBytes(db.journalAllocatedBytes)} allocated</dd></div>
    {db.reusableBytes !== null && <div><dt>Reusable SQLite space</dt><dd>{formatBytes(db.reusableBytes)}</dd></div>}
    {db.storedContentBytes !== null && <div><dt>SQLite content</dt><dd>{formatBytes(db.storedContentBytes)}</dd></div>}
   </dl>
  </div>)}
 </section>;
}

function StorageDetails({generation, busy, onRejected, onClear}: {
 generation: string;
 busy: boolean;
 onRejected: (error: unknown, detailGeneration?: string) => void;
 onClear: (generation: string) => void;
}) {
 const [details, setDetails] = useState<Details | null>(null);
 const [failed, setFailed] = useState(false);
 useEffect(() => {
  const controller = new AbortController();
  void (async () => {
   try {
    const result = await hostRequest('GET', `${endpoint}/details?generation=${encodeURIComponent(generation)}`,
     undefined, controller.signal) as Details;
    if (!controller.signal.aborted) setDetails(result);
   } catch (error) {
    if (controller.signal.aborted) return;
    setFailed(true);
    onRejected(error, generation);
   }
  })();
  return () => controller.abort();
 }, [generation, onRejected]);

 if (!details) return failed ? null : <p>Loading storage details…</p>;
 const archives = details.eligibleLogArchives;
 const archiveBytes = archives.reduce((sum, archive) => sum + archive.allocatedBytes, 0);
 return <div className="storage-details">
  <Ranking title="Top projects" items={details.topProjects}/>
  <Ranking title="Top sessions" items={details.topSessions}/>
  <DiskDetails details={details}/>
  {archives.length > 0 && <section className="storage-toolbar storage-detail-group">
   <div>
    <h4>Old log archives</h4>
    <p>{archives.length} rotated {archives.length === 1 ? 'archive' : 'archives'} · {formatBytes(archiveBytes)} allocated</p>
   </div>
   <button type="button" className="quiet" disabled={busy}
    onClick={() => onClear(details.generation)}>Clear old logs</button>
  </section>}
 </div>;
}

export function StorageSettings() {
 const [summary, setSummary] = useState<Summary | null>(null);
 const [expanded, setExpanded] = useState(false);
 const [revision, setRevision] = useState(0);
 const [measuredRevision, setMeasuredRevision] = useState(0);
 const [rejectedGeneration, setRejectedGeneration] = useState<string | null>(null);
 const [notice, setNotice] = useState('');
 const [loadError, setLoadError] = useState(false);
 const [localDenied, setLocalDenied] = useState(false);
 const [action, setAction] = useState<'refresh' | 'clear-old-logs' | null>(null);
 const actionController = useRef<AbortController | null>(null);
 const heading = useId();

 useEffect(() => () => actionController.current?.abort(), []);

 useEffect(() => {
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout>;
  let polling = false;
  async function measure() {
   try {
    const result = await hostRequest('GET', endpoint, undefined, controller.signal) as Summary;
    if (controller.signal.aborted) return;
    setSummary(result);
    setMeasuredRevision(revision);
    setLoadError(false);
    if (!result.canViewDetails) setExpanded(false);
    polling = result.refreshing || result.status === 'measuring' || result.status === 'indexing';
   } catch {
    if (!controller.signal.aborted) setLoadError(true);
   }
   if (polling && !controller.signal.aborted) timer = setTimeout(() => void measure(), 1000);
  }
  void measure();
  return () => {
   controller.abort();
   clearTimeout(timer);
  };
 }, [revision]);

 const onRejected = useCallback((error: unknown, detailGeneration?: string) => {
  if (error instanceof HttpError && error.status === 409) {
   if (detailGeneration) setRejectedGeneration(detailGeneration);
   setNotice('Storage measurements changed. Review the latest measurement before clearing logs.');
   setRevision(value => value + 1);
  } else if (error instanceof HttpError && error.status === 403) {
   setExpanded(false);
   setLocalDenied(true);
   setNotice('Open Deck on this computer to manage storage.');
  } else {
   setNotice(error instanceof Error ? error.message : 'Unable to load storage details.');
  }
 }, []);

 async function manage(operation: 'refresh' | 'clear-old-logs', generation?: string) {
  if (actionController.current || !summary?.canViewDetails || localDenied) return;
  const controller = new AbortController();
  actionController.current = controller;
  setAction(operation);
  setNotice('');
  try {
   if (operation === 'refresh') {
    const result = await hostRequest('POST', `${endpoint}/refresh`, undefined, controller.signal) as Refresh;
    if (controller.signal.aborted) return;
    setRejectedGeneration(null);
    if (result.status !== 'finished') {
     setSummary(previous => previous && {...previous, refreshing: true});
    }
   } else {
    const result = await hostRequest('POST', `${endpoint}/clear-old-logs`, {generation}, controller.signal) as Cleared;
    if (controller.signal.aborted) return;
    setNotice(`${formatBytes(result.releasedBytes)} released · ${result.deletedCount} removed${result.skippedCount ? ` · ${result.skippedCount} skipped` : ''}.`);
   }
   if (!controller.signal.aborted) setRevision(value => value + 1);
  } catch (error) {
   if (!controller.signal.aborted) onRejected(error);
  } finally {
   if (!controller.signal.aborted) {
    actionController.current = null;
    setAction(null);
   }
  }
 }

 const local = summary?.canViewDetails && !localDenied;
 const busy = Boolean(action || summary?.refreshing || summary?.status === 'measuring' || summary?.status === 'indexing');
 const status = action === 'refresh' ? 'Refreshing' : action === 'clear-old-logs' ? 'Clearing old logs' :
  loadError ? null : measurementStatus(summary);
 const measuredAt = summary?.measuredAt == null ? null : new Date(summary.measuredAt);
 const legacyBytes = summary?.legacyDeck1?.allocatedBytes ?? 0;
 return <section className="settings-card storage-card" data-setting-id="storage" aria-labelledby={heading}>
  <div className="storage-toolbar">
   <div className="storage-heading">
    <h3 id={heading}>Storage</h3>
    {status && <span className="storage-badge" role="status">{status}</span>}
   </div>
   {local && <button className="quiet" type="button" disabled={Boolean(action || summary.refreshing)}
    onClick={() => void manage('refresh')}>Refresh</button>}
  </div>
  {loadError && <p role="status">Unable to load storage usage.</p>}
  {summary?.totalAllocatedBytes != null && <>
   <div className="storage-total">
    <div><strong>{formatBytes(summary.totalAllocatedBytes)}</strong> Deck 2 allocated on disk</div>
    {measuredAt && <p>Measured <time dateTime={measuredAt.toISOString()}>{measuredAt.toLocaleString()}</time></p>}
   </div>
   <Breakdown categories={summary.categories}/>
  </>}
  {legacyBytes > 0 && <div className="storage-legacy">
   <div className="storage-toolbar"><strong>Legacy Deck 1</strong><span className="storage-badge">{formatBytes(legacyBytes)}</span></div>
   <p>Separate disk allocation. {local && 'See “Migrate from Deck 1” below.'}</p>
  </div>}
  {local && <div className="storage-controls">
   <button className="quiet" type="button" aria-expanded={expanded} onClick={() => setExpanded(value => !value)}>
    {expanded ? 'Hide details' : 'Show details'}
   </button>
   {expanded && (summary.generation && !summary.stale && action !== 'clear-old-logs' &&
    summary.generation !== rejectedGeneration && measuredRevision === revision
    ? <StorageDetails key={summary.generation} generation={summary.generation} busy={busy} onRejected={onRejected}
      onClear={generation => void manage('clear-old-logs', generation)}/>
    : <p>{!busy && measuredRevision === revision && summary.generation === rejectedGeneration
      ? 'Refresh to get current storage details.' : 'Waiting for a current storage measurement.'}</p>)}
  </div>}
  {notice && <p role="status">{notice}</p>}
 </section>;
}
