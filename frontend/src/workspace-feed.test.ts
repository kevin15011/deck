import {expect, test} from 'bun:test';
import {API} from './api';
import {startWorkspaceFeed} from './workspace-feed';

test('resync backs off until a heartbeat or valid delta confirms replay', async () => {
 const epoch = 'a'.repeat(32);
 const snapshot = {
  api: API, host_id: 'host', session: 's', project: '/fixture', runner: 'codex',
  queue_paused: false, steering_unavailable: '', availability: null, team_availability: null,
  sessions: [{id: 's', title: 'Test', native: null}], receipts: [], tasks: [],
 };
 let requests = 0;
 let stream: Stream;
 class Stream extends EventTarget {
  constructor() { super(); stream = this; }
  close() {}
 }
 const timers = new Map<() => void, number>();
 const browser = {
  window: new EventTarget(), document: new EventTarget(), navigator: {onLine: true},
  EventSource: Stream,
  fetch: async () => {
   requests++;
   return Response.json(snapshot, {headers: {'x-deck-workspace-cursor': epoch + ':0'}});
  },
  setTimeout: (run: () => void, ms: number) => { timers.set(run, ms); return run; },
  clearTimeout: (run: () => void) => timers.delete(run),
  requestAnimationFrame: (paint: () => void) => { paint(); return 1; },
  cancelAnimationFrame: () => {},
 };
 const restore = Object.getOwnPropertyDescriptors(globalThis);
 let feed: ReturnType<typeof startWorkspaceFeed> | undefined;
 try {
  for (const [key, value] of Object.entries(browser)) {
   Object.defineProperty(globalThis, key, {value, configurable: true, writable: true});
  }
  const client = feed = startWorkspaceFeed({
   denied: () => false, accept() {}, resumed() {}, updating() {}, stale() {},
  });
  await client.refresh();
  async function resync(wait: number) {
   const before = requests;
   stream.dispatchEvent(new Event('resync'));
   if (wait) {
    expect(requests).toBe(before);
    expect([...timers.values()]).toEqual([wait]);
    const run = [...timers.keys()][0];
    timers.delete(run);
    run();
   }
   expect(requests).toBe(before + 1);
   await client.refresh(); // Join the bootstrap already started by the feed.
  }
  await resync(0);
  await resync(500);
  await resync(1000);
  stream!.dispatchEvent(new Event('heartbeat'));
  await resync(0);
  await resync(500);
  stream!.dispatchEvent(Object.assign(new Event('delta'), {
   lastEventId: epoch + ':1',
   data: JSON.stringify({fields: {queue_paused: true}, removed: [], collections: {}}),
  }));
  await resync(0);
  await resync(500);
 } finally {
  feed?.close();
  for (const key of Object.keys(browser)) {
   if (restore[key]) Object.defineProperty(globalThis, key, restore[key]);
   else Reflect.deleteProperty(globalThis, key);
  }
 }
});
