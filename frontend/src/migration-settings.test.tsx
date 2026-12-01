import {afterAll, afterEach, beforeAll, beforeEach, expect, test} from 'bun:test';
import {chromium, type Browser, type Page} from 'playwright';

const edit = {
 id: 'a'.repeat(64), runner: 'codex', path: '/home/deck/.codex/config.toml',
 selector: 'hooks', target: 'Codex hooks', action: 'replace', summary: 'Point hooks at Deck 2',
};
const designSkillPath = '/home/deck/.agents/skills/frontend-design';
const preview = {
 frontendDesignSkillsToRemove: [designSkillPath],
 revision: 'b'.repeat(64), detected: true, reclaimableBytes: 1_850_000_000,
 summary: {
  projects: 2, sessions: {native: 3, history_recap: 4, read_only_missing_project: 1},
  attachments: 6, dictationModel: true, hostDefaults: 2, push: true, pushSubscriptions: 1, devices: 2,
 },
 runnerEdits: [edit], deletionCount: 101, retainedCount: 1,
 warnings: ['One attachment is missing'], blockers: [] as string[],
 unreadableSessions: [] as {id: string; reason: string}[],
};
const plannedPaths = [
 {path: '/home/deck/legacy.db'},
 ...Array.from({length: 100}, (_, i) => ({path: `/home/deck/artifact-${i + 1}`})),
];
const retainedPath = {path: '/home/deck/keep.db', reason: 'Unrecognized entry'};
const report = {
 frontendDesignSkillsRemoved: [designSkillPath],
 imported: {session: 7}, runnerEditsApplied: [edit], runnerEditIdsSkipped: [],
 reclaimedBytes: 420_000_000, retained: [{path: '/home/deck/keep.db', reason: 'Changed after verification'}],
};
const job = {id: 'job', revision: preview.revision, stage: 'completed', progress: {removed: 1}, report, issue: null};
let browser: Browser;
let server: ReturnType<typeof Bun.serve>;
let page: Page;

beforeAll(async () => {
 const fixture = await Bun.build({
  entrypoints: ['./migration-settings-fixture.tsx'],
  files: {'./migration-settings-fixture.tsx': `
   import {createRoot} from 'react-dom/client';
   import {MigrationSettings} from './frontend/src/migration-settings';
   createRoot(document.getElementById('root')).render(<MigrationSettings/>);
  `},
  target: 'browser',
 });
 const script = await fixture.outputs[0].text();
 server = Bun.serve({hostname: '127.0.0.1', port: 0, fetch(request) {
  if (new URL(request.url).pathname === '/fixture.js') {
   return new Response(script, {headers: {'Content-Type': 'text/javascript'}});
  }
  return new Response('<div id="root"></div><script type="module" src="/fixture.js"></script>', {
   headers: {'Content-Type': 'text/html'},
  });
 }});
 browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
});
afterAll(async () => {
 await browser?.close();
 await server?.stop(true);
});
beforeEach(async () => { page = await browser.newPage({locale: 'en-US'}); });
afterEach(async () => { await page?.close(); });

function mount(responses: {
 preview: () => typeof preview;
 status?: () => (Omit<typeof job, 'issue'> & {issue: string | null}) | null;
 run?: (body: unknown) => {status: number; json: unknown};
}) {
 return page.route('**/api/migration/*', route => {
  const endpoint = new URL(route.request().url()).pathname.split('/').pop();
  if (endpoint === 'preview') return route.fulfill({json: responses.preview()});
  if (endpoint === 'details') {
   const query = new URL(route.request().url()).searchParams;
   const page = Number(query.get('page'));
   const paths = query.get('kind') === 'retained' ? [retainedPath] : plannedPaths;
   return route.fulfill({json: {paths: paths.slice(page * 100, (page + 1) * 100)}});
  }
  if (endpoint === 'status') return route.fulfill({json: {job: responses.status?.() ?? null}});
  if (endpoint === 'run' && responses.run) return route.fulfill(responses.run(route.request().postDataJSON()));
  return route.abort();
 }).then(() => page.goto(server.url.href));
}

const migrate = () => page.getByRole('button', {name: 'Migrate and delete listed Deck 1 data'});
const confirm = () => page.getByRole('checkbox', {name: /^I confirm that Deck 2 can permanently delete/i});

test('shows storage and continuation counts and blocks migration when Deck 1 is active', async () => {
 await mount({preview: () => ({...preview, blockers: ['Deck 1 is running']})});
 for (const value of ['1.85 GB', '3 native', '4 history recap', '1 missing project',
  preview.warnings[0], 'Deck 1 is running']) {
  await page.getByText(value, {exact: false}).first().waitFor();
 }
 expect(await confirm().isDisabled()).toBe(true);
 await page.getByText(/resolve the 1 blocker listed above/i).waitFor({timeout: 1200});
 expect(await migrate().isDisabled()).toBe(true);
});

test('mounts preview details on demand and shows one page of paths at a time', async () => {
 await mount({preview: () => preview});
 const pending = page.getByText(plannedPaths[0].path, {exact: true});
 const last = page.getByText(plannedPaths[100].path, {exact: true});
 const runner = page.getByRole('group', {name: 'Runner integrations'});
 const retained = page.getByText(retainedPath.path, {exact: true});
 const show = page.getByRole('button', {name: 'Show details'});
 await migrate().waitFor();
 await page.getByText(/frontend design skills to remove/i).click();
 await page.getByText(designSkillPath, {exact: true}).waitFor();
 expect(await runner.count()).toBe(0);
 expect(await pending.count()).toBe(0);
 expect(await retained.count()).toBe(0);
 await show.click({timeout: 1600});
 await runner.waitFor();
 await pending.waitFor();
 await retained.waitFor();
 expect(await last.count()).toBe(0);
 const deletions = page.getByRole('region', {name: /paths scheduled for deletion/i});
 expect(await deletions.getByRole('listitem').count()).toBe(100);
 await deletions.getByRole('button', {name: 'Next page'}).click();
 await last.waitFor();
 expect(await pending.count()).toBe(0);
 await page.getByRole('button', {name: 'Hide details'}).click();
 expect(await last.count()).toBe(0);
 expect(await retained.count()).toBe(0);
 expect(await runner.count()).toBe(0);
}, 10_000);

test('requires confirmation and submits exactly the reviewed revision and runner exclusions', async () => {
 let payload: unknown;
 await mount({preview: () => preview, run: body => {
  payload = body;
  return {status: 202, json: {job}};
 }});
 await migrate().waitFor();
 expect(await migrate().isDisabled()).toBe(true);
 expect(payload).toBeUndefined();
 await page.getByRole('button', {name: 'Show details'}).click();
 await page.getByRole('checkbox', {name: /apply.*codex hooks/i}).uncheck();
 await confirm().check();
 await migrate().click();
 await page.getByText('420 MB', {exact: true}).waitFor();
 await page.getByText(/frontend design skills removed/i).click();
 await page.getByText(designSkillPath, {exact: true}).waitFor();
 expect(payload).toEqual({
  expectedRevision: preview.revision, confirmDelete: true, overrideDefaults: false,
  skipRunnerEditIds: [edit.id],
 });
});

test('requires separate consent to skip unreadable sessions', async () => {
 const session = {id: 'corrupt-session', reason: 'Invalid event sequence'};
 let payload: unknown;
 await mount({
  preview: () => ({...preview, unreadableSessions: [session]}),
  run: body => {
   payload = body;
   return {status: 202, json: {job: {...job, report: {...report, skippedUnreadableSessions: [session.id]}}}};
  },
 });
 await page.getByText('Ready to review', {exact: true}).waitFor();
 await confirm().check();
 expect(await migrate().isDisabled()).toBe(true);
 expect(payload).toBeUndefined();
 const details = page.getByText('Unreadable session details (1)', {exact: true});
 await details.click({timeout: 1200});
 await page.getByText(session.id, {exact: true}).waitFor();
 await page.getByText(session.reason, {exact: true}).waitFor();
 await page.getByRole('checkbox', {name: /skip 1 unreadable Deck 1 session/i}).check();
 await migrate().click();
 await page.getByText('420 MB', {exact: true}).waitFor();
 expect(payload).toMatchObject({expectedRevision: preview.revision, skipUnreadableSessions: true});
});

test('refreshes a stale plan and requires fresh confirmation', async () => {
 let stale = false;
 await mount({
  preview: () => stale ? {...preview, revision: 'c'.repeat(64), reclaimableBytes: 500_000_000} : preview,
  run: () => {
   stale = true;
   return {status: 409, json: {code: 'migration-stale', message: 'Preview changed'}};
  },
 });
 await confirm().check();
 await migrate().click();
 await page.getByText('500 MB', {exact: true}).waitFor();
 await page.getByText(/review the updated plan/i).waitFor();
 expect(await confirm().isChecked()).toBe(false);
 expect(await migrate().isDisabled()).toBe(true);
});

test('resumes polling an active migration and shows the completion report', async () => {
 let settled = false;
 await page.clock.install();
 await mount({
  preview: () => ({...preview, detected: false}),
  status: () => settled ? job : {...job, stage: 'cleanup'},
 });
 await page.getByText('Cleaning Deck 1 files', {exact: true}).waitFor();
 settled = true;
 await page.clock.fastForward(1500);
 await page.getByText('420 MB', {exact: true}).waitFor();
 expect(await page.getByText(report.retained[0].path, {exact: true}).count()).toBe(0);
 expect(await page.getByText(edit.target, {exact: true}).count()).toBe(0);
 await page.getByRole('button', {name: 'Show details'}).click();
 await page.getByText(report.retained[0].path, {exact: true}).waitFor();
 await page.getByText(report.retained[0].reason, {exact: true}).waitFor();
 await page.getByRole('button', {name: 'Hide details'}).click();
 expect(await page.getByText(report.retained[0].path, {exact: true}).count()).toBe(0);
 await page.getByRole('button', {name: 'Reload workspace'}).waitFor();
});

test('lets the user stop paused cleanup and review a fresh plan', async () => {
 const paused = {...job, stage: 'cleanup', issue: 'Deck 1 is still running'};
 const stopped = {...job, issue: 'Cleanup stopped. Remaining Deck 1 files were retained.'};
 let current = paused;
 let payload: unknown;
 await mount({
  preview: () => preview,
  status: () => current,
  run: body => {
   payload = body;
   current = stopped;
   return {status: 202, json: {job: stopped}};
  },
 });
 await page.getByRole('button', {name: 'Stop cleanup'}).click({timeout: 1200});
 expect(payload).toEqual({expectedRevision: paused.revision, abandonCleanup: true});
 await migrate().waitFor();
 expect(await confirm().isChecked()).toBe(false);
 expect(await migrate().isDisabled()).toBe(true);
});
