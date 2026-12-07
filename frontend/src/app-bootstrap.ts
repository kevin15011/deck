import { request } from './api';
import { readPreference, resolveTheme, resolveFont } from './preferences';

export async function bootstrapApp() {
 // Fragment capabilities are consumed once and removed before application rendering.
 addEventListener('hashchange', () => {
  if (location.hash) location.reload();
 });
 document.documentElement.dataset.theme = resolveTheme(readPreference('theme'));
 document.documentElement.dataset.font = resolveFont(readPreference('font'));
 const capability = location.hash.slice(1);
 history.replaceState(null, '', location.pathname + location.search);
 const pairingLink = capability.startsWith('pair=');
 let authError = '';
 if (capability) {
  try {
   if (pairingLink) await request('POST', '/pair', { token: capability.slice(5) });
   else {
    const response = await fetch('/auth', {
     method: 'POST',
     headers: { 'Content-Type': 'text/plain' },
     body: capability,
    });
    if (!response.ok) {
     const problem: unknown = await response.json();
     if (
      typeof problem === 'object' &&
      problem !== null &&
      'message' in problem &&
      typeof problem.message === 'string'
     )
      authError = problem.message;
     else throw Error();
    }
   }
  } catch (e) {
   authError = pairingLink
    ? (e as Error).message
    : 'Launch authentication could not reach this host. Your saved draft and unresolved identity are retained. In the terminal that started this host, use its Open/reopen command with the exact state directory; if stopped, restart that host first.';
  }
 }
 if (!capability && location.protocol === 'https:') {
  try {
   await fetch('/api/local-access', {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify({ name: 'Browser' }),
   });
  } catch {
   /* Normal workspace admission reports unavailable access. */
  }
 }
 if ('serviceWorker' in navigator && window.isSecureContext)
  void navigator.serviceWorker.register('/service-worker.js', { scope: '/' }).catch(() => {});
 return {
  authError,
  offerRemember: !!capability && !pairingLink && !authError,
  pairingFailed: pairingLink && !!authError,
 };
}
