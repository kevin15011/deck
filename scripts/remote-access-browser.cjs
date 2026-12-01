// Exercise the shipped browser bundle with disposable HTTP and HTTPS API fixtures.
const assert = require('node:assert/strict');
const {execFileSync} = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const https = require('node:https');
const os = require('node:os');
const path = require('node:path');
const {chromium} = require('playwright');

const assets = path.resolve(__dirname, '../dist/assets');
const session = 'phone-fixture';
const cursor = 'a'.repeat(32) + ':0';
const workspace = {
 api: 7, host_id: 'remote-fixture', session, project: '/fixture', runner: 'codex',
 availability: null, team_availability: null, queue_paused: false, steering_unavailable: '',
 sessions: [{id: session, title: 'Remote fixture workspace', native: null}],
 receipts: [], tasks: [], trusted: true,
};
const scope = 'deck2.host.remote-fixture.project.%2Ffixture.session.phone-fixture.';
const savedDraft = 'Phone draft survives pairing errors.';
const pending = JSON.stringify({
 id: 'retained-command', session, prompt: 'Retained input', mode: 'read_only',
 fresh: false, attachments: [], target: null, queue: false,
});
const token = 'pairing-link-fixture';
const code = '01234567';
const replacementCode = '02345678';
const qr = 'data:image/svg+xml;base64,' + Buffer.from(
 '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 21 21"><rect width="21" height="21" fill="white"/><rect x="4" y="4" width="7" height="7"/></svg>',
).toString('base64');

const servers = [];
const phoneStreams = new Set();
const redemptions = [];
const updates = [];
let origin, browser, paired = false, revoked = false, phoneManagementCalls = 0;
let status = {revision: 0, desiredEnabled: false, phase: 'loginRequired', origin: null, verifiedAt: null,
 step: 'Start Tailscale.', shell: 'PowerShell', command: 'tailscale.exe up'};
let failNextPairing = false;
let pairingCount = 0;
let challenge;

function handler(phone){
 return async (req, res) => {
  const url = new URL(req.url, 'http://fixture');
  const json = (body, code = 200, headers = {}) => {
   res.writeHead(code, {'Content-Type':'application/json', ...headers});
   res.end(JSON.stringify(body));
  };
  const body = async () => {
   const chunks = [];
   for await (const chunk of req) chunks.push(chunk);
   return JSON.parse(Buffer.concat(chunks).toString());
  };
  const admitted = !phone || (!revoked && /(?:^|; )fixture-phone=yes(?:;|$)/.test(req.headers.cookie ?? ''));
  if (url.pathname === '/api/workspace'){
   return admitted
    ? json(workspace, 200, {'X-Deck-Workspace-Cursor': cursor})
    : json({code:'pairing-required', message:'Pair this device from Deck on your computer'}, 403);
  }
  if (url.pathname === '/api/workspace/events'){
   if (!admitted) return json({code:'pairing-required'}, 403);
   res.writeHead(200, {'Content-Type':'text/event-stream', 'Cache-Control':'no-store'});
   res.write('event: heartbeat\ndata: {}\n\n');
   if (phone){
    phoneStreams.add(res);
    res.on('close', () => phoneStreams.delete(res));
    res.write('id: ' + 'a'.repeat(32) + ':1\nevent: delta\ndata: ' + JSON.stringify({
     fields:{}, removed:[], collections:{sessions:{removed:[], changed:[{
      ...workspace.sessions[0], title:'Workspace updated over SSE',
     }]}},
    }) + '\n\n');
   }
   return;
  }
  if (url.pathname === '/pair' && phone){
   const submitted = await body();
   redemptions.push(submitted);
   if (!challenge || (submitted.token !== challenge.token && submitted.code !== challenge.code)){
    return json({code:'pairing-invalid', message:'Pairing is invalid or expired'}, 401);
   }
   challenge = undefined;
   paired = true;
   return json({ok:true}, 200, {'Set-Cookie':'fixture-phone=yes; Path=/; Secure; HttpOnly; SameSite=Strict'});
  }
  if (url.pathname === '/api/browser-device'){
   return json({available:!phone, remembered:false, expiresAt:null, canManageRemoteAccess:!phone});
  }
  if (url.pathname.startsWith('/api/remote-access')){
   if (phone){phoneManagementCalls++; return json({}, 403);}
   if (url.pathname === '/api/remote-access'){
    if (req.method === 'PUT'){
     const submitted = await body();
     updates.push(submitted);
     if (submitted.expectedRevision !== status.revision) return json({message:'Stale revision'}, 409);
     status = {revision:status.revision + 1, desiredEnabled:submitted.enabled,
      mode:submitted.mode || status.mode || 'managed',
      phase:submitted.enabled ? 'ready' : 'available', origin, verifiedAt:submitted.enabled ? Date.now() : null, step:null};
    }
    return json(status);
   }
   if (url.pathname === '/api/remote-access/pairings'){
    if (failNextPairing){
     failNextPairing = false;
     return json({message:'Remote access is waiting for a verified HTTPS transport'}, 409);
    }
    pairingCount++;
    challenge = {token, code:pairingCount < 4 ? '0000000' + pairingCount : pairingCount === 4 ? code : replacementCode};
    return json({url:origin + '/#pair=' + token, code:challenge.code, expiresAt:Date.now() + 60_000, qrSvgDataUrl:qr});
   }
   if (url.pathname === '/api/remote-access/devices'){
    return json({devices:paired ? [{id:'phone', name:'Fixture phone', expiresAt:'2099-01-01T00:00:00Z',
     revokedAt:revoked ? new Date().toISOString() : null}] : []});
   }
   if (req.method === 'DELETE' && url.pathname === '/api/remote-access/devices/phone'){
    revoked = true;
    for (const stream of phoneStreams) stream.destroy();
    return json({ok:true});
   }
  }
  if (url.pathname.startsWith('/api/')) return json({}, 404);
  const asset = path.resolve(assets, '.' + (url.pathname === '/' ? '/index.html' : url.pathname));
  if (!asset.startsWith(assets + path.sep) || !fs.existsSync(asset)){
   res.writeHead(404).end();
   return;
  }
  const mime = {'.html':'text/html', '.js':'text/javascript', '.css':'text/css',
   '.svg':'image/svg+xml', '.png':'image/png', '.woff2':'font/woff2'};
  res.writeHead(200, {'Content-Type':mime[path.extname(asset)] || 'application/octet-stream',
   'Content-Security-Policy':"img-src 'self' data:"});
  fs.createReadStream(asset).pipe(res);
 };
}

async function listen(server){
 servers.push(server);
 await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
 return server.address().port;
}

async function settings(page){
 const button = page.getByRole('button', {name:'Settings', exact:true});
 if (!(await button.isVisible())) await page.getByRole('button', {name:/^Open projects and sessions/}).click();
 await button.click();
 await page.getByRole('button', {name:'Application', exact:true}).click();
 return page.getByRole('region', {name:'Connect phone'});
}

async function main(){
 const temporary = fs.mkdtempSync(path.join(os.tmpdir(), 'deck2-remote-browser-'));
 try {
  const key = path.join(temporary, 'key.pem'), cert = path.join(temporary, 'cert.pem');
  execFileSync('openssl', ['req','-x509','-nodes','-newkey','rsa:2048','-days','1','-subj','/CN=127.0.0.1',
   '-keyout',key,'-out',cert], {stdio:'ignore'});
  origin = 'https://127.0.0.1:' + await listen(https.createServer({
   key:fs.readFileSync(key), cert:fs.readFileSync(cert),
  }, handler(true)));
  const desktopOrigin = 'http://127.0.0.1:' + await listen(http.createServer(handler(false)));
  browser = await chromium.launch({executablePath: process.env.DECK2_CHROMIUM || undefined, args:['--no-sandbox']});
  const desktop = await browser.newContext({viewport:{width:1365,height:900}, reducedMotion:'reduce'});
  const pc = await desktop.newPage();
  pc.setDefaultTimeout(8000);
  await pc.goto(desktopOrigin);
  const composer = pc.locator('#prompt');
  await composer.fill('PC draft before pairing.');
  let card = await settings(pc);
  await card.getByText('PowerShell', {exact:true}).waitFor();
  await card.getByText('tailscale.exe up', {exact:true}).waitFor();
  status = {...status, phase:'available', shell:undefined, command:undefined, step:null};
  await card.getByRole('button', {name:'Re-check'}).click();
  await card.getByRole('button', {name:'Enable', exact:true}).click();
  await card.getByRole('button', {name:'Copy address'}).waitFor();
  assert.equal(await card.getByText(origin, {exact:true}).count(), 1);
  failNextPairing = true;
  await card.getByRole('button', {name:'Pair phone', exact:true}).click();
  await card.getByRole('alert').getByText(/waiting for a verified HTTPS transport/).waitFor();
  await card.getByRole('button', {name:'Pair phone', exact:true}).click();
  const image = card.getByRole('img', {name:'Phone pairing QR code'});
  assert.equal(await image.getAttribute('src'), qr);
  await image.evaluate(element => element.decode());
  await card.getByText('0000 0001', {exact:true}).waitFor();
  assert.equal(await card.getByRole('button', {name:'Generate new code', exact:true}).count(), 2);
  await card.getByRole('region', {name:'Pairing code'}).getByRole('button', {name:'Generate new code'}).click();
  await card.getByText('0000 0002', {exact:true}).waitFor();
  await card.getByRole('button', {name:'Hide', exact:true}).click();
  await image.waitFor({state:'hidden'});
  await card.getByRole('button', {name:'Pair phone', exact:true}).click();
  await card.getByText('0000 0003', {exact:true}).waitFor();
  await pc.getByRole('button', {name:'Close settings'}).click();
  assert.equal(await composer.inputValue(), 'PC draft before pairing.');
  await composer.fill('PC draft after pairing.');
  card = await settings(pc);
  await card.getByRole('button', {name:'Pair phone'}).waitFor();
  assert.equal(await card.getByRole('img', {name:'Phone pairing QR code'}).count(), 0);

  await card.getByRole('button', {name:'Pair phone', exact:true}).click();
  await image.waitFor();

  const linked = await browser.newContext({ignoreHTTPSErrors:true, reducedMotion:'reduce'});
  const link = await linked.newPage();
  link.setDefaultTimeout(8000);
  await link.goto(origin + '/#pair=' + token);
  await link.getByRole('heading', {name:'Workspace updated over SSE'}).waitFor();
  assert.equal(new URL(link.url()).hash, '');
  assert.deepEqual(redemptions.at(-1), {token});
  assert.equal(await link.getByRole('button', {name:'Remember this device'}).count(), 0);
  await card.getByText('Device paired!', {exact:true}).waitFor();
  assert.equal(await image.count(), 0);
  assert.equal(await card.getByText('0123 4567', {exact:true}).count(), 0);
  await card.getByRole('button', {name:'Revoke Fixture phone'}).waitFor();
  await linked.close();

  const mobile = await browser.newContext({ignoreHTTPSErrors:true, viewport:{width:390,height:844}, reducedMotion:'reduce'});
  const phone = await mobile.newPage();
  phone.setDefaultTimeout(8000);
  await phone.goto(origin);
  const field = phone.getByLabel('8-digit pairing code');
  await field.waitFor();
  await phone.evaluate(({scope, savedDraft, pending}) => {
   localStorage.setItem(scope + 'draft', savedDraft);
   localStorage.setItem(scope + 'pending-command.retained-command', pending);
  }, {scope, savedDraft, pending});
  await phone.goto(origin + '/?session=' + session + '#pair=expired-link');
  await field.waitFor();
  assert.equal(new URL(phone.url()).searchParams.get('session'), session);
  assert.deepEqual(redemptions.at(-1), {token:'expired-link'});
  await field.fill('0123 4567');
  await phone.getByRole('button', {name:'Pair device'}).click();
  await phone.getByRole('form', {name:'Enter pairing code'}).getByRole('alert').filter({hasText:'Generate new code'}).waitFor();
  assert.equal(await field.inputValue(), code);
  assert.equal(new URL(phone.url()).hash, '');
  assert.deepEqual(await phone.evaluate(scope => [
   localStorage.getItem(scope + 'draft'), localStorage.getItem(scope + 'pending-command.retained-command'),
  ], scope), [savedDraft, pending]);
  await card.getByRole('button', {name:'Pair another device'}).click();
  await image.waitFor();
  await field.fill('0234-5678');
  await phone.getByRole('button', {name:'Pair device'}).click();
  await phone.getByRole('heading', {name:'Workspace updated over SSE'}).waitFor();
  assert.deepEqual(redemptions.slice(-2), [{code}, {code:replacementCode}]);
  assert.equal(await phone.locator('#prompt').inputValue(), savedDraft);
  await settings(phone);
  await phone.getByRole('heading', {name:'Browser access'}).waitFor();
  await phone.getByText('Changes are unavailable', {exact:false}).waitFor();
  assert.equal(await phone.getByRole('region', {name:'Connect phone'}).count(), 0);
  assert.equal(phoneManagementCalls, 0);
  await phone.getByRole('button', {name:'Close settings'}).click();

  await card.getByRole('button', {name:'Re-check'}).click();
  await card.getByRole('button', {name:'Revoke Fixture phone'}).click();
  await field.waitFor();
  await card.getByText('No paired devices.').waitFor();
  await card.getByRole('button', {name:'Disable', exact:true}).click();
  await card.getByRole('button', {name:'Enable', exact:true}).waitFor();
  assert.deepEqual(updates, [{enabled:true, expectedRevision:0}, {enabled:false, expectedRevision:1}]);

  status = {...status, phase:'funnelConflict', alternatePort:8443, step:'Choose a checked port.'};
  await card.getByRole('button', {name:'Re-check'}).click();
  const port = card.getByRole('button', {name:'Use port 8443'});
  await port.waitFor();
  assert.equal(updates.length, 2);
  await port.click();
  await card.getByRole('button', {name:'Pair phone'}).waitFor();
  assert.deepEqual(updates.at(-1), {enabled:true, expectedRevision:2, publicPort:8443});

  const manualCommand = 'sudo tailscale serve --https=8443 --set-path=/ http://127.0.0.1:3333';
  status = {...status, phase:'operatorRequired', verifiedAt:null, step:'Grant operator access or use manual mode.',
   shell:'WSL', manualCommand};
  await card.getByRole('button', {name:'Re-check'}).click();
  await card.getByText(manualCommand, {exact:true}).waitFor();
  await card.getByRole('button', {name:'Use manual mode'}).click();
  await card.getByRole('button', {name:'Pair phone'}).waitFor();
  assert.deepEqual(updates.at(-1), {enabled:true, expectedRevision:3, mode:'manual'});
  await pc.getByRole('button', {name:'Close settings'}).click();
  assert.equal(await composer.inputValue(), 'PC draft after pairing.');
  await composer.fill('Still drafting on the PC after revocation.');
  console.log('PASS: setup, explicit port and manual mode, local error recovery, QR display, code regeneration, live redemption detection, fragment removal, leading-zero pairing, draft and identity retention, SSE, revocation, and PC drafting.');
 } finally {
  await browser?.close();
  for (const server of servers){
   server.closeAllConnections();
   await new Promise(resolve => server.close(resolve));
  }
  fs.rmSync(temporary, {recursive:true, force:true});
 }
}

main().catch(error => {console.error(error); process.exitCode = 1;});
