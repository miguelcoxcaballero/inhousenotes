// Manual CI only. No signing, APK assembly, deletion of user data, or connection to a real account.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { createHash } from 'node:crypto';
import { once } from 'node:events';
import fs from 'node:fs/promises';
import path from 'node:path';
import { createInterface } from 'node:readline';
import { setTimeout as delay } from 'node:timers/promises';
import { promisify } from 'node:util';
import { startMock } from '../../tests/v6/mock/http.mjs';

const pkg = 'com.local.inhousenotes';
const events = 100_000;
// TCG-only emulators can spend minutes just installing a build. Keep the
// input count, distribution, instrumentation and pass criteria identical.
const software = process.env.IHN_SOFTWARE_AVD === '1';
const exec = promisify(execFile);
const adb = async (...args) => (await exec('adb', args, { timeout: software ? 480_000 : 90_000, maxBuffer: 8 << 20 })).stdout.trim();
const shell = (...args) => adb('shell', ...args);

function argumentsFor(seed, gestures = false) {
  assert.match(seed, /^[1-9]\d{0,8}$/);
  // Restrict activities to Notes and keep random keys away from global device controls.
  // Separate pointer stress for software emulation. Never weaken the
  // default mixed-input run or turn a partial result into a pass.
  const input = gestures
    ? ['--pct-touch', '15', '--pct-motion', '80', '--pct-pinchzoom', '5']
    : ['--pct-syskeys', '0', '--pct-rotation', '1', '--pct-pinchzoom', '4'];
  return ['shell', 'monkey', '-p', pkg, '-s', seed, '-v', '--throttle', '5', ...input,
    '--monitor-native-crashes', '--kill-process-after-error', String(events)];
}

function observe() {
  const state = { injected: null, finished: false, errors: new Set(), tail: [] };
  return {
    monkey(line) {
      const match = /^\s*Events injected:\s*(\d+)\s*$/.exec(line);
      if (match) state.injected = Number(match[1]);
      if (/^\s*\/\/\s*Monkey finished\s*$/.test(line)) state.finished = true;
      if (/\/\/\s*(CRASH|NOT RESPONDING|WATCHDOG|native crash)|ANR in |FATAL EXCEPTION/i.test(line)) {
        state.errors.add('Monkey reported crash, ANR or watchdog');
      }
      if (/Monkey aborted|system appears to have crashed|Error: |Injection Failed|security exception/i.test(line)) {
        state.errors.add('Monkey reported aborted or rejected events');
      }
      if (state.tail.length >= 20) state.tail.shift();
      state.tail.push(line.slice(0, 240));
    },
    logcat(line) {
      if (!line.includes(pkg)) return;
      if (/am_anr|ANR in |not responding/i.test(line)) state.errors.add('Android ANR');
      if (/am_crash|FATAL EXCEPTION|AndroidRuntime.*Process:|>>> .* <<<|Fatal signal/i.test(line)) {
        state.errors.add('Android crash');
      }
      if (/panicked at|engine (stopped|failed)/i.test(line)) state.errors.add('native engine failure');
    },
    result(exit, logOk) {
      const complete = exit === 0 && state.injected === events && state.finished && logOk;
      return { complete, ok: complete && !state.errors.size, injected: state.injected,
        exit, logOk, finished: state.finished, errors: [...state.errors], tail: state.tail };
    }
  };
}

function selfTest() {
  const finished = ['Events injected: 100000', '## Network stats: elapsed time=850000ms', '// Monkey finished'];
  const check = ({ out = finished, log = [], code = 0, logOk = true }) => {
    const o = observe();
    out.forEach(o.monkey);
    log.forEach(o.logcat);
    return o.result(code, logOk).ok;
  };
  assert.ok(check({ log: ['I/am_crash: [0,1,another.package,0]'] }));
  assert.ok(!check({ code: null }));
  assert.ok(!check({ code: 1 }));
  assert.ok(!check({ logOk: false }));
  assert.ok(!check({ out: ['Events injected: 99999', '// Monkey finished'] }));
  assert.ok(!check({ out: ['Events injected: 100000'] }));
  assert.ok(!check({ out: ['// Monkey finished'] }));
  for (const msg of ['// NOT RESPONDING: ' + pkg, '// CRASH: ' + pkg, '** Monkey aborted due to error.',
    '// Native crash', '// Injection Failed', '** Security exception', 'System appears to have crashed at event 100']) {
    assert.ok(!check({ out: [msg, ...finished] }), msg);
  }
  for (const msg of ['I/am_crash: [0,1234,' + pkg + ',0]', 'I/am_anr: [0,1234,' + pkg + ',0]',
    'E/ActivityManager: ANR in ' + pkg, 'F/DEBUG: pid: 3 >>> ' + pkg + ' <<<',
    'E/AndroidRuntime: Process: ' + pkg + ', PID: 29']) {
    assert.ok(!check({ log: [msg] }), msg);
  }
  assert.throws(() => argumentsFor('4 --ignore-crashes'));
  assert.equal(argumentsFor('42').at(-1), '100000');
  const pointer = argumentsFor('42', true);
  assert.equal(pointer.at(-1), '100000');
  assert.deepEqual(pointer.slice(pointer.indexOf('--pct-touch'), -3),
    ['--pct-touch', '15', '--pct-motion', '80', '--pct-pinchzoom', '5']);
  assert.ok(argumentsFor('42').includes('--pct-rotation'));
  assert.ok(pointer.includes('--monitor-native-crashes'));
  assert.throws(() => argumentsFor('42 --ignore-timeouts', true));
  console.log('Monkey parser and seed checks passed');
}

function watch(args, consume) {
  const child = spawn('adb', args, { stdio: ['ignore', 'pipe', 'pipe'] });
  const done = once(child, 'close');
  for (const input of [child.stdout, child.stderr]) {
    const lines = createInterface({ input, crlfDelay: Infinity });
    lines.on('line', consume);
  }
  return { child, done };
}

async function run() {
  const env = process.env;
  const gestures = env.IHN_MONKEY_GESTURES === '1';
  if (gestures) assert.ok(software, 'the mixed-input run is mandatory on CI');
  const args = argumentsFor(env.IHN_MONKEY_SEED, gestures);
  const returning = env.IHN_MONKEY_PROFILE === '1';
  if (returning) assert.ok(software, 'only a disposable software emulator may provision a mock session');
  assert.match(env.IHN_SOURCE_RUN, /^[1-9]\d{0,18}$/);
  const out = path.join(env.RUNNER_TEMP, 'ihn-monkey');
  const apk = env.IHN_BENCHMARK_APK;
  const git = async (...args) => (await exec('git', args)).stdout.trim();
  const verifierCommit = await git('rev-parse', 'HEAD');
  const commit = env.IHN_APK_COMMIT || verifierCommit;
  assert.match(commit, /^[0-9a-f]{40}$/);
  // A local verifier may be newer than the existing benchmark. Never assign
  // a result to a different engine, APK or Google mock.
  assert.equal(await git('diff', '--name-only', commit, verifierCommit, '--', 'native', 'rust', 'tests/v6',
    'shared', 'vendor', 'package-lock.json', ':(exclude)native/stress'), '', 'select matching application sources');
  assert.equal(await git('status', '--porcelain', '--', 'native', 'rust', 'tests/v6'), '');
  assert.equal(await shell('getprop', 'ro.kernel.qemu'), '1', 'a fresh emulator is required');
  assert.equal(await shell('pm', 'list', 'packages', pkg), '', 'a pre-existing installation must be left alone');
  await fs.mkdir(out, { recursive: true });
  assert.equal(await fs.stat(path.join(out, 'run.json')).then(() => true, e => {
    if (e.code !== 'ENOENT') throw e;
    return false;
  }), false, 'use a fresh evidence directory');
  const base = {
    command: (gestures ? 'IHN_MONKEY_GESTURES=1 ' : '') + (returning ? 'IHN_MONKEY_PROFILE=1 ' : '') + (software ? 'IHN_SOFTWARE_AVD=1 ' : '') +
      (commit !== verifierCommit ? 'IHN_APK_COMMIT=' + commit + ' ' : '') + 'IHN_SOURCE_RUN=' + env.IHN_SOURCE_RUN + ' IHN_MONKEY_SEED=' + env.IHN_MONKEY_SEED +
      ' node native/stress/monkey.mjs',
    commit, verifierCommit, software, returning, date: new Date().toISOString(), dirty: false,
    device: 'Android emulator API ' + await shell('getprop', 'ro.build.version.sdk') + ' ' + await shell('getprop', 'ro.product.cpu.abi'),
    scope: (gestures ? 'Pointer-only Monkey. Taps, drags and pinch gestures. Excludes keys, rotation and activity switches. ' : '') +
      (returning ? 'Synthetic returning account via fresh offline local storage. Provider login excluded. ' : '') +
      'Native Android benchmark artifact on a fresh emulator. Random events restricted to Notes, synthetic Google account. Full run and logcat required.',
    details: { artifactRun: env.IHN_SOURCE_RUN, sha256: createHash('sha256').update(await fs.readFile(apk)).digest('hex'),
      invocation: 'adb ' + args.join(' '), events, seed: Number(env.IHN_MONKEY_SEED) }
  };
  const write = (name, data) => fs.writeFile(path.join(out, name + '.json'), JSON.stringify(data, null, 2) + '\n');
  await write('run', base);
  const { mock, port, close } = await startMock({ port: 0, host: '127.0.0.1', scenes: ['library', 'dense-20'] });
  const observation = observe();
  let logger, monkey, timer, code, logOk = false;
  const said = [];
  try {
    console.log('Installing benchmark APK');
    assert.match(await adb('install', '-t', apk), /Success/);
    if (returning) {
      console.log('Preparing synthetic returning account on the fresh installation');
      const { provision } = await import('./monkey-session.mjs');
      await provision({ adb, shell, mock, pkg, out });
    }
    await adb('logcat', '-b', 'all', '-c');
    logger = watch(['logcat', '-b', 'events', '-b', 'crash', '-b', 'main', '-b', 'system', '-v', 'brief',
      'am_anr:I', 'am_crash:I', 'ActivityManager:E', 'AndroidRuntime:E', 'DEBUG:F', 'libc:F', 'ihn:E', '*:S'], observation.logcat);
    const launch = () => shell('am', 'start', '-W', '-n', pkg + '/.MainActivity', '--es', 'ihn.mock', 'http://10.0.2.2:' + port);
    // On a fresh emulator the shared session can come after PROVIDER_MS (auth.rs) and the app stays signed out; the next
    // start asks for it again. native/android/ci/device.sh starts twice too.
    assert.match(await launch(), /Status:\s*ok/);
    await delay(software ? 5_000 : 2_000);
    await shell('am', 'force-stop', pkg);
    assert.match(await launch(), /Status:\s*ok/);
    const until = Date.now() + (software ? 240_000 : 60_000);
    const listed = () => mock.calls.some(c => c.method === 'GET' && /\/drive\/v3\/files$/.test(c.path) && c.status === 200);
    while (!listed() && Date.now() < until) await delay(250);
    assert.ok(listed(), 'the native home did not load from the local mock');
    console.log('Drive list verified, starting Monkey');
    monkey = watch(args, line => {
      observation.monkey(line);
      if (said.push(line) > 6000) said.shift();
      const event = /Sending event #(\d+)/.exec(line);
      if (event && Number(event[1]) % (software ? 100 : 1000) === 0) {
        console.log('Monkey event', event[1], new Date().toISOString());
      }
    });
    timer = setTimeout(() => monkey.child.kill(), (software ? 175 : 65) * 60_000);
    [code] = await monkey.done;
    clearTimeout(timer);
    assert.match(await launch(), /Status:\s*ok/);
    await delay(2_000); // give ActivityManager time to report a final crash
    logOk = logger.child.exitCode === null && logger.child.signalCode === null;
  } finally {
    clearTimeout(timer);
    monkey?.child.kill();
    if (logger) {
      logger.child.kill();
      await logger.done;
    }
    await close();
    const result = observation.result(code, logOk);
    // Keep diagnostics for partial or failed attempts. Only a confirmed full result can earn a zero.
    await write('outcome', { ...result, requests: mock.calls.length });
    if (!result.ok) {
      // Where every thread stood when the app stopped answering: Monkey's own words and the system's traces.
      await fs.writeFile(path.join(out, 'monkey.txt'), said.join('\n'));
      try {
        await fs.writeFile(path.join(out, 'logcat.txt'), await adb('logcat', '-d', '-t', '6000'));
        await adb('root'); await adb('wait-for-device'); await adb('pull', '/data/anr', out);
      } catch (e) { console.log('no traces:', String(e.message).slice(0, 300)); }
    }
    if (result.ok) {
      const key = gestures ? 'stress.gestureMonkeyCrashes' : 'native.monkeyCrashes';
      await write(gestures ? 'gesture-monkey' : 'native-monkey',
        { [key]: { ...base, value: 0, details: { ...base.details, injected: result.injected } } });
    }
    console.log(JSON.stringify({ complete: result.complete, injected: result.injected, errors: result.errors }));
  }
  assert.ok(observation.result(code, logOk).ok, 'Monkey failed or the result is incomplete');
}

if (process.argv[2] === '--self-test') selfTest();
else await run();
