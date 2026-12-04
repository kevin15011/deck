import React, {useEffect, useId, useLayoutEffect, useRef, useState} from 'react';
import {hostRequest} from '../api';
import {terminalEndpoint} from './inventory';

type SavedAction = {id: string; name: string; command: string; projectId: string | null};
type ActionDraft = Omit<SavedAction, 'id'> & {id?: string};
const endpoint = terminalEndpoint + '/actions';
export type ProjectDirectory = {id: string; root: string};

function ActionIcon({name}: {name: 'add' | 'close' | 'edit' | 'delete' | 'run'}) {
 const paths = {
  add: 'M8 3.5v9m-4.5-4.5h9',
  close: 'm4 4 8 8m0-8-8 8',
  edit: 'm9.5 4.5 2 2M3 13l.6-3.1 7-7a1.4 1.4 0 0 1 2 2l-7 7L3 13Z',
  delete: 'M3 4.5h10m-9 0 .6 8h6.8l.6-8M6 4.5v-2h4v2M7 6.5v4m2-4v4',
  run: 'M5 3.5v9l7-4.5-7-4.5Z',
 };
 return <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.3"
  strokeLinecap="round" strokeLinejoin="round" aria-hidden="true"><path d={paths[name]}/></svg>;
}

export function SavedActions({project, projects, pending, run, onClose}: {
 project?: ProjectDirectory;
 projects?: ReadonlyMap<string, string>;
 pending: boolean;
 run: (actionId: string, projectId: string|undefined, actionName: string) => Promise<unknown>;
 onClose: () => void;
}) {
 const [items, setItems] = useState<SavedAction[]>();
 const [editing, setEditing] = useState<ActionDraft>();
 const [scope, setScope] = useState('');
 const [busy, setBusy] = useState(false);
 const [error, setError] = useState('');
 const titleId = useId();
 const dialog = useRef<HTMLDialogElement>(null);
 const heading = useRef<HTMLHeadingElement>(null);
 const nameInput = useRef<HTMLInputElement>(null);
 const editTrigger = useRef<string | null>(null);
 const newAction = useRef<HTMLButtonElement>(null);
 const editButtons = useRef(new Map<string, HTMLButtonElement>());
 const returningFromEditor = useRef(false);

 useLayoutEffect(() => {
  const node = dialog.current!;
  node.showModal();
  heading.current?.focus();
  return () => node.close();
 }, []);

 useLayoutEffect(() => {
  if (editing) {
   if (!returningFromEditor.current) nameInput.current?.focus();
   returningFromEditor.current = true;
  } else if (returningFromEditor.current) {
   returningFromEditor.current = false;
   (editButtons.current.get(editTrigger.current ?? '') ?? newAction.current)?.focus();
  }
 }, [editing]);

 useEffect(() => {
  const abort = new AbortController();
  void hostRequest('GET', endpoint, undefined, abort.signal).then(result => {
   if (!abort.signal.aborted) setItems((result as {actions: SavedAction[]}).actions);
  }).catch(e => {if (!abort.signal.aborted) setError((e as Error).message);});
  return () => abort.abort();
 }, []);

 const projectActions = items?.filter(item => item.projectId && (!project || item.projectId === project.id));
 const globalActions = items?.filter(item => !item.projectId);
 const locked = pending || busy;

 function startEditing(draft: ActionDraft) {
  editTrigger.current = draft.id ?? null;
  setError('');
  setEditing(draft);
 }

 async function save(draft: ActionDraft) {
  setBusy(true);
  setError('');
  try {
   const value = await hostRequest('POST', endpoint, draft) as SavedAction;
   setItems(previous => [...(previous ?? []).filter(item => item.id !== value.id), value]);
   editTrigger.current = value.id;
   setEditing(undefined);
  } catch (e) {
   setError((e as Error).message);
  } finally {
   setBusy(false);
  }
 }

 async function remove(action: SavedAction) {
  if (!window.confirm('Delete the saved action “' + action.name + '”?')) return;
  setBusy(true);
  setError('');
  try {
   await hostRequest('DELETE', endpoint + '/' + action.id);
   if (dialog.current?.contains(document.activeElement)) heading.current?.focus();
   setItems(previous => previous?.filter(item => item.id !== action.id));
  } catch (e) {
   setError((e as Error).message);
  } finally {
   setBusy(false);
  }
 }

 async function runAction(action: SavedAction) {
  setError('');
  try {
   await run(action.id, action.projectId ?? (scope || undefined), action.name);
  } catch (e) {
   setError((e as Error).message);
  }
 }

 function actionRow(item: SavedAction) {
  const projectName = !project && item.projectId && projects?.get(item.projectId);
  return <li className="saved-action-row" key={item.id}>
   <div className="saved-action-summary">
    <div className="saved-action-name">
     <strong title={item.name}>{item.name}</strong>
     {projectName && <span title={projectName}>{projectName}</span>}
    </div>
    <code title={item.command}>{item.command.replace(/\s+/g, ' ')}</code>
   </div>
   <div className="saved-action-controls">
    <button type="button" className="quiet saved-action-run" disabled={locked}
     aria-label={'Run ' + item.name} onClick={() => void runAction(item)}><ActionIcon name="run"/>Run</button>
    <button type="button" className="quiet saved-action-icon" disabled={locked}
     ref={node => {
      if (node) editButtons.current.set(item.id, node);
      else editButtons.current.delete(item.id);
     }}
     aria-label={'Edit ' + item.name} title="Edit" onClick={() => startEditing(item)}><ActionIcon name="edit"/></button>
    <button type="button" className="quiet saved-action-icon saved-action-delete" disabled={locked}
     aria-label={'Delete ' + item.name} title="Delete" onClick={() => void remove(item)}><ActionIcon name="delete"/></button>
   </div>
  </li>;
 }

 return <dialog ref={dialog} className="workspace-dialog saved-terminal-actions" aria-labelledby={titleId}
  onCancel={event => {
   event.preventDefault();
   if (!locked) onClose();
  }}>
  <header className="saved-actions-header">
   <h2 id={titleId} ref={heading} tabIndex={-1}>{editing ? (editing.id ? 'Edit action' : 'New action') : 'Actions'}</h2>
   {!editing && <button type="button" ref={newAction} className="quiet saved-action-new" disabled={!items || locked}
    onClick={() => startEditing({name: '', command: '', projectId: project?.id ?? null})}>
    <ActionIcon name="add"/>New action
   </button>}
   <button type="button" className="quiet saved-action-icon saved-actions-close" aria-label="Close Actions" title="Close"
    disabled={locked} onClick={onClose}><ActionIcon name="close"/></button>
  </header>
  <div className="saved-actions-body">
   {error && <p className="error" role="alert">{error}</p>}
   {editing ? <form id={titleId + '-editor'} onSubmit={event => {event.preventDefault(); void save(editing);}}>
    <div className="saved-action-field">
     <label htmlFor={titleId + '-name'}>Name</label>
     <input id={titleId + '-name'} ref={nameInput} required maxLength={80} value={editing.name} disabled={busy}
      onChange={event => setEditing({...editing, name: event.target.value})}/>
    </div>
    <div className="saved-action-field">
     <label htmlFor={titleId + '-command'}>Command</label>
     <textarea id={titleId + '-command'} required maxLength={4096} value={editing.command} disabled={busy} spellCheck={false}
      onChange={event => setEditing({...editing, command: event.target.value})}/>
    </div>
    <div className="saved-action-field">
     <label htmlFor={titleId + '-scope'}>Scope</label>
     <select id={titleId + '-scope'} value={editing.projectId ?? ''} disabled={busy}
      onChange={event => setEditing({...editing, projectId: event.target.value || null})}>
      <option value="">Global</option>
      {project ? <option value={project.id}>This project</option>
       : [...(projects ?? [])].map(([id, label]) => <option key={id} value={id}>{label}</option>)}
     </select>
    </div>
   </form> : <>
    {!items && !error && <p className="saved-actions-notice" role="status">Loading actions…</p>}
    {items && !projectActions?.length && !globalActions?.length && <p className="saved-actions-notice">No saved actions.</p>}
    {!!projectActions?.length && <section className="saved-actions-group" aria-labelledby={titleId + '-project'}>
     <h3 id={titleId + '-project'}>Project</h3>
     <ul>{projectActions.map(actionRow)}</ul>
    </section>}
    {!!globalActions?.length && <section className="saved-actions-group" aria-labelledby={titleId + '-global'}>
     <h3 id={titleId + '-global'}>Global</h3>
     {!project && !!projects?.size && <div className="saved-actions-directory">
      <label htmlFor={titleId + '-directory'}>Run global actions in</label>
      <select id={titleId + '-directory'} value={scope} disabled={locked} onChange={event => setScope(event.target.value)}>
       <option value="">Selected directory or home</option>
       {[...projects].map(([id, label]) => <option key={id} value={id}>{label}</option>)}
      </select>
     </div>}
     <ul>{globalActions.map(actionRow)}</ul>
    </section>}
   </>}
  </div>
  {editing && <footer className="saved-actions-footer">
   <button type="button" className="quiet" disabled={busy} onClick={() => {setError(''); setEditing(undefined);}}>Cancel</button>
   <button type="submit" form={titleId + '-editor'} disabled={busy}>Save</button>
  </footer>}
 </dialog>;
}
