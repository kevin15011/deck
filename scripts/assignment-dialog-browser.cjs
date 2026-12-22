// Exercise the shipped modal with a revisioned fake at the host HTTP boundary.
const assert = require('node:assert/strict');
const {execFileSync} = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const {chromium} = require('playwright');

async function run() {
    const assets = fs.mkdtempSync(path.join(os.tmpdir(), 'deck2-assign-'));
    let browser;
    try {
        execFileSync('bun', ['build', 'frontend/src/app.tsx', '--target=browser', '--external', '/fonts/*', '--outdir', assets]);
        browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM || chromium.executablePath(), args: ['--no-sandbox']});
        const page = await browser.newPage({viewport: {width: 1280, height: 900}, reducedMotion: 'reduce', serviceWorkers: 'block'});
        page.setDefaultTimeout(5000);
        const assignment = (modelId = 'a', thinking) => ({runnerId: 'codex', modelId, thinking});
        const project = {id: 'project', root: '/fixture', identity: null, available: true};
        const contract = {version: 1, revision: 1, generation: 1, leadTask: 'lead-task', approvals: 'relay',
            members: {lead: assignment(), architect: assignment(), quality: assignment()}};
        const session = {id: 'assign', title: 'Assignment fixture', native: null, project, contract};
        const workspace = {api: 7, session: session.id, project: project.root, runner: 'codex', availability: null,
            host_id: 'assignment-fixture', queue_paused: false, steering_unavailable: '', sessions: [session],
            tasks: [], team_availability: null, receipts: [], projects: [project]};
        const calls = [];
        const creations = [];
        let reject = 'architect';
        let loseReply = false;
        let externalChange;
        let unblock;
        const firstWrite = new Promise(resolve => { unblock = resolve; });
        const origin = 'http://127.0.0.1:7654';
        await page.route(origin + '/**', async route => {
            const endpoint = new URL(route.request().url()).pathname;
            const json = value => route.fulfill({json: value});
            if (endpoint === '/') return route.fulfill({path: 'frontend/index.html', contentType: 'text/html'});
            if (endpoint === '/app.js' || endpoint === '/app.css') return route.fulfill({path: path.join(assets, endpoint.slice(1))});
            if (endpoint === '/api/workspace') return route.fulfill({json: workspace,
                headers: {'x-deck-workspace-cursor': '00000000000000000000000000000000:0'}});
            if (endpoint === '/api/workspace/events') return; // Keep the idle stream open for the modal exercise.
            if (endpoint === '/api/sidebar') return json({projects: {}, sessions: {}});
            if (endpoint === '/api/history/projects') return json({projects: [], issues: []});
            if (endpoint === '/api/models') return json({runners: [
                {runnerId: 'codex', label: 'Codex', available: true,
                    models: ['a', 'b'].map(modelId => ({modelId, label: modelId, thinkingLevels: ['high', 'low']}))},
                {runnerId: 'claude', label: 'Claude Code', available: true, models: [
                    {modelId: 'default', label: 'Claude Code default', thinkingLevels: []},
                    {modelId: 'sonnet', label: 'Sonnet', thinkingLevels: ['low', 'high']},
                ]},
                {runnerId: 'agy', label: 'Antigravity', available: true, models: [
                    {modelId: 'google-test', label: 'Google test model', thinkingLevels: ['high']},
                ]},
            ]});
            if (endpoint === '/api/sessions' && route.request().method() === 'POST') {
                const input = route.request().postDataJSON();
                creations.push(input);
                const created = {...session, id: input.id, title: input.title, contract: {
                    ...contract, revision: 1, members: {setup: assignment('b', 'low'), ...input.members},
                }};
                workspace.sessions.push(created);
                return json(created);
            }
            if (endpoint === '/api/sessions/assign/assignments') {
                const input = route.request().postDataJSON();
                calls.push([input.memberId, input.expectedRevision]);
                if (calls.length === 1) await firstWrite;
                if (externalChange) {
                    externalChange();
                    externalChange = undefined;
                    contract.revision++;
                }
                if (input.expectedRevision !== contract.revision) return route.fulfill({status: 409, json: {message: 'assignment-revision-stale'}});
                if (input.memberId === reject) return route.fulfill({status: 409, json: {message: 'Fixture write declined'}});
                contract.members[input.memberId] = input.assignment;
                contract.revision++;
                if (loseReply) {
                    loseReply = false;
                    return route.abort();
                }
                return json(session);
            }
            return route.fulfill({status: 404, body: ''});
        });
        await page.addInitScript(() => localStorage.setItem('deck2.session.last-assignments', JSON.stringify({
            lead: {runnerId: 'codex', modelId: 'b'},
        })));
        await page.goto(origin);
        const openAssignments = async () => {
            await page.getByRole('button', {name: 'Session', exact: true}).press('Enter');
            await page.getByRole('button', {name: 'Session assignments', exact: true}).click();
        };
        await openAssignments();
        const modal = page.getByRole('dialog', {name: 'Session assignments'});
        const save = modal.getByRole('button', {name: 'Save', exact: true});
        const model = role => modal.getByLabel('Model for ' + role, {exact: true});
        const reasoning = role => modal.getByLabel('Reasoning level for ' + role, {exact: true});
        await model('Lead').waitFor();
        assert.equal(await save.count(), 1, 'one global save');
        assert(await save.isDisabled());
        await model('Lead').selectOption('b');
        assert(await save.isEnabled());
        await model('Lead').selectOption('a');
        assert(await save.isDisabled());
        await reasoning('Lead').selectOption('high');
        await model('architect').selectOption('b');
        await model('quality').selectOption('b');
        await save.evaluate(button => { button.click(); button.click(); });
        await modal.getByRole('button', {name: 'Saving…', exact: true}).waitFor();
        assert.deepEqual(calls.slice(1), []);
        assert(await modal.getByRole('button', {name: 'Done', exact: true}).isDisabled());
        unblock();
        await modal.getByRole('alert').filter({hasText: 'Fixture write declined'}).waitFor();
        assert.deepEqual(calls, [['lead', 1], ['architect', 2]]);
        assert.equal(contract.members.lead.thinking, 'high');
        assert.equal(await model('architect').inputValue(), 'b');
        assert.equal(await model('quality').inputValue(), 'b');
        const remembered = await page.evaluate(() => JSON.parse(localStorage.getItem('deck2.session.last-assignments')));
        assert.deepEqual(remembered, JSON.parse(JSON.stringify(contract.members)), 'remember the confirmed contract, including unchanged roles');
        reject = '';
        await save.click();
        await modal.waitFor({state: 'hidden'});
        assert.deepEqual(calls, [['lead', 1], ['architect', 2], ['architect', 2], ['quality', 3]]);
        assert.equal(contract.revision, 4);

        await openAssignments();
        await reasoning('Lead').selectOption('low');
        await model('architect').selectOption('a');
        externalChange = () => {
            contract.members.lead = assignment('b');
            contract.members.quality = assignment('a');
        };
        await save.click();
        await modal.getByRole('button', {name: 'Keep my draft for Lead'}).waitFor();
        assert(await save.isDisabled());
        assert.equal(await model('quality').inputValue(), 'a');
        assert.equal(await reasoning('Lead').inputValue(), 'low');
        await modal.getByRole('button', {name: 'Keep my draft for Lead'}).click();
        await save.click();
        await modal.waitFor({state: 'hidden'});
        assert.deepEqual(calls.slice(4), [['lead', 4], ['lead', 5], ['architect', 6]]);
        assert.equal(contract.members.lead.thinking, 'low');

        await openAssignments();
        const desktop = await reasoning('Lead').boundingBox();
        const modelBox = await model('Lead').boundingBox();
        const roleBox = await modal.getByRole('heading', {name: 'Lead', exact: true}).boundingBox();
        assert.equal(desktop.y, modelBox.y);
        assert(roleBox.y >= modelBox.y && roleBox.y < modelBox.y + modelBox.height);
        assert(desktop.width < modelBox.width);
        // A response lost after commit must clear that draft and leave later rows for retry.
        loseReply = true;
        await model('Lead').selectOption('a');
        await reasoning('Lead').selectOption('high');
        await model('quality').selectOption('b');
        await save.click();
        await model('Lead').and(modal.locator('select:enabled')).waitFor();
        assert(await save.isEnabled());
        assert.deepEqual(calls.slice(7), [['lead', 7]]);
        const rememberedLead = await page.evaluate(() => JSON.parse(localStorage.getItem('deck2.session.last-assignments')).lead);
        assert.deepEqual(rememberedLead, assignment('a', 'high'), 'a reconciled save is remembered');
        await save.click();
        await modal.waitFor({state: 'hidden'});
        assert.deepEqual(calls.slice(7), [['lead', 7], ['quality', 8]]);

        // Accepting latest clears the dirty row and does not send a replacement.
        await openAssignments();
        await model('Lead').selectOption('b');
        externalChange = () => { contract.members.lead = assignment('a', 'low'); };
        await save.click();
        await modal.getByRole('button', {name: 'Use latest for Lead'}).click();
        assert(await save.isDisabled());
        assert.equal(await model('Lead').inputValue(), 'a');
        assert.equal(await reasoning('Lead').inputValue(), 'low');
        assert.deepEqual(calls.slice(9), [['lead', 9]]);

        const runner = modal.getByLabel('Runner for architect', {exact: true});
        await runner.selectOption('claude');
        await model('architect').selectOption('sonnet');
        await reasoning('architect').selectOption('high');
        await save.click();
        await modal.waitFor({state: 'hidden'});
        assert.deepEqual(contract.members.architect, {runnerId: 'claude', modelId: 'sonnet', thinking: 'high'});
        await openAssignments();
        assert.equal(await runner.inputValue(), 'claude');
        assert.equal(await model('architect').inputValue(), 'sonnet');
        assert.equal(await reasoning('architect').inputValue(), 'high');

        const leadRunner = modal.getByLabel('Runner for Lead', {exact: true});
        await runner.selectOption('agy');
        await reasoning('architect').selectOption('high');
        await leadRunner.selectOption('agy');
        await reasoning('Lead').selectOption('high');
        await save.click();
        await modal.waitFor({state: 'hidden'});
        assert.deepEqual(contract.members.lead, {runnerId: 'agy', modelId: 'google-test', thinking: 'high'});
        assert.deepEqual(contract.members.architect, {runnerId: 'agy', modelId: 'google-test', thinking: 'high'});

        await openAssignments();
        // Issue #39: named snapshots include Lead and every configured member.
        const roles = ['Lead', 'investigate', 'architect', 'apply-fast', 'apply-deep', 'quality'];
        for (const role of roles) {
            await modal.getByLabel('Runner for ' + role, {exact: true}).selectOption('agy');
            await reasoning(role).selectOption('high');
        }
        const saveProfile = async name => {
            await modal.getByLabel('Profile name', {exact: true}).fill(name);
            await modal.getByRole('button', {name: 'Save profile', exact: true}).click();
        };
        await saveProfile('Everyday');
        await saveProfile('Everyday copy');
        await modal.getByRole('alert').filter({hasText: 'Everyday'}).waitFor();
        assert.equal(await modal.getByLabel('Saved profile', {exact: true}).locator('option').count(), 2, 'duplicate snapshot is not saved');
        assert.equal(await modal.getByLabel('Saved profile', {exact: true}).inputValue(), 'Everyday');
        await save.click();
        await modal.waitFor({state: 'hidden'});
        await openAssignments();
        for (const role of roles) {
            await modal.getByLabel('Runner for ' + role, {exact: true}).selectOption('codex');
            await model(role).selectOption('b');
            await reasoning(role).selectOption('low');
        }
        await saveProfile('Deep review');
        await save.click();
        await modal.waitFor({state: 'hidden'});
        await page.reload();
        await openAssignments();
        assert.match(await modal.getByRole('status').innerText(), /Active profile: Deep review/);
        const storedProfiles = await page.evaluate(() => localStorage.getItem('deck2.session.assignment-profiles'));
        for (const name of ['Everyday', 'Deep review', 'Everyday']) {
            await modal.getByLabel('Saved profile', {exact: true}).selectOption(name);
            for (const role of roles) assert.equal(await model(role).inputValue(), name === 'Everyday' ? 'google-test' : 'b');
            await save.click();
            await modal.waitFor({state: 'hidden'});
            for (const role of roles) assert.equal(contract.members[role === 'Lead' ? 'lead' : role].modelId, name === 'Everyday' ? 'google-test' : 'b');
            await openAssignments();
            assert.match(await modal.getByRole('status').innerText(), new RegExp('Active profile: ' + name));
        }
        assert.equal(await page.evaluate(() => localStorage.getItem('deck2.session.assignment-profiles')), storedProfiles, 'switching never overwrites profiles');
        await page.setViewportSize({width: 320, height: 780});
        assert(await modal.evaluate(node => node.scrollWidth <= node.clientWidth));
        await modal.getByRole('button', {name: 'Done', exact: true}).click();
        await modal.waitFor({state: 'hidden'});

        if (process.env.DECK2_ASSIGNMENT_PROFILES_ONLY === '1') {
            console.log('Assignment profiles: save, all roles, switch/back, active profile, reload persistence and 320px layout passed');
            return;
        }

        await page.setViewportSize({width: 1280, height: 900});
        const createModal = page.getByRole('dialog', {name: 'New session'});
        const openCreation = async () => {
            const sidebar = page.getByRole('button', {name: /^Open projects and sessions/, expanded: false});
            if (await sidebar.isVisible()) await sidebar.click();
            await page.getByRole('button', {name: 'New session in fixture', exact: true}).press('Enter');
            await createModal.getByLabel('Runner', {exact: true}).waitFor();
        };
        const createSession = async title => {
            await createModal.getByLabel('Session name').fill(title);
            await createModal.getByRole('button', {name: 'Create session', exact: true}).click();
            await createModal.waitFor({state: 'hidden'});
        };
        await openCreation();
        assert.equal(await createModal.getByLabel('Runner', {exact: true}).inputValue(), 'agy');
        assert.equal(await createModal.getByLabel('Model', {exact: true}).inputValue(), 'google-test');
        assert.equal(await createModal.getByLabel('Reasoning level', {exact: true}).inputValue(), 'high');
        await createModal.getByLabel('Runner', {exact: true}).selectOption('codex');
        await createModal.getByLabel('Model', {exact: true}).selectOption('b');
        await createModal.getByLabel('Reasoning level', {exact: true}).selectOption('low');
        await createSession('First creation');
        assert.deepEqual(creations[0].members, {...contract.members, lead: assignment('b', 'low')});
        await openCreation();
        assert.equal(await createModal.getByLabel('Model', {exact: true}).inputValue(), 'b');
        assert.equal(await createModal.getByLabel('Reasoning level', {exact: true}).inputValue(), 'low');
        await createSession('Second creation');
        assert.deepEqual(creations[1].members, {setup: assignment('b', 'low'), ...creations[0].members});
        console.log('Assignment saves, retries, conflicts, dialog closure, and new-session defaults passed');
    } finally {
        await browser?.close();
        fs.rmSync(assets, {recursive: true, force: true});
    }
}
run().catch(error => { console.error(error); process.exitCode = 1; });
