import { isImageRejection } from './images';
import { PairingCodeForm } from './remote-access';
import React, { useEffect, useRef, useState } from 'react';
import { startWorkspaceFeed } from './workspace-feed';
import { request, HttpError, load, type Workspace, type Receipt } from './api';
import { pendingCommands, type PendingCommand } from './command-pending';
import { observeCommandReceipt } from './command-timing';

export const quotaApi = (path: string, init?: RequestInit) =>
 request(
  init?.method ?? 'GET',
  path,
  init?.body ? JSON.parse(String(init.body)) : undefined,
  init?.signal ?? undefined,
 );

type UseWorkspaceConnectionOptions = {
 pairingFailed: boolean;
};

export function useWorkspaceConnection({ pairingFailed }: UseWorkspaceConnectionOptions) {
 const [pairingRequired, setPairingRequired] = useState(pairingFailed && location.protocol === 'https:');
 return {
  pairingRequired,
  setPairingRequired,
 };
}

type UseWorkspaceStateOptions = {
 authError: string;
};

export function useWorkspaceState({ authError }: UseWorkspaceStateOptions) {
 const [w, setW] = useState<Workspace>(),
  [error, setError] = useState(authError),
  [connected, setConnected] = useState(false),
  [busy, setBusy] = useState(false);
 return {
  w,
  setW,
  error,
  setError,
  connected,
  setConnected,
  busy,
  setBusy,
 };
}

export function useWorkspaceFeedState() {
 const [workspaceError, setWorkspaceError] = useState('');
 const [workspaceUpdating, setWorkspaceUpdating] = useState(false);
 const workspaceFeed = useRef<ReturnType<typeof startWorkspaceFeed> | undefined>(undefined);
 function refreshWorkspace() {
  return workspaceFeed.current?.refresh() ?? Promise.reject(Error('Workspace connection unavailable'));
 }
 return {
  workspaceError,
  setWorkspaceError,
  workspaceUpdating,
  setWorkspaceUpdating,
  workspaceFeed,
  refreshWorkspace,
 };
}

type UseWorkspaceFeedOptions = {
 authError: string;
 offerRemember: boolean;
 setPairingRequired: React.Dispatch<React.SetStateAction<boolean>>;
 setW: React.Dispatch<React.SetStateAction<Workspace | undefined>>;
 setError: React.Dispatch<React.SetStateAction<string>>;
 setConnected: React.Dispatch<React.SetStateAction<boolean>>;
 scope: React.RefObject<string>;
 selectedRef: React.RefObject<string>;
 retry: number;
 setWorkspaceError: React.Dispatch<React.SetStateAction<string>>;
 setWorkspaceUpdating: React.Dispatch<React.SetStateAction<boolean>>;
 workspaceFeed: React.RefObject<{ refresh: () => Promise<Workspace>; close(): void } | undefined>;
 sendFlight: React.RefObject<{ id: string; controller: AbortController; reconciled: boolean } | undefined>;
 sendError: React.RefObject<{ id: string; message: string } | undefined>;
 denied: React.RefObject<boolean>;
 choose: (next: Workspace, id: string, preserveHistory?: boolean) => boolean;
 refreshPending: () => void;
 acknowledge: (p: PendingCommand, accepted: Receipt, owner?: string) => void;
 reconcileRecovery: (next: Workspace) => void;
};

export function useWorkspaceFeed({
 authError,
 offerRemember,
 setPairingRequired,
 setW,
 setError,
 setConnected,
 scope,
 selectedRef,
 retry,
 setWorkspaceError,
 setWorkspaceUpdating,
 workspaceFeed,
 sendFlight,
 sendError,
 denied,
 choose,
 refreshPending,
 acknowledge,
 reconcileRecovery,
}: UseWorkspaceFeedOptions) {
 useEffect(() => {
  if (authError && !retry) return;
  const feed = startWorkspaceFeed({
   recheckAdmissionOnDisconnect: location.protocol === 'https:',
   denied: () => denied.current,
   updating: setWorkspaceUpdating,
   stale: (e, message) => {
    setConnected(false);
    if (e instanceof HttpError && (e.status === 403 || e.status === 401)) {
     denied.current = true;
     if (location.protocol === 'http:') {
      message += ' Run deck open on the host with the same state directory to sign in again.';
     }
     if (location.protocol === 'https:' && (!offerRemember || e.status === 401)) setPairingRequired(true);
    }
    setWorkspaceError(message);
   },
   resumed: () => {
    setConnected(true);
    setWorkspaceError('');
   },
   accept: (next) => {
    if (!next.sessions.some((s) => s.id === selectedRef.current)) {
     const remembered = load(`host.${next.host_id}.selected`);
     choose(
      next,
      next.sessions.find((s) => s.id === remembered)?.id ||
       next.sessions.find((s) => s.project?.id === next.initial_project)?.id ||
       next.session,
      true,
     );
    }
    setW(next);
    setConnected(true);
    setWorkspaceError('');
    for (const p of pendingCommands(localStorage, scope.current, selectedRef.current)) {
     const accepted = next.receipts.find((r) => r.id === p.id && r.session === selectedRef.current);
     if (!accepted) continue;
     acknowledge(p, accepted);
     observeCommandReceipt(accepted, 'workspace');
     const flight = sendFlight.current;
     if (flight?.id === p.id) {
      flight.reconciled = true;
      flight.controller.abort();
     }
     const failed = sendError.current;
     if (failed?.id === p.id) {
      setError((current) => (current === failed.message ? '' : current));
      sendError.current = undefined;
     }
    }
    for (const r of next.receipts) {
     if (r.first_output_ms !== null) observeCommandReceipt(r, 'workspace');
    }
    refreshPending();
    reconcileRecovery(next);
   },
  });
  workspaceFeed.current = feed;
  setWorkspaceUpdating(false);
  void feed.refresh().catch(() => {});
  return () => {
   workspaceFeed.current = undefined;
   feed.close();
  };
 }, [retry]);
}

type WorkspaceNoticeProps = {
 authError: string;
 pairingRequired: boolean;
 setPairingRequired: React.Dispatch<React.SetStateAction<boolean>>;
 error: string;
 setError: React.Dispatch<React.SetStateAction<string>>;
 setRetry: React.Dispatch<React.SetStateAction<number>>;
 workspaceError: string;
 setWorkspaceError: React.Dispatch<React.SetStateAction<string>>;
 workspaceUpdating: boolean;
 denied: React.RefObject<boolean>;
};

export function WorkspaceNotice({
 authError,
 pairingRequired,
 setPairingRequired,
 error,
 setError,
 setRetry,
 workspaceError,
 setWorkspaceError,
 workspaceUpdating,
 denied,
}: WorkspaceNoticeProps) {
 const rejectedImage = !workspaceError && isImageRejection(error);
 return (
  <div className="workspace-notice">
   {pairingRequired && (
    <PairingCodeForm
     onPaired={() => {
      setPairingRequired(false);
      setError('');
      setWorkspaceError('');
      denied.current = false;
      setRetry((v) => v + 1);
     }}
    />
   )}
   <div role="status">
    {workspaceUpdating && !workspaceError && <p className="workspace-notice-card">Updating sessions…</p>}
   </div>
   {(workspaceError || error) && (
    <div className="error app-error workspace-notice-card">
     <div role="alert">{workspaceError || error}</div>
     <div className="workspace-notice-actions">
      <button
       className="quiet"
       onClick={() => {
        if (workspaceError) setWorkspaceError('');
        else setError('');
        if (!rejectedImage && !denied.current) setRetry((v) => v + 1);
       }}
      >
       Dismiss
      </button>
      {!rejectedImage && <button
       className="quiet"
       onClick={() => {
        if (error === authError) setError('');
        denied.current = false;
        setRetry((v) => v + 1);
       }}
      >
       Reconnect
      </button>}
     </div>
    </div>
   )}
  </div>
 );
}
