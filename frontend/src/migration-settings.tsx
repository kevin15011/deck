import {useCallback, useEffect, useId, useRef, useState} from 'react';
import {hostRequest, HttpError} from './api';

type RunnerEdit = {
 id: string; runner: string; path: string; selector: string; target: string; action: string; summary: string;
};
type RetainedPath = {path: string; reason: string};
type PreviewPath = {path: string; reason?: string};
type MigrationPreview = {
 revision: string;
 detected: boolean;
 summary: {
  projects: number;
  sessions: {native: number; history_recap: number; read_only_missing_project: number};
  attachments: number;
  dictationModel: boolean;
  hostDefaults: number;
  push: boolean;
  pushSubscriptions: number;
  devices: number;
 };
 runnerEdits: RunnerEdit[];
 frontendDesignSkillsToRemove?: string[];
 deletionCount: number;
 retainedCount: number;
 reclaimableBytes: number;
 warnings: string[];
 blockers: string[];
 unreadableSessions: {id: string; reason: string}[];
};
type MigrationJob = {
 id: string;
 revision: string;
 stage: string;
 progress: Record<string, number>;
 report: {
  imported: Record<string, number>;
  runnerEditsApplied: RunnerEdit[];
  runnerEditIdsSkipped: string[];
  skippedUnreadableSessions?: string[];
  frontendDesignSkillsRemoved?: string[];
  reclaimedBytes: number;
  retained: RetainedPath[];
 };
 issue: string | null;
};
type MigrationStatus = {job: MigrationJob | null};

const endpoint = '/api/migration';
const runnerLabels: Record<string, string> = {
 codex: 'Codex', claude: 'Claude', gemini: 'Gemini/AGY', opencode: 'OpenCode',
};
const stageLabels: Record<string, string> = {
 staging: 'Staging migration', importing: 'Importing and verifying Deck 1 data',
 verifying: 'Verifying the import', patching: 'Updating runner integrations',
 runners: 'Updating runner integrations', cleanup: 'Cleaning Deck 1 files', cleaning: 'Cleaning Deck 1 files',
};
const stageLabel = (stage: string) => stageLabels[stage] ?? stage;
const isRunning = (job: MigrationJob | null) =>
 job !== null && !job.issue && job.stage !== 'completed' && job.stage !== 'failed';

function storage(bytes: number) {
 const units = ['B', 'KB', 'MB', 'GB', 'TB'];
 const unit = bytes > 0 ? Math.min(units.length - 1, Math.floor(Math.log10(bytes) / 3)) : 0;
 const value = (bytes / 1000 ** unit).toLocaleString(undefined, {maximumFractionDigits: 2});
 return `${value} ${units[unit]}`;
}

const pageSize = 100;

function PageControls({page, count, setPage}: {
 page: number; count: number; setPage: (page: number) => void;
}) {
 if (count <= pageSize) return null;
 return <div className="migration-pagination">
  <button type="button" className="quiet" disabled={page === 0} onClick={() => setPage(page - 1)}>Previous page</button>
  <span>{page + 1} of {Math.ceil(count / pageSize)}</span>
  <button type="button" className="quiet" disabled={(page + 1) * pageSize >= count} onClick={() => setPage(page + 1)}>Next page</button>
 </div>;
}

function PathList({paths}: {paths: PreviewPath[]}) {
 return <ul>{paths.map(({path, reason}) => <li key={path + (reason ?? '')}>
  <code>{path}</code>{reason && <div>{reason}</div>}
 </li>)}</ul>;
}

function RetainedPaths({paths}: {paths: RetainedPath[]}) {
 const [page, setPage] = useState(0);
 if (!paths.length) return null;
 return <div>
  <h4>Retained paths</h4>
  <PathList paths={paths.slice(page * pageSize, (page + 1) * pageSize)}/>
  <PageControls page={page} count={paths.length} setPage={setPage}/>
 </div>;
}

function PreviewPaths({revision, kind, count}: {
 revision: string; kind: 'deletions' | 'retained'; count: number;
}) {
 const heading = useId();
 const [page, setPage] = useState(0);
 const [result, setResult] = useState<{page: number; paths?: PreviewPath[]}>();
 useEffect(() => {
  if (count === 0) return;
  const controller = new AbortController();
  const query = new URLSearchParams({revision, kind, page: String(page)});
  void hostRequest('GET', endpoint + '/details?' + query, undefined, controller.signal).then(value => {
   if (!controller.signal.aborted) setResult({page, paths: (value as {paths: PreviewPath[]}).paths});
  }).catch(() => {
   if (!controller.signal.aborted) setResult({page});
  });
  return () => controller.abort();
 }, [revision, kind, page, count]);
 if (count === 0) return null;
 const active = result?.page === page ? result : undefined;
 return <section aria-labelledby={heading}>
  <h4 id={heading}>{kind === 'deletions' ? 'Paths scheduled for deletion' : 'Retained paths'} ({count.toLocaleString()})</h4>
  {active?.paths ? <PathList paths={active.paths}/> : <p role="status">
   {active ? 'Could not load these paths. Re-scan to refresh the preview.' : 'Loading paths…'}
  </p>}
  <PageControls page={page} count={count} setPage={setPage}/>
 </section>;
}

function RunnerDetails({edit}: {edit: RunnerEdit}) {
 return <><span className="migration-pill">{runnerLabels[edit.runner] ?? edit.runner}</span>{' '}
  <strong>{edit.target}</strong><span className="migration-runner-summary">{edit.summary}</span></>;
}

function RunnerOptions({edits, skipped, disabled, onChange}: {
 edits: RunnerEdit[]; skipped: string[]; disabled: boolean; onChange: (id: string, apply: boolean) => void;
}) {
 const [page, setPage] = useState(0);
 return <fieldset className="migration-runner-edits" disabled={disabled}>
  <legend>Runner integrations</legend>
  {edits.slice(page * pageSize, (page + 1) * pageSize).map(edit => <label key={edit.id} className="migration-option">
   <input type="checkbox" aria-label={`Apply ${edit.target}`} checked={!skipped.includes(edit.id)}
    onChange={event => onChange(edit.id, event.currentTarget.checked)}/>
   <span><RunnerDetails edit={edit}/><code>{edit.path}</code></span>
  </label>)}
  <PageControls page={page} count={edits.length} setPage={setPage}/>
 </fieldset>;
}

function Completion({job}: {job: MigrationJob}) {
 const [showDetails, setShowDetails] = useState(false);
 const {imported, runnerEditsApplied, reclaimedBytes, retained, frontendDesignSkillsRemoved = [], skippedUnreadableSessions = []} = job.report;
 const hasDetails = runnerEditsApplied.length > 0 || skippedUnreadableSessions.length > 0 || retained.length > 0;
 return <div className="migration-section">
  <p><strong>{storage(reclaimedBytes)}</strong> reclaimed</p>
  <FrontendDesignPaths paths={frontendDesignSkillsRemoved} label="Deck 1 frontend design skills removed"/>
  <div>
   <h4>Imported items</h4>
   <dl className="migration-counts migration-imports">{Object.entries(imported).map(([kind, count]) =>
    <div key={kind}><dt>{kind.replace(/[_-]/g, ' ')}</dt><dd>{count}</dd></div>,
   )}</dl>
   {!Object.keys(imported).length && <p>No imported items reported.</p>}
  </div>
  {hasDetails && <p className="migration-breakdown">
   {runnerEditsApplied.length} runner edits applied · {retained.length} retained paths
   {skippedUnreadableSessions.length > 0 ? ` · ${skippedUnreadableSessions.length} unreadable sessions skipped` : ''}
  </p>}
  <div className="migration-header-actions">
   {hasDetails && <button type="button" className="quiet" aria-expanded={showDetails}
    onClick={() => setShowDetails(open => !open)}>
    {showDetails ? 'Hide details' : 'Show details'}
   </button>}
   <button type="button" className="quiet" onClick={() => window.location.reload()}>Reload workspace</button>
  </div>
  {showDetails && <>
   {runnerEditsApplied.length > 0 && <div>
    <h4>Runner edits applied ({runnerEditsApplied.length})</h4>
    <ul>{runnerEditsApplied.map(edit =>
     <li key={edit.id}><RunnerDetails edit={edit}/></li>,
    )}</ul>
   </div>}
   {skippedUnreadableSessions.length > 0 && <div>
    <h4>Unreadable Deck 1 sessions skipped ({skippedUnreadableSessions.length})</h4>
    <ul>{skippedUnreadableSessions.map(id => <li key={id}><code>{id}</code></li>)}</ul>
   </div>}
   <RetainedPaths paths={retained}/>
  </>}
 </div>;
}

function FrontendDesignPaths({paths, label}: {paths: string[]; label: string}) {
 if (paths.length === 0) return null;
 return <details>
  <summary>{label} ({paths.length})</summary>
  <ul>{paths.map(path => <li key={path}><code className="settings-path">{path}</code></li>)}</ul>
 </details>;
}

function ImportSummary({summary}: {summary: MigrationPreview['summary']}) {
 const {native, history_recap: recap, read_only_missing_project: missing} = summary.sessions;
 return <dl className="migration-counts">
  <div><dt>Projects</dt><dd>{summary.projects}</dd></div>
  <div><dt>Sessions</dt><dd>{native + recap + missing}</dd>
   <dd className="migration-breakdown">{native} native · {recap} history recap · {missing} missing project</dd>
  </div>
  <div><dt>Attachments and images</dt><dd>{summary.attachments}</dd></div>
  <div><dt>Dictation model</dt><dd>{summary.dictationModel ? 'Found' : 'None'}</dd></div>
  <div><dt>Host defaults</dt><dd>{summary.hostDefaults}</dd></div>
  <div><dt>Push and devices</dt><dd>{summary.push ? 'Push settings found' : 'No push settings'}</dd>
   <dd className="migration-breakdown">{summary.pushSubscriptions} subscriptions · {summary.devices} devices</dd>
  </div>
 </dl>;
}

export function MigrationSettings() {
 const blockerHintId = useId();
 const lifetime = useRef<AbortController | null>(null);
 const [preview, setPreview] = useState<MigrationPreview | null>(null);
 const [job, setJob] = useState<MigrationJob | null>(null);
 const [scanning, setScanning] = useState(true);
 const [starting, setStarting] = useState(false);
 const [confirmed, setConfirmed] = useState(false);
 const [skipUnreadableSessions, setSkipUnreadableSessions] = useState(false);
 const [showDetails, setShowDetails] = useState(false);
 const [overrideDefaults, setOverrideDefaults] = useState(false);
 const [skipped, setSkipped] = useState<string[]>([]);
 const [previewError, setPreviewError] = useState('');
 const [statusError, setStatusError] = useState('');
 const [notice, setNotice] = useState('');
 const running = isRunning(job);
 const paused = job?.stage === 'cleanup' && !!job.issue;

 const scan = useCallback(async (signal: AbortSignal) => {
  setScanning(true);
  setConfirmed(false);
  setSkipUnreadableSessions(false);
  setShowDetails(false);
  setOverrideDefaults(false);
  setSkipped([]);
  setPreview(null);
  setPreviewError('');
  setStatusError('');
  await Promise.all([
   hostRequest('GET', endpoint + '/status', undefined, signal).then(result => {
    if (!signal.aborted) setJob((result as MigrationStatus).job);
   }).catch(() => {
    if (!signal.aborted) setStatusError('Could not check migration status. Re-scan to try again.');
   }),
   hostRequest('GET', endpoint + '/preview', undefined, signal).then(result => {
    if (!signal.aborted) setPreview(result as MigrationPreview);
   }).catch(() => {
    if (!signal.aborted) setPreviewError('Could not scan for Deck 1 data. Re-scan to try again.');
   }),
  ]);
  if (!signal.aborted) setScanning(false);
 }, []);

 useEffect(() => {
  const controller = new AbortController();
  lifetime.current = controller;
  void scan(controller.signal);
  return () => controller.abort();
 }, [scan]);

 useEffect(() => {
  if (!running) return;
  const controller = new AbortController();
  let timer: ReturnType<typeof setTimeout>;
  const poll = async () => {
   try {
    const status = await hostRequest('GET', endpoint + '/status', undefined, controller.signal) as MigrationStatus;
    if (controller.signal.aborted) return;
    if (!status.job) throw new Error('Missing migration job');
    setJob(status.job);
    setStatusError('');
    if (!isRunning(status.job)) return;
   } catch {
    if (controller.signal.aborted) return;
    setStatusError('Could not check migration progress. Retrying…');
   }
   timer = setTimeout(poll, 1500);
  };
  timer = setTimeout(poll, 1500);
  return () => {
   controller.abort();
   clearTimeout(timer);
  };
 }, [running]);

 const busy = scanning || starting || running;
 const blockerCount = preview?.blockers.length ?? 0;
 const blocked = busy || !!statusError || blockerCount > 0;
 const unreadableSessions = preview?.unreadableSessions ?? [];
 const unreadableCount = unreadableSessions.length;
 const canStart = preview?.detected && confirmed && !blocked && (!unreadableCount || skipUnreadableSessions);

 async function migrate() {
  const signal = lifetime.current?.signal;
  if (!canStart || !preview || !signal || signal.aborted) return;
  setStarting(true);
  setNotice('');
  setConfirmed(false);
  try {
   const result = await hostRequest('POST', endpoint + '/run', {
    expectedRevision: preview.revision,
    confirmDelete: true,
    overrideDefaults,
    skipRunnerEditIds: skipped,
    ...(unreadableCount > 0 ? {skipUnreadableSessions} : {}),
   }, signal) as MigrationStatus;
   if (!signal.aborted) setJob(result.job);
  } catch (error) {
   if (signal.aborted) return;
   if (error instanceof HttpError && error.status === 409) {
    setNotice('The migration plan changed. Review the updated plan before confirming again.');
   } else {
    setNotice('Could not confirm that migration started. Check the refreshed status before trying again.');
   }
   await scan(signal);
  } finally {
   if (!signal.aborted) setStarting(false);
  }
 }

 async function updateCleanup(abandon: boolean) {
  const signal = lifetime.current?.signal;
  if (!job || !paused || busy || !signal || signal.aborted) return;
  setStarting(true);
  setNotice('');
  try {
   const result = await hostRequest('POST', endpoint + '/run', {
    expectedRevision: job.revision,
    ...(abandon ? {abandonCleanup: true} : {confirmDelete: true}),
   }, signal) as MigrationStatus;
   if (!signal.aborted) {
    setJob(result.job);
    if (abandon) await scan(signal);
   }
  } catch {
   if (!signal.aborted) {
    setNotice('Could not update cleanup. Check the refreshed status and try again.');
    await scan(signal);
   }
  } finally {
   if (!signal.aborted) setStarting(false);
  }
 }

 const completedPlan = job?.stage === 'completed' && !job.issue && job.revision === preview?.revision;
 const showPlan = preview?.detected && !running && !paused && !completedPlan;
 const label = starting ? 'Updating migration' : paused ? 'Cleanup paused'
  : job?.stage === 'completed' ? (job.issue ? 'Cleanup stopped' : 'Completed')
  : job?.stage === 'failed' ? 'Failed' : running && job ? stageLabel(job.stage)
   : scanning ? 'Scanning…' : preview?.blockers.length ? 'Blocked' : preview?.detected ? 'Ready to review' : null;

 return <section className="settings-card migration-card" data-setting-id="migrate-deck-1" aria-labelledby="migration-heading">
  <header className="migration-section migration-header">
   <div><h3 id="migration-heading">Migrate from Deck 1</h3>
    {!scanning && preview?.detected === false && !job && <p>No Deck 1 data detected</p>}
   </div>
   <div className="migration-header-actions">
    {label && <span className="migration-pill" role="status">{label}</span>}
    <button type="button" className="quiet" disabled={busy} onClick={() => {
     const signal = lifetime.current?.signal;
     if (signal) {
      setNotice('');
      void scan(signal);
     }
    }}>Re-scan</button>
   </div>
  </header>
  {(notice || statusError || previewError) && <div className="migration-section" role="status">
   {notice && <p>{notice}</p>}
   {statusError && <p>{statusError}</p>}
   {previewError && <p>{previewError}</p>}
  </div>}
  {running && <div className="migration-section">
   <p>You can close Settings and keep working while the migration runs.</p>
  </div>}
  {paused && <div className="migration-section">
   <p role="alert">{job.issue}</p>
   <div className="migration-header-actions">
    <button type="button" className="quiet" disabled={busy} onClick={() => void updateCleanup(false)}>Resume cleanup</button>
    <button type="button" className="quiet" disabled={busy} onClick={() => void updateCleanup(true)}>Stop cleanup</button>
   </div>
  </div>}
  {job?.stage === 'failed' && <div className="migration-section" role="alert">
   <p>{job.issue ?? 'Migration stopped before cleanup.'}</p>
   <p>Migration stopped before deletion. The listed Deck 1 files were preserved.</p>
  </div>}
  {job?.stage === 'completed' && <>
   {job.issue && <div className="migration-section"><p>{job.issue}</p></div>}
   <Completion job={job}/>
  </>}
  {showPlan && <form className="migration-section" onSubmit={event => {
   event.preventDefault();
   void migrate();
  }}>
   <p><strong>{storage(preview.reclaimableBytes)}</strong> estimated reclaimable storage</p>
   <ImportSummary summary={preview.summary}/>
   <FrontendDesignPaths paths={preview.frontendDesignSkillsToRemove ?? []} label="Deck 1 frontend design skills to remove"/>
   {preview.blockers.length > 0 && <div className="migration-warning" role="alert">
    <h4>Resolve before migrating</h4><ul>{preview.blockers.map(item => <li key={item}>{item}</li>)}</ul>
   </div>}
   {preview.warnings.length > 0 && <div className="migration-warning">
    <h4>Warnings</h4><ul>{preview.warnings.map(item => <li key={item}>{item}</li>)}</ul>
   </div>}
   {unreadableCount > 0 && <div className="migration-warning">
    <details>
     <summary>Unreadable session details ({unreadableCount})</summary>
     <ul>{unreadableSessions.map(({id, reason}) => <li key={id}><code>{id}</code><div>{reason}</div></li>)}</ul>
    </details>
    <label className="migration-option">
     <input type="checkbox" checked={skipUnreadableSessions} disabled={blocked}
      onChange={event => setSkipUnreadableSessions(event.currentTarget.checked)}/>
     Skip {unreadableCount} unreadable Deck 1 {unreadableCount === 1 ? 'session' : 'sessions'} and permanently delete the listed session files.
    </label>
   </div>}
   {(preview.runnerEdits.length > 0 || preview.deletionCount > 0 || preview.retainedCount > 0) && <div>
    <button type="button" className="quiet" aria-expanded={showDetails} onClick={() => setShowDetails(open => !open)}>
     {showDetails ? 'Hide details' : 'Show details'}
    </button>
   </div>}
   {showDetails && <>
    {preview.runnerEdits.length > 0 && <RunnerOptions edits={preview.runnerEdits} skipped={skipped}
     disabled={busy} onChange={(id, apply) => {
      setSkipped(ids => apply ? ids.filter(entry => entry !== id) : [...ids, id]);
      setConfirmed(false);
     }}/>}
    <PreviewPaths key={`deletions-${preview.revision}`} revision={preview.revision} kind="deletions" count={preview.deletionCount}/>
    <PreviewPaths key={`retained-${preview.revision}`} revision={preview.revision} kind="retained" count={preview.retainedCount}/>
   </>}
   {skipped.length > 0 && <p className="migration-warning" role="status">
    Deck 1 files still referenced by runner configurations will be kept.
   </p>}
   {preview.summary.hostDefaults > 0 && <label className="migration-option">
    <input type="checkbox" checked={overrideDefaults} disabled={busy} onChange={event => {
     setOverrideDefaults(event.currentTarget.checked);
     setConfirmed(false);
    }}/>
    Replace existing Deck 2 host defaults with Deck 1 defaults
   </label>}
   <div className="migration-warning">
    <h4>Permanent deletion</h4>
    <p>Deck 2 first imports and verifies your chats and assets, then updates the selected runner
     integrations. It then permanently deletes the listed Deck 1 files. This cleanup requires no Deck 1 signatures.</p>
   </div>
   <label className="migration-option">
    <input type="checkbox" checked={confirmed} disabled={blocked}
     aria-describedby={blockerCount > 0 ? blockerHintId : undefined}
     onChange={event => setConfirmed(event.currentTarget.checked)}/>
    I confirm that Deck 2 can permanently delete the listed Deck 1 files.
   </label>
   {blockerCount > 0 && <p id={blockerHintId} className="muted">
    Resolve the {blockerCount} {blockerCount === 1 ? 'blocker' : 'blockers'} listed above before confirming migration.
   </p>}
   <div><button type="submit" className="quiet migration-submit" disabled={!canStart}>Migrate and delete listed Deck 1 data</button></div>
  </form>}
 </section>;
}
