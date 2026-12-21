const hostEnv = require('./host-env.cjs');
const fs = require('node:fs');
const path = require('node:path');
const assert = require('node:assert/strict');
const {spawn} = require('node:child_process');
const {createHash} = require('node:crypto');
const {setTimeout: wait} = require('node:timers/promises');

function executable(file) {
  assert(file && path.isAbsolute(file) && fs.statSync(file).isFile(), 'Expected an absolute executable path');
  fs.accessSync(file, fs.constants.X_OK);
  return file;
}

function silence() {
  const wav = Buffer.alloc(44 + 32000);
  wav.write('RIFF');
  wav.writeUInt32LE(wav.length - 8, 4);
  wav.write('WAVEfmt ', 8);
  wav.writeUInt32LE(16, 16);
  wav.writeUInt16LE(1, 20);
  wav.writeUInt16LE(1, 22);
  wav.writeUInt32LE(16000, 24);
  wav.writeUInt32LE(32000, 28);
  wav.writeUInt16LE(2, 32);
  wav.writeUInt16LE(16, 34);
  wav.write('data', 36);
  wav.writeUInt32LE(32000, 40);
  return wav;
}

async function connect(state, host, previous) {
  const file = path.join(state, 'launcher.json');
  for (let i = 0; i < 400; i++) {
    assert(host.exitCode === null && !host.signalCode, 'Fixture host exited during startup');
    if (fs.existsSync(file)) {
      const record = fs.readFileSync(file, 'utf8');
      if (!record) { await wait(50); continue; }
      const launcher = JSON.parse(record);
      if (launcher.admin === previous) { await wait(50); continue; }
      assert(/^127\.0\.0\.1:\d+$/.test(launcher.host), 'Expected loopback launcher');
      const base = 'http://' + launcher.host;
      const post = (route, body) => fetch(base + route, {
        method:'POST', headers:{Origin:base}, body, redirect:'error', signal:AbortSignal.timeout(5000)
      });
      const response = await post('/launch', launcher.admin);
      assert.equal(response.status, 200);
      const {url} = await response.json();
      assert.equal(new URL(url).origin, base);
      return {base, url, async authenticate() {
        const auth = await post('/auth', new URL(url).hash.slice(1));
        assert.equal(auth.status, 204);
        const Cookie = auth.headers.get('set-cookie').split(';')[0];
        return async (route = '', method = 'GET', data, status = 200, headers = {}, signal = AbortSignal.timeout(90000)) => {
          const audio = Buffer.isBuffer(data);
          const r = await fetch(base + '/api/dictation' + route, {
            method, headers:{Cookie, Origin:base, 'Content-Type':audio?'audio/wav':'application/json', ...headers},
            body:audio ? data : JSON.stringify(data), redirect:'error', signal
          });
          assert.equal(r.status, status, method + ' /api/dictation' + route);
          return r.json();
        };
      }};
    }
    await wait(50);
  }
  throw Error('Fixture launcher deadline');
}

async function run(name, test) {
  assert(['linux','darwin'].includes(process.platform), 'Unsupported platform');
  const binary = executable(path.resolve(process.argv[2] || 'dist/deck2'));
  const out = path.resolve(process.env.DECK2_EVIDENCE_DIR || 'target/dictation-' + name);
  fs.mkdirSync(out, {recursive:true});
  const started = performance.now();
  const result = {binarySha256:createHash('sha256').update(fs.readFileSync(binary)).digest('hex'), checks:[], passed:false};
  const root = fs.realpathSync(fs.mkdtempSync('/tmp/d2-'));
  const project = path.join(root, 'project'), codex = path.join(root, 'codex');
  const handy = path.join(root, 'Handy fixture');
  async function serve(check, {isolated=false, engine=handy, simulateWsl=false} = {}) {
    const state = path.join(root, isolated ? 's2' : 's');
    fs.mkdirSync(state, {recursive:true, mode:0o700});
    const file = path.join(state, 'launcher.json');
    const previous = fs.existsSync(file) && JSON.parse(fs.readFileSync(file)).admin;
    const env = {
      HOME:root, TMPDIR:root, CODEX_HOME:root+'/native', XDG_STATE_HOME:root+'/state',
      XDG_DATA_HOME:root+'/data', XDG_CONFIG_HOME:root+'/config', XDG_CACHE_HOME:root+'/cache',
      PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin', LANG:'en_US.UTF-8'
    };
    if (engine) env.DECK_HANDY_CLI = engine;
    for (const key of ['DISPLAY','WAYLAND_DISPLAY','XDG_RUNTIME_DIR','XAUTHORITY','GDK_BACKEND']) {
      if (process.env[key]) env[key] = process.env[key];
    }
    if (simulateWsl) env.WSL_DISTRO_NAME = 'DeckTest';
    const host = spawn(binary, ['serve','--foreground','--project',project,'--state-dir',state,
      '--codex',codex,'--no-open',...(isolated?['--artifact-store',root+'/other']:[])],
      {env: hostEnv(env), cwd:root, stdio:'ignore'});
    const exited = new Promise(resolve => host.once('exit', resolve).once('error', resolve));
    try {
      assert(host.pid, 'Could not launch fixture host');
      await check(await connect(state, host, previous));
    } finally {
      if (host.pid) {
        host.kill('SIGINT');
        const timer = setTimeout(() => host.kill('SIGKILL'), 10000);
        const code = await exited;
        clearTimeout(timer);
        assert.equal(code, 0, 'Fixture host did not settle cleanly');
      }
    }
  }
  try {
    fs.mkdirSync(project, {mode:0o700});
    fs.copyFileSync(path.join(__dirname,'../../crates/host/tests/fake_session_native.py'), codex);
    fs.chmodSync(codex, 0o700);
    await test({root, handy, serve, result, out, owned:root+'/.local/share/deck2-managed-v1/dictation'});
    result.passed = true;
  } finally {
    fs.rmSync(root, {recursive:true, force:true});
    result.durationMs = Math.round(performance.now() - started);
    fs.writeFileSync(path.join(out,'result.json'), JSON.stringify(result,null,2));
    console.log(JSON.stringify(result));
  }
}

module.exports = {fakeModelId:'fixture-labs/parakeet-ultra-v2', run, executable, silence, wait};
