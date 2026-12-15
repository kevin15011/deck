import {afterEach, beforeEach, expect, spyOn, test} from 'bun:test';
import {chromium} from 'playwright';
import {redeemPairingCode, remoteStatusPollDelay} from './remote-access';

let fetchMock: ReturnType<typeof spyOn<typeof globalThis, 'fetch'>>;
beforeEach(() => {fetchMock = spyOn(globalThis, 'fetch');});
afterEach(() => fetchMock.mockRestore());

test('redeems all eight digits as a string, preserving a leading zero', async () => {
 fetchMock.mockResolvedValueOnce(Response.json({ok: true}));
 const signal = new AbortController().signal;
 await redeemPairingCode('0123 4567', signal);
 expect(fetchMock.mock.calls[0]).toEqual(['/pair', {
  method: 'POST', signal, headers: {'Content-Type': 'application/json'},
  body: '{"code":"01234567"}',
 }]);
});

test('rejects malformed codes before contacting the host', async () => {
 for (const code of ['1234567', '123456789', '0123 567', '0123456a']) {
  await expect(redeemPairingCode(code)).rejects.toThrow('8-digit');
 }
 expect(fetchMock).not.toHaveBeenCalled();
});

test('a rejected pairing reports the host error and leaves the code available for retry', async () => {
 fetchMock.mockResolvedValueOnce(Response.json({code: 'pairing-invalid', message: 'Pairing is invalid or expired'}, {status: 401}));
 await expect(redeemPairingCode('01234567')).rejects.toThrow(/Generate new code.*computer/);
 fetchMock.mockResolvedValueOnce(Response.json({ok: true}));
 await redeemPairingCode('00000001');
 expect(fetchMock.mock.calls[1]?.[1]?.body).toBe('{"code":"00000001"}');
});

test('polls enabled non-ready phases with increasing, bounded delays', () => {
 for (const phase of ['starting', 'unreachable', 'drifted', 'portConflict', 'probeUnknown',
  'cleanupPending', 'verifying', 'waiting', 'futurePhase']) {
  const first = remoteStatusPollDelay(true, phase, 0)!;
  const next = remoteStatusPollDelay(true, phase, 1)!;
  const capped = remoteStatusPollDelay(true, phase, 10)!;
  expect(first).toBeGreaterThan(0);
  expect(next).toBeGreaterThan(first);
  expect(capped).toBeLessThanOrEqual(15_000);
  expect(remoteStatusPollDelay(true, phase, 20)).toBe(capped);
 }
 expect(remoteStatusPollDelay(true, 'ready', 0)).toBeUndefined();
 expect(remoteStatusPollDelay(false, 'starting', 0)).toBeUndefined();
});

test('offers the default HTTPS port only when enabled on an available alternate port', async () => {
 const bundle = await Bun.build({
  entrypoints: ['./remote-access-fixture.tsx'],
  files: {'./remote-access-fixture.tsx': `
   import React from 'react';
   import {createRoot} from 'react-dom/client';
   import {ConnectPhoneSettings} from './frontend/src/remote-access';
   createRoot(document.getElementById('root')).render(<ConnectPhoneSettings/>);
  `},
  target: 'browser',
 });
 const script = await bundle.outputs[0].text();
 const browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
 try {
  const page = await browser.newPage();
  await page.route('http://deck.test/', route => route.fulfill({
   contentType: 'text/html',
   body: '<div id="root"></div><script type="module" src="/fixture.js"></script>',
  }));
  await page.route('**/fixture.js', route => route.fulfill({contentType: 'text/javascript', body: script}));
  await page.route('**/api/remote-access/devices', route => route.fulfill({json: {devices: []}}));
  let update: unknown;
  let status = {revision: 12, desiredEnabled: true, mode: 'managed', phase: 'ready',
   publicPort: 8443, defaultPortAvailable: false, verifiedAt: Date.now()};
  await page.route('**/api/remote-access', route => {
   if (route.request().method() === 'PUT') {
    update = route.request().postDataJSON();
    status = {...status, publicPort: 443, defaultPortAvailable: false};
   }
   return route.fulfill({json: status});
  });
  await page.goto('http://deck.test/');
  const recheck = page.getByRole('button', {name: 'Re-check'});
  const useDefault = page.getByRole('button', {name: 'Use default port 443'});
  await page.waitForFunction(() => [...document.querySelectorAll('button')].some(button =>
   button.textContent === 'Re-check' && !button.disabled));
  expect(await useDefault.count()).toBe(0);

  async function refresh(next: Partial<typeof status>){
   status = {...status, ...next};
   const response = page.waitForResponse('**/api/remote-access');
   await recheck.click();
   await response;
   await page.waitForFunction(() => [...document.querySelectorAll('button')].some(button =>
    button.textContent === 'Re-check' && !button.disabled));
  }

  await refresh({defaultPortAvailable: true, publicPort: 443});
  expect(await useDefault.count()).toBe(0);
  await refresh({publicPort: 8443, desiredEnabled: false});
  expect(await useDefault.count()).toBe(0);
  await refresh({desiredEnabled: true});
  expect(await useDefault.count()).toBe(1);
  const response = page.waitForResponse(response => response.request().method() === 'PUT');
  await useDefault.click();
  await response;
  expect(update).toEqual({enabled: true, expectedRevision: 12, publicPort: 443});
  await useDefault.waitFor({state: 'hidden'});
 } finally {
  await browser.close();
 }
});
