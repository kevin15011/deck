import {afterAll, beforeAll, expect, test} from 'bun:test';
import {chromium, type Browser, type Locator} from 'playwright';
import {API, type Workspace} from './api';

const project = {id: 'project', root: '/fixture/project', identity: null};
const session = {id: 'session', title: 'Selected session', project, native: null};
const workspace: Workspace = {
 api: API, host_id: 'host', session: session.id, project: project.root, projects: [project],
 runner: 'codex', availability: null, team_availability: null, trusted: false,
 sessions: [session], receipts: [], tasks: [], queue_paused: false, steering_unavailable: '',
};
let browser: Browser;
let server: ReturnType<typeof Bun.serve>;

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
