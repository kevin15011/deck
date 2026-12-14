// Real authenticated host, isolated default and explicit stores, synthetic legacy files.
const fs = require('node:fs');
const assert = require('node:assert/strict');
const {run, fakeModelId, silence, wait} = require('./fixtures/dictation.cjs');

run('compat', async ({root, owned, handy, serve, result}) => {
  const settings = JSON.stringify({selected:'large-v3-turbo-q5_0', language:'es'});
  const paths = [owned, root+'/state/deck/dictation'];
  const legacy = new Map();
  for (const parent of paths) {
    fs.mkdirSync(parent+'/models', {recursive:true, mode:0o700});
    for (const [name, data] of [['settings.json',settings],['models/ggml-large-v3-turbo-q5_0.bin','synthetic']]) {
      const file = parent+'/'+name;
      fs.writeFileSync(file, data, {mode:0o600});
      legacy.set(file, {data, ino:fs.statSync(file).ino, ctime:fs.statSync(file).ctimeMs});
    }
  }
  const install = () => {
    fs.copyFileSync(__dirname+'/fixtures/handy.py', handy);
    fs.chmodSync(handy, 0o700);
  };
  const catalog = downloaded => fs.writeFileSync(root+'/catalog.json', JSON.stringify([
    {id:fakeModelId,name:'Parakeet Ultra',is_downloaded:downloaded,is_downloading:false,supported_languages:['es']},
    {id:'pending',name:'Pending',is_downloaded:false,is_downloading:true}
  ]));
  const calls = () => fs.existsSync(root+'/calls') ? fs.readFileSync(root+'/calls','utf8').trim().split('\n') : [];
  const enable = {enabled:true, selected:null};
  let graphical;
  await serve(async ({base, authenticate}) => {
    const unauthorized = await fetch(base+'/api/dictation', {redirect:'error'});
    assert.equal(unauthorized.status, 403);
    const call = await authenticate();
    const initial = await call();
    assert.equal(initial.state, 'disabled');
    assert.equal(initial.selected, null);
    assert.equal(initial.legacyLanguage, 'es');
    assert.equal((await call('/settings','PUT',{...enable,path:handy},400)).code,'dictation-settings-invalid');
    assert.equal((await call('/settings','PUT',enable)).state,'invalid');
    const upload = (status, headers) => call('/transcriptions','POST',silence(),status,headers);
    assert.equal((await upload(409, {'X-Deck-Dictation-Sequence':'1'})).code,'dictation-upgrade-required');
    assert.equal((await upload(415, {'Content-Type':'text/plain'})).code,'dictation-audio-format');
    assert.equal((await call('/legacy/preview','POST')).items.length,0);
    result.checks.push('Authentication, legacy isolation, invalid override, settings and upload validation');
    catalog(true);
    install();
    const ready = await call('/refresh','POST');
    assert.equal(ready.source,'override');
    assert.equal(ready.path,handy);
    graphical = ready.state !== 'display';
    if (!graphical) {
      assert.equal(process.platform,'linux');
      assert.equal(ready.available,false);
      assert.equal((await upload(409)).code,'dictation-display');
      assert.deepEqual(calls(),[]);
      result.checks.push('Headless host blocked inference. Catalog and inference checks not exercised.');
      return;
    }
    assert.equal(ready.state,'unverified');
    assert.equal(ready.available,true);
    assert.deepEqual(calls(),[]);
    assert.equal((await call('/settings','PUT',{...enable,selected:'pending'},400)).code,'dictation-model-invalid');
    const tested = await call('/test','POST');
    assert.equal(tested.state,'verified');
    assert.equal(tested.lastRun.modelId,fakeModelId);
    assert.equal((await call('/settings','PUT',{...enable,selected:fakeModelId})).state,'unverified');
    const run = await upload(200);
    assert(run.ok && run.audioMs === 1000 && run.text === '' && run.modelId === fakeModelId);
    assert.deepEqual(calls(),['default',fakeModelId]);
    assert.deepEqual(fs.readdirSync(owned+'/tmp'),[]);
    catalog(false);
    await wait(300); // Refresh coalesces bursts for 250 ms.
    const drift = await call('/refresh','POST');
    assert.equal(drift.state,'model-missing');
    assert.equal(drift.available,false);
    assert(!drift.lastRun);
    assert.equal((await upload(409)).code,'dictation-model-missing');
    assert.deepEqual(calls(),['default',fakeModelId]);
    catalog(true);
    fs.unlinkSync(handy);
    assert.equal((await call()).state,'invalid');
    install();
    assert.equal((await call()).state,'unverified');
    result.checks.push('Default and explicit argv, private WAV, empty result, cleanup, model and executable drift');
  });
  await serve(async ({authenticate}) => {
    const call = await authenticate();
    const deadline = AbortSignal.timeout(10000);
    let summary;
    do {
      summary = await call('', 'GET', undefined, 200, {}, deadline);
      assert.equal(summary.enabled,true);
      assert.equal(summary.selected,graphical?fakeModelId:null);
      if (summary.active === true) await wait(50, undefined, {signal:deadline});
    } while (summary.active === true);
    assert.equal(summary.active,false);
    if (graphical) assert(summary.models.some(m => m.id === fakeModelId && m.downloaded && !m.downloading));
    assert.equal(summary.state,graphical?'unverified':'display');
    assert(!summary.lastRun);
  });
  await serve(async ({authenticate}) => {
    const call = await authenticate();
    const summary = await call();
    assert.equal(summary.state,'disabled');
    assert.equal(summary.selected,null);
    assert(!summary.legacyLanguage);
    if (process.platform === 'linux') {
      assert.equal(summary.platform,'wsl');
      const checked = await call('/settings','PUT',enable);
      assert.equal(checked.available,graphical);
      assert.equal(checked.state,graphical?'unverified':'display');
      result.checks.push('Simulated WSL marker with the Linux runner display environment');
    }
  }, {isolated:true, simulateWsl:process.platform === 'linux'});
  for (const [file, expected] of legacy) {
    const {ino,ctimeMs} = fs.statSync(file);
    assert.deepEqual({ino,ctime:ctimeMs,data:fs.readFileSync(file,'utf8')},expected);
  }
  for (const parent of paths) assert.deepEqual(fs.readdirSync(parent+'/models'),['ggml-large-v3-turbo-q5_0.bin']);
  assert.deepEqual(fs.readdirSync(paths[1]).sort(),['models','settings.json']);
  result.checks.push('Restart retained preferences, separate store started disabled, legacy identities and bytes unchanged');
}).catch(error => { console.error(error); process.exitCode = 1; });
