#!/usr/bin/env node

import { createHash, randomBytes } from 'node:crypto';
import { spawn, spawnSync } from 'node:child_process';
import { createReadStream } from 'node:fs';
import { lstat, mkdtemp, open, readdir, readFile, readlink, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, dirname, isAbsolute, join, relative, resolve, sep } from 'node:path';

const expected = ['catalog', 'file_management', 'database_upgrades', 'audio_decoder', 'audio_editor',
  'mcp', 'assistant', 'artwork', 'vst3', 'wwise', 'audiomesh', 'fmod', 'cri'];
const external = ['electron', 'no_python_process_trace', 'clean_install', 'old_library_upgrade',
  'mcp_audio_export', 'assistant_provider', 'vst3_host', 'middleware_hosts', 'daw_drag_out'];

function checkName(name, path) {
  if (/(?:^(?:_internal|_MEI|base_library\.zip|site-packages|pyvenv\.cfg|conda-meta|pip(?:3)?(?:\.|$)|python(?:w|3[.\d]*)?(?:\.|$)|libpython|pypy|pyinstaller)|\.py[cod]?$)/i.test(name)) {
    throw new Error(`Python runtime component in release tree: ${path}`);
  }
}

async function inspectAsar(path) {
  const file = await open(path);
  try {
    const prefix = Buffer.alloc(16);
    if ((await file.read(prefix, 0, prefix.length, 0)).bytesRead !== prefix.length) {
      throw new Error(`Truncated Electron archive: ${path}`);
    }
    const headerSize = prefix.readUInt32LE(4);
    const jsonSize = prefix.readUInt32LE(12);
    if (headerSize < 8 || jsonSize > headerSize - 8 || jsonSize > 16 * 1024 * 1024) {
      throw new Error(`Invalid Electron archive header: ${path}`);
    }
    const json = Buffer.alloc(jsonSize);
    if ((await file.read(json, 0, json.length, 16)).bytesRead !== json.length) {
      throw new Error(`Truncated Electron archive header: ${path}`);
    }
    const visit = (node, parent) => {
      for (const [name, child] of Object.entries(node.files ?? {})) {
        const member = `${parent}/${name}`;
        checkName(name, member);
        visit(child, member);
      }
    };
    visit(JSON.parse(json.toString('utf8')), path);
  } finally {
    await file.close();
  }
}

async function sha256(path) {
  const hash = createHash('sha256');
  for await (const chunk of createReadStream(path)) hash.update(chunk);
  return hash.digest('hex');
}

async function inventory(root) {
  const digest = createHash('sha256');
  const walk = async directory => {
    const entries = await readdir(directory, { withFileTypes: true });
    entries.sort((left, right) => left.name < right.name ? -1 : left.name === right.name ? 0 : 1);
    for (const entry of entries) {
      const path = join(directory, entry.name);
      const name = relative(root, path).split(sep).join('/');
      checkName(entry.name, path);
      if (entry.isDirectory()) {
        await walk(path);
      } else if (entry.isSymbolicLink()) {
        const target = await readlink(path);
        const resolved = resolve(directory, target);
        if (isAbsolute(target) || (resolved !== root && !resolved.startsWith(root + sep))) {
          throw new Error(`Release bundle points outside its installation: ${path}`);
        }
        for (const part of target.split(/[\\/]/)) checkName(part, path);
        digest.update(JSON.stringify(['link', name, target]) + '\n');
      } else if (entry.isFile()) {
        if (path.endsWith('.asar')) await inspectAsar(path);
        digest.update(JSON.stringify(['file', name, await sha256(path)]) + '\n');
      } else {
        throw new Error(`Unexpected installed item: ${path}`);
      }
    }
  };
  await walk(root);
  return digest.digest('hex');
}

async function verifyRuntime(executable, profile) {
  const env = {
    SOUNDBOT_USER_DATA_DIR: profile,
    SOUNDBOT_IPC_TOKEN: randomBytes(32).toString('hex'),
    PATH: '',
    ...(process.platform === 'win32' ? { SystemRoot: process.env.SystemRoot } : {}),
  };
  const version = spawnSync(executable, ['--native-version'], { env, encoding: 'utf8', timeout: 15_000 });
  if (version.status !== 0 || version.stdout.trim() !== 'soundbot-native/1') {
    throw new Error('Installed backend failed the Rust runtime identity check with an empty PATH');
  }
  const child = spawn(executable, ['--native-service'], { env, stdio: ['pipe', 'pipe', 'pipe'] });
  const stopped = new Promise(resolveStop => child.once('close', resolveStop));
  child.stdin.on('error', () => {});
  let startup = '';
  let diagnostics = '';
  child.stderr.on('data', data => { diagnostics = (diagnostics + data).slice(-2048); });
  try {
    const port = await new Promise((resolvePort, reject) => {
      const timer = setTimeout(() => reject(new Error('Rust backend port handshake timed out')), 15_000);
      const finish = callback => value => { clearTimeout(timer); callback(value); };
      child.once('error', finish(reject));
      child.once('exit', code => finish(reject)(new Error(`Rust backend exited ${code}. ${diagnostics}`)));
      const ready = finish(resolvePort);
      child.stdout.on('data', data => {
        startup = (startup + data).slice(-2048);
        const match = /^BOUND_PORT=(\d+)$/m.exec(startup);
        if (match) ready(Number(match[1]));
      });
    });
    const get = async path => {
      const response = await fetch(`http://127.0.0.1:${port}${path}`, {
        headers: { 'X-SoundBot-IPC': env.SOUNDBOT_IPC_TOKEN },
        redirect: 'error',
        signal: AbortSignal.timeout(10_000),
      });
      if (!response.ok) throw new Error(`${path} failed with HTTP ${response.status}`);
      return response.json();
    };
    const health = await get('/api/v1/health');
    if (health.status !== 'healthy' || health.runtime !== 'rust-native') {
      throw new Error('Installed desktop uses a preview or compatibility runtime');
    }
    const reported = await get('/api/v1/runtime/capabilities');
    const missing = expected.filter(key => reported[key] !== true && reported[key]?.available !== true);
    if (missing.length) throw new Error(`Unavailable production features: ${missing.join(', ')}`);
  } finally {
    child.stdin.end();
    const timer = setTimeout(() => child.kill(), 3000);
    await stopped.catch(() => {});
    clearTimeout(timer);
  }
}

async function main([install, evidence]) {
  if (!install || !evidence) {
    throw new Error('Usage: node scripts/verify_rust_release.mjs INSTALLED_APP TEST_EVIDENCE_JSON|--runtime-only|--fingerprint');
  }
  const root = resolve(install);
  if (!(await lstat(root)).isDirectory()) throw new Error('Expected the installed application directory');
  const resources = process.platform === 'darwin' ? join(root, 'Contents', 'Resources') : join(root, 'resources');
  const artifactHash = await inventory(root);
  if (evidence === '--fingerprint') {
    console.log(artifactHash);
    return;
  }
  const bin = process.platform === 'win32' ? 'soundbot-backend.exe' : 'soundbot-backend';
  const executable = join(resources, 'backend', 'soundbot-backend', bin);
  const marker = await readdir(dirname(executable));
  if (!marker.includes('rust-native.json') || marker.some(name => /preview/i.test(name))) {
    throw new Error('A verified production Rust runtime marker is required');
  }
  const manifest = JSON.parse(await readFile(join(dirname(executable), 'rust-native.json'), 'utf8'));
  if (manifest.runtime !== 'rust-native' || manifest.protocol !== 1) throw new Error('Invalid Rust runtime marker');
  const profile = await mkdtemp(join(tmpdir(), 'soundbot-release-check-'));
  try {
    await verifyRuntime(executable, profile);
    if (evidence === '--runtime-only') {
      console.log(`Production Rust runtime and installed inventory verified: ${artifactHash}`);
      return;
    }
    const results = JSON.parse(await readFile(evidence, 'utf8'));
    const files = results.tests ?? {};
    if (results.platform !== process.platform || results.arch !== process.arch
        || results.artifact !== basename(root) || results.sha256 !== artifactHash) {
      throw new Error('Test evidence does not match this installed application');
    }
    for (const key of external) {
      if (files[key]?.passed !== true || typeof files[key].log !== 'string') {
        throw new Error(`Missing executed test evidence: ${key}`);
      }
      const logPath = resolve(dirname(resolve(evidence)), files[key].log);
      if (!logPath.startsWith(dirname(resolve(evidence)) + sep)) {
        throw new Error(`Test log is outside the evidence directory: ${key}`);
      }
      const log = await lstat(logPath);
      if (!log.isFile() || log.size === 0 || files[key].sha256 !== await sha256(logPath)) {
        throw new Error(`Missing test log: ${key}`);
      }
    }
    console.log('SoundBot production acceptance passed.');
  } finally {
    await rm(profile, { recursive: true, force: true });
  }
}

main(process.argv.slice(2)).catch(error => {
  console.error(error.message);
  process.exitCode = 1;
});
