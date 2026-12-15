import React, {useEffect, useRef, useState} from 'react';
import {hostRequest, HttpError} from './api';
import {copyText} from './clipboard';

const endpoint = '/api/remote-access';
const devicesEndpoint = endpoint + '/devices';
type RemoteStatus = {
 revision: number;
 desiredEnabled: boolean;
 mode: 'managed' | 'manual';
 phase: string;
 origin: string | null;
 observedOrigin?: string;
 verifiedAt: number | null;
 step: string | null;
 shell?: string;
 command?: string;
 manualCommand?: string;
 alternatePort?: number;
 publicPort: number | null;
 defaultPortAvailable?: boolean;
 actionUrl?: string;
};
type Pairing = {url: string; code: string; expiresAt: number; qrSvgDataUrl: string};
type OpenPairing = Pairing & {initialDeviceIds: Set<string>};
type Device = {id: string; name: string; expiresAt: string; revokedAt: string | null};

function activeRemoteDevices(devices: Device[]){
 return devices.filter(device => !device.revokedAt && Date.parse(device.expiresAt) > Date.now());
}

async function getDevices(signal: AbortSignal){
 const next = await hostRequest('GET', devicesEndpoint, undefined, signal) as {devices: Device[]};
 if (!Array.isArray(next?.devices) || !next.devices.every(device => typeof device?.id === 'string' && typeof device.name === 'string' && typeof device.expiresAt === 'string')) {
  throw Error('Paired device status is unavailable.');
 }
 return next.devices;
}

export function remoteStatusPollDelay(enabled: boolean, phase: string | undefined, attempt: number){
 if (!enabled || phase === 'ready') return;
 return 1500 * 2 ** Math.min(attempt, 3);
}

export function ConnectPhoneSettings(){
 const [status, setStatus] = useState<RemoteStatus>();
 const [devices, setDevices] = useState<Device[]>([]);
 const [pairing, setPairing] = useState<OpenPairing>();
 const [paired, setPaired] = useState(false);
 const [pending, setPending] = useState(true);
 const [error, setError] = useState('');
 const [copied, setCopied] = useState('');
 const lifetime = useRef<AbortController>(null);
 const working = useRef(false);
 const ready = status?.phase === 'ready' && status.verifiedAt != null;
 const [pollAttempt, setPollAttempt] = useState(0);
 const {desiredEnabled, phase} = status ?? {};
 const canEnable = !status?.desiredEnabled && (status?.phase === 'available' ||
  (status?.phase === 'disabled' && status.mode === 'manual'));
 const activeDevices = activeRemoteDevices(devices);

 async function refreshStatus(signal: AbortSignal){
  const next = await hostRequest('GET', endpoint, undefined, signal) as RemoteStatus;
  if (signal.aborted) return;
  setStatus(next);
  if (next.phase !== 'ready' || next.verifiedAt == null) {
   setPairing(undefined);
   setPaired(false);
  }
 }

 async function refreshDevices(signal: AbortSignal){
  const next = await getDevices(signal);
  if (!signal.aborted) setDevices(next);
 }

 async function run(action: (signal: AbortSignal) => Promise<void>){
  const signal = lifetime.current?.signal;
  if (!signal || signal.aborted || working.current) return;
  working.current = true;
  setPending(true);
  setError('');
  setCopied('');
  try {await action(signal);}
  catch (e) {if (!signal.aborted) setError((e as Error).message);}
  finally {
   if (!signal.aborted) {
    working.current = false;
    setPending(false);
   }
  }
 }

 function recheck(){
  return run(async signal => {
   const results = await Promise.allSettled([refreshStatus(signal), refreshDevices(signal)]);
   for (const result of results) if (result.status === 'rejected') throw result.reason;
  });
 }

 useEffect(() => {
  const controller = new AbortController();
  lifetime.current = controller;
  working.current = false;
  void recheck();
  return () => controller.abort();
 }, []);
 useEffect(() => {
  const delay = remoteStatusPollDelay(desiredEnabled ?? false, phase, pollAttempt);
  if (delay === undefined){
   if (pollAttempt !== 0) setPollAttempt(0);
   return;
  }
  if (pending) return;
  const timer = setTimeout(() => {
   setPollAttempt(attempt => attempt + 1);
   void run(refreshStatus);
  }, delay);
  return () => clearTimeout(timer);
 }, [desiredEnabled, phase, pending, pollAttempt]);
 useEffect(() => {
  if (!ready || !pairing) return;
  const {initialDeviceIds, expiresAt} = pairing;
  const controller = new AbortController();
  const {signal} = controller;
  let pollTimer = setTimeout(poll, 2500);
  const expiryTimer = setTimeout(() => {
   controller.abort();
   setPairing(undefined);
   setCopied('');
  }, Math.max(0, expiresAt - Date.now()));

  async function poll(){
   try {
    const next = await getDevices(signal);
    if (signal.aborted) return;
    if (activeRemoteDevices(next).some(device => !initialDeviceIds.has(device.id))){
     controller.abort();
     setDevices(next);
     setPairing(undefined);
     setCopied('');
     setPaired(true);
     return;
    }
   } catch {
    // A later poll can recover from a transient connection failure.
   }
   if (!signal.aborted) pollTimer = setTimeout(poll, 2500);
  }

  return () => {
   controller.abort();
   clearTimeout(pollTimer);
   clearTimeout(expiryTimer);
  };
 }, [ready, pairing]);

 function update(enabled: boolean, options?: {mode?: 'manual'; publicPort?: number; confirmIdentity?: boolean}){
  if (!status) return;
  return run(async signal => {
   setPairing(undefined);
   setPaired(false);
   const next = await hostRequest('PUT', endpoint, {enabled, expectedRevision: status.revision, ...options}, signal) as RemoteStatus;
   if (signal.aborted) return;
   setStatus(next);
   await refreshStatus(signal);
  });
 }

 function pair(){
  return run(async signal => {
   setPairing(undefined);
   setPaired(false);
   const currentDevices = await getDevices(signal);
   if (signal.aborted) return;
   setDevices(currentDevices);
   const initialDeviceIds = new Set(activeRemoteDevices(currentDevices).map(device => device.id));
   const next = await hostRequest('POST', endpoint + '/pairings', undefined, signal) as Pairing;
   const url = new URL(next?.url);
   if (url.protocol !== 'https:' || !/^[0-9]{8}$/.test(next.code) ||
       !Number.isFinite(new Date(next.expiresAt).getTime()) || next.expiresAt <= Date.now() ||
       !next.qrSvgDataUrl?.startsWith('data:image/svg+xml;')) {
    throw Error('Deck returned an invalid or expired pairing.');
   }
   if (!signal.aborted) setPairing({...next, initialDeviceIds});
  });
 }

 function copy(value: string, label: string){
  void run(async signal => {
   await copyText(value);
   if (!signal.aborted) setCopied(label + ' copied.');
  });
 }

 const address = ready ? status.origin : null;
 const step = status?.step;
 const shellNames: Record<string, string> = {powershell: 'PowerShell', wsl: 'WSL', linux: 'Linux', macos: 'macOS'};
 const shell = status?.shell ? (shellNames[status.shell.toLowerCase()] ?? status.shell)
  : status?.actionUrl?.startsWith('https://login.tailscale.com/admin/') ? 'Admin console' : undefined;
 const statusLabel = ready ? 'Connected'
  : !status ? pending ? 'Checking…' : 'Status unavailable'
  : phase === 'portConflict' || phase === 'funnelConflict' ? 'Port conflict'
  : phase === 'starting' || phase === 'verifying' ? 'Checking…'
  : phase === 'disabled' || phase === 'available' ? 'Off' : 'Setup needed';

 return <section className="settings-card remote-access-card" data-setting-id="connect-phone" aria-labelledby="connect-phone-heading">
  <header className="remote-access-section remote-access-row">
   <div>
    <div className="remote-access-actions">
     <h3 id="connect-phone-heading">Connect phone</h3>
     <span className="remote-access-badge" data-connected={ready}>{statusLabel}</span>
    </div>
    <p>Open this Deck workspace on your phone with Tailscale.</p>
   </div>
   <div className="remote-access-actions">
    {ready && (!paired || pairing) && <button type="button" className="settings-primary" disabled={pending} onClick={() => void pair()}>
     {pairing ? 'Generate new code' : 'Pair phone'}
    </button>}
    {pairing && <button type="button" className="quiet" onClick={() => {
     setPairing(undefined);
     setCopied('');
    }}>Hide</button>}
   </div>
  </header>
  {address && <div className="remote-access-section remote-access-row">
   <div><strong>Workspace address</strong><p><code className="remote-access-address">{address}</code></p></div>
   <button type="button" className="quiet" disabled={pending} onClick={() => copy(address, 'Address')}>Copy address</button>
  </div>}
  <div className="remote-access-section">
   <div className={step ? 'remote-access-callout' : undefined}>
    {step && <>
     {shell && <span className="remote-access-badge">{shell}</span>}
     <p>{step}</p>
     {status.command && <div className="remote-access-command remote-access-row">
      <code>{status.command}</code>
      <button type="button" className="quiet" disabled={pending} aria-label="Copy command" onClick={() => copy(status.command!, 'Command')}>Copy</button>
     </div>}
     {status.manualCommand && <div className="remote-access-command remote-access-row">
      <code>{status.manualCommand}</code>
      <button type="button" className="quiet" disabled={pending} aria-label="Copy manual command" onClick={() => copy(status.manualCommand!, 'Manual command')}>Copy</button>
     </div>}
    </>}
    <div className="remote-access-actions">
     {status?.actionUrl?.startsWith('https://') && <a href={status.actionUrl} target="_blank" rel="noreferrer">Open Tailscale</a>}
     <button type="button" className="quiet" disabled={pending} onClick={() => void recheck()}>Re-check</button>
     {status?.manualCommand && <button type="button" className="quiet" disabled={pending} onClick={() => void update(true, {mode:'manual'})}>Use manual mode</button>}
     {status?.alternatePort && <button type="button" disabled={pending} onClick={() => void update(true, {publicPort: status.alternatePort})}>Use port {status.alternatePort}</button>}
     {status?.desiredEnabled && status.publicPort != null && status.publicPort !== 443 && status.defaultPortAvailable && <button type="button" disabled={pending} onClick={() => void update(true, {publicPort: 443})}>Use default port 443</button>}
     {status?.observedOrigin && status.desiredEnabled && <button type="button" disabled={pending} onClick={() => void update(true, {confirmIdentity: true})}>Confirm {status.observedOrigin}</button>}
     {canEnable && <button type="button" disabled={pending} onClick={() => void update(true)}>Enable</button>}
     {status?.desiredEnabled && <button type="button" className="quiet" disabled={pending} onClick={() => void update(false)}>Disable</button>}
    </div>
   </div>
  </div>
  {ready && pairing && <section className="remote-access-section" aria-labelledby="phone-pairing-heading">
   <div className="remote-access-callout remote-access-pairing">
    <img className="remote-access-qr" src={pairing.qrSvgDataUrl} alt="Phone pairing QR code" width="224" height="224"/>
    <div className="remote-access-pairing-details">
     <h4 id="phone-pairing-heading">Pairing code</h4>
     <code className="remote-access-code">{pairing.code.slice(0, 4)} {pairing.code.slice(4)}</code>
     <p>The QR and 8-digit code are single-use for one browser. Expires at <time dateTime={new Date(pairing.expiresAt).toISOString()}>{new Date(pairing.expiresAt).toLocaleTimeString()}</time>.</p>
     <div className="remote-access-actions">
      <button type="button" className="settings-primary" disabled={pending} onClick={() => void pair()}>Generate new code</button>
      <button type="button" className="quiet" disabled={pending} onClick={() => copy(pairing.code, 'Pairing code')}>Copy code</button>
     </div>
     <p>Connect your phone to the same tailnet in the Tailscale app. Scan the QR code, or open the workspace address and enter the code.</p>
    </div>
   </div>
  </section>}
  {ready && paired && <div className="remote-access-section">
   <div className="remote-access-callout remote-access-row">
    <div role="status"><strong>Device paired!</strong><p>Generate a fresh code for each additional browser.</p></div>
    <div className="remote-access-actions">
     <button type="button" className="settings-primary" disabled={pending} onClick={() => void pair()}>Pair another device</button>
     <button type="button" className="quiet" onClick={() => setPaired(false)}>Done</button>
    </div>
   </div>
  </div>}
  {status && <section className="remote-access-section remote-access-devices" aria-label="Paired devices">
   <div className="remote-access-actions"><h4>Paired devices</h4><span className="remote-access-badge">{activeDevices.length}</span></div>
   {!activeDevices.length && <p>No paired devices.</p>}
   {activeDevices.map(device => <div className="remote-access-row remote-access-device" key={device.id}>
    <div><strong>{device.name}</strong><p>Expires {new Date(device.expiresAt).toLocaleDateString()}</p></div>
    <button type="button" className="quiet settings-danger" disabled={pending} aria-label={`Revoke ${device.name}`} onClick={() => void run(async signal => {
     await hostRequest('DELETE', devicesEndpoint + '/' + encodeURIComponent(device.id), undefined, signal);
     await refreshDevices(signal);
    })}>Revoke</button>
   </div>)}
  </section>}
  {(error || copied) && <div className="remote-access-section">
   {error && <p className="error" role="alert">{error}</p>}
   {copied && <p role="status">{copied}</p>}
  </div>}
 </section>;
}

function normalizePairingCode(value: string){
 return value.replace(/[\s-]/g, '');
}

export async function redeemPairingCode(input: string, signal?: AbortSignal){
 const code = normalizePairingCode(input);
 if (!/^[0-9]{8}$/.test(code)) throw Error('Enter the 8-digit pairing code.');
 try {
  const response = await hostRequest('POST', '/pair', {code}, signal) as {ok?: boolean};
  if (response?.ok !== true) throw Error('Deck could not confirm pairing. Try again.');
 } catch (error) {
  if (error instanceof HttpError && (error.status === 401 ||
      (error.problem as {code?: string} | null)?.code === 'pairing-invalid')) {
   throw Error('This code is invalid, expired, or was already used. Click “Generate new code” on your computer and try again.');
  }
  throw error;
 }
}

export function PairingCodeForm({onPaired}: {onPaired: () => void}){
 const [code, setCode] = useState('');
 const [pending, setPending] = useState(false);
 const [error, setError] = useState('');
 const submission = useRef<AbortController>(null);
 useEffect(() => () => submission.current?.abort(), []);

 async function submit(event: React.FormEvent<HTMLFormElement>){
  event.preventDefault();
  if (submission.current) return;
  const controller = new AbortController();
  submission.current = controller;
  setPending(true);
  setError('');
  try {
   await redeemPairingCode(code, controller.signal);
   if (!controller.signal.aborted) onPaired();
  } catch (e) {
   if (!controller.signal.aborted) setError((e as Error).message);
  } finally {
   if (!controller.signal.aborted) {
    submission.current = null;
    setPending(false);
   }
  }
 }

 return <form className="workspace-notice-card remote-access-form" onSubmit={submit} aria-labelledby="pairing-code-heading">
  <h2 id="pairing-code-heading">Enter pairing code</h2>
  <p>On your computer, open Settings → Application → Connect phone to get a code.</p>
  <label htmlFor="pairing-code">8-digit pairing code</label>
  <div className="remote-access-actions"><input id="pairing-code" name="code" type="text" size={10} inputMode="numeric" autoComplete="one-time-code" pattern="[0-9]{8}" required value={code} disabled={pending} onChange={event => setCode(normalizePairingCode(event.currentTarget.value))}/>
  <button type="submit" disabled={pending}>{pending ? 'Pairing…' : 'Pair device'}</button></div>
  {error && <p className="error" role="alert">{error}</p>}
 </form>;
}
