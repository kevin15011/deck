import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser, type Locator, type Page} from 'playwright';
import {API, type Workspace} from './api';

const project = {id: 'project', root: '/fixture/project', identity: null};
const session = {id: 'session', title: 'Selected session', project, native: null};
const otherSession = {id: 'other-session', title: 'Other session', project, native: null};
const workspace: Workspace = {
 api: API, host_id: 'host', session: session.id, project: project.root, projects: [project],
 runner: 'codex', availability: null, team_availability: null, trusted: false,
 sessions: [session], receipts: [], tasks: [], queue_paused: false, steering_unavailable: '',
};
let browser: Browser;
let server: ReturnType<typeof Bun.serve>;

function openNotification(page: Page, id: string) {
 return page.evaluate(sessionId => {
  const channel = new MessageChannel();
  return new Promise<boolean>(resolve => {
   channel.port1.onmessage = event => {
    channel.port1.close();
    resolve(event.data?.opened === true);
   };
   navigator.serviceWorker.dispatchEvent(new MessageEvent('message', {
    data: {type: 'deck.open-session', sessionId}, ports: [channel.port2],
   }));
  });
 }, id);
}

beforeAll(async () => {
 const bundle = await Bun.build({
  entrypoints: ['./frontend/src/app.tsx'],
  naming: {entry: 'app.[ext]'},
  target: 'browser',
  minify: true,
  external: ['/fonts/*'],
  define: {'process.env.NODE_ENV': '"production"'},
 });
 const assets = new Map(bundle.outputs.map(asset => ['/' + asset.path.split('/').at(-1), asset]));
 const html = await Bun.file('frontend/index.html').text();
 server = Bun.serve({hostname: '127.0.0.1', port: 0, idleTimeout: 0, fetch(request) {
  const path = new URL(request.url).pathname;
  const asset = assets.get(path);
  if (asset) return new Response(asset);
  switch (path) {
   case '/': return new Response(html, {headers: {'Content-Type': 'text/html'}});
   case '/api/workspace':
    return Response.json(workspace, {headers: {'x-deck-workspace-cursor': '0'.repeat(32) + ':1'}});
   case '/api/workspace/events': {
    const heartbeat = new TextEncoder().encode('event: heartbeat\ndata: {}\n\n');
    let timer: ReturnType<typeof setInterval>;
    return new Response(new ReadableStream({
     start(controller) {
      controller.enqueue(heartbeat);
      timer = setInterval(() => controller.enqueue(heartbeat), 1000);
     },
     cancel() {clearInterval(timer);},
    }), {headers: {'Content-Type': 'text/event-stream'}});
   }
   case '/api/sidebar': return Response.json({projects: {}, sessions: {}});
   case '/api/history/projects': return Response.json({projects: [], issues: []});
   case '/api/terminals': return Response.json({terminals: []});
   case '/api/replies': return Response.json({replies: []});
   case '/api/push/presence': return Response.json({});
   default: return new Response(null, {status: 404});
  }
 }});
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});

afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});

async function activate(button: Locator) {
 await button.evaluate(element => (element as HTMLButtonElement).click());
}

test('a selected mobile session keeps its unread reply while terminals hide the chat', async () => {
 const page = await browser.newPage({viewport: {width: 390, height: 844}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(8000);
 const replyArrived = Promise.withResolvers<void>();
 try {
  await page.route('**/api/replies', async route => {
   await replyArrived.promise;
   await route.fulfill({json: {replies: [{sessionId: session.id, completedSeq: 7}]}});
  });
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const conversation = page.getByRole('main', {name: 'Conversation'});
  const workspaceNav = page.getByRole('navigation', {name: 'Workspace'});
  await activate(workspaceNav.getByRole('button', {name: /^Terminals/, disabled: false}));
  await page.getByText('No open terminals.').waitFor();
  await conversation.waitFor({state: 'hidden'});

  // Mobile navigation changes what the user can read without releasing conversation push presence.
  const lease = page.waitForRequest(request => new URL(request.url()).pathname === '/api/push/presence');
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  expect((await lease).postDataJSON()).toMatchObject({sessionId: session.id, terminalScope: project.id});
  const replyList = page.waitForResponse(response => new URL(response.url()).pathname === '/api/replies');
  replyArrived.resolve();
  await replyList;
  await page.getByLabel(/Unread reply/).waitFor({state: 'attached'});

  const openProjects = page.getByRole('button', {name: 'Open projects and sessions'});
  await activate(openProjects);
  const row = page.getByRole('button', {name: session.title, exact: true});
  const unread = row.getByRole('img', {name: /Unread reply/});
  expect(await row.getAttribute('aria-current')).toBe('page');
  await unread.waitFor();
  await activate(page.getByRole('button', {name: 'Close project navigation'}));
  await activate(workspaceNav.getByRole('button', {name: 'Chat', exact: true}));
  await conversation.waitFor();
  await page.bringToFront();
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  await activate(openProjects);
  await row.waitFor();
  await unread.waitFor({state: 'hidden'});
 } finally {
  replyArrived.resolve();
  await page.close();
 }
}, 20000);

// Protects session drafts and view choices, including targeted notification navigation.
test('mobile view choice survives resizing and drafts follow the selected conversation', async () => {
 const page = await browser.newPage({viewport: {width: 390, height: 844}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(15000);
 try {
  await page.route(url => url.pathname === '/api/workspace', route => route.fulfill({
   json: {...workspace, sessions: [session, otherSession]},
   headers: {'x-deck-workspace-cursor': '0'.repeat(32) + ':1'},
  }));
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const conversation = page.getByRole('main', {name: 'Conversation'});
  const draft = conversation.getByRole('textbox', {name: 'Ask a read-only question'});
  const workspaceNav = page.getByRole('navigation', {name: 'Workspace'});
  await page.getByRole('button', {name: 'Session details'}).getByText(session.title, {exact: true}).waitFor();
  await draft.fill('Keep this draft in the selected session');
  await activate(workspaceNav.getByRole('button', {name: /^Terminals/, disabled: false}));
  await conversation.waitFor({state: 'hidden'});

  const currentView = workspaceNav.locator('[aria-current="page"]');
  await page.setViewportSize({width: 1440, height: 900});
  await conversation.waitFor();
  expect(await draft.inputValue()).toBe('Keep this draft in the selected session');
  await page.getByText('No open terminals.').waitFor();

  await page.setViewportSize({width: 390, height: 844});
  await workspaceNav.getByRole('button', {name: /^Terminals/}).and(currentView).waitFor();
  await conversation.waitFor({state: 'hidden'});
  const openProjects = page.getByRole('button', {name: 'Open projects and sessions'});
  await activate(openProjects);
  await activate(page.getByRole('button', {name: otherSession.title, exact: true}));
  await workspaceNav.getByRole('button', {name: 'Chat', exact: true}).and(currentView).waitFor();
  expect(await draft.inputValue()).toBe('');

  await activate(openProjects);
  await activate(page.getByRole('button', {name: session.title, exact: true}));
  await workspaceNav.getByRole('button', {name: /^Terminals/}).and(currentView).waitFor();
  await activate(openProjects);
  await activate(page.getByRole('button', {name: otherSession.title, exact: true}));
  const team = workspaceNav.getByRole('button', {name: /^Team/});
  await activate(team);
  await team.and(currentView).waitFor();
  expect(await openNotification(page, session.id)).toBe(true);
  expect(await conversation.isVisible()).toBe(true);
  expect(await draft.inputValue()).toBe('Keep this draft in the selected session');
  await activate(openProjects);
  await activate(page.getByRole('button', {name: otherSession.title, exact: true}));
  await team.and(currentView).waitFor();
 } finally {
  await page.close();
 }
}, 40000);

test('quota summaries report failed reads and refreshes until the next observation', async () => {
 const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(2000);
 try {
  let fail = false;
  const updatedAt = Date.now();
  const state = { runners: Object.fromEntries(['codex','claude','agy'].map(runnerId => [runnerId, {
   refreshing: false, refreshAfter: 0, snapshot: {runnerId, updatedAt, windows: [
    {id: 'seven-day', usedPercent: 15, resetsAt: updatedAt + 600000},
   ]},
  }])) };
  await page.route('**/api/quota', route => fail ? route.abort() : route.fulfill({json: state}));
  await page.route('**/api/quota/codex/refresh', route => route.abort());
  await page.goto(server.url.href, {waitUntil:'commit'});
  const summary = page.getByRole('button', {name:/Subscription usage, remaining quota/});
  const stale = page.getByRole('button', {name:/Subscription usage.*last reported quota/i});
  await summary.getByText('85%', {exact:true}).first().waitFor();
  expect(await stale.count()).toBe(0);
  await summary.click();
  await page.getByRole('button', {name:'Refresh Codex quota'}).click();
  await stale.waitFor();
  await page.keyboard.press('Escape');
  const poll = () => page.evaluate(() => document.dispatchEvent(new Event('visibilitychange')));
  const cached = page.waitForResponse('**/api/quota');
  await poll();
  await (await cached).finished();
  await page.evaluate(() => new Promise<void>(resolve => requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  expect(await stale.count()).toBe(1);
  state.runners.codex!.snapshot.updatedAt++;
  await poll();
  await stale.waitFor({state:'hidden'});
  fail = true;
  await poll();
  await stale.waitFor();
  await page.setViewportSize({width:390, height:844});
  await page.getByRole('button', {name:/Context.*Last reported/}).waitFor();
  fail = false;
  await poll();
  await page.getByRole('button', {name:/Context.*Quotas ✓/}).waitFor();
 } finally {
  await page.close();
 }
}, 15000);

test('desktop project terminals coexist with chat until host terminals replace the session body', async () => {
 const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(8000);
 try {
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const conversation = page.getByRole('main', {name: 'Conversation'});
  await conversation.waitFor();
  await activate(page.getByRole('button', {name: /^Project terminals · .* open/}));
  const emptyDock = page.getByText('No open terminals.');
  await emptyDock.waitFor();
  expect(await conversation.isVisible()).toBe(true);
  await activate(page.getByRole('button', {name: /^Terminals · .* open/}));
  await page.getByRole('heading', {name: 'Terminals', exact: true}).waitFor();
  await conversation.waitFor({state: 'hidden'});
  await activate(page.getByRole('button', {name: session.title, exact: true}));
  await conversation.waitFor();
  await emptyDock.waitFor();
 } finally {
  await page.close();
 }
}, 20000);

test('terminal position switches between bottom, right inspector tab and independent left panel without remounting or creating a shell', async () => {
 const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(8000);
 const createdTerminals: string[] = [];
 try {
  await page.route(url => url.pathname === '/api/workspace', route => route.fulfill({
   json: {...workspace, sessions: [session, otherSession]},
   headers: {'x-deck-workspace-cursor': '0'.repeat(32) + ':1'},
  }));
  await page.route('**/api/terminals', route => {
   if (route.request().method() === 'POST') createdTerminals.push(route.request().url());
   return route.fulfill({json: {terminals: []}});
  });
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const conversation = page.getByRole('main', {name: 'Conversation'});
  await conversation.waitFor();

  const selectPosition = async (label: 'Bottom' | 'Right' | 'Left') => {
   await activate(page.getByRole('button', {name: 'Settings', exact: true}));
   await activate(page.getByRole('button', {name: 'Chat', exact: true}));
   await page.getByRole('group', {name: 'Terminal position'}).getByRole('radio', {name: label}).check();
   await activate(page.getByRole('button', {name: 'Close settings', exact: true}));
  };

  // Changing preference alone never opens a terminal or creates a shell.
  await selectPosition('Right');
  expect(await page.locator('#session-terminal-dock').count()).toBe(0);
  await selectPosition('Left');
  expect(await page.locator('#session-terminal-dock').count()).toBe(0);
  await selectPosition('Bottom');
  expect(await page.locator('#session-terminal-dock').count()).toBe(0);
  expect(createdTerminals).toEqual([]);

  // Open at bottom and stamp the mounted TerminalView node to prove moves preserve identity.
  await activate(page.getByRole('button', {name: /^Project terminals · .* open/}));
  await page.locator('#session-terminal-dock .terminal-view').waitFor();
  await page.evaluate(() => {
   const view = document.querySelector('#session-terminal-dock .terminal-view');
   if (!view) throw new Error('Missing terminal view');
   (view as HTMLElement & {__deckTerminalNode?: string}).__deckTerminalNode = 'stable';
  });

  // Move to right: shares the workspace inspector via the Terminal tab next to Review.
  await selectPosition('Right');
  const inspector = page.locator('#session-inspector');
  const terminalTab = inspector.getByRole('tab', {name: 'Terminal', exact: true});
  await terminalTab.waitFor();
  expect(await terminalTab.getAttribute('aria-selected')).toBe('true');
  expect(await page.locator('#panel-terminal #session-terminal-dock .terminal-view').evaluate(
   el => (el as HTMLElement & {__deckTerminalNode?: string}).__deckTerminalNode,
  )).toBe('stable');

  // Keyboard navigation moves between Terminal and Review tabs inside the inspector.
  await terminalTab.focus();
  await terminalTab.press('ArrowLeft');
  expect(await inspector.getByRole('tab', {name: 'Review', exact: true}).getAttribute('aria-selected')).toBe('true');
  await inspector.getByRole('tab', {name: 'Review', exact: true}).press('ArrowRight');
  expect(await terminalTab.getAttribute('aria-selected')).toBe('true');

  // Move to left: independent side panel lets terminal, chat and Review stay open simultaneously.
  await selectPosition('Left');
  await page.locator('#session-terminal-left #session-terminal-dock .terminal-view').waitFor();
  expect(await page.locator('#session-terminal-left #session-terminal-dock .terminal-view').evaluate(
   el => (el as HTMLElement & {__deckTerminalNode?: string}).__deckTerminalNode,
  )).toBe('stable');
  // Leaving the right terminal restores Review, which was open before switching tabs.
  await inspector.getByRole('tab', {name: 'Review', exact: true, selected: true}).waitFor();
  expect(await page.getByRole('button', {name: 'Open Review', exact: true}).getAttribute('aria-expanded')).toBe('true');
  expect(await page.locator('#session-terminal-left').isVisible()).toBe(true);
  expect(await conversation.isVisible()).toBe(true);
  expect(await inspector.isVisible()).toBe(true);

  const widthDivider = page.getByRole('separator', {name: 'Terminal width'});
  const before = Number(await widthDivider.getAttribute('aria-valuenow'));
  await widthDivider.focus();
  await widthDivider.press('ArrowRight');
  expect(Number(await widthDivider.getAttribute('aria-valuenow'))).toBeGreaterThan(before);

  // Move back to bottom: still the same mounted node and zero shells created.
  await selectPosition('Bottom');
  expect(await page.locator('.session-panes > .terminal-dock #session-terminal-dock .terminal-view').evaluate(
   el => (el as HTMLElement & {__deckTerminalNode?: string}).__deckTerminalNode,
  )).toBe('stable');
  // The right-hand terminal hides Review in A. Neither its placement nor its
  // underlying tab should be replaced when B switches to a different layout.
  await selectPosition('Right');
  const choose = async (title: string) => {
   await activate(page.getByRole('button', {name: title, exact: true}));
   await page.getByRole('heading', {name: title, exact: true}).waitFor();
  };
  await choose(otherSession.title);
  await selectPosition('Left');
  await activate(page.getByRole('button', {name: /^Project terminals · .* open/}));
  await page.getByRole('separator', {name: 'Terminal width'}).waitFor();
  await activate(page.getByRole('button', {name: 'Settings', exact: true}));
  await activate(page.getByRole('button', {name: 'Chat', exact: true}));
  await page.getByRole('radio', {name: 'Full width'}).check();
  await activate(page.getByRole('button', {name: 'Close settings', exact: true}));
  await choose(session.title);
  await terminalTab.waitFor();
  expect(await terminalTab.getAttribute('aria-selected')).toBe('true');
  await selectPosition('Bottom');
  await inspector.getByRole('tab', {name: 'Review', selected: true}).waitFor();
  await activate(page.getByRole('button', {name: 'Settings', exact: true}));
  await activate(page.getByRole('button', {name: 'Chat', exact: true}));
  expect(await page.getByRole('radio', {name: 'Compact', exact: true}).isChecked()).toBe(true);
  expect(createdTerminals).toEqual([]);
 } finally {
  await page.close();
 }
}, 30000);

test('original history owns the screen while loading and a notification can reopen the live session', async () => {
 const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(15000);
 const historyPage = Promise.withResolvers<void>();
 const historical = {
  sessionId: 'original-session', title: 'Original session', createdAt: '2026-02-01',
  members: {lead: {runnerId: 'codex', modelId: 'original-model'}},
 };
 try {
  await page.route(url => url.pathname === '/api/history/projects', route => route.fulfill({json: {
   projects: [{projectId: project.id, path: project.root, name: 'Fixture project', available: true}],
   issues: [],
  }}));
  await page.route(url => url.pathname === '/api/history/projects/project/sessions', route => route.fulfill({
   json: {sessions: [historical]},
  }));
  await page.route(url => url.pathname === '/api/history/sessions/original-session', async route => {
   await historyPage.promise;
   await route.fulfill({json: {
    summary: historical, snapshot: 'snapshot', boundary: 1, tasks: [],
    messages: [{seq: 1, ts: '2026-02-01T00:00:00Z', kind: 'message.completed',
     source: {memberId: 'lead', runnerId: 'codex'}, data: {role: 'assistant', text: 'Recorded answer'}}],
   }});
  });
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const live = page.getByRole('main', {name: 'Conversation'});
  const draft = live.getByRole('textbox', {name: 'Ask a read-only question'});
  await page.getByRole('heading', {name: session.title, exact: true}).waitFor();
  await draft.fill('Retain live input when history opens');
  await activate(page.getByRole('button', {name: historical.title, exact: true}));
  await page.getByRole('heading', {name: historical.title, exact: true}).waitFor();
  await page.getByText('Opening conversation', {exact: true}).waitFor();
  await live.waitFor({state: 'hidden'});

  historyPage.resolve();
  await page.getByText('Recorded answer', {exact: true}).waitFor();
  const lease = page.waitForRequest(request => new URL(request.url()).pathname === '/api/push/presence' &&
   request.postDataJSON()?.sessionId === historical.sessionId);
  await page.evaluate(() => window.dispatchEvent(new Event('focus')));
  expect((await lease).postDataJSON()).toMatchObject({sessionId: historical.sessionId});

  expect(await openNotification(page, session.id)).toBe(true);
  await live.waitFor();
  expect(await draft.inputValue()).toBe('Retain live input when history opens');
 } finally {
  historyPage.resolve();
  await page.close();
 }
}, 40000);

// Protects focus through admission. Tapping Send exercises button focus
// restoration. A direct form submission rules out incidental blur from a tap.
for (const gesture of ['touch form', 'touch tap', 'desktop']) {
 test(`confirmed submission dismisses only a touch keyboard (${gesture})`, async () => {
  const touch = gesture !== 'desktop';
  const page = await browser.newPage({viewport: {width: touch ? 390 : 1440, height: 844}, hasTouch: touch});
  page.setDefaultTimeout(5000);
  const admission = Promise.withResolvers<void>();
  try {
   await page.route(url => url.pathname === '/api/commands', async route => {
    await admission.promise;
    await route.fulfill({json: {
     ...route.request().postDataJSON(), phase: 'queued', text: '', detail: 'Waiting', native_pid: null,
     model: null, local_tool_calls: 0, thread: null, turn: null, accepted_ms: 1, handshake_ms: null,
     dispatch_ms: null, first_output_ms: null, revision: 1, policy: 'fixture', runner: 'codex', delivery: 'Not dispatched',
    }});
   });
   await page.goto(server.url.href, {waitUntil: 'commit'});
   const prompt = page.locator('#prompt');
   await prompt.fill('Save this input');
   const focused = () => prompt.evaluate(node => node === document.activeElement);
   expect(await focused()).toBe(true);
   const sending = page.waitForRequest(request => new URL(request.url()).pathname === '/api/commands');
   if (gesture === 'touch tap') await page.locator('.composer button[type=submit]').tap();
   else await prompt.evaluate(node => (node as HTMLTextAreaElement).form!.requestSubmit());
   await sending;
   if (gesture !== 'touch tap') expect(await focused()).toBe(true);
   admission.resolve();
   await page.waitForFunction(() => document.querySelector<HTMLTextAreaElement>('#prompt')?.value === '');
   expect(await focused()).toBe(!touch);
  } finally {
   admission.resolve();
   await page.close();
  }
 }, 15000);
}

for (const width of [390, 1440]) {
 test(`long pasted drafts survive reload and submit intact at the UTF-8 limit (${width}px)`, async () => {
  const page = await browser.newPage({viewport: {width, height: 844}, hasTouch: width === 390,
   permissions: ['clipboard-read', 'clipboard-write']});
  page.setDefaultTimeout(5000);
  try {
   const requests: string[] = [];
   await page.route(url => url.pathname === '/api/commands', route => {
    requests.push(route.request().postDataJSON().prompt);
    return route.fulfill({status: 503});
   });
   await page.goto(server.url.href, {waitUntil: 'commit'});
   const prompt = page.locator('#prompt');
   const send = page.locator('.composer button[type=submit]');
   const exact = ' ' + 'é'.repeat(131069) + '🦀 ';
   const over = exact + 'x';
   await prompt.click();
   await page.evaluate(value => navigator.clipboard.writeText(value), over);
   await prompt.press('ControlOrMeta+v');
   expect((await prompt.inputValue()) === over).toBe(true);
   expect(await send.isDisabled()).toBe(true);
   expect(await page.locator('#message-size').isVisible()).toBe(true);
   expect(await page.locator('#message-size').evaluate(node =>
    node.scrollWidth <= node.clientWidth && document.documentElement.scrollWidth <= innerWidth,
   )).toBe(true);
   expect(await prompt.getAttribute('aria-invalid')).toBe('true');
   if (width > 390) await prompt.press('Enter');
   await page.reload({waitUntil: 'commit'});
   await page.waitForFunction(() => !!document.querySelector<HTMLTextAreaElement>('#prompt')?.value);
   expect((await prompt.inputValue()) === over).toBe(true);
   expect(requests).toHaveLength(0);
   await prompt.fill(exact);
   const submitted = page.waitForResponse(response => new URL(response.url()).pathname === '/api/commands');
   await send.click();
   await submitted;
   expect(requests.length === 1 && requests[0] === exact).toBe(true);
  } finally {
   await page.close();
  }
 }, 20000);
}

// Protects independent terminal and inspector choices when switching sessions in one project.
test('per-session layout keeps terminal and inspector state independent across switches and reload', async () => {
 const page = await browser.newPage({viewport: {width: 1440, height: 900}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(8000);
 try {
  await page.route(url => url.pathname === '/api/workspace', route => route.fulfill({
   json: {...workspace, sessions: [session, otherSession]},
   headers: {'x-deck-workspace-cursor': '0'.repeat(32) + ':1'},
  }));
  await page.goto(server.url.href, {waitUntil: 'commit'});
  await page.getByRole('heading', {name: session.title, exact: true}).waitFor();

  const sessionA = page.getByRole('button', {name: session.title, exact: true});
  const sessionB = page.getByRole('button', {name: otherSession.title, exact: true});
  const terminalToggle = page.getByRole('button', {name: /^Project terminals · .* open/});
  const terminalDock = page.locator('#session-terminal-dock');
  const terminalHeight = page.getByRole('separator', {name: 'Terminal height'});
  const inspector = page.locator('#session-inspector');
  const inspectorWidth = page.getByRole('separator', {name: 'Inspector width'});
  const openReview = page.getByRole('button', {name: 'Open Review', exact: true});
  const openSubagents = page.getByRole('button', {name: 'Open Subagents', exact: true});
  const reviewTab = inspector.getByRole('tab', {name: 'Review', exact: true});
  const subagentsTab = inspector.getByRole('tab', {name: 'Subagents', exact: true});

  const stepSeparator = async (label: string, key: 'ArrowUp' | 'ArrowDown' | 'ArrowLeft' | 'ArrowRight') => {
   const divider = page.getByRole('separator', {name: label});
   const before = Number(await divider.getAttribute('aria-valuenow'));
   await divider.focus();
   await divider.press(key);
   await page.waitForFunction(
    ({name, prev}) => {
     const node = document.querySelector(`[role="separator"][aria-label="${name}"]`);
     return node !== null && Number(node.getAttribute('aria-valuenow')) !== prev;
    },
    {name: label, prev: before},
   );
   return Number(await divider.getAttribute('aria-valuenow'));
  };

  // Both panes start closed in session A.
  expect(await terminalToggle.getAttribute('aria-expanded')).toBe('false');
  expect(await terminalDock.count()).toBe(0);
  expect(await inspector.isVisible()).toBe(false);

  // Customize session A: open terminal and increase height, open inspector on Review and widen it.
  await activate(terminalToggle);
  await terminalDock.waitFor();
  const initialTerminalHeight = Number(await terminalHeight.getAttribute('aria-valuenow'));
  const heightA = await stepSeparator('Terminal height', 'ArrowUp');
  expect(heightA).toBeGreaterThan(initialTerminalHeight);

  await activate(openReview);
  await inspector.waitFor();
  await reviewTab.and(inspector.locator('[aria-selected="true"]')).waitFor();
  const initialInspectorWidth = Number(await inspectorWidth.getAttribute('aria-valuenow'));
  const widthA = await stepSeparator('Inspector width', 'ArrowLeft');
  expect(widthA).toBeGreaterThan(initialInspectorWidth);

  // Switching to session B in the same project starts with both panes closed.
  await activate(sessionB);
  await page.getByRole('heading', {name: otherSession.title, exact: true}).waitFor();
  expect(await terminalToggle.getAttribute('aria-expanded')).toBe('false');
  expect(await terminalDock.count()).toBe(0);
  expect(await inspector.isVisible()).toBe(false);
  expect(await openReview.getAttribute('aria-expanded')).toBe('false');

  // Give session B a distinct terminal height, inspector tab, and inspector width.
  await activate(terminalToggle);
  await terminalDock.waitFor();
  const heightB = await stepSeparator('Terminal height', 'ArrowDown');
  expect(heightB).not.toBe(heightA);

  await activate(openSubagents);
  await inspector.waitFor();
  await subagentsTab.and(inspector.locator('[aria-selected="true"]')).waitFor();
  const widthB = await stepSeparator('Inspector width', 'ArrowRight');
  expect(widthB).not.toBe(widthA);

  // Returning to session A restores A's layout.
  await activate(sessionA);
  await page.getByRole('heading', {name: session.title, exact: true}).waitFor();
  expect(await terminalToggle.getAttribute('aria-expanded')).toBe('true');
  await terminalDock.waitFor();
  expect(Number(await terminalHeight.getAttribute('aria-valuenow'))).toBe(heightA);
  await inspector.waitFor();
  await reviewTab.and(inspector.locator('[aria-selected="true"]')).waitFor();
  expect(Number(await inspectorWidth.getAttribute('aria-valuenow'))).toBe(widthA);

  // Reloading preserves both sessions' layouts.
  await page.reload({waitUntil: 'commit'});
  await page.getByRole('heading', {name: session.title, exact: true}).waitFor();
  expect(await terminalToggle.getAttribute('aria-expanded')).toBe('true');
  await terminalDock.waitFor();
  expect(Number(await terminalHeight.getAttribute('aria-valuenow'))).toBe(heightA);
  await inspector.waitFor();
  await reviewTab.and(inspector.locator('[aria-selected="true"]')).waitFor();
  expect(Number(await inspectorWidth.getAttribute('aria-valuenow'))).toBe(widthA);

  await activate(sessionB);
  await page.getByRole('heading', {name: otherSession.title, exact: true}).waitFor();
  expect(await terminalToggle.getAttribute('aria-expanded')).toBe('true');
  await terminalDock.waitFor();
  expect(Number(await terminalHeight.getAttribute('aria-valuenow'))).toBe(heightB);
  await inspector.waitFor();
  await subagentsTab.and(inspector.locator('[aria-selected="true"]')).waitFor();
  expect(Number(await inspectorWidth.getAttribute('aria-valuenow'))).toBe(widthB);
 } finally {
  await page.close();
 }
}, 30000);

// Protects: Add requires a separate decision, and stale retries keep the original trust choice.
test('reconnection is never submitted by opening or cancelling the dialog', async () => {
 const page = await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(5000);
 const posts: Array<{trusted:boolean;reconnection?:{choice:string;challenge:string}}> = [];
 let stale = true;
 try {
  await page.route('**/api/projects', async route => {
   const request = route.request().postDataJSON();
   posts.push(request);
   if (!request.reconnection) return route.fulfill({status:409,json:{
    code:'project_reconnection_required',message:'Choose',
    reconnection:{root:project.root,conversationCount:1,challenge:'reviewed'},
   }});
   if (stale) {
    stale = false;
    return route.fulfill({status:409,json:{code:'project_reconnection_stale',message:'Select again'}});
   }
   await route.fulfill({json:project});
  });
  await page.goto(server.url.href,{waitUntil:'commit'});
  const add = page.getByRole('button',{name:'Add project',exact:true});
  const dialog = page.getByRole('dialog');
  const directory = dialog.getByRole('combobox');
  const action = (name:string) => dialog.getByRole('button',{name,exact:true});
  const open = async () => {
   await add.click();
   await directory.fill(project.root);
   await action('Add project').click();
   await action('Reconnect conversations').waitFor();
  };
  await open();
  expect(await action('Cancel').evaluate(el=>el===document.activeElement)).toBe(true);
  await page.keyboard.press('Escape');
  await dialog.waitFor({state:'hidden'});
  expect(posts).toHaveLength(1);
  expect(await add.evaluate(el=>el===document.activeElement)).toBe(true);
  await open();
  await action('Reconnect conversations').click();
  await dialog.getByRole('alert').waitFor();
  expect(await directory.inputValue()).toBe(project.root);
  await action('Add project').click();
  await action('Add without reconnecting').click();
  await dialog.waitFor({state:'hidden'});
  expect(posts.map(p=>p.reconnection?.choice)).toEqual([undefined,undefined,'reconnect',undefined,'add_only']);
  expect(posts.every(p=>!p.trusted&&(!p.reconnection||p.reconnection.challenge==='reviewed'))).toBe(true);
 } finally {
  await page.close();
 }
},20000);

test('pasted image positions follow visible previews and submitted attachment order', async () => {
 const page = await browser.newPage({viewport: {width: 1100, height: 780}, reducedMotion: 'reduce'});
 page.setDefaultTimeout(4000);
 try {
  const ids: string[] = [];
  await page.route('**/uploads/*', route => {
   if (route.request().method() === 'DELETE') return route.fulfill({json: {}});
   const id = crypto.randomUUID();
   ids.push(id);
   return route.fulfill({json: {id, digest: 'a'.repeat(64), mime: 'image/png', width: 10, height: 10, size: 500}});
  });
  await page.goto(server.url.href, {waitUntil: 'commit'});
  const prompt = page.locator('#prompt');
  await prompt.fill('Compare before with after.');
  const png = Buffer.from(await Bun.file('scripts/fixtures/s8c-synthetic.png').arrayBuffer()).toString('base64');
  async function paste(at: number) {
   await prompt.evaluate((element, {at, png}) => {
    const input = element as HTMLTextAreaElement;
    input.setSelectionRange(at, at);
    const data = new DataTransfer();
    data.items.add(new File([Uint8Array.from(atob(png), c => c.charCodeAt(0))], 'view.png', {type: 'image/png'}));
    input.dispatchEvent(new ClipboardEvent('paste', {clipboardData: data, bubbles: true, cancelable: true}));
   }, {at, png});
  }
  await paste(14);
  expect(await prompt.inputValue()).toBe('Compare before [Image 1] with after.');
  expect(await prompt.evaluate(element => (element as HTMLTextAreaElement).selectionStart)).toBe(24);
  await paste(35);
  expect(await prompt.inputValue()).toBe('Compare before [Image 1] with after [Image 2].');
  await page.getByText('Ready', {exact: true}).nth(1).waitFor();
  if (process.env.DECK2_EVIDENCE_DIR)
   await page.locator('.composer-wrap').screenshot({path: process.env.DECK2_EVIDENCE_DIR + '/composer.png'});
  await prompt.press('ControlOrMeta+z');
  expect(await prompt.inputValue()).toBe('Compare before [Image 1] with after.');
  expect(await page.locator('.image-draft').count()).toBe(2);
  await prompt.press('ControlOrMeta+Shift+z');
  expect(await prompt.inputValue()).toBe('Compare before [Image 1] with after [Image 2].');
  await page.getByRole('button', {name: 'Remove attached image 1'}).click();
  expect(await prompt.inputValue()).toBe('Compare before with after [Image 1].');
  await paste(14);
  await page.getByText('Ready', {exact: true}).nth(1).waitFor();
  await page.reload({waitUntil: 'commit'});
  await page.getByText('Ready', {exact: true}).nth(1).waitFor();
  const sent = page.waitForRequest('**/api/commands');
  await prompt.press('Enter');
  expect((await sent).postDataJSON()).toMatchObject({
   prompt: 'Compare before [Image 2] with after [Image 1].', attachments: [ids[1], ids[2]],
  });
 } finally {
  await page.close();
 }
}, 15000);

test('TIFF paste waits for the host PNG before enabling preview', async () => {
 const page = await browser.newPage();
 page.setDefaultTimeout(4000);
 try {
  const id = crypto.randomUUID();
  const upload = Promise.withResolvers<void>();
  await page.route('**/uploads/*', async route => {
   await upload.promise;
   await route.fulfill({json: {id, digest:'a'.repeat(64), mime:'image/png', width:10, height:10, size:500}});
  });
  await page.route('**/images/' + id, route => route.fulfill({path:'scripts/fixtures/s8c-synthetic.png'}));
  await page.goto(server.url.href, {waitUntil:'commit'});
  const prompt = page.locator('#prompt');
  await prompt.focus();
  await prompt.evaluate(input => {
   const data = new DataTransfer();
   data.items.add(new File(['tiff'], 'capture.tif'));
   input.dispatchEvent(new ClipboardEvent('paste', {clipboardData:data, bubbles:true, cancelable:true}));
  });
  const preview = page.getByRole('button', {name:'Preview attached image 1'});
  expect(await prompt.inputValue()).toBe('[Image 1]');
  expect(await preview.isDisabled()).toBe(true);
  expect(await preview.locator('img').count()).toBe(0);
  upload.resolve();
  await preview.locator('img').evaluate(element => (element as HTMLImageElement).decode());
  expect(await preview.isEnabled()).toBe(true);
 } finally {
  await page.close();
 }
});

test('sidebar search temporarily reveals active matches and collapse all persists without switching sessions', async () => {
 const page = await browser.newPage({viewport:{width:1440,height:800}, reducedMotion:'reduce'});
 page.setDefaultTimeout(3000);
 const second = {...project,id:'second',root:'/fixture/second'};
 try {
  await page.route(url => url.pathname === '/api/workspace', route => route.fulfill({json:{
   ...workspace,projects:[project,second],sessions:[session,{...otherSession,project:second},
    {...session,id:'import',title:'Archived import',imported_history:{hidden:false,lifecycle:'retained',order:null}}],
  },headers:{'x-deck-workspace-cursor':'0'.repeat(32)+':1'}}));
  await page.route(url=>url.pathname==='/api/history/projects',route=>route.fulfill({json:{projects:[
   {projectId:project.id,path:project.root,name:'Fixture',available:true},
   {projectId:'archive',path:'/archive',name:'Archived project',available:true},
  ],issues:[]}}));
  await page.route(url=>url.pathname==='/api/history/projects/project/sessions',route=>route.fulfill({json:{
   sessions:[{sessionId:'old',title:'Archived conversation',createdAt:'2026-02-01',members:{lead:{runnerId:'codex',modelId:'old'}}}],
  }}));
  await page.goto(server.url.href,{waitUntil:'commit'});
  const nav=page.locator('.project-navigation');
  const button=(name:string)=>nav.getByRole('button',{name,exact:true});
  const search=nav.getByRole('searchbox');
  const collapse=button('Collapse all projects');
  const expanded=nav.locator('.project-toggle[aria-expanded=true]');
  await button('Archived conversation').waitFor();
  await button('Search projects and sessions').click();
  expect(await search.evaluate(node=>node===document.activeElement)).toBe(true);
  await search.fill('ARCHIVED');
  expect(await nav.locator('.project-group').count()).toBe(0);
  expect(await collapse.isDisabled()).toBe(true);
  await search.fill('FiXtUrE');
  expect(await nav.locator('.session').allTextContents()).toEqual([session.title]);
  await search.fill('oTHER');
  expect(await button(otherSession.title).isVisible()).toBe(true);
  await search.press('Escape');
  expect(await button('Archived conversation').isVisible()).toBe(true);
  expect(await button(otherSession.title).isVisible()).toBe(false);
  await button('Search projects and sessions').click();
  const draft=page.getByRole('textbox',{name:'Ask a read-only question'});
  await search.fill('other');
  await draft.evaluate(node=>node.addEventListener('click',event=>event.stopPropagation(),{once:true}));
  await draft.click();
  await search.waitFor({state:'hidden'});
  expect(await draft.evaluate(node=>node===document.activeElement)).toBe(true);
  await button('Search projects and sessions').click();
  await search.fill('other');
  await search.click();
  await button(otherSession.title).click();
  await page.getByRole('heading',{name:otherSession.title,exact:true}).waitFor();
  await search.waitFor({state:'hidden'});
  expect(await button('Archived conversation').isVisible()).toBe(true);
  expect(await button(otherSession.title).isVisible()).toBe(false);
  await button(session.title).click();
  await page.getByRole('heading',{name:session.title,exact:true}).waitFor();
  const secondToggle=nav.getByTitle(second.root,{exact:true});
  for(const initiallyOpen of [false,true]){
   if(initiallyOpen)await secondToggle.click();
   expect(await secondToggle.getAttribute('aria-expanded')).toBe(String(initiallyOpen));
   await button('Search projects and sessions').click();
   await search.fill('other');
   expect(await secondToggle.getAttribute('aria-expanded')).toBe('true');
   await secondToggle.click();
   await search.waitFor({state:'hidden'});
   expect(await secondToggle.getAttribute('aria-expanded')).toBe('false');
   expect(await button(session.title).isVisible()).toBe(true);
   await page.reload({waitUntil:'commit'});
   await button(session.title).waitFor();
   expect(await secondToggle.getAttribute('aria-expanded')).toBe('false');
  }
  await button('Search projects and sessions').click();
  await search.fill('session');
  expect(await expanded.count()).toBe(2);
  await collapse.click();
  expect(await expanded.count()).toBe(0);
  expect(await collapse.isDisabled()).toBe(true);
  expect(await page.getByRole('heading',{name:session.title,exact:true}).isVisible()).toBe(true);
  await page.reload({waitUntil:'commit'});
  await nav.locator('.project-toggle').first().waitFor();
  expect(await expanded.count()).toBe(0);
  await nav.getByTitle(project.root,{exact:true}).click();
  expect(await button(session.title).getAttribute('aria-current')).toBe('page');
 } finally {await page.close();}
},15000);

test('project toolbar fits docked and touch navigation and clears search in place', async () => {
 for(const hasTouch of [false,true]){
  const page=await browser.newPage({hasTouch,viewport:{width:hasTouch?320:1440,height:800},reducedMotion:'reduce'});
  page.setDefaultTimeout(3000);
  try {
   await page.goto(server.url.href,{waitUntil:'commit'});
   if(hasTouch)await page.getByRole('button',{name:'Open projects and sessions'}).tap();
   const toolbar=page.locator('.project-toolbar');
   const action=(name:string)=>toolbar.getByRole('button',{name});
   const fits=()=>toolbar.evaluate((node,touch)=>{
    const bounds=node.getBoundingClientRect();
    return [...node.children].every(child=>{
     const rect=child.getBoundingClientRect();
     return rect.left>=bounds.left && rect.right<=bounds.right &&
      (!touch || !(child instanceof HTMLButtonElement) || Math.min(rect.width,rect.height)>=44);
    });
   },hasTouch);
   await action('Search projects and sessions').waitFor();
   expect(await fits()).toBe(true);
   await action('Search projects and sessions').click();
   const add=action('Add project');
   if(hasTouch)await add.tap();
   else await add.click();
   const dialog=page.getByRole('dialog',{name:'Add project'});
   await dialog.getByRole('button',{name:'Cancel'}).click();
   await toolbar.getByRole('searchbox').waitFor({state:'hidden'});
   await action('Search projects and sessions').click();
   await toolbar.getByRole('searchbox').fill('no such session');
   expect(await fits()).toBe(true);
   await action('Clear search').click();
   expect(await page.getByRole('button',{name:session.title,exact:true}).isVisible()).toBe(true);
  } finally {await page.close();}
 }
},15000);

test('sidebar search distinguishes resumed imports and adoptions from retained history', async () => {
 const page=await browser.newPage({reducedMotion:'reduce'});
 page.setDefaultTimeout(3000);
 const native={thread:'legacy',mode:'session_v1'};
 const original={fingerprint:'snapshot',task:'lead',attempt:1,thread:native.thread,model:'codex'};
 const imported=(id:string,title:string,hidden=false)=>({id,title,project,native,imported_history:{hidden,lifecycle:'completed',order:null}});
 const adopted=(id:string,title:string)=>({id,title,project,native,original});
 const key=(id:string)=>JSON.stringify(['history','source',project.id,id]);
 const fingerprintKey=(id:string)=>JSON.stringify(['adopted',original.fingerprint,project.id,id]);
 const sessions=[session,adopted('fallback','Previous title'),adopted('concealed','Archived concealed'),
  imported('import','Resumed import'),adopted('adopt','Old name'),
  imported('retained','Archived import'),adopted('opened','Archived adoption'),
  imported('queued','Queued import'),imported('cancelled','Archived cancelled'),
  imported('hidden','Archived hidden import',true),adopted('removed','Archived hidden adoption')];
 const receipts=['fallback','concealed','import','adopt','hidden','removed','queued','cancelled'].map(id=>({
  fresh:false,id:'turn-'+id,session:id,prompt:'Archived prompt',phase:id==='queued'||id==='cancelled'?id:'completed',text:'',detail:'',
  native_pid:null,model:null,local_tool_calls:0,thread:native.thread,turn:'turn',accepted_ms:1,
  handshake_ms:null,dispatch_ms:id==='queued'||id==='cancelled'?null:2,first_output_ms:null,revision:1,policy:'fixture',runner:'codex',delivery:'observed',
 }));
 try {
  await page.route(url=>url.pathname==='/api/workspace',route=>route.fulfill({json:{...workspace,sessions,receipts},
   headers:{'x-deck-workspace-cursor':'0'.repeat(32)+':1'}}));
  await page.route('**/api/sidebar',route=>route.fulfill({json:{projects:{},
   adopted_order_keys:{adopt:key('adopt'),fallback:fingerprintKey('fallback'),concealed:fingerprintKey('concealed')},
   session_order:{[project.id]:[fingerprintKey('fallback'),key('adopt')]},
   sessions:{
   [fingerprintKey('fallback')]:{hidden:false,title:'Resumed fallback'},
   [fingerprintKey('concealed')]:{hidden:true},
   [key('fallback')]:{hidden:true},[key('concealed')]:{hidden:false,title:'Archived unrelated'},
   [key('adopt')]:{hidden:false,title:'Resumed adoption'},[key('removed')]:{hidden:true},
  }}}));
  await page.route(url=>url.pathname==='/api/history/projects',route=>route.fulfill({json:{
   source:'source',adopted:true,projects:[{projectId:project.id,path:project.root,name:'Fixture',available:true}],issues:[],
  }}));
  await page.route(url=>url.pathname==='/api/history/projects/project/sessions',route=>route.fulfill({json:{
   sessions:['opened','adopt','old','fallback'].map(sessionId=>({sessionId,title:'Archived '+sessionId,
    createdAt:'2026-02-01',members:{lead:{runnerId:'codex',modelId:'codex'}}})),
  }}));
  await page.goto(server.url.href,{waitUntil:'commit'});
  const nav=page.locator('.project-navigation');
  const button=(name:string)=>nav.getByRole('button',{name,exact:true});
  await button('Archived old').waitFor();
  await button('Resumed adoption').waitFor();
  const matched=nav.locator('.session').filter({hasText:'Resumed'});
  expect(await matched.allTextContents()).toEqual(['Resumed fallback','Resumed adoption','Resumed import']);
  expect(await button('Archived unrelated').count()).toBe(0);
  expect(await button('Archived concealed').count()).toBe(0);
  await button('Resumed fallback').click();
  await page.getByRole('heading',{name:'Previous title',exact:true}).waitFor();
  await button('Search projects and sessions').click();
  const search=nav.getByRole('searchbox');
  await search.fill('resumed');
  expect(await matched.allTextContents()).toEqual(['Resumed fallback','Resumed adoption','Resumed import']);
  expect(await button('Resumed import').isVisible()).toBe(true);
  expect(await button('Resumed adoption').isVisible()).toBe(true);
  for(const query of ['archived','old name','previous title']){
   await search.fill(query);
   expect(await nav.locator('.project-group').count()).toBe(0);
  }
  await search.fill('fixture');
  expect(await button('Queued import').isVisible()).toBe(true);
  expect(await nav.locator('.session').count()).toBe(5);
  await button('Resumed adoption').click();
  await search.waitFor({state:'hidden'});
  expect(await button('Resumed adoption').getAttribute('aria-current')).toBe('page');
 } finally {await page.close();}
},15000);

test('cold restart requires fresh admission and restores the selected project draft without replay', async () => {
 const page = await browser.newPage();
 page.setDefaultTimeout(4000);
 try {
  const second = {...otherSession, project: {...project, id:'second', root:'/fixture/second'}};
  const image = crypto.randomUUID();
  const queued = {
   id:'queued',session:second.id,attempt:'waiting',prompt:'Already queued',phase:'queued',attachments:[],
   fresh:false,text:'',detail:'',native_pid:null,model:null,local_tool_calls:0,thread:null,turn:null,
   accepted_ms:1,handshake_ms:null,dispatch_ms:null,first_output_ms:null,revision:1,policy:'fixture',runner:'codex',delivery:'observed',
  };
  let authorized = true;
  const writes:string[] = [];
  page.on('request', request => {
   const path = new URL(request.url()).pathname;
   if(request.method()==='POST' && (path.startsWith('/api/sessions/') || path.startsWith('/api/commands') || path==='/auth' || path==='/api/local-access')) writes.push(path);
  });
  await page.route('**/auth', route => {
   authorized = route.request().postData()==='fresh';
   return route.fulfill({status:authorized?200:403,json:{}});
  });
  await page.route('**/api/workspace?*', route => authorized
   ? route.fulfill({json:{...workspace,projects:[project,second.project],sessions:[session,second],receipts:[queued]},
      headers:{'x-deck-workspace-cursor':'0'.repeat(32)+':1'}})
   : route.fulfill({status:403,json:{message:'Login expired'}}));
  await page.route('**/api/workspace/events?*', route => authorized ? route.continue() : route.fulfill({status:403}));
  await page.route('**/images/'+image, route => route.fulfill({path:'scripts/fixtures/s8c-synthetic.png'}));
  await page.goto(server.url.href);
  await page.locator('#prompt').waitFor();
  await page.evaluate(({second,image})=>{
   localStorage.setItem('deck2.host.host.selected',second.id);
   localStorage.setItem('deck2.font','inter');
   const key='deck2.host.host.project.'+encodeURIComponent(second.project.root)+'.session.'+second.id;
   localStorage.setItem(key+'.images',JSON.stringify([{id:'local',name:'draft.png',size:500,
    attachment:{id:image,digest:'a'.repeat(64),mime:'image/png',width:10,height:10,size:500}}]));
  },{second,image});
  await page.reload();
  const preview = page.getByRole('button',{name:'Preview attached image 1'});
  await preview.waitFor();
  const prompt = page.locator('#prompt');
  await prompt.fill('Inspect [Image 1]');
  const queue = page.getByRole('button',{name:'Cancel queued message 1'});
  await queue.waitFor();
  authorized=false;
  await page.evaluate(()=>{
   window.dispatchEvent(new Event('pagehide'));
   window.dispatchEvent(new Event('pageshow'));
  });
  const alert = page.locator('.workspace-notice').getByRole('alert');
  await alert.filter({hasText:/reconnecting/i}).waitFor();
  await alert.filter({hasText:/Login expired.*deck open/}).waitFor();
  expect(writes).toEqual([]);
  await prompt.fill('Still editing [Image 1]');
  const login = page.waitForRequest('**/auth');
  await page.evaluate(()=>{location.hash='fresh';});
  await login;
  await preview.waitFor();
  expect(await prompt.inputValue()).toBe('Still editing [Image 1]');
  expect(await page.locator('html').getAttribute('data-font')).toBe('inter');
  expect(new URL(page.url()).hash).toBe('');
  expect(await queue.count()).toBe(1);
  expect(writes).toEqual(['/auth']);
 } finally { await page.close(); }
},12000);
