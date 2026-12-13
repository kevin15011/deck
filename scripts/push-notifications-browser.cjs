const assert = require('node:assert/strict');
const { chromium } = require('playwright');
const { mkdtempSync, readFileSync, writeFileSync, rmSync } = require('node:fs');
const path = require('node:path');
const { createHash } = require('node:crypto');
const { createServer } = require('node:http');
const { spawnSync } = require('node:child_process');

async function checkWorker(page, base, rename, denyLookup, generated) {
    await page.bringToFront();
    assert.equal(await page.evaluate(() => document.visibilityState), 'visible');
    const cdp = await page.context().newCDPSession(page);
    const registrations = [];
    cdp.on('ServiceWorker.workerRegistrationUpdated', event => registrations.push(...event.registrations));
    await cdp.send('ServiceWorker.enable');
    await page.evaluate(async () => {
        await window.realServiceWorker.register('/service-worker.js');
        await window.realServiceWorker.ready;
    });
    const {registrationId} = registrations.find(r => r.scopeURL === base + '/');
    const worker = page.context().serviceWorkers().find(w => w.url() === base + '/service-worker.js');
    assert(worker);
    // Observe requests from the installed worker without using the OS
    // notification or badge backends.
    await worker.evaluate(() => {
        self.navigator.setAppBadge = async () => {};
        self.navigator.clearAppBadge = async () => {};
        self.registration.showNotification = async (title, options) => {
            self.testDisplay = {title, options};
            self.displayed ??= new Map();
            self.displayed.set(options.tag, self.testDisplay);
        };
        self.registration.getNotifications = async () => [...(self.displayed?.values() ?? [])].map(({title, options}) => ({
            title, ...options, close: () => self.displayed.delete(options.tag),
        }));
    });
    await cdp.send('ServiceWorker.deliverPushMessage', {
        origin:base, registrationId, data:JSON.stringify({kind:'test'}),
    });
    let notice;
    for (let i = 0; i < 80 && !notice; i++) {
        notice = await worker.evaluate(() => self.testDisplay);
        if (!notice) await new Promise(resolve => setTimeout(resolve, 50));
    }
    assert(notice, 'A push in the visible tab must request notification display');
    assert(notice.title && notice.options.body);
    assert.equal(notice.options.actions, undefined);
    assert.equal(notice.options.data, undefined);
    assert(!notice.options.tag.startsWith('deck:'));
    const deliver = payload => worker.evaluate(async payload => {
        self.testDisplay = null;
        const event = new Event('push');
        let complete;
        Object.assign(event, {data: {json: () => payload}, waitUntil: promise => { complete = promise; }});
        self.dispatchEvent(event);
        await complete;
        return self.testDisplay;
    }, payload);
    const sessionId = '4d0cca21-b715-4122-afd0-cc204dbbbd20';
    const reply = {sessionId, kind: 'finished', replyId: 'reply-10-1'};
    const privateReply = await deliver({...reply, seq: 10});
    console.log('Private reply:', privateReply.title, '|', privateReply.options.body);
    assert(!privateReply.title.includes(sessionId));
    const named = await deliver({...reply, seq: 12, lookupSessionName: true, replyId: 'reply-12-1'});
    assert(named.title.includes('Delivery work'));
    assert.equal(named.options.body, privateReply.options.body);
    rename('Renamed delivery');
    const late = await deliver({...reply, seq: 11, lookupSessionName: true});
    console.log('Grouped reply:', late.title, '|', late.options.body);
    assert(late.title.includes('Renamed delivery'));
    assert.equal(late.options.body, named.options.body);
    assert.equal(late.options.data.count, 3);
    await page.evaluate(() => {
        window.realServiceWorker.addEventListener('message', event => {
            if (event.data.type === 'deck.open-session') {
                window.notificationTarget = event.data;
                event.ports[0].postMessage({opened: true});
            }
        });
    });
    await worker.evaluate(() => {
        const matchAll = self.clients.matchAll.bind(self.clients);
        self.clients.matchAll = async options => {
            const windows = await matchAll(options);
            for (const window of windows) window.focus = async () => window;
            return windows;
        };
    });
    const clickReply = sessionId => worker.evaluate(async sessionId => {
        const [notification] = (await self.registration.getNotifications())
            .filter(n => n.tag === `deck:${sessionId}:replies`);
        const event = new Event('notificationclick');
        let complete;
        Object.assign(event, {notification, waitUntil: promise => { complete = promise; }});
        self.dispatchEvent(event);
        await complete;
    }, sessionId);
    await clickReply(sessionId);
    assert.deepEqual(await page.evaluate(() => window.notificationTarget),
        {type: 'deck.open-session', sessionId, replyId: 'reply-12-1'});
    const defaultTitle = await deliver({...reply, seq: 13, sessionName: sessionId, summary: sessionId});
    console.log('Legacy default title:', defaultTitle.title, '|', defaultTitle.options.body);
    assert(!defaultTitle.title.includes(sessionId) && !defaultTitle.options.body.includes(sessionId));
    if (generated.length) {
        const [english, spanish, sensitive] = generated.map(c => c.push);
        const first = await deliver(english);
        assert.equal(first.title, '1 new reply · Session');
        assert.equal(first.options.body, 'Connected reply');
        const second = await deliver(spanish);
        assert.equal(second.title, '2 new replies');
        assert.equal(second.options.body, 'Arreglé la entrega.');
        const late = await deliver(english);
        assert.equal(late.options.body, second.options.body);
        assert.equal(late.options.data.count, 2);
        assert.equal(late.options.renotify, false);
        assert.equal(late.options.data.replyId, spanish.replyId);
        await clickReply(spanish.sessionId);
        assert.deepEqual(await page.evaluate(() => window.notificationTarget),
            {type: 'deck.open-session', sessionId: spanish.sessionId, replyId: spanish.replyId});
        const generic = await deliver(sensitive);
        assert.equal(generic.title, '1 new reply');
        assert.equal(generic.options.body, 'The Lead replied.');
        const stale = await deliver(spanish);
        assert.equal(stale.title, '2 new replies');
        assert.equal(stale.options.body, generic.options.body);
        assert.equal(stale.options.data.replyId, sensitive.replyId);
        console.log('Generated reply:', first.title, '|', first.options.body);
        console.log('Generated grouped reply:', second.title, '|', second.options.body);
        console.log('Generated sensitive-only reply:', generic.title, '|', generic.options.body);
        await clickReply(sensitive.sessionId);
    }
    denyLookup();
    const unavailable = await deliver({...reply, seq: 17, lookupSessionName: true});
    assert(!unavailable.title.includes(sessionId) && !unavailable.title.includes('Renamed delivery'));
    if (generated.length) {
        const denied = await deliver(generated[1].push);
        assert.equal(denied.title, '1 new reply');
        assert.equal(denied.options.body, 'The Lead replied.');
        console.log('Generated reply with unavailable lookup:', denied.title, '|', denied.options.body);
    }
    const decision = await deliver({sessionId, seq: 14, kind: 'question', attention: 'decision',
        sessionName: 'Delivery work', summary: 'Choose a release window.'});
    assert(decision.title.includes('Delivery work'));
    assert.equal(decision.options.body, 'Choose a release window.');
    const approval = await deliver({sessionId, seq: 15, kind: 'approval', summary: 'Unsafe approval preview'});
    assert(!approval.options.body.includes('Unsafe approval preview'));
    const failure = await deliver({sessionId, seq: 16, kind: 'failure'});
    for (const notice of [decision, approval, failure]) console.log(notice.title, '|', notice.options.body);
    console.log('Test notification states and service worker display request in a visible tab passed');
}

async function check() {
    const workerOnly = process.argv.includes('--worker-only');
    let build;
    if (!workerOnly) build = buildFixture();
    const browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM});
    const generated = process.env.DECK2_TEST_REPLY_PREVIEWS
        ? JSON.parse(readFileSync(process.env.DECK2_TEST_REPLY_PREVIEWS, 'utf8')) : [];
    const run = await startFixtureServer(build, generated);
    try {
        const page = await browser.newPage({permissions:['notifications']});
        page.setDefaultTimeout(8000);
        if (workerOnly) {
            await page.goto(run.base);
            await page.evaluate(() => { window.realServiceWorker = navigator.serviceWorker; });
        } else {
            await checkSettings(page, run.base);
        }
        await checkWorker(page, run.base, run.rename, run.denyLookup, generated);
    } finally {
        await browser.close();
        await run.close();
    }
}

function buildFixture() {
    const directory = mkdtempSync(path.join(__dirname, '.push-fixture-'));
    const entry = path.join(directory, 'entry.js');
    let build;
    try {
        writeFileSync(entry, `
            import React from 'react';
            import {createRoot} from 'react-dom/client';
            import {request} from '../../frontend/src/api';
            import {Appearance} from '../../frontend/src/appearance';
            import {usePushNotifications} from '../../frontend/src/push-notifications';
            const api = (path, init) => request(init?.method ?? 'GET', path,
                init?.body ? JSON.parse(init.body) : undefined);
            function App() {
                return React.createElement(Appearance, {
                    notifications: usePushNotifications(api), open: true,
                    theme: 'dark', font: 'system', chatWidth: 'full',
                    onDictation: () => {}, onBack: () => {},
                });
            }
            createRoot(document.getElementById('app')).render(React.createElement(App));
        `);
        build = spawnSync('bun', ['build', '--target=browser', entry], {encoding:'utf8', maxBuffer: 8 * 1024 * 1024});
    } finally {
        rmSync(directory, {recursive:true});
    }
    assert.equal(build.status, 0, build.stderr);
    return build;
}

async function startFixtureServer(build, generated) {
    let sessionName = 'Delivery work';
    let titleLookupAllowed = true;
    const server = createServer((request, response) => {
        if (request.url === '/') {
            response.writeHead(200, {'Content-Type': 'text/html'});
            response.end(build ? '<div id="app"></div><script src="/test.js"></script>' : '<title>Push fixture</title>');
            return;
        }
        if (request.url === '/test.js') {
            response.writeHead(200, {'Content-Type': 'text/javascript'});
            response.end(build.stdout);
            return;
        }
        // Replay the exact HTTP responses and push metadata captured by the
        // native Rust fixture. Only Web Push transport and OS display are faked.
        const url = new URL(request.url, 'http://localhost');
        if (generated.some(({push}) => url.pathname === `/api/push/session-name/${push.sessionId}`)) {
            const exact = generated.find(({push}) => url.searchParams.get('replyId') === push.replyId
                && url.searchParams.get('seq') === String(push.seq));
            response.writeHead(titleLookupAllowed ? 200 : 403, {
                'Content-Type': 'application/json', 'Cache-Control': 'no-store',
            });
            response.end(JSON.stringify(titleLookupAllowed ? exact?.details ?? {name: null} : {}));
            return;
        }
        if (url.pathname === '/api/push/session-name/4d0cca21-b715-4122-afd0-cc204dbbbd20') {
            response.writeHead(titleLookupAllowed ? 200 : 403, {
                'Content-Type': 'application/json', 'Cache-Control': 'no-store',
            });
            response.end(JSON.stringify(titleLookupAllowed ? {name: sessionName} : {}));
            return;
        }
        if (request.url !== '/service-worker.js') {
            response.writeHead(404).end();
            return;
        }
        response.writeHead(200, {'Content-Type':'text/javascript'});
        response.end(readFileSync(path.join(__dirname, '../frontend/public/service-worker.js')));
    });
    await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
    const base = `http://127.0.0.1:${server.address().port}`;
    return {
        base,
        rename: name => { sessionName = name; },
        denyLookup: () => { titleLookupAllowed = false; },
        close: () => new Promise(resolve => server.close(resolve)),
    };
}

async function checkSettings(page, base) {
    await page.addInitScript(() => {
        let subscription = null;
        window.workerFailure = false;
        window.permissionPrompts = 0;
        window.subscriptions = 0;
        window.notificationPermission = 'granted';
        Object.defineProperty(Notification, 'permission', {get: () => window.notificationPermission});
        Notification.requestPermission = async () => {
            window.permissionPrompts++;
            return window.notificationPermission = 'granted';
        };
        const registration = {active: {}, pushManager: {
            getSubscription: async () => subscription,
            subscribe: async () => {
                window.subscriptions++;
                return subscription = {
                    options: {applicationServerKey: new Uint8Array([1]).buffer},
                    expirationTime: null,
                    toJSON: () => ({
                        endpoint: 'https://wns2-ln2p.notify.windows.com/w/?token=fixture',
                        keys: {p256dh:'fixture-point',auth:'fixture-auth'},
                    }),
                    unsubscribe: async () => { subscription = null; return true; },
                };
            },
        }};
        window.realServiceWorker = navigator.serviceWorker;
        Object.defineProperty(navigator, 'serviceWorker', {value: {
            register: async () => {
                if (window.workerFailure) throw Error('registration failed');
                return registration;
            },
            ready: Promise.resolve(registration),
            getRegistration: async () => registration,
        }});
    });
    let device = false, enabled = false, offline = false, serverError = false, enrollmentDenied = false;
    let sessionAuthorized = true, historyUnavailable = false, registrationRejected = false;
    const writes = [];
    let testStatus = 201, testGate = Promise.resolve();
    const expectedProof = createHash('sha256').update(JSON.stringify([
        'https://wns2-ln2p.notify.windows.com/w/?token=fixture', 'fixture-point', 'fixture-auth',
    ])).digest('hex');
    await page.route(base + '/api/**', async route => {
        const pathname = new URL(route.request().url()).pathname;
        const method = route.request().method();
        const json = (status, body) => route.fulfill({status, json: body});
        if (method !== 'GET') writes.push(pathname + ' ' + method);
        if (pathname === '/api/browser-device') {
            assert.deepEqual(route.request().postDataJSON(), {remember:true});
            if (enrollmentDenied) return json(403, {code: 'device-required'});
            device = true;
            return json(200, {ok:true});
        }
        if (pathname === '/api/push/test') {
            assert.equal(method, 'POST');
            assert.deepEqual(route.request().postDataJSON(), {subscriptionProof:expectedProof});
            await testGate;
            if (!testStatus) return route.abort('internetdisconnected');
            return testStatus === 410
                ? json(409, {code:'push-test-reconnect'})
                : json(200, {outcome:testStatus < 300 ? 'accepted' : 'rejected',status:testStatus});
        }
        assert.equal(pathname, '/api/push');
        if (!sessionAuthorized) return json(403, {code:'session_required'});
        if (offline) return route.abort('internetdisconnected');
        if (!device) return json(403, {code:'device-required'});
        if (serverError) return json(503, {code:'notification-storage-unavailable'});
        if (historyUnavailable) return json(503, {code:'push-history-unavailable'});
        if (method === 'POST') {
            assert.equal(route.request().postDataJSON().subscription.endpoint,
                'https://wns2-ln2p.notify.windows.com/w/?token=fixture');
            if (registrationRejected) return json(400, {code:'push-subscription-invalid'});
            enabled = true;
        }
        if (method === 'DELETE') enabled = false;
        return json(200, {ok:true, enabled, publicKey:'AQ'});
    });
    const status = pattern => page.getByRole('status').filter({hasText:pattern}).waitFor();
    const button = name => page.getByRole('button', {name, exact:true}).click();
    await page.goto(base);
    await button('Notifications');
    await status(/remember this browser|device authorization/i);
    assert.deepEqual(writes, []);
    assert.equal(await page.evaluate(() => window.subscriptions), 0);
    await page.evaluate(() => { window.notificationPermission = 'denied'; });
    await button('Refresh status');
    await status(/blocked in browser settings/i);
    await button('Enable notifications');
    assert.deepEqual(writes, []);
    await page.evaluate(() => { window.notificationPermission = 'granted'; });
    sessionAuthorized = false;
    await button('Enable notifications');
    await status(/open Deck from the launcher/i);
    assert.deepEqual(writes, []);
    sessionAuthorized = true;
    enrollmentDenied = true;
    await button('Enable notifications');
    await status(/revoked|device access ended/i);
    assert.deepEqual(writes, ['/api/browser-device POST']);
    assert.equal(await page.evaluate(() => window.subscriptions), 0);
    enrollmentDenied = false;
    await button('Enable notifications');
    await status(/^On for this browser$/);
    assert.deepEqual(writes.slice(1), ['/api/browser-device POST', '/api/push POST']);
    assert.equal(await page.evaluate(() => window.permissionPrompts), 0);
    const testButton = page.getByRole('button', {name:'Send a test notification', exact:true});
    let completeTest;
    testGate = new Promise(resolve => { completeTest = resolve; });
    await testButton.click();
    await status(/sending a test notification/i);
    assert(await testButton.isDisabled());
    completeTest();
    await status(/accepted.*display/i);
    testStatus = 429;
    await testButton.click();
    await status(/rejected.*429/i);
    testStatus = 410;
    await testButton.click();
    await status(/turn notifications off and back on/i);
    testStatus = 0;
    await testButton.click();
    await status(/could not confirm the test result/i);
    await button('Disable notifications');
    await status(/^Off for this browser$/);
    offline = true;
    await button('Refresh status');
    await status(/could not reach Deck/i);
    offline = false;
    serverError = true;
    await button('Refresh status');
    await status(/notification storage/i);
    serverError = false;
    await button('Refresh status');
    await status(/^Off for this browser$/);
    historyUnavailable = true;
    await button('Refresh status');
    await status(/original history/i);
    historyUnavailable = false;
    registrationRejected = true;
    await button('Enable notifications');
    await status(/rejected.*subscription/i);
    registrationRejected = false;
    await button('Refresh status');
    await status(/^Off for this browser$/);
    await page.evaluate(() => { window.workerFailure = true; });
    await page.evaluate(() => { window.notificationPermission = 'default'; });
    await button('Enable notifications');
    await status(/service worker/i);
    assert.equal(await page.evaluate(() => window.permissionPrompts), 1);
    await page.evaluate(() => { window.workerFailure = false; });
    await button('Enable notifications');
    await status(/^On for this browser$/);
    enabled = true;
    await page.reload();
    await button('Notifications');
    await status(/reconnect notifications/i);
    console.log('Notification authorization, opt-in, off state, retry and missing subscription passed');
}

check().catch(error => { console.error(error); process.exitCode = 1; });
