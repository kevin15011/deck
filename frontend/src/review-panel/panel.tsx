import React, {useCallback,useEffect,useLayoutEffect,useMemo,useRef,useState,useSyncExternalStore} from 'react';
import {Markdown} from '../markdown';
import {readPreference,savePreference} from '../preferences';
import {views,type Entry,type Tree,type View} from './api';
import ReviewEditor, {sideLabels,type Layout,type ReviewEditorHandle} from './editor';
import {changeEdit,finishSave,startEdit,startSave,type ReviewEdit} from './edit';
import {guardReviewNavigation} from './edit-navigation';
import {resolveReviewPresentation} from './presentation';
import type {ReviewStore} from './store';
import {buildTree,visibleRows} from './tree';
import {TreeView} from './tree-view';

const titles = {all:'All',changes:'Changes',diff:'Diff'};
const splitWidth = 520;
const unavailable:Record<string,string> = {
 no_repository:'No Git repository is available for this project.',
 no_origin_default:'No local origin default branch is available.',
 no_head:'This branch has no commits yet.',
 no_merge_base:'There is no available common ancestor between HEAD and the origin default branch.',
 ambiguous_merge_base:'HEAD and the origin default branch have multiple merge bases.',
 unsupported_repository:'This repository layout cannot be reviewed.',
};

function ConflictNotice({text,copyButton,onReload,onKeepEditing}:{
 text:string; copyButton:React.Ref<HTMLButtonElement>; onReload:()=>void; onKeepEditing:()=>void;
}) {
 const [copyResult,setCopyResult] = useState<{kind:'copied'|'manual'; text:string}>();
 const selectDraft = useCallback((field:HTMLTextAreaElement|null) => {
  if (!field) return;
  field.focus();
  field.select();
 },[]);
 const copy = async () => {
  try {
   await navigator.clipboard.writeText(text);
   setCopyResult({kind:'copied',text});
  } catch {
   setCopyResult({kind:'manual',text});
  }
 };
 return <div className="review-side-notice">
  <span role="alert">The file changed on disk. Copy your unsaved version before reloading, then review the disk version before applying your edits.</span>
  <div className="review-layouts">
   <button type="button" className="quiet" ref={copyButton} onClick={()=>void copy()}>Copy my version</button>
   <button type="button" className="quiet" onClick={onReload}>Reload</button>
   <button type="button" className="quiet" onClick={onKeepEditing}>Keep editing</button>
  </div>
  <span role="status">{copyResult?.kind === 'manual' ? 'Clipboard unavailable. Copy your draft manually below.'
   : copyResult?.text === text ? 'Draft copied.' : ''}</span>
  {copyResult?.kind === 'manual' && <textarea ref={selectDraft} className="review-draft-copy"
   aria-label="Your draft" readOnly rows={3} value={text}/>}
 </div>;
}

export default function ReviewPanel({store,scope,visible}:{store:ReviewStore;scope:string;visible:boolean}) {
 const state = useSyncExternalStore(store.subscribe,store.snapshot);
 const {view,tree,document,selection,error,fileError,counts} = state;
 const [query,setQuery] = useState('');
 const [search,setSearch] = useState<{tree:Tree; query:string; ids:ReadonlySet<string>}>();
 const [expansions,setExpansions] = useState<Partial<Record<View,Set<string>>>>(()=>{
  const initial:Partial<Record<View,Set<string>>> = {};
  for (const candidate of views) {
   const segments = readPreference(scope+'.review-path.'+candidate).split('/');
   initial[candidate] = new Set(segments.slice(0,-1).map((_,i)=>'folder:'+segments.slice(0,i+1).join('/')));
  }
  return initial;
 });
 const [preferred,setPreferred] = useState<Layout>(()=>readPreference(scope+'.review-layout') === 'split' ? 'split' : 'inline');
 const [allPresentation,setAllPresentation] = useState(()=>readPreference(scope+'.review-markdown-all'));
 const [diffPresentation,setDiffPresentation] = useState(()=>readPreference(scope+'.review-markdown-diff'));
 const [width,setWidth] = useState(0);
 const panel = useRef<HTMLDivElement>(null);
 const viewer = useRef<HTMLDivElement>(null);
 const editor = useRef<ReviewEditorHandle>(null);
 const bookmarks = useRef<React.ComponentProps<typeof ReviewEditor>['bookmarks']>(new Map());
 const layout = width >= splitWidth ? preferred : 'inline';
 const [edit,setEdit] = useState<ReviewEdit>();
 const activeEdit = useRef<ReviewEdit|undefined>(undefined);
 const conflictCopy = useRef<HTMLButtonElement>(null);
 const [saveError,setSaveError] = useState<string>();
 const [saved,setSaved] = useState(false);
 const [reloading,setReloading] = useState(false);
 const editingFile = view === 'all' && !!edit;
 useLayoutEffect(() => {
  const element = panel.current;
  const viewport = window.visualViewport;
  if (!visible || !editingFile || !element || !viewport) return;
  const touch = matchMedia('(any-pointer: coarse)');
  const fitViewport = () => {
   // Mobile browsers can shrink the visual viewport without resizing the layout.
   if (touch.matches && viewport.scale === 1 && innerHeight - viewport.height > 100) {
    const top = Math.max(element.getBoundingClientRect().top,viewport.offsetTop);
    element.style.setProperty('--review-visible-height',Math.max(0,viewport.offsetTop + viewport.height - top)+'px');
    element.dataset.keyboardViewport = 'true';
   } else {
    element.style.removeProperty('--review-visible-height');
    delete element.dataset.keyboardViewport;
   }
  };
  fitViewport();
  viewport.addEventListener('resize',fitViewport);
  viewport.addEventListener('scroll',fitViewport);
  return () => {
   viewport.removeEventListener('resize',fitViewport);
   viewport.removeEventListener('scroll',fitViewport);
   element.style.removeProperty('--review-visible-height');
   delete element.dataset.keyboardViewport;
  };
 },[editingFile,visible]);
 const updateEdit = useCallback((next:ReviewEdit|undefined) => {
  activeEdit.current = next;
  setEdit(next);
 },[]);
 const allowNavigation = useCallback(() => {
  const current = activeEdit.current;
  return !current || current.phase === 'clean' ||
   (current.phase !== 'saving' && window.confirm('Discard your unsaved file changes?'));
 },[]);
 const leaveFile = useCallback(() => {
  if (!allowNavigation()) return false;
  updateEdit(undefined);
  setSaveError(undefined);
  setSaved(false);
  return true;
 },[allowNavigation,updateEdit]);

 useLayoutEffect(()=>guardReviewNavigation(allowNavigation),[allowNavigation]);
 useEffect(() => {
  if (!edit || edit.phase === 'clean') return;
  const beforeUnload = (event:BeforeUnloadEvent) => {
   event.preventDefault();
   event.returnValue = '';
  };
  window.addEventListener('beforeunload',beforeUnload);
  return () => window.removeEventListener('beforeunload',beforeUnload);
 },[edit?.phase]);

 const updateText = useCallback((text:string) => {
  if (activeEdit.current) updateEdit(changeEdit(activeEdit.current,text));
 },[updateEdit]);
 const saveEdit = useCallback(async () => {
  const current = activeEdit.current;
  if (current?.phase === 'conflict') {
   conflictCopy.current?.focus();
   return;
  }
  const saving = current && startSave(current);
  if (!saving) return;
  updateEdit(saving);
  setSaveError(undefined);
  try {
   const result = await store.save(saving.target,saving.text);
   updateEdit(finishSave(saving,result));
   if (result.kind === 'saved') {
    setSaved(true);
    setReloading(true);
    try { await store.refreshAfterEdit(); }
    finally { setReloading(false); }
   }
  } catch (error) {
   if (activeEdit.current === saving) updateEdit({...saving,phase:'dirty'});
   setSaveError(error instanceof Error ? error.message : String(error));
  }
 },[store,updateEdit]);

 useEffect(() => {
  if (!visible || !edit) return;
  const shortcut = (event:KeyboardEvent) => {
   if ((!event.metaKey && !event.ctrlKey) || event.altKey || event.shiftKey || event.key.toLowerCase() !== 's') return;
   event.preventDefault();
   void saveEdit();
  };
  window.addEventListener('keydown',shortcut);
  return () => window.removeEventListener('keydown',shortcut);
 },[visible,!!edit,saveEdit]);

 useLayoutEffect(() => {
  for (const candidate of views) store.restoreSelection(candidate,readPreference(scope+'.review-path.'+candidate));
 },[scope,store]);
 useLayoutEffect(() => {
  const element = viewer.current;
  if (!element) return;
  const observer = new ResizeObserver(([entry]) => {
   const next = entry?.contentRect.width;
   if (next) setWidth(next);
  });
  observer.observe(element);
  return () => observer.disconnect();
 },[]);
 useEffect(() => {
  if (!visible || !tree || !query) return;
  let current = true;
  const timer = setTimeout(() => void store.search(query,tree).then(ids=>{
   if (ids && current) setSearch({tree,query,ids});
  }),160);
  return () => {current = false; clearTimeout(timer);};
 },[query,store,tree,visible]);

 const root = useMemo(()=>buildTree(tree?.entries ?? []),[tree]);
 const matching = search && search.tree === tree && search.query === query ? search.ids : undefined;
 const rows = useMemo(()=>visibleRows(root,expansions[view] ?? new Set(),query,matching),
  [root,expansions,view,query,matching]);
 const select = useCallback((entry:Entry) => {
  if (entry.path !== selection?.path && !leaveFile()) return;
  savePreference(scope+'.review-path.'+view,entry.path);
  store.select(entry);
 },[scope,store,view,selection?.path,leaveFile]);
 const artifactEntries = useMemo(()=>new Map((tree?.entries ?? [])
  .filter(entry=>entry.kind !== 'directory').map(entry=>[entry.path,entry])),[tree]);
 const artifactPaths = useMemo(()=>Array.from(artifactEntries.keys()),[artifactEntries]);
 const selectArtifact = useCallback((path:string) => {
  const entry = artifactEntries.get(path);
  if (!entry) return;
  const segments = path.split('/');
  setExpansions(value=>{
   const next = new Set(value[view]);
   for (let i = 1; i < segments.length; i++) next.add('folder:'+segments.slice(0,i).join('/'));
   return {...value,[view]:next};
  });
  select(entry);
 },[artifactEntries,select,view]);
 const presentation = document && resolveReviewPresentation(document,
  document.before ? diffPresentation : allPresentation);
 const previewing = presentation?.mode === 'preview';
 const choosePresentation = (mode:'code'|'diff'|'preview') => {
  if (document?.before) {
   setDiffPresentation(mode);
   savePreference(scope+'.review-markdown-diff',mode);
  } else {
   setAllPresentation(mode);
   savePreference(scope+'.review-markdown-all',mode);
  }
 };
 const chooseLayout = (layout:Layout) => {
  setPreferred(layout);
  savePreference(scope+'.review-layout',layout);
  if (previewing) choosePresentation('diff');
 };
 const toggle = (key:string) => setExpansions(value=>{
  const next = new Set(value[view]);
  if (!next.delete(key)) next.add(key);
  return {...value,[view]:next};
 });
 const stats = useCallback((ids:string[]) => {
  if (visible && tree && !state.reading) void store.loadStats(ids,tree);
 },[visible,store,tree,state.reading]);
 const report = error?.code === 'git_toolchain'
  ? error.message || "Deck cannot use Apple's Git toolchain."
  : error && (unavailable[error.code ?? ''] ?? error.message);
 const splitAvailable = width >= splitWidth;
 const editAccess = document?.edit;
 const editReason = document?.after.kind !== 'text'
  ? document && sideLabels[document.after.kind]
  : editAccess && 'reason' in editAccess
   ? editAccess.reason === 'untrusted' ? 'Trust the project to edit files.' : 'This file path cannot be edited.'
   : !editAccess ? 'Editing is unavailable.' : undefined;
 const openEdit = () => {
  if (document?.after.kind !== 'text' || !editAccess || !('path' in editAccess)) return;
  setSaved(false);
  updateEdit(startEdit(editAccess,document.after.text));
 };
 const reload = async () => {
  if (!leaveFile()) return;
  setReloading(true);
  try {await store.refreshAfterEdit();}
  finally {setReloading(false);}
 };
 const focusEditor = () => editor.current?.focus();

 return <div ref={panel} className="review-panel" data-editing={editingFile || undefined}>
  <div className="review-toolbar">
   <div className="review-views" role="group" aria-label="Review view">
    {views.map(option=><button className="quiet" type="button" key={option} aria-pressed={option===view}
     onClick={()=>{if (option !== view && leaveFile()) store.setView(option);}}>{titles[option]} <small>{counts[option] ?? '—'}</small></button>)}
   </div>
   <button className="quiet review-refresh" type="button" disabled={reloading || edit?.phase === 'saving'} onClick={()=>{if (leaveFile()) void store.refresh();}}>Refresh</button>
  </div>
  {view === 'diff' && tree?.origin && tree.base && <div className="review-comparison">
   <span>{tree.origin.ref}</span><span>Merge base <code>{tree.base.oid}</code></span>
  </div>}
  {report && <p className="review-message" role="alert">{report}</p>}
  <div className="review-browser">
   <div className="review-navigation">
    <div className="review-search">
     <input type="search" aria-label="Filter files" placeholder="Filter files" maxLength={256} value={query}
      onChange={event=>setQuery(event.currentTarget.value)}/>
    </div>
    {tree && <TreeView key={view} rows={rows} selection={selection} stats={state.stats} filtered={!!query}
     onToggle={toggle} onSelect={select} onPrefetch={entry=>store.prefetch(entry)} onVisible={stats}/>}
    {!rows.length && !error && <p className="review-message" role="status">
     {!tree ? state.loading ? 'Reading project files…' : 'Opening Review…' :
      query ? 'No matching files.' : view === 'all' ? 'No project files.' : 'No changes.'}
    </p>}
   </div>
   <div ref={viewer} className="review-viewer">
    {(document || edit) && <div className="review-file-heading">
     <div className="review-file-path" title={edit?.target.path ?? document?.entry.path}>
      {document?.entry.oldPath && <span className="review-old-path">{document.entry.oldPath} → </span>}
      {edit?.target.path ?? document?.entry.path}
     </div>
     {view === 'all' && (edit || editAccess) && <div className="review-layouts" role="group" aria-label="File editing">
      {edit ? <>
       <button type="button" className="quiet review-show-keyboard" disabled={edit.phase === 'saving'}
        aria-label="Show keyboard" onClick={focusEditor}>Keyboard</button>
       <button type="button" className="quiet" disabled={edit.phase !== 'dirty'} onClick={()=>void saveEdit()}>Save</button>
       <button type="button" className="quiet" disabled={edit.phase === 'saving'} onClick={leaveFile}>Discard</button>
      </> : <button type="button" className="quiet"
       disabled={!!editReason || state.reading || !!fileError || reloading || selection?.path !== document?.entry.path}
       onClick={openEdit}>Edit</button>}
     </div>}
     {!edit && (document?.before || presentation?.preview) && <div className="review-layouts" role="group"
      aria-label={document?.before ? 'Diff layout' : 'Markdown view'}>
      {document?.before ? <>
       <button type="button" className="quiet" aria-pressed={!previewing && layout==='inline'}
        onClick={()=>chooseLayout('inline')}>Inline</button>
       <button type="button" className="quiet" aria-pressed={!previewing && layout==='split'} disabled={!splitAvailable}
        title={splitAvailable ? undefined : 'Widen Review to show both sides'}
        onClick={()=>chooseLayout('split')}>Side by side</button>
      </> : <button type="button" className="quiet" aria-pressed={!previewing}
       onClick={()=>choosePresentation('code')}>Code</button>}
      {presentation?.preview && <button type="button" className="quiet" aria-pressed={previewing}
       onClick={()=>choosePresentation('preview')}>Preview</button>}
     </div>}
    </div>}
    {view === 'all' && !edit && document?.after.kind === 'text' && editReason &&
     <p className="review-message">{editReason}</p>}
    {(edit?.phase === 'dirty' || edit?.phase === 'saving' || saved) && <p className="review-message" role="status">
     {edit?.phase === 'saving' ? 'Saving…' : edit?.phase === 'dirty' ? 'Unsaved changes' : 'Saved'}
    </p>}
    {edit?.phase === 'conflict' && <ConflictNotice text={edit.text} copyButton={conflictCopy}
     onReload={()=>void reload()} onKeepEditing={focusEditor}/>}
    {saveError && <p className="review-message" role="alert">{saveError}</p>}
    {fileError && <p className="review-message" role="status">{selection?.path} · {fileError.message}</p>}
    {state.reading && selection?.path !== document?.entry.path &&
     <p className="review-message" role="status">Opening {selection?.path}…</p>}
    {edit ? <ReviewEditor ref={editor} path={edit.target.path} oldPath={null} before={null}
     after={{kind:'text',text:edit.original,bytes:0,mode:''}} layout="inline"
     bookmarkKey={JSON.stringify(['edit',edit.target.path])} bookmarks={bookmarks.current}
     editing={{initialText:edit.original,disabled:edit.phase==='saving',onChange:updateText}}/>
    : document && presentation?.mode === 'preview' ? <div key={document.entry.path} className="review-markdown-preview"
     tabIndex={0} role="region" aria-label="Markdown preview">
     {presentation.preview.deleted && <p className="review-markdown-notice">Previewing deleted version</p>}
     <Markdown text={presentation.preview.text} basePath={document.entry.path}
      artifactPaths={artifactPaths} onArtifactLink={selectArtifact}/>
    </div> : document ? <ReviewEditor path={document.entry.path} oldPath={document.entry.oldPath} before={document.before}
     after={document.after} layout={layout} bookmarkKey={JSON.stringify([view,document.entry.path])}
     bookmarks={bookmarks.current}/> : !selection && <p className="review-message">Select a file to review.</p>}
   </div>
  </div>
 </div>;
}
