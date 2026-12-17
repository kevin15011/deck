// Opt in with a trusted Handy executable prepared for a disposable HOME.
// The fixture must expose an offline model. Never point this at a personal profile.
const fs = require('node:fs');
const assert = require('node:assert/strict');
const {run, executable, silence, wait} = require('./fixtures/dictation.cjs');

async function qualify() {
  const engine = executable(process.env.DECK2_TEST_HANDY_CLI);
  const selected = process.env.DECK2_TEST_HANDY_MODEL;
  assert(selected, 'Missing explicit fixture model ID');
  await run('native', async ({root, serve, owned, result}) => {
    if (process.platform === 'darwin' && process.env.DECK2_TEST_HANDY_APP) {
      // Discovery only. Never enable the unwrapped application in this process.
      const bundle = fs.realpathSync(process.env.DECK2_TEST_HANDY_APP);
      assert(bundle.endsWith('.app'));
      fs.mkdirSync(root+'/Applications', {mode:0o700});
      fs.symlinkSync(bundle, root+'/Applications/Handy.app');
      await serve(async ({authenticate}) => {
        const call = await authenticate();
        const signal = AbortSignal.timeout(15000);
        let info;
        do {
          info = await call('', 'GET', undefined, 200, {}, signal);
          if (info.active) await wait(100, undefined, {signal});
        } while (info.active);
        assert.equal(info.state,'disabled');
        assert.equal(info.source,'bundle');
        assert(info.path.startsWith(bundle+'/Contents/MacOS/') && info.version);
        result.checks.push('Signed user Applications discovery and version without a CLI override');
      }, {engine:null, isolated:true});
    }
    await serve(async ({authenticate}) => {
      const call = await authenticate();
      assert.equal((await call()).state, 'disabled');
      const catalog = await call('/settings','PUT',{enabled:true,selected:null});
      assert(catalog.source === 'override' && catalog.state === 'unverified' && catalog.available);
      assert(catalog.models.some(m => m.id === selected && m.downloaded && !m.downloading));
      const prefs = await call('/settings','PUT',{enabled:true, selected});
      assert(prefs.selected === selected && prefs.available);
      const clip = await call('/transcriptions','POST',silence());
      assert(clip.ok === true && clip.modelId === selected && typeof clip.text === 'string');
      assert(clip.audioMs === 1000 && Number.isSafeInteger(clip.elapsedMs) && clip.elapsedMs >= 0);
      const summary = await call();
      assert(summary.state === 'verified' && summary.lastRun.modelId === selected);
      assert(summary.lastRun.audioMs === clip.audioMs && summary.lastRun.elapsedMs === clip.elapsedMs);
      assert(fs.readdirSync(owned+'/tmp').length === 0);
      Object.assign(result, {platform:summary.platform, arch:summary.arch, audioMs:clip.audioMs,
        elapsedMs:clip.elapsedMs, empty:clip.text.length === 0, backendReported:!!clip.backend});
      result.checks.push('Synthetic silence processed and scratch removed. No accuracy claim.');
    }, {engine});
    const sample = process.env.DECK2_TEST_HANDY_WAV;
    if (sample) {
      await serve(async connection => {
        result.live = await require('./fixtures/handy-live.cjs')(connection, sample, selected);
        assert(fs.readdirSync(owned+'/tmp').length === 0);
        result.checks.push('Rolling preview before end of sample, final insertion on Stop, no submission');
      }, {engine});
    }
  });
}
qualify().catch(error => {
  console.error('Native check failed. Verify explicit DECK2_TEST_HANDY_CLI, DECK2_TEST_HANDY_MODEL, graphical access and isolated model availability.',
    error.stack?.split('\n').find(line => line.includes('at ') && line.includes('dictation-native.cjs:'))?.match(/:\d+:\d+/)?.[0] || '');
  process.exitCode = 1;
});
