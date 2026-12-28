#!/usr/bin/env node

import { spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { devNull, tmpdir } from 'node:os';
import { basename, dirname, join, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parseArgs } from 'node:util';

const root = dirname(dirname(fileURLToPath(import.meta.url)));
const windows = process.platform === 'win32';
const mac = process.platform === 'darwin';
const target = windows ? 'x86_64-pc-windows-msvc' : 'aarch64-apple-darwin';
const arch = windows ? 'x64' : 'arm64';
const suffix = windows ? '.exe' : '';
const librarySuffix = windows ? '.dll' : '.dylib';
const manifest = join(root, 'rust-backend', 'Cargo.toml');
const environment = { ...process.env, npm_config_registry: 'https://registry.npmjs.org/', npm_config_userconfig: devNull };
for (const key of Object.keys(environment)) {
  if (/^(npm_config_electron|electron_.*(dist|mirror|checksum))/.test(key.toLowerCase())) delete environment[key];
}

function run(command, args, { capture = false, cwd = root, env = environment } = {}) {
  const result = spawnSync(command, args, {
    cwd, env, encoding: 'utf8', stdio: capture ? ['ignore', 'pipe', 'inherit'] : 'inherit',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(`${command} ${args[0]} exited with status ${result.status}`);
  return result.stdout?.trim();
}

function writeJson(path, value) {
  writeFileSync(path, JSON.stringify(value) + '\n');
}

function validateFonts() {
  const pins = {
    'build/licenses/MiSans-License.pdf': '4a93a27cd2bd81b3b5ecfd0a853144a876fa26938a93a68443c67d74172fcb86',
    'assets/fonts/misans/MiSansVF.ttf': '0ddef90648998900175cfdca9a6f087a2544c182f130b0ad4f7e94a03a115e79',
    'assets/fonts/misans/MiSansTCVF.ttf': '4236ee573cdc4fd7ef631e9b884fc112c8c2125824e3a4f3b47dc6c496e7467f',
    'assets/fonts/misans/MiSansLatinVF.ttf': '0e9cd4d867fa61cecd7b6a315bc67a54bee91bd1c693d865cbbcc9e030b051db',
  };
  for (const [path, hash] of Object.entries(pins)) {
    if (!existsSync(join(root, path)) || createHash('sha256').update(readFileSync(join(root, path))).digest('hex') !== hash) {
      throw new Error(`Missing or changed pinned asset ${path}`);
    }
  }
}

function stageLicenses(bundle) {
  const metadata = JSON.parse(run('cargo', ['metadata', '--locked', '--format-version', '1',
    '--manifest-path', manifest, '--filter-platform', target], { capture: true }));
  const dependencies = new Set(metadata.resolve.nodes.map(node => node.id));
  dependencies.delete(metadata.resolve.root);
  const inventory = [];
  const objcCrates = new Set(['objc2', 'objc2-encode', 'objc2-foundation', 'objc2-core-foundation', 'objc2-app-kit', 'dispatch2']);
  for (const crate of metadata.packages.filter(crate => dependencies.has(crate.id))) {
    const source = dirname(crate.manifest_path);
    const destination = join(bundle, 'licenses', 'rust-worker', `${crate.name}-${crate.version}`);
    mkdirSync(destination, { recursive: true });
    const files = readdirSync(source, { withFileTypes: true })
      .filter(entry => entry.isFile() && /^(licen[sc]e|copying|notice|copyright|unlicense)/i.test(entry.name))
      .map(entry => join(source, entry.name));
    if (crate.license_file) files.push(resolve(source, crate.license_file));
    if (!files.length && objcCrates.has(crate.name) && crate.license?.split(' OR ').includes('MIT')) {
      files.push(join(root, 'tests/build/licenses/objc2-MIT.txt'));
    }
    if (!files.length) throw new Error(`No license text for ${crate.name} ${crate.version}`);
    if (crate.name === 'vst3') files.push(join(source, 'SOURCE.md'));
    const notices = [];
    for (const file of new Set(files)) {
      if (!readFileSync(file).length) throw new Error(`Empty license or notice: ${file}`);
      copyFileSync(file, join(destination, basename(file)));
      notices.push(basename(file));
    }
    const license = crate.license ?? 'See license file';
    writeFileSync(join(destination, 'package-license.txt'), license + '\n');
    inventory.push({ name: crate.name, version: crate.version, license, repository: crate.repository, notices });
  }
  writeJson(join(bundle, 'licenses', 'rust-worker.json'), { target, packages: inventory });
}

function copyLibraries(source, destination) {
  mkdirSync(destination, { recursive: true });
  const libs = readdirSync(source, { withFileTypes: true }).filter(entry => {
    return (entry.isFile() || entry.isSymbolicLink()) && entry.name.toLowerCase().endsWith(librarySuffix);
  });
  if (!libs.length) throw new Error('The FFmpeg directory has no native libraries');
  for (const { name } of libs) {
    if (/^(lib)?python/i.test(name)) throw new Error(`Unexpected Python component: ${name}`);
    copyFileSync(join(source, name), join(destination, name));
  }
}

function runtimeCheck(bundle, data) {
  mkdirSync(data, { recursive: true });
  const env = {
    PATH: '',
    SOUNDBOT_USER_DATA_DIR: data,
    ...(windows ? { SystemRoot: process.env.SystemRoot } : {}),
  };
  const backend = join(bundle, `soundbot-backend${suffix}`);
  const worker = join(bundle, `soundbot-vst-worker${suffix}`);
  for (const [binary, flag, expected] of [
    [backend, '--native-initialize', 'soundbot-native/1'],
    [backend, '--native-ffmpeg-check', 'ffmpeg/8'],
    [worker, '--native-version', 'soundbot-native/1'],
  ]) {
    if (run(binary, [flag], { capture: true, env, cwd: bundle }) !== expected) {
      throw new Error(`Unexpected native runtime for ${basename(binary)} ${flag}`);
    }
  }
}

function macSigningIdentity(notarize) {
  const requested = environment.CSC_NAME?.trim();
  if (!notarize) return requested || '-';
  const valid = run('/usr/bin/security', ['find-identity', '-v', '-p', 'codesigning'], { capture: true });
  const candidates = Array.from(valid.matchAll(/^\s*\d+\)\s+([0-9A-F]{40})\s+"Developer ID Application: ([^"]+)"\s*$/gm));
  const matches = candidates.filter(([, hash, name]) => !requested || hash === requested || name.includes(requested));
  if (!matches.length) throw new Error('Notarization requires a matching Developer ID Application identity in the macOS keychain');
  if (matches.length !== 1) throw new Error('Set CSC_NAME to the fingerprint of the Developer ID Application identity to use');
  return matches[0][1];
}

function main() {
  const { values } = parseArgs({ options: {
    ffmpeg: { type: 'string' }, sqlite: { type: 'string' }, out: { type: 'string' },
    'native-media': { type: 'string' }, release: { type: 'boolean' },
    'stage-only': { type: 'boolean' },
    notarize: { type: 'boolean' },
  } });
  if ((!mac && !windows) || process.arch !== arch) throw new Error('Run on macOS arm64 or Windows x64');
  if (!values.out || (values.release ? !values['native-media'] : (!values.ffmpeg || (windows && !values.sqlite)))) {
    throw new Error('For release builds pass --release --native-media DIRECTORY --out NEW_DIRECTORY. For previews pass --ffmpeg DIRECTORY and --sqlite DLL on Windows.');
  }
  const media = values.release ? resolve(values['native-media']) : null;
  const ffmpeg = media ? join(media, 'ffmpeg') : resolve(values.ffmpeg);
  const sqlite = windows ? (media ? join(media, 'sqlite3.dll') : resolve(values.sqlite)) : null;
  if (media) {
    const ffmpegSource = join(media, 'sources', 'ffmpeg-8.1.4.tar.xz');
    const hash = createHash('sha256').update(readFileSync(ffmpegSource)).digest('hex');
    if (hash !== '8155bdaf6640bfcec206d543a152832d1737a225eb64edf7d9e4f912f0f04bac') {
      throw new Error('FFmpeg sources do not match the pinned release');
    }
  }
  if (values.notarize && (!mac || values['stage-only'])) throw new Error('--notarize requires a macOS app build');
  if (values.notarize && !environment.APPLE_KEYCHAIN_PROFILE
    && !environment.APPLE_API_KEY && !environment.APPLE_ID) {
    throw new Error('Configure an Apple notarization profile or API credentials before using --notarize');
  }
  const signingIdentity = mac && !values['stage-only'] ? macSigningIdentity(values.notarize) : null;
  const out = resolve(values.out);
  if (!values['stage-only']) validateFonts();
  mkdirSync(dirname(out), { recursive: true });
  mkdirSync(out);
  const staging = mkdtempSync(join(tmpdir(), 'soundbot-native-pack-'));
  try {
    const bundle = join(out, 'backend', 'soundbot-backend');
    const binary = `soundbot-backend${suffix}`;
    mkdirSync(bundle, { recursive: true });
    run('cargo', ['build', '--release', '--locked', '--manifest-path', manifest,
      '--target', target, '--target-dir', join(root, 'rust-backend', 'target')]);
    copyFileSync(join(root, 'rust-backend', 'target', target, 'release', binary), join(bundle, binary));
    copyFileSync(join(bundle, binary), join(bundle, `soundbot-vst-worker${suffix}`));
    stageLicenses(bundle);
    if (sqlite) copyFileSync(sqlite, join(bundle, 'sqlite3.dll'));
    copyLibraries(ffmpeg, join(bundle, 'ffmpeg'));
    const runtime = values.release ? 'rust-native' : 'rust-native-preview';
    writeJson(join(bundle, `${runtime}.json`), { runtime, protocol: 1 });
    runtimeCheck(bundle, join(staging, 'backend-profile'));
    if (values['stage-only']) {
      console.log(bundle);
      return;
    }

    const node = process.execPath;
    const electron = join(root, 'node_modules', 'electron');
    run(node, [join(electron, 'install.js')], {
      env: { ...environment, ELECTRON_INSTALL_PLATFORM: process.platform, ELECTRON_INSTALL_ARCH: arch },
    });
    const pkg = JSON.parse(readFileSync(join(root, 'package.json'), 'utf8'));
    const config = pkg.build;
    const output = join(out, 'installer');
    if (values.release) {
      config.artifactName = windows ? 'SoundBot-Setup-${version}.${ext}' : 'SoundBot-${version}-${arch}.${ext}';
      config.extraResources = config.extraResources.filter(item => !['licenses/ffmpeg', 'licenses/THIRD_PARTY_AUDIO_NOTICES.txt'].includes(item.to));
      config.extraResources.push({ from: join(media, 'licenses'), to: 'licenses/native-media' });
      if (windows) {
        config.extraResources.push({
          from: 'tests/build/licenses/winpthreads-COPYING.txt', to: 'licenses/native-media/winpthreads-COPYING.txt',
        });
      }
      config.extraResources.push({ from: 'tests/build/licenses/RUST_AUDIO_NOTICES.txt', to: 'licenses/RUST_AUDIO_NOTICES.txt' });
    } else {
      config.appId = 'com.soundbot.app.rust-preview';
      config.productName = 'SoundBot Rust Preview';
      config.artifactName = 'SoundBot-Rust-Preview-${version}-${arch}.${ext}';
    }
    config.electronDist = join(electron, 'dist');
    config.directories.output = output;
    config.extraResources.find(item => item.to === 'backend/soundbot-backend').from = bundle;
    if (mac) {
      config.mac.identity = signingIdentity;
      config.mac.notarize = Boolean(values.notarize);
    }
    const configPath = join(out, 'electron-builder.json');
    writeJson(configPath, config);
    run(node, [join(root, 'node_modules', 'electron-builder', 'cli.js'), '--config', configPath,
      ...(windows ? ['--win', '--x64'] : [...(values.release ? [] : ['--dir']), '--mac', '--arm64']),
    ]);
    const evidence = readdirSync(output).filter(name => windows ? /-unpacked$/.test(name) : /^mac/.test(name));
    if (evidence.length !== 1) throw new Error('Missing unpacked native Electron application');
    const app = windows ? join(output, evidence[0]) : join(output, evidence[0], `${config.productName}.app`);
    const resources = windows ? join(app, 'resources') : join(app, 'Contents', 'Resources');
    runtimeCheck(join(resources, 'backend', 'soundbot-backend'), join(staging, 'packaged-profile'));
    if (mac) {
      run('/usr/bin/codesign', ['--verify', '--deep', '--strict', app]);
      if (values.notarize) {
        run('/usr/bin/xcrun', ['stapler', 'validate', app]);
        run('/usr/sbin/spctl', ['--assess', '--type', 'execute', '--verbose', app]);
      }
      if (!values.release) {
        run('/usr/bin/ditto', ['-c', '-k', '--sequesterRsrc', '--keepParent', app,
          join(output, `SoundBot-Rust-Preview-${pkg.version}-arm64.zip`)]);
      }
    }
    console.log(output);
  } finally {
    rmSync(staging, { recursive: true, force: true });
  }
}

try {
  main();
} catch (error) {
  console.error(error.message);
  process.exitCode = 1;
}
