import {useEffect, useState} from 'react';
import {
 getSkillCatalog, getSkillOperation, HttpError, runSkillOperation,
 type SkillCatalog, type SkillDestinationId, type SkillInstallationState,
 type SkillOperation, type SkillOperationRequest, type StandaloneSkill,
} from './api';
import {settingsError} from './cbm';

const destinationNames: Record<SkillDestinationId, string> = {
 shared: 'Shared · Codex & OpenCode', claude: 'Claude Code', agy: 'Antigravity CLI',
};
const stateLabels: Record<SkillInstallationState, string> = {
 available: 'Available', installed_by_deck: 'Installed', installed_by_deck1: 'Deck 1',
 modified: 'Modified', external: 'External', conflict: 'Conflict',
};
const installed = (state: SkillInstallationState) => state === 'installed_by_deck' || state === 'installed_by_deck1';
const canInstall = (skill: StandaloneSkill) => skill.observations.some(item => item.state === 'available');
const canUninstall = (skill: StandaloneSkill) => skill.observations.some(item => installed(item.state));
const pending = new Map<string, Promise<SkillOperation>>();

function rememberOperation(key: string, id: string) {
 try { localStorage.setItem(key, id); } catch { /* Storage may be unavailable. */ }
}

function rememberedOperation(key: string) {
 try { return localStorage.getItem(key); } catch { return null; }
}

function OperationResult({operation}: {operation: SkillOperation}) {
 const counts = {installed: 0, removed: 0, preserved: 0, skipped: 0, error: 0};
 for (const item of operation.results) counts[item.outcome]++;
 const issues = operation.results.filter(item => item.outcome === 'error' || item.outcome === 'preserved');
 return <>
  <p role="status">{operation.completed ? 'Latest operation' : 'Operation incomplete'} · {counts.installed} installed · {counts.removed} removed · {counts.preserved} preserved · {counts.skipped} skipped · {counts.error} {counts.error === 1 ? 'error' : 'errors'}</p>
  {issues.length > 0 && <details>
   <summary>Preserved files and errors</summary>
   <ul>{issues.map(item => <li key={item.destinationId + ':' + item.path}>
    <code className="settings-path">{item.path}</code>
    {item.message ?? (item.outcome === 'preserved' ? stateLabels[item.state] : 'Operation failed')}
   </li>)}</ul>
  </details>}
 </>;
}

export function StandaloneSkills({hostId, connected}: {hostId: string; connected: boolean}) {
 const [catalog, setCatalog] = useState<SkillCatalog>();
 const [query, setQuery] = useState('');
 const [operation, setOperation] = useState<SkillOperation>();
 const [error, setError] = useState('');
 const [refresh, setRefresh] = useState(0);
 const [busy, setBusy] = useState(false);
 const storageKey = 'deck2.standalone-skills.latest.' + hostId;

 useEffect(() => {
  if (!connected) return;
  const controller = new AbortController();
  const {signal} = controller;
  const outstanding = pending.get(storageKey);
  setBusy(!!outstanding);
  setError('');
  async function load() {
   if (outstanding) {
    try {
     const result = await outstanding;
     if (!signal.aborted) setOperation(result);
    } catch (err) {
     if (!signal.aborted) setError(settingsError(err));
    }
   }
   if (signal.aborted) return;
   const id = rememberedOperation(storageKey);
   await Promise.all([
    getSkillCatalog(signal).then(result => {
     if (!signal.aborted) setCatalog(result);
    }).catch(err => {
     if (!signal.aborted) {
      setCatalog(undefined);
      setError(settingsError(err));
     }
    }),
    id && !outstanding && getSkillOperation(id, signal).then(result => {
     if (!signal.aborted) setOperation(result);
    }).catch(err => {
     if (!signal.aborted) setError(err instanceof HttpError && err.status === 404
      ? 'The host has no result for the last operation. Refresh to check again.'
      : settingsError(err));
    }),
   ]);
   if (!signal.aborted) setBusy(false);
  }
  void load();
  return () => controller.abort();
 }, [connected, refresh, storageKey]);

 function change(action: SkillOperationRequest['action'], skillIds: SkillOperationRequest['skillIds']) {
  if (!connected || !catalog || busy || pending.has(storageKey)) return;
  const expectedCatalogRevision = catalog.catalogRevision;
  const work = (async () => {
   const idempotencyKey = crypto.randomUUID();
   // The host keys its operation ledger by the SHA-256 of the idempotency key.
   const digest = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(idempotencyKey));
   rememberOperation(storageKey, Array.from(new Uint8Array(digest), byte => byte.toString(16).padStart(2, '0')).join(''));
   const result = await runSkillOperation({action, skillIds, expectedCatalogRevision, idempotencyKey});
   rememberOperation(storageKey, result.id);
   return result;
  })();
  pending.set(storageKey, work);
  const clear = () => pending.delete(storageKey);
  void work.then(clear, clear);
  setOperation(undefined);
  setBusy(true);
  setRefresh(value => value + 1);
 }

 const filter = query.trim().toLowerCase();
 const visible = catalog?.skills.filter(skill =>
  [skill.name, skill.description, skill.category].some(value => value.toLowerCase().includes(filter))) ?? [];
 const disabled = !connected || busy;
 return <section className="settings-card standalone-skills" aria-labelledby="standalone-skills-heading" data-setting-id="standalone-skills">
  <div className="settings-row">
   <div>
    <h3 id="standalone-skills-heading">Standalone skills</h3>
    <p>Skills are installed host-wide and are visible to compatible tools outside Deck.</p>
   </div>
   <button type="button" className="quiet" disabled={disabled} onClick={() => setRefresh(value => value + 1)}>Refresh skills</button>
  </div>
  {error && <p className="error" role="alert">{error}</p>}
  {!connected && <p role="status">Waiting for connection</p>}
  {busy && <p role="status">Updating skills…</p>}
  {operation && <OperationResult operation={operation}/>}
  {!catalog && connected && !error && <p role="status">Loading skill catalog…</p>}
  {catalog && <>
   <dl className="standalone-skill-destinations" aria-label="Host destinations">
    {catalog.destinations.map(destination => <div key={destination.id}>
     <dt>{destinationNames[destination.id]}</dt>
     <dd><code className="settings-path">{destination.path}</code></dd>
    </div>)}
   </dl>
   <div className="settings-row standalone-skill-toolbar">
    <input type="search" aria-label="Search skills" placeholder="Search skills" value={query} onChange={event => setQuery(event.target.value)}/>
    <div className="settings-row-actions">
     <button type="button" className="quiet settings-primary" disabled={disabled || !catalog.skills.some(canInstall)} onClick={() => change('install', 'all')}>Install all</button>
     <button type="button" className="quiet" disabled={disabled || !catalog.skills.some(canUninstall)} onClick={() => change('uninstall', 'all')}>Uninstall installed</button>
    </div>
   </div>
   {visible.length === 0 && <p>No matching skills.</p>}
   {visible.map(skill => <div className="settings-row standalone-skill-row" key={skill.id}>
    <div>
     <div className="settings-tool-heading"><h4>{skill.name}</h4><span className="settings-badge">{skill.category}</span></div>
     <p>{skill.description}</p>
     <ul className="standalone-skill-statuses" aria-label={skill.name + ' destinations'}>
      {skill.observations.map(item => {
       const showRoot = item.state === 'installed_by_deck1' || skill.observations.some(other =>
        other !== item && other.destinationId === item.destinationId);
       const separator = item.path.lastIndexOf('/');
       const root = separator > 0 ? item.path.slice(0, separator) : item.path;
       return <li key={item.destinationId + ':' + item.path} title={item.path}>
        {destinationNames[item.destinationId]}{showRoot && ' · ' + root}{' '}
        <span className="settings-badge" data-ready={installed(item.state)}>{stateLabels[item.state]}</span>
       </li>;
      })}
     </ul>
    </div>
    <div className="settings-row-actions">
     <button type="button" className="quiet" aria-label={'Install ' + skill.name} disabled={disabled || !canInstall(skill)} onClick={() => change('install', [skill.id])}>Install</button>
     <button type="button" className="quiet" aria-label={'Uninstall ' + skill.name} disabled={disabled || !canUninstall(skill)} onClick={() => change('uninstall', [skill.id])}>Uninstall</button>
    </div>
   </div>)}
  </>}
 </section>;
}
