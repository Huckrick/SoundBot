#!/usr/bin/env node

const assert = require('assert');
const fs = require('fs');
const path = require('path');
const vm = require('vm');

const root = path.resolve(__dirname, '..', '..');
const read = relative => fs.readFileSync(path.join(root, relative), 'utf8');
const indexHtml = read('index.html');
const mainJs = read('main.js');
const preloadJs = read('preload.js');
const packageJson = JSON.parse(read('package.json'));
const backendVersionMatch = read('backend/config.py').match(/^APP_VERSION\s*=\s*["']([^"']+)["']/m);
const moduleNames = ['api', 'audio', 'waveform'];
const moduleSources = Object.fromEntries(
  moduleNames.map(name => [name, read(`assets/renderer/${name}.js`)])
);

async function checkAudioMeshDraft() {
  assert(!indexHtml.includes('id="aapiBank"'), 'SoundBank selection does not belong in SoundBot');
  assert(!indexHtml.includes('id="aapiWorkUnit"'), 'redundant WorkUnit dropdown should stay removed');
  assert(indexHtml.includes('id="btnExportWwise"') && !indexHtml.includes('id="btnDeliverPrimary"'),
    'AudioMesh/Wwise should expose a single primary deliver button');
  const nodes = new Map();
  const node = id => {
    if (!nodes.has(id)) nodes.set(id, {
      value: '', parentElement: {}, clientHeight: 0, scrollTop: 0,
      classList: { add() {}, toggle() {}, contains() { return false; } }, setAttribute() {},
      replaceChildren(...children) { this.options = children; }
    });
    return nodes.get(id);
  };
  const project = { id: 'project', name: 'Studio' };
  const unit = { id: 'new:unit', name: 'Foley', workUnitId: 'unit', workUnitPath: 'Foley', path: 'Foley/Foley', new: true };
  const nextUnit = { id: 'new:other', name: 'Gameplay', workUnitId: 'other', workUnitPath: 'Gameplay', path: 'Gameplay/Gameplay', new: true };
  const delivered = { id: 'delivered', name: 'Footstep_2', workUnitId: 'other', path: 'Gameplay/Footstep_2' };
  const starter = { project, endpoint: 'http://127.0.0.1:48725', banks: [{ id: 'one', name: 'Main' }, { id: 'two', name: 'SFX' }], sources: [unit, nextUnit], write: true };
  let connected = starter;
  const confirmations = [];
  const deliveries = [];
  const selections = [];
  const desktop = {
    editingDirty() {},
    async desktopMedia(action, data) {
      if (action === 'connect' || action === 'refresh-middleware') return connected;
      if (action === 'select') {
        selections.push(data.id);
        return { project, delivery: 'audiomesh_new', token: data.id, sample_rate: 48000, channels: 2, bits: 24 };
      }
      deliveries.push(data);
      return { name: delivered.name, asset_id: delivered.id, connection: { ...starter, sources: [...starter.sources, delivered] } };
    }
  };
  const window = {
    SoundBotWorkspace: { $: node, state: { workspace: 'wwise', library: { id: 'default' } },
      desktop, stop() {}, say() {}, el() { return { classList: { add() {}, toggle() {} }, style: {}, append() {}, setAttribute() {} }; },
      button() { return { setAttribute() {} }; }, closeDockEditor() {}, attempt(fn) { return fn(); },
      confirm(text) { confirmations.push(text); return true; } },
    SoundBotRenderer: {},
    SoundBotEffects: { create() { return []; }, enabled() { return []; }, finishEditing() {} },
    SoundBotI18n: { t(text, params = {}) { return text.replace(/\{(\w+)\}/g, (key, name) => params[name] ?? key); } }
  };
  // Run the real state transitions with a small DOM test double. Canvas,
  // layout and virtual scrolling are covered by the renderer checks below.
  const timeline = read('assets/renderer/timeline.js');
  const start = timeline.indexOf("    document.addEventListener('DOMContentLoaded'");
  assert(start >= 0);
  const harness = timeline.slice(0, start) + `
    render = renderLog = closeClipMenu = () => {};
    renderHostLabels = syncDeliveryUI;
    window.workflow = { connect, choose, writeback, refreshAudioMeshDraft,
      draft: () => ({ tracks, connection, source, target, treeRows, busy }) };
  })();`;
  vm.runInNewContext(harness, {
    window, localStorage: { getItem() { return 'audiomesh'; } },
    crypto: require('node:crypto'), Option: class { constructor(name, value) { Object.assign(this, { name, value }); } }
  });
  const { workflow, SoundBotTimeline } = window;
  await workflow.connect();
  assert.strictEqual(workflow.draft().treeRows.length, 0);
  await SoundBotTimeline.step(1);
  await SoundBotTimeline.stageClip({ file_id: 'first', duration: .13 }, { filename: 'Footstep.wav', duration: .13, peaks: [1] });
  await SoundBotTimeline.stageClip({ file_id: 'second', duration: .14 }, { filename: 'Tail.wav', duration: .14, peaks: [1] });
  assert.deepStrictEqual(selections, []);
  await workflow.choose(unit);
  assert.deepStrictEqual(selections, [unit.id]);
  assert.strictEqual(workflow.draft().tracks.length, 1);
  assert.strictEqual(workflow.draft().tracks[0].clips[1].start, .13);
  assert.strictEqual(node('aapiAssetName').value, 'Footstep');
  // Even with multiple banks in Studio, delivery must be immediately enabled without bank selection.
  assert.strictEqual(node('btnExportWwise').disabled, false);
  assert.strictEqual(node('dawModeBadge').textContent, '新建素材');
  node('aapiAssetName').value = 'Custom name';
  await workflow.choose(nextUnit);
  assert.strictEqual(confirmations.length, 0);
  assert.strictEqual(workflow.draft().tracks[0].clips.length, 2);
  assert.strictEqual(node('aapiAssetName').value, 'Custom name');
  await workflow.connect();
  assert.strictEqual(confirmations.length, 0);
  assert.strictEqual(workflow.draft().target.token, nextUnit.id);
  assert.strictEqual(workflow.draft().tracks[0].clips.length, 2);
  await workflow.writeback();
  assert.strictEqual(confirmations.length, 0, 'AudioMesh new-asset delivery should not pop a redundant confirmation modal');
  assert.strictEqual(deliveries[0].token, nextUnit.id);
  assert.strictEqual(deliveries[0].delivery_name, 'Custom name');
  assert.strictEqual(deliveries[0].bank_id, undefined, 'SoundBot must not send bank_id');
  assert(workflow.draft().connection.sources.some(item => item.id === 'delivered'));
  assert.strictEqual(Array.from(workflow.draft().treeRows, row => row.item?.id).filter(Boolean).join(), delivered.id);
  assert.strictEqual(workflow.draft().target, null);
  assert.strictEqual(node('btnExportWwise').disabled, true);

  connected = { project, banks: [], sources: [{ new: true, id: 'new', name: project.name }], write: true };
  await workflow.connect();
  await SoundBotTimeline.stageClip({ file_id: 'first', duration: .13 }, { filename: 'Footstep.wav', duration: .13, peaks: [1] });
  assert.strictEqual(workflow.draft().target, null);
  await workflow.choose(connected.sources[0]);
  assert.strictEqual(workflow.draft().target.token, 'new');
  assert.strictEqual(workflow.draft().tracks[0].clips.length, 1);
  assert.strictEqual(node('btnExportWwise').disabled, false);

  // Refreshing when a WorkUnit disappears in Studio clears the deleted draft cleanly.
  connected = { project, banks: [], sources: [], write: true };
  await workflow.refreshAudioMeshDraft();
  assert.strictEqual(workflow.draft().source, null);
  assert.strictEqual(workflow.draft().target, null);
  assert.strictEqual(node('btnExportWwise').disabled, true);

  // Background auto-connect must never block controls or flash connecting status when Studio is closed.
  let seenBusyDuringAuto = false;
  const hostSelect = node('middlewareHost');
  hostSelect.disabled = false;
  desktop.desktopMedia = async action => {
    if (action === 'connect') {
      seenBusyDuringAuto = workflow.draft().busy || hostSelect.disabled;
      const err = new Error('AAPI_STUDIO_UNAVAILABLE');
      err.code = 'AAPI_STUDIO_UNAVAILABLE';
      throw err;
    }
    throw new Error('unexpected');
  };
  await workflow.connect(false, true);
  assert.strictEqual(seenBusyDuringAuto, false, 'background auto-connect blocked middleware controls');
  assert.strictEqual(workflow.draft().busy, false);

  // SESSION_REVOKED during refresh must clear the stale connection state.
  desktop.desktopMedia = async action => {
    if (action === 'refresh-middleware') {
      const err = new Error('SESSION_REVOKED');
      err.code = 'SESSION_REVOKED';
      throw err;
    }
    throw new Error('unexpected');
  };
  await assert.rejects(() => workflow.refreshAudioMeshDraft(), /SESSION_REVOKED/);
  assert.strictEqual(workflow.draft().connection, null);
}

function checkLoudnessMeter() {
  let Meter;
  const messages = [];
  const sampleRate = 48000;
  vm.runInNewContext(read('assets/renderer/loudness-meter.js'), {
    sampleRate,
    AudioWorkletProcessor: class {
      constructor() { this.port = { postMessage: message => messages.push(message) }; }
    },
    registerProcessor: (name, processor) => { Meter = processor; }
  });
  const meter = new Meter();
  const control = (command, epoch) => meter.port.onmessage({ data: { command, epoch } });
  const tone = (duration, level, frequency = 1000, phase = 0, stereo = true) => {
    const frames = Math.round(duration * sampleRate);
    const gain = 10 ** (level / 20);
    for (let start = 0; start < frames; start += 128) {
      const samples = Float32Array.from({ length: Math.min(128, frames - start) }, (_, i) =>
        gain * Math.sin(2 * Math.PI * frequency * (start + i) / sampleRate + phase));
      meter.process([stereo ? [samples, samples] : [samples]]);
    }
  };
  const approx = (value, expected, tolerance = 0.1) =>
    assert(Number.isFinite(value) && Math.abs(value - expected) <= tolerance, `expected ${expected}, measured ${value}`);

  // EBU 3341 reference tone, then the 10 LU contrast from EBU 3342.
  control('start', 1);
  tone(0.3, -23);
  assert.strictEqual(messages.at(-1).integrated, null);
  tone(0.7, -23);
  approx(messages.at(-1).integrated, -23);
  assert.strictEqual(messages.at(-1).range, null);
  tone(4, -23);
  tone(5, -33);
  control('stop', 1);
  approx(messages.at(-1).range, 10);
  assert.strictEqual(messages.at(-1).overload, 0);

  control('start', 2);
  tone(1, -23, 1000, 0, false);
  approx(messages.at(-1).integrated, -26.01);
  control('stop', 2);

  // At fs/4 with a 45 degree phase, the peak lies between samples.
  control('start', 3);
  tone(0.2, 0.5, sampleRate / 4, Math.PI / 4, false);
  approx(messages.at(-1).truePeak, 0.5, 0.2);
  assert(messages.some(message => message.epoch === 3 && message.overload === 3));
  control('stop', 3);

  // A single full-scale PCM sample still reaches the indicator before 100 ms.
  control('start', 4);
  meter.process([[new Float32Array([32767 / 32768])]]);
  control('stop', 4);
  assert.strictEqual(messages.at(-1).overload, 3);
  assert.strictEqual(messages.at(-1).integrated, null);
}

async function main() {
  assert(!/wavesurfer/i.test(indexHtml), 'renderer still references WaveSurfer');
  assert(!/playbackWebSocket|connectPlaybackWebSocket|disconnectPlaybackWebSocket/.test(indexHtml), 'backend playback WebSocket remains');
  assert(!/readAudioFile|read-audio-file/.test(indexHtml + mainJs + preloadJs), 'whole-file IPC reader remains');
  assert(!/requestBackendBinary|audio-stream/.test(mainJs + preloadJs), 'unused whole-file binary playback IPC remains');
  assert.deepStrictEqual(
    [...preloadJs.matchAll(/require\((['"])([^'"]+)\1\)/g)].map(match => match[2]),
    ['electron'],
    'sandboxed preload imports a local or unsupported CommonJS module'
  );
  assert(mainJs.includes('sandbox: true'), 'renderer sandbox is not explicit');
  assert(mainJs.includes("webContents.on('preload-error'"), 'preload failures are not observed');
  assert(mainJs.includes("channel === 'renderer-bridge-ready'"), 'preload bridge handshake is not verified');
  assert(preloadJs.includes("ipcRenderer.send('renderer-bridge-ready'"), 'preload bridge handshake is not sent');
  assert(mainJs.includes('windowsHide: true'), 'Windows backend console window is not hidden');
  assert(mainJs.includes("app.setAppLogsPath()"), 'main-process diagnostics are not persisted');
  assert(mainJs.includes("ipcMain.handle('open-log-directory'"), 'log-directory recovery action is missing');
  assert(preloadJs.includes("openLogs: () => ipcRenderer.invoke('open-log-directory')"), 'renderer cannot open diagnostics');
  const redactorMatch = mainJs.match(/function redactDiagnosticText\(value\) \{([\s\S]*?)\n\}/);
  assert(redactorMatch, 'diagnostic credential redactor is missing');
  const redactDiagnosticText = vm.runInNewContext(`(function(value) {${redactorMatch[1]}\n})`);
  for (const sample of [
    '{"api_key":"secret-value-123"}',
    "api-key=secret-value-123",
    '{"Authorization":"Bearer secret-value-123"}',
    'https://example.test?q=1&' + 'access_token=secret-value-123&next=2'
  ]) {
    assert(!redactDiagnosticText(sample).includes('secret-value-123'), 'diagnostic log leaks a credential');
  }
  assert(mainJs.includes("payload?.audio_decoder_available === false"), 'startup does not reject a missing audio runtime');
  assert(mainJs.includes('BrowserWindow.fromWebContents(event.sender)'), 'native dialogs are not owned by their requesting window');
  assert(mainJs.includes('nativeOpenDialogActive'), 'native open dialogs are not serialized');
  assert(mainJs.includes('if (owner.isMinimized()) owner.restore()'), 'native dialog owner is not restored before opening');
  assert(mainJs.includes("loadFile(path.join(__dirname, 'splash.html'),"), 'splash is not loaded from the packaged local page');
  assert(mainJs.includes('pendingSplashState') && mainJs.includes('applySplashState()'), 'early splash state is not queued until load');
  const rendererEntries = ['api', 'audio', 'waveform', 'playback', 'workspace', 'equalizer', 'effects', 'timeline'];
  for (const name of rendererEntries) {
    assert(indexHtml.includes(`<script src="./assets/renderer/${name}.js"></script>`), `${name} is not loaded`);
    new vm.Script(read(`assets/renderer/${name}.js`), { filename: `${name}.js` });
  }
  const workspace = read('assets/renderer/workspace.js');
  const timeline = read('assets/renderer/timeline.js');
  for (const element of ['rows', 'wwiseView', 'wwiseTree', 'wave', 'waveformStatus', 'btnExportWwise', 'dragRange',
    'moveRange', 'tabVst', 'groupsPanel', 'jobsList']) {
    assert(indexHtml.includes(`id="${element}"`), `${element} is missing`);
  }
  assert(workspace.includes('desktop.fileImport.selectFolder'), 'native folder selection is missing');
  assert(workspace.includes("route('/imports', libraryId)"), 'imports are not scoped to the chosen library');
  assert(workspace.includes("api.get(route('/jobs', library))") && workspace.includes("api.get('/api/v1/jobs/active')"),
    'library history and global active job polling are missing');
  assert(workspace.includes('state.cursor = result.next_cursor'), 'cursor continuation is missing');
  assert(workspace.includes('waveform.renderMain(canvas'), 'main waveform is not wired to the canvas');
  const previewContext = { window: {}, Audio: class {}, document: { currentScript: { src: 'file:///playback.js' } } };
  vm.runInNewContext(read('assets/renderer/playback.js'), previewContext);
  const wetPeaks = previewContext.window.SoundBotPlayback.renderedPeaks(1.04, 1);
  const samples = new Float32Array(2400);
  samples[48] = 0.8;
  samples[1992] = 0.4;
  const buffer = {
    numberOfChannels: 1, length: samples.length, sampleRate: 48000,
    duration: 0.05, getChannelData: () => samples
  };
  wetPeaks.append(buffer, 1);
  assert(wetPeaks.peakBetween(1.0009, 1.0011) > 0.79, 'wet waveform lost a short transient');
  assert.strictEqual(wetPeaks.peakBetween(1.003, 1.004), 0, 'wet peak bled into quiet source samples');
  assert(wetPeaks.peakBetween(1.041, 1.042) > 0.39, 'wet tail lost its alignment');
  wetPeaks.truncate(1.04);
  assert.strictEqual(wetPeaks.peakBetween(1.041, 1.042), -1, 'waveform retained stale tail data after seeking');
  checkLoudnessMeter();
  assert(workspace.includes('visiblePreviews()') && workspace.includes('[...waves].slice(0, 8)') &&
    workspace.includes('MAX_VISIBLE_ROWS') && workspace.includes('PRELOAD_AHEAD_ROWS'),
    'thumbnail generation must be bounded to viewport + preload buffer');
  const renderRowsIdx = workspace.indexOf('function renderRows(');
  assert(renderRowsIdx >= 0, 'renderRows is missing');
  const renderRowsSnippet = workspace.slice(renderRowsIdx, renderRowsIdx + 1200);
  const clearIdx = renderRowsSnippet.indexOf('if (!scrolling) clearRowPool();');
  const windowIdx = renderRowsSnippet.indexOf('rowWindow = { first, last };');
  assert(clearIdx >= 0 && windowIdx > clearIdx,
    'renderRows must clear rowPool before assigning rowWindow so visiblePreviews() runs on initial render');
  assert(!workspace.includes('peaks: miniFor(item)'),
    'wholeDrag must unpack peaks and channelPeaks from miniFor(item) instead of passing a preview object');
  assert(workspace.includes('function locateFolderMatch(') && workspace.includes('folderNodeByKey') &&
    indexHtml.includes('id="treeSearchNav"') && indexHtml.includes('id="treeSearchNext"'),
    'folder search must locate matches directly inside the hierarchy tree');
  assert(workspace.includes('appendTagEntriesChunked(') && workspace.includes('bindTagDropZone(') &&
    workspace.includes('renameTagFolder('),
    'tag sidebar must support chunked/lazy rendering, drag-drop, and tag folder rename');
  assert(workspace.includes('treeRequest?.abort()') && workspace.includes('renderedTreeView !== view') &&
    workspace.includes('function renderGroupTree(') && workspace.includes('async function removeGroup(') &&
    workspace.includes('async function renameGroup(') && workspace.includes('group-delete-btn') &&
    workspace.includes('api.delete(route(`/folders/${encodeURIComponent(group.id)}`, library))'),
    'sidebar must cancel stale tree requests on tab switch and allow deleting and renaming custom groups');
  assert(timeline.includes('function evalCurve(') && timeline.includes('function shapeFromMidY(') &&
    timeline.includes('function showCurvePopover(') && timeline.includes('clip-fade-bend') &&
    timeline.includes('crossfade-bend') && timeline.includes('crossfade_override_shapes'),
    'Workbench timeline must support visual fade/crossfade curve popovers and continuous curvature handles');
  assert(!indexHtml.includes('id="wIn"') && !indexHtml.includes('id="wOut"') && !indexHtml.includes('class="wave-times"'),
    'waveform in/out horizontal bar should stay removed');
  assert(timeline.includes("delivery === 'wwise_new'") && timeline.includes("soundbot-workbench-host"),
    'Wwise new-audio draft and Wwise default workbench host should be wired');
  assert(!workspace.includes('if (!previous && next && Object.keys(state.filter).length) applyFilter({})'),
    'searching must not silently clear active user filters');
  assert(workspace.includes("className = 'filter-chip'") || workspace.includes("'filter-chip'"),
    'removable filter chips are missing');
  assert(timeline.includes("addEventListener('compositionend', applyTreeFilter)"),
    'middleware tree filter is missing IME compositionend handling');
  assert(indexHtml.includes('#aapiAssetName{'), 'AudioMesh asset name input is unstyled');
  assert(indexHtml.includes('id="btnExportWwise"') && indexHtml.includes('id="btnEditorInsert"') &&
    indexHtml.includes('id="aapiDeliverStatus"'),
    'AudioMesh header deliver CTA, editor insert action, and readiness status are missing');
  assert(!timeline.includes("event.target.closest('input,button')"),
    'clip pointerdown must not block clip-fade-handle buttons');
  assert(timeline.includes("event.target.closest('.clip-fade-handle.in')") &&
    timeline.includes("event.target.closest('.clip-fade-handle.out')"),
    'clip fade-in and fade-out handles must be draggable');
  assert(timeline.includes('ui.openDockEditor(item)') && timeline.includes('ui.miniCanvas(item)'),
    'Wwise dock does not share the asset waveform workflow');
  assert(workspace.includes('desktop.startDrag(delivery)') && workspace.includes('preparedDrags.get(deliverySignature(drag.edit))'),
    'native drag does not use a prepared delivery');
  assert(workspace.includes('bindAudioDrag(drag, rangeDrag)') && timeline.includes('ui.bindAudioDrag(wave') &&
    workspace.includes("bindAudioDrag($('btnDawDrag'), selectedDelivery"),
    'editor, dock, and DAW button must share the audio gesture');
  assert(timeline.includes('ui.browseCatalog(48, cursor') && workspace.includes('function catalogFilters()'),
    'the dock must use the same catalog filters and cursor protocol as the full library');
  assert(timeline.includes("desktop.desktopMedia('writeback', session)"), 'Wwise writeback is not wired');
  assert(mainJs.includes('event.sender.startDrag({ file,'), 'Electron native drag is missing');
  assert(!/https?:\/\//.test(indexHtml.match(/<script[^>]*src[^>]*>/gi).join('')), 'offline renderer depends on remote scripts');
  assert(!packageJson.build.extraResources.some(entry => entry.to === 'models'), 'core ships with model resources');
  assert(moduleSources.waveform.includes('value.length > 0 && value.every(Number.isFinite)'), 'strict waveform validation is missing');
  assert(moduleSources.waveform.includes('const layerCache = new WeakMap()'), 'offscreen waveform cache is missing');
  assert(mainJs.includes("const BACKEND_ERROR_SENTINEL = '__soundbotBackendError'"), 'structured backend error sentinel is missing');
  assert(preloadJs.includes('throw createRendererError(result.error)'), 'preload does not reject structured backend errors');
  assert(mainJs.includes('retryable: Boolean(') && mainJs.includes('details,'), 'structured backend error fields are incomplete');
  assert(mainJs.includes("ipcMain.handle('backend-api-cancel'"), 'backend request cancellation IPC is missing');
  assert(mainJs.includes('match(/BOUND_PORT='), 'backend bound-port handshake is not parsed');
  assert(mainJs.includes('updateBackendEndpoint(Number(match[1]))'), 'announced backend port is not authoritative');
  assert(mainJs.includes("payload?.status === 'healthy'"), 'health polling can accept an unrelated HTTP service');
  assert(preloadJs.includes("cancelRequest: (requestId) => ipcRenderer.invoke('backend-api-cancel'"), 'preload cancellation API is missing');
  assert(workspace.includes('peakRequest?.abort()'), 'main waveform does not cancel stale HTTP requests');
  assert(mainJs.includes('safeStorage.encryptString'), 'safeStorage secret encryption is missing');
  assert(!preloadJs.includes('secrets: {'), 'preload exposes a general-purpose credential bridge');
  assert(mainJs.includes('devTools: false') && !mainJs.includes('openDevTools('), 'developer tools are enabled');
  assert(mainJs.includes('X-SoundBot-IPC') && !preloadJs.includes('X-SoundBot-IPC'), 'desktop token escaped the main process');

  assert(/^\d+\.\d+\.\d+(?:-[0-9A-Za-z.-]+)?$/.test(packageJson.version), 'package version is not SemVer');
  assert(backendVersionMatch, 'backend APP_VERSION is missing');
  assert.strictEqual(packageJson.version, backendVersionMatch[1], 'frontend/backend versions drifted');
  assert(packageJson.build.files.includes('assets/renderer/*.js'), 'renderer modules are not included in packaging');
  assert(packageJson.build.files.includes('splash.html'), 'the app-styled splash page is not packaged');
  const splashHtml = read('splash.html');
  assert(splashHtml.includes('id="closeButton"'), 'fatal splash state has no exit control');
  assert(splashHtml.includes('window.close()'), 'fatal splash exit control is not wired');
  assert(!packageJson.build.files.some(entry => /wavesurfer/i.test(entry) && !entry.startsWith('!')), 'WaveSurfer is still packaged');

  const calls = [];
  const fakeContext = {
    console,
    URLSearchParams,
    setTimeout,
    clearTimeout,
    devicePixelRatio: 2,
    fetch: async (url, options = {}) => {
      calls.push({ url, options });
      let payload = { success: true };
      if (url.includes('/playback-source')) payload = { path: '/tmp/rendered.wav', mode: 'transcoded_wav' };
      if (url.includes('/api/v1/files?')) payload = { files: [], total: 0, next_cursor: 42 };
      if (url.includes('/api/v1/jobs/')) payload = { id: 'job-1', state: 'completed', processed: 3, total: 3 };
      if (url.includes('/index/status')) payload = {
        artifacts: {
          audio_vector: { ready: 5, pending: 2, stale: 1, failed: 1 },
          text_vector: { ready: 4, pending: 3, stale: 0, failed: 2 }
        }
      };
      return {
        ok: true,
        status: 200,
        headers: { get: () => 'application/json' },
        json: async () => payload,
        text: async () => JSON.stringify(payload)
      };
    }
  };
  fakeContext.window = fakeContext;
  fakeContext.globalThis = fakeContext;
  vm.createContext(fakeContext);
  for (const name of moduleNames) vm.runInContext(moduleSources[name], fakeContext, { filename: `${name}.js` });
  const modules = fakeContext.SoundBotRenderer;

  modules.api.configure({ apiBase: 'http://127.0.0.1:19000/', wsBase: 'ws://127.0.0.1:19000/' });
  assert.strictEqual(modules.api.url('/api/v1/health'), 'http://127.0.0.1:19000/api/v1/health');
  assert.strictEqual(modules.api.wsUrl('/ws/scan/x'), 'ws://127.0.0.1:19000/ws/scan/x');

  const normalSource = await modules.audio.resolvePlaybackSource({ filePath: '/tmp/test.wav', fileId: 'wav-id' });
  assert(normalSource.startsWith('soundbot-audio://local/'));
  const soundA = { id: 'sound-a', fileId: 'sound-a' };
  const soundB = { id: 'sound-b', fileId: 'sound-b' };
  assert.strictEqual(modules.audio.playbackAction(soundA, soundA, true), 'pause');
  // selectSound(B) has already replaced currentSound while the old playing
  // flag may still describe A. One AI-result click must nevertheless play B.
  assert.strictEqual(
    modules.audio.playbackAction(soundB, soundB, true, { forcePlay: true }),
    'play',
    'AI select-and-play was mistaken for a pause because of stale isPlaying state'
  );
  const callCountBeforeWma = calls.length;
  const wmaSource = await modules.audio.resolvePlaybackSource(
    { filePath: 'C:\\Audio\\test.wma', fileId: 'wma-id' },
    { api: modules.api, projectId: 'project-a' }
  );
  assert.strictEqual(wmaSource, 'soundbot-audio://local/%2Ftmp%2Frendered.wav');
  assert.strictEqual(calls.length, callCountBeforeWma + 1);
  assert(calls.at(-1).url.includes('/api/v1/files/wma-id/playback-source?project_id=project-a'));
  await modules.audio.resolvePlaybackSource(
    { filePath: 'C:\\Audio\\test.wma', fileId: 'wma-id' },
    { api: modules.api, projectId: 'project-a' }
  );
  assert.strictEqual(calls.length, callCountBeforeWma + 2, 'renderer retained an evictable backend WAV path');

  assert.strictEqual(modules.waveform.isValidData([]), false);
  assert.strictEqual(modules.waveform.isValidData([0, 0.25, -0.5]), true);
  assert.strictEqual(modules.waveform.isValidData([0, NaN]), false);

  const fillLabels = [];
  const offscreenLayers = [];
  let lineToCalls = 0;
  let strokeCalls = 0;
  const context2d = () => ({
    setTransform() {}, fillRect() {}, save() {}, beginPath() {}, rect() {}, clip() {}, translate() {},
    moveTo() {}, lineTo() { lineToCalls += 1; }, closePath() {}, fill() {}, restore() {},
    clearRect() {}, drawImage() {}, stroke() { strokeCalls += 1; }, arc() {}, fillText(text) { fillLabels.push(text); }
  });
  const ownerDocument = {
    createElement: () => {
      const layer = { width: 0, height: 0, getContext: context2d };
      offscreenLayers.push(layer);
      return layer;
    }
  };
  const mainCanvas = {
    width: 0,
    height: 0,
    ownerDocument,
    getBoundingClientRect: () => ({ width: 300, height: 80 }),
    getContext: context2d
  };
  const peaks = [0.1, 0.4, 0.2, 0.8];
  modules.waveform.renderMain(mainCanvas, { waveformData: peaks, duration: 1000, progress: 0.1 });
  modules.waveform.renderMain(mainCanvas, { waveformData: peaks, duration: 1000, progress: 0.8 });
  assert.strictEqual(offscreenLayers.length, 2, 'static waveform layers were rebuilt for a progress-only frame');
  assert(fillLabels.includes('M'), 'mono waveform should label M channel');
  const stereoLanes = [[0.9, 0.8, 0.7, 0.6], [0.1, 0.2, 0.1, 0.2]];
  modules.waveform.renderMain(mainCanvas, { waveformData: peaks, channelPeaks: stereoLanes, duration: 1000, progress: 0.2 });
  assert(fillLabels.includes('L') && fillLabels.includes('R'), 'stereo waveform should render split L and R lanes');
  lineToCalls = 0;
  strokeCalls = 0;
  const detailSlice = {
    start: 0,
    end: 200,
    bins: 4,
    envelope: new Float32Array([-0.2, 0.3, -0.8, 0.9, -0.4, 0.4, -0.1, 0.2]),
    channelEnvelopes: [
      new Float32Array([-0.2, 0.3, -0.8, 0.9, -0.4, 0.4, -0.1, 0.2]),
      new Float32Array([-0.1, 0.1, -0.3, 0.3, -0.2, 0.2, -0.05, 0.05])
    ]
  };
  modules.waveform.renderMain(mainCanvas, {
    waveformData: peaks, channelPeaks: stereoLanes, detailSlice,
    duration: 1000, zoomLevel: 12, scrollOffset: 0, progress: 0.05
  });
  assert(lineToCalls > 0 && strokeCalls > 0, 'zoomed high-res bipolar waveform should trace crisp vector contours');
  assert.strictEqual(offscreenLayers.length, 2, 'offscreen waveform canvases should be reused at matching dimensions');
  modules.waveform.invalidate(mainCanvas);
  assert(offscreenLayers.every(layer => layer.width === 0 && layer.height === 0),
    'waveform.invalidate must release offscreen GPU canvas backing stores');
  assert(workspace.includes('waveArea.onpointerdown') && !workspace.includes('canvas.onlostpointercapture'),
    'waveform range selection should use full waveArea window listeners without destructive lostpointercapture rollback');
  assert(workspace.includes('scheduleWaveDetail') && read('assets/renderer/timeline.js').includes('scheduleClipRepaint'),
    'zoomed waveforms and DAW clips should refresh high-resolution vectors on zoom');
  assert(!workspace.includes('listWindowLimit') && !workspace.includes('listPreviousWindows'),
    'hard catalog page limit and stale page-window array should stay removed');
  assert(workspace.includes('ROW_UNLOAD_DELAY_MS') && workspace.includes('maybePrefetchAhead'),
    'infinite list requires lookahead prefetch and delayed off-screen unloading');
  assert(read('assets/renderer/equalizer.js').includes('responseEngines'),
    'equalizer should reuse cached OfflineAudioContext instances instead of leaking per render');
  assert(indexHtml.includes('id="mcpStatusPill"') && indexHtml.includes('id="mcpFolderScope"') && indexHtml.includes('id="mcpQuickToggle"'),
    'unified MCP & API Hub controls are missing');
  assert(indexHtml.includes('id="treeSearch"') && indexHtml.includes('#22c55e'),
    'left rail folder name search input and green connected MCP dot are required');
  assert(indexHtml.includes('id="waveAxis"') && workspace.includes('showChannelLabels: false') && !indexHtml.includes('支持任意 MCP 客户端实时接管与自定义 API 模型对话。'),
    'waveform L/R labels should live in dedicated waveAxis gutter without overlapping waveform, and redundant AI footer note should stay removed');

  const inlineScripts = [...indexHtml.matchAll(/<script(?![^>]*\bsrc=)[^>]*>([\s\S]*?)<\/script>/gi)];
  assert.strictEqual(inlineScripts.length, 0, 'workspace logic should be packaged in renderer modules');
  for (const [index, match] of inlineScripts.entries()) {
    new vm.Script(match[1], { filename: `index.inline.${index}.js` });
  }

  await checkAudioMeshDraft();
  console.log('Renderer module and integration contract checks passed.');
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
