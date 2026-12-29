/* Library views, real jobs, selection, and DAW delivery. */
(() => {
    const { api, audio, waveform } = window.SoundBotRenderer;
    const i18n = window.SoundBotI18n;
    const { t, number, date, describeError, setText } = i18n;
    const fx = () => window.SoundBotEffects;
    const libraryName = project => project?.id === 'default' && project.name === '默认工程' ? t('默认音效库') : project?.name || '';
    const clipSessions = new Map();
    let libraryEffects;
    const desktop = window.electronAPI;
    const playback = window.SoundBotPlayback;
    const $ = id => document.getElementById(id);
    const state = {
        library: null, libraries: [], workspace: 'library', items: [], cursor: null, total: 0,
        view: 'folder', filter: {}, sort: 'newest', groupByFolder: false, displayRows: [],
        search: '', selected: null, selectedIds: new Set(),
        range: null, waveform: null, channelPeaks: null, waveDetail: null, zoom: 1, pan: 0, position: 0, loop: false, muted: false,
        dawDirectory: null, jobs: [], facets: null, dockEditing: false, aiStage: null
    };
    let toastTimer;
    let searchTimer;
    let assistantRequest;
    let listRequest = null;
    let listQueryKey;
    let peakRequest = null;
    let waveDetailRequest = null;
    let waveDetailTimer = null;
    const MAX_WAVE_ZOOM = 64;
    let previewRevision = 0;
    let renderFrame = null;
    let rowWindow;
    let rowPool = new Map();
    let poolSweepTimer = null;
    let topSpacer = null;
    let bottomSpacer = null;
    const ROW_UNLOAD_DELAY_MS = 45000;
    const ROW_POOL_MAX = 240;
    const MAX_VISIBLE_ROWS = 48;
    const PRELOAD_AHEAD_ROWS = 36;
    const PRELOAD_BEHIND_ROWS = 12;
    const MAX_CONCURRENT_ARTWORK = 4;
    const CLIP_SESSIONS_LIMIT = 128;
    const emitWorkspaceChange = () => window.dispatchEvent(new CustomEvent('soundbot-workspace-change'));
    let effectsPreviewTimer;
    let renderedWave;
    const waveDuration = () => Math.max(state.selected?.duration || 0, renderedWave?.duration || 0);
    const auditionEnd = () => Math.max(state.range?.[1] ?? state.selected?.duration ?? 0, renderedWave?.duration || 0);
    let libraryRevision = 0;
    let directoryRevision = 0;
    let treeRequest = null;
    let treeView;
    let renderedTreeView = null;
    let renderedTreeLibrary = null;
    let facetsLibrary = null;
    let folderSearchQuery = '';
    let folderSearchTimer = null;
    let folderSearchRequest = null;
    let folderMatches = [];
    let folderMatchIndex = -1;
    let folderLocateRevision = 0;
    let tagSearchQuery = '';
    const TAG_CHUNK_SIZE = 140;
    const expandedFolders = new Set();
    const folderNodeByKey = new Map();
    let hiddenFolderEntries = [];
    let groupRevision = 0;
    let libraryEditor;
    let timelinePosition = 0;
    let activeJobs = [];
    const preparedDrags = new Map();
    let preparingDrag;
    let dawPicker;
    let deliveryRevision = 0;
    let audioPress;
    let clipDrag;
    const dawWaitingMessage = '正在准备 DAW 音频，请继续按住鼠标…';
    let refreshRowsAfterDrag = false;
    let libraryPanel = 'tabDetail';
    let wwisePanel = 'tabDetail';
    const peakCache = new Map();
    const peakCacheLimit = 64;
    const miniPeaks = new Map();
    const miniLimit = 3072;
    const artCache = new Map();
    const artCacheLimit = 2048;
    const artBlobByHash = new Map();
    const artworkRequests = new Map();
    let artworkBatch = null;
    let activeArtworkLoads = 0;
    let sourceDetails;
    let detailsRequest;
    const previewItems = new WeakMap();
    const ROW = 52;
    const route = (part = '', id = state.library?.id) => `/api/v1/projects/${encodeURIComponent(id || 'default')}${part}`;
    const fileRoute = (id, part, params = {}) => `/api/v1/files/${encodeURIComponent(id)}/${part}?${new URLSearchParams({ project_id: state.library.id, ...params })}`;
    const say = message => {
        $('toast').textContent = message;
        $('toast').classList.add('show');
        clearTimeout(toastTimer);
        toastTimer = setTimeout(() => $('toast').classList.remove('show'), 3500);
    };
    const fmt = seconds => {
        const ms = Math.round(Math.max(0, Number(seconds) || 0) * 1000);
        return `${String(Math.floor(ms / 60000)).padStart(2, '0')}:${String(Math.floor(ms / 1000) % 60).padStart(2, '0')}.${String(ms % 1000).padStart(3, '0')}`;
    };
    const attempt = async fn => {
        try { return await fn(); }
        catch (error) {
            if (error.name === 'AbortError') return;
            console.warn('[SoundBot]', error);
            say(describeError(error));
        }
    };
    const el = (tag, text, className) => {
        const node = document.createElement(tag);
        if (text != null) node.textContent = text;
        if (className) node.className = className;
        return node;
    };
    const button = (text, fn, className = 'ghost-btn') => {
        const node = el('button', text, className);
        node.type = 'button';
        node.onclick = () => attempt(fn);
        return node;
    };
    const modal = (id, open = true) => $(id).classList.toggle('show', open);
    const isLibrary = () => state.workspace === 'library';
    const isSourceEditing = () => isLibrary() || state.dockEditing;
    const timeline = () => window.SoundBotTimeline;
    const color = name => getComputedStyle(document.documentElement).getPropertyValue(name).trim();

    function updateDragHandle() {
        const drag = $('dragRange');
        const request = rangeDrag();
        const preparing = Boolean(request && preparingDrag?.signature === deliverySignature(request));
        const label = preparing ? t('正在渲染…') : t('拖出到 DAW');
        $('dragRangeLabel').textContent = label;
        drag.setAttribute('aria-busy', String(preparing));
        drag.classList.toggle('ready', Boolean(request && preparedDrags.has(deliverySignature(request))));
        const native = $('btnDawDrag');
        const edit = selectedDelivery();
        native.disabled = Boolean(state.dawDirectory && !edit);
        native.textContent = t(state.dawDirectory ? '拖出到 DAW' : '选择 DAW 目录');
        const signature = edit && deliverySignature(edit);
        const ready = Boolean(signature && preparedDrags.has(signature));
        native.classList.toggle('ready', ready);
        native.setAttribute('aria-busy', String(Boolean(signature && preparingDrag?.signature === signature)));
        native.title = t(state.dawDirectory ? '拖出到 DAW' : '选择 DAW 工程媒体目录');
    }

    function invalidateDelivery() {
        deliveryRevision++;
        preparedDrags.clear();
        updateDragHandle();
    }

    function syncTransport() {
        const time = playback.active ? playback.currentTime() : state.position;
        $('tc').textContent = fmt(time);
        $('tcTotal').textContent = `/ ${fmt(isSourceEditing() ? auditionEnd() : timeline()?.auditionEnd())}`;
        $('btnPlay').classList.toggle('playing', playback.active);
        $('btnPlay').setAttribute('aria-pressed', String(playback.active));
        $('playIcon').innerHTML = playback.active
            ? '<path d="M3 2h2v8H3zm4 0h2v8H7z" fill="currentColor"/>'
            : '<path d="M2.5 1.5l8 4.5-8 4.5z" fill="currentColor"/>';
        if (isSourceEditing()) drawWave(time);
        else timeline()?.playhead(time);
        timeline()?.syncPlayState?.();
    }

    function stop(reset = false) {
        if (playback.active && !reset) state.position = playback.currentTime();
        playback.stop();
        if (reset) { state.position = 0; renderedWave = null; }
        syncTransport();
    }

    function refreshAudition() {
        if (!playback.active) return;
        const generation = playback.generation;
        clearTimeout(effectsPreviewTimer);
        effectsPreviewTimer = setTimeout(() => {
            if (!playback.active || playback.generation !== generation) return;
            stop();
            attempt(isSourceEditing() ? playLibrary : () => timeline()?.play());
        }, 180);
    }

    async function playLibrary() {
        const item = state.selected;
        if (!item || item.missing) return say(t('请选择可用的音频素材'));
        if (item.automation_result) {
            return playback.playSource(api.url(`/api/v1/automation/admin/results/${item.automation_result}/source`),
                state.position, () => { state.position = 0; syncTransport(); }, item.channels || 2);
        }
        const range = state.range;
        const edits = currentClip();
        const masterEffects = libraryEffects ? fx().enabled(libraryEffects, true) : [];
        const processed = range || edits?.gain || edits?.fade_in || edits?.fade_out || masterEffects.length;
        const offset = processed ? Math.max(range?.[0] || 0, state.position) : state.position;
        const end = auditionEnd();
        const start = offset >= end ? (range?.[0] || 0) : offset;
        const playbackId = ++previewRevision;
        const onEnd = () => {
            state.position = range?.[0] || 0;
            if (state.loop && playbackId === previewRevision && isSourceEditing()) attempt(playLibrary);
            syncTransport();
        };
        if (processed && edits) {
            const startRelative = start - edits.offset;
            const sourceChannels = item.channels || 2;
            const channels = sourceChannels > 2 ? 2 : sourceChannels;
            const rendered = (start > edits.offset && renderedWave) ||
                playback.renderedPeaks(range?.[1] ?? item.duration, edits.offset);
            rendered.truncate(start);
            return fx().preview({
                project_id: state.library.id, tracks: [{ clips: [edits] }], master_effects: masterEffects,
                rate: item.sample_rate || 48000, channels,
                start: startRelative
            }, start, onEnd, (buffer, time) => {
                if (playbackId !== previewRevision) return;
                rendered.append(buffer, time);
                renderedWave = rendered;
            });
        }
        renderedWave = null;
        if (!audio.requiresPlaybackSource({ filePath: item.path, format: item.format })) {
            try { return await playback.playSource(api.url(fileRoute(item.id, 'source')), start, onEnd, item.channels || 2); }
            catch (error) {
                if (playbackId !== previewRevision || state.selected !== item) return;
                if (error.name === 'NotAllowedError') throw error;
            }
        }
        return playback.playPCM(api.url(fileRoute(item.id, 'stream', { offset: start })), {}, start, onEnd);
    }

    function togglePlay() {
        if (playback.active) {
            previewRevision++;
            stop();
        } else attempt(isSourceEditing() ? playLibrary : () => timeline()?.play());
    }

    function currentClip() {
        const item = state.selected;
        if (!item?.duration || item.missing || item.automation_result) return null;
        const [offset, end] = state.range || [0, item.duration];
        const duration = end - offset;
        if (duration <= 0.001) return null;
        return { file_id: item.id, offset, duration, start: 0,
            gain: Math.min(24, Math.max(-96, Number($('clipGain').value) || 0)),
            fade_in: Math.min(duration, Math.max(0, Number($('fadeIn').value) || 0)),
            fade_out: Math.min(duration, Math.max(0, Number($('fadeOut').value) || 0)) };
    }

    function positionRangeHandles() {
        const waveArea = $('wave').closest('.wave-gesture');
        const duration = waveDuration();
        const fraction = time => Math.min(1, Math.max(0, time / duration * state.zoom - state.pan));
        const left = duration && state.range ? fraction(state.range[0]) : 0;
        const right = duration && state.range ? fraction(state.range[1]) : 0;
        waveArea.style.setProperty('--range-left', `${left * 100}%`);
        waveArea.style.setProperty('--range-width', `${(right - left) * 100}%`);
        for (const id of ['dragRange', 'moveRange']) $(id).classList.toggle('hidden', !(right > left));
    }

    function syncWaveAxis(stereo, visible) {
        const axis = $('waveAxis');
        if (!axis) return;
        if (!visible) {
            axis.dataset.channels = '0';
            return;
        }
        axis.dataset.channels = stereo ? '2' : '1';
        const top = $('waveLaneTop');
        const bottom = $('waveLaneBottom');
        if (top) top.textContent = stereo ? 'L' : 'M';
        if (bottom) bottom.textContent = 'R';
    }

    function drawWave(position) {
        const item = state.selected;
        const canvas = $('wave');
        const duration = waveDuration();
        if (!item || !state.waveform) {
            syncWaveAxis(false, false);
            canvas.getContext('2d').clearRect(0, 0, canvas.width, canvas.height);
            return;
        }
        if (renderedWave && renderedWave.painted !== renderedWave.revision) {
            const original = item.duration;
            const useRendered = time => !state.range || (time >= state.range[0] && time < renderedWave.duration);
            renderedWave.data = Float32Array.from({ length: 2000 }, (_, index) => {
                const time = index / 2000 * duration;
                const wet = useRendered(time) ? renderedWave.peakBetween(time, (index + 1) / 2000 * duration) : -1;
                if (wet >= 0) return wet;
                return time < original ? state.waveform[Math.floor(time / original * state.waveform.length)] || 0 : 0;
            });
            const hasStereo = (renderedWave.channels >= 2) || Boolean(state.channelPeaks?.length >= 2);
            renderedWave.channelData = hasStereo ? [0, 1].map(ch => Float32Array.from({ length: 2000 }, (_, index) => {
                const time = index / 2000 * duration;
                const wet = useRendered(time)
                    ? (renderedWave.channels >= 2
                        ? renderedWave.channelPeakBetween(ch, time, (index + 1) / 2000 * duration)
                        : renderedWave.peakBetween(time, (index + 1) / 2000 * duration))
                    : -1;
                if (wet >= 0) return wet;
                const dryLane = state.channelPeaks?.[ch] || state.waveform;
                return time < original ? dryLane[Math.floor(time / original * dryLane.length)] || 0 : 0;
            })) : null;
            renderedWave.painted = renderedWave.revision;
            positionRangeHandles();
            showRange();
        }
        const channelPeaks = renderedWave?.channelData || state.channelPeaks;
        const detailSlice = renderedWave ? null : (state.waveDetail?.fileId === item.id ? state.waveDetail : null);
        const isStereo = Boolean(
            (Array.isArray(detailSlice?.channelEnvelopes) && detailSlice.channelEnvelopes.length >= 2)
            || (Array.isArray(channelPeaks) && channelPeaks.length >= 2)
        );
        syncWaveAxis(isStereo, true);
        waveform.renderMain(canvas, {
            waveformData: renderedWave?.data || state.waveform,
            channelPeaks,
            detailSlice,
            showChannelLabels: false,
            duration, zoomLevel: state.zoom,
            scrollOffset: canvas.clientWidth * state.pan, progress: position / (duration || 1),
            activeColor: color('--tx1'), inactiveColor: color('--tx2'), inactiveOpacity: 0.6,
            backgroundColor: color('--bg0'), selectionColor: color('--tx1'),
            highlightSelection: true,
            selectionStart: state.range?.[0] ?? null, selectionEnd: state.range?.[1] ?? null
        });
    }

    function clearWaveDetail() {
        clearTimeout(waveDetailTimer);
        waveDetailTimer = null;
        waveDetailRequest?.abort();
        waveDetailRequest = null;
        state.waveDetail = null;
    }

    function scheduleWaveDetail() {
        const item = state.selected;
        const duration = item?.duration || 0;
        if (!item || item.missing || item.automation_result || renderedWave || !state.waveform || !(duration > 0) || state.zoom <= 1.25) {
            clearTimeout(waveDetailTimer);
            waveDetailTimer = null;
            waveDetailRequest?.abort();
            waveDetailRequest = null;
            if (state.waveDetail && (state.zoom <= 1.25 || renderedWave || state.waveDetail.fileId !== item?.id)) {
                state.waveDetail = null;
            }
            return;
        }
        const viewStart = Math.max(0, (state.pan / state.zoom) * duration);
        const viewEnd = Math.min(duration, ((state.pan + 1) / state.zoom) * duration);
        const viewSpan = viewEnd - viewStart;
        if (!(viewSpan > 0)) return;

        const canvasWidth = Math.max(300, $('wave').clientWidth || 1000);
        const dpr = Math.max(2, Math.min(3, window.devicePixelRatio || 1));
        const desiredVisibleBins = Math.min(2400, Math.round(canvasWidth * Math.min(dpr, 2)));
        const current = state.waveDetail;
        if (current && current.fileId === item.id) {
            const eps = Math.max(duration * 0.0005, 1e-4);
            const covers = current.start <= viewStart + eps && current.end >= viewEnd - eps;
            const visibleBins = current.bins * (viewSpan / Math.max(1e-6, current.end - current.start));
            if (covers && visibleBins >= desiredVisibleBins * 0.72) return;
        }

        clearTimeout(waveDetailTimer);
        waveDetailTimer = setTimeout(() => {
            waveDetailTimer = null;
            if (state.selected !== item || !state.waveform || renderedWave || state.zoom <= 1.25) return;
            const activeStart = Math.max(0, (state.pan / state.zoom) * duration);
            const activeEnd = Math.min(duration, ((state.pan + 1) / state.zoom) * duration);
            const activeSpan = activeEnd - activeStart;
            if (!(activeSpan > 0)) return;

            const padStart = Math.max(0, activeStart - activeSpan * 0.5);
            const padEnd = Math.min(duration, activeEnd + activeSpan * 0.5);
            const base = state.waveform;
            const baseCount = base.length;
            let bin0 = Math.max(0, Math.floor((padStart / duration) * baseCount));
            let bin1 = Math.min(baseCount, Math.ceil((padEnd / duration) * baseCount));
            if (bin1 <= bin0) bin1 = Math.min(baseCount, bin0 + 1);
            const reqStart = (bin0 / baseCount) * duration;
            const reqEnd = (bin1 / baseCount) * duration;
            let baseWindowMax = 0;
            for (let i = bin0; i < bin1; i++) {
                const value = Math.abs(base[i]);
                if (value > baseWindowMax) baseWindowMax = value;
            }

            waveDetailRequest?.abort();
            const controller = waveDetailRequest = new AbortController();
            const url = fileRoute(item.id, 'waveform', {
                start: reqStart.toFixed(6),
                end: reqEnd.toFixed(6),
                points: '2400'
            });
            api.get(url, { signal: controller.signal }).then(result => {
                if (controller.signal.aborted || state.selected !== item || !Array.isArray(result.envelope)) return;
                const rawMax = Number(result.raw_max) || 0;
                const scale = baseWindowMax > 0.0005 ? baseWindowMax : rawMax;
                const scaleSeries = arr => {
                    const out = new Float32Array(arr.length);
                    for (let i = 0; i < arr.length; i++) out[i] = arr[i] * scale;
                    return out;
                };
                const envelope = scaleSeries(result.envelope);
                const channelEnvelopes = Array.isArray(result.channel_envelopes) && result.channel_envelopes.length >= 2
                    ? result.channel_envelopes.map(scaleSeries)
                    : null;
                state.waveDetail = {
                    fileId: item.id,
                    start: Number(result.start),
                    end: Number(result.end),
                    bins: Number(result.bins) || Math.floor(envelope.length / 2),
                    envelope,
                    channelEnvelopes
                };
                drawWave(playback.active ? playback.currentTime() : state.position);
            }).catch(() => {});
        }, 55);
    }

    function showRange() {
        const wIn = $('wIn');
        const wOut = $('wOut');
        const wSel = $('wSel');
        if (!wIn && !wOut && !wSel) return;
        const range = state.range;
        if (wIn) wIn.textContent = `${t('入点')} ${range ? fmt(range[0]) : '—'}`;
        if (wOut) wOut.textContent = `${t('出点')} ${range ? fmt(range[1]) : '—'}`;
        if (wSel) {
            wSel.textContent = range ? `${t('选区')} ${fmt(range[1] - range[0])}` : t('拖动波形框选');
            const tail = Math.max(0, (renderedWave?.duration || 0) - (range?.[1] ?? state.selected?.duration ?? 0));
            if (tail > 0.001) wSel.textContent += ` · ${t('效果尾音')} +${fmt(tail)}`;
        }
    }

    function updateRange() {
        renderedWave = null;
        showRange();
        positionRangeHandles();
        updateDragHandle();
        syncTransport();
    }

    function keepClip() {
        if (!currentClip()) return;
        const controls = Object.fromEntries(['fadeIn', 'fadeOut', 'clipGain'].map(id => [id, $(id).value]));
        const name = $('clipName').value.trim();
        if (!state.range && !name && !Object.values(controls).some(Number)) {
            clipSessions.delete(state.selected.id);
            return;
        }
        if (clipSessions.has(state.selected.id)) clipSessions.delete(state.selected.id);
        else if (clipSessions.size >= CLIP_SESSIONS_LIMIT) clipSessions.delete(clipSessions.keys().next().value);
        clipSessions.set(state.selected.id, {
            name,
            range: state.range && [...state.range],
            controls
        });
    }

    function editorClip() {
        const clip = currentClip();
        if (!clip) return null;
        const item = { ...state.selected, filename: $('clipName').value.trim() || state.selected.filename,
            peaks: state.waveform, channelPeaks: state.channelPeaks };
        return { item, clip };
    }

    function downsampleLane(values, target = 256) {
        const out = new Float32Array(target);
        for (let index = 0; index < target; index++) {
            const lo = Math.floor(index * values.length / target);
            const hi = Math.max(lo + 1, Math.floor((index + 1) * values.length / target));
            let peak = 0;
            for (let i = lo; i < hi && i < values.length; i++) if (values[i] > peak) peak = values[i];
            out[index] = peak;
        }
        return out;
    }

    async function select(item, play = false) {
        keepClip();
        previewRevision++;
        peakRequest?.abort();
        stop(true);
        state.selected = item;
        emitWorkspaceChange();
        const saved = item && clipSessions.get(item.id);
        fx()?.resetLoudness();
        if (isLibrary()) showLibraryEffects();
        state.range = saved?.range && saved.range[1] <= item.duration ? [...saved.range] : null;
        state.waveform = null;
        state.channelPeaks = null;
        clearWaveDetail();
        state.zoom = 1;
        state.pan = 0;
        $('zoomLevel').textContent = '100%';
        for (const id of ['fadeIn', 'fadeOut', 'clipGain']) $(id).value = saved?.controls[id] ?? 0;
        if (isLibrary()) updateAssetDetails(item?.automation_result ? null : item);
        for (const id of ['fadeIn', 'fadeOut', 'clipGain', 'clipName']) $(id).disabled = Boolean(item?.automation_result);
        $('editorFileName').title = item?.path || '';
        $('editorFileName').textContent = item?.title || item?.filename || '—';
        $('clipName').value = saved?.name || '';
        $('editorSourceBadge').textContent = item?.automation_result ? t('自动化渲染') : libraryName(state.library);
        $('sampleRateInfo').textContent = item?.sample_rate
            ? `${number(item.sample_rate)} Hz · ${item.channels === 1 ? 'Mono' : item.channels ? `${item.channels}ch` : ''}`.replace(/ · $/, '')
            : '';
        updateRange();
        if (isLibrary()) {
            for (const row of $('rows').querySelectorAll('[data-file-id]')) {
                row.classList.toggle('sel', row.dataset.fileId === item?.id);
            }
            if ($('tabGroups').classList.contains('on')) attempt(renderAssetGroups);
        }
        if (!item || item.missing) {
            setText($('waveformStatus'), item?.missing ? () => t('音频离线 · 可重新定位') : '');
            return;
        }
        const key = previewKey(item);
        const cached = peakCache.get(key);
        if (play) attempt(playLibrary);
        if (cached) {
            peakCache.delete(key);
            peakCache.set(key, cached);
            state.waveform = cached.peaks || cached;
            state.channelPeaks = cached.channelPeaks || null;
            setText($('waveformStatus'), '');
            syncTransport();
            return;
        }
        const current = peakRequest = new AbortController();
        setText($('waveformStatus'), () => t('正在读取波形…'));
        try {
            const waveRoute = item.automation_result
                ? `/api/v1/automation/admin/results/${item.automation_result}/waveform` : fileRoute(item.id, 'waveform');
            const result = await api.get(waveRoute, { signal: current.signal });
            if (current.signal.aborted) return;
            const peaks = Float32Array.from(result.peaks);
            const channelPeaks = Array.isArray(result.channel_peaks) && result.channel_peaks.length >= 2
                ? result.channel_peaks.map(ch => Float32Array.from(ch)) : null;
            state.waveform = peaks;
            state.channelPeaks = channelPeaks;
            if (!item.duration && result.duration) item.duration = result.duration;
            if (!item.channels && result.channels) item.channels = result.channels;
            rememberPreview(peakCache, key, { peaks, channelPeaks }, peakCacheLimit);
            if ((!item.source_fingerprint || result.source_fingerprint === item.source_fingerprint) && !miniPeaks.has(key)) {
                const compact = downsampleLane(peaks, 256);
                const compactChannels = channelPeaks ? channelPeaks.map(ch => downsampleLane(ch, 256)) : null;
                rememberPreview(miniPeaks, key, { peaks: compact, channelPeaks: compactChannels }, miniLimit);
            }
            scheduleMiniPeaks();
            setText($('waveformStatus'), '');
            syncTransport();
        } catch (error) {
            if (!current.signal.aborted) setText($('waveformStatus'), () => describeError(error));
        }
    }

    function updateAssetDetails(item) {
        $('inspName').textContent = item?.title || item?.filename || t('选择素材');
        $('inspMeta').textContent = item ? [
            item.format?.toUpperCase(), item.sample_rate ? `${number(item.sample_rate)} Hz` : '',
            item.channels ? `${t('声道数：{count}', { count: item.channels })}` : '', fmt(item.duration)
        ].filter(Boolean).join(' · ') : '';
        $('btnFavorite').textContent = item?.favorite ? t('取消收藏') : t('添加到收藏');
        $('btnRelocate').disabled = !item;
        $('btnAssetInfo').disabled = !item;
        $('btnReveal').disabled = !item;
        $('btnFavorite').disabled = !item;
        $('btnUseWwise').disabled = !item || item.missing;
        $('assetArtwork').classList.toggle('hidden', !item);
        $('assetArtworkImage').replaceChildren(...(item ? [assetCover(item)] : []));
        $('artworkMetadata').textContent = item?.missing ? t('素材离线') : t('正在读取封面…');
        const key = item && previewKey(item);
        if (sourceDetails?.key !== key) sourceDetails = null;
        if (detailsRequest?.key !== key) detailsRequest?.controller.abort();
        $('assetDetailsStatus').hidden = true;
        renderAssetDetails(item, sourceDetails?.data);
        loadAssetDetails();
    }

    function formatBytes(size) {
        if (!Number.isFinite(size)) return '';
        if (size < 1024) return `${number(size)} B`;
        const power = Math.min(3, Math.floor(Math.log(size) / Math.log(1024)));
        return `${number(size / 1024 ** power, { maximumFractionDigits: 1 })} ${['B', 'KB', 'MB', 'GB'][power]}`;
    }

    function renderAssetDetails(item, details) {
        const root = $('assetDetailsSections');
        const open = new Set([...root.querySelectorAll('details[open]')].map(node => node.dataset.section));
        root.replaceChildren();
        if (!item) return;
        const rows = fields => {
            const list = el('dl');
            for (const [name, value] of fields) {
                if (value === null || value === undefined || value === '') continue;
                const row = el('div', null, 'asset-data-row');
                row.append(el('dt', name), el('dd', String(value)));
                list.append(row);
            }
            return list;
        };
        const section = (key, title, fields, expandable = false) => {
            const content = rows(fields);
            if (!content.childElementCount) return;
            const block = el(expandable ? 'details' : 'section', null, 'asset-section');
            block.dataset.section = key;
            if (expandable) block.open = open.has(key);
            block.append(el(expandable ? 'summary' : 'h3', title), content);
            root.append(block);
        };
        const source = details?.audio || {};
        const file = details?.file || {};
        const value = (n, unit) => Number.isFinite(n) && n > 0 ? `${number(n)} ${unit}` : '';
        section('library', t('库内信息'), [
            [t('描述'), item.description],
            [t('库内标签'), item.tags?.join(' · ')],
            ['UCS', item.ucs],
            [t('素材库'), item.library_name],
            [t('关键词'), item.keywords]
        ]);
        const tagNames = {
            title: t('原始标题'), artist: t('艺术家'), album: t('专辑'),
            album_artist: t('专辑艺术家'), composer: t('作曲'), genre: t('流派'),
            date: t('日期'), track: t('曲目'), disc: t('碟号'),
            comment: t('备注'), copyright: t('版权'), publisher: t('发行方')
        };
        const originalTags = new Map(Object.values(details?.tags || {}).flatMap(group =>
            Object.entries(group).map(([key, entry]) => [key.toLowerCase(), entry])));
        section('common', t('原始标签'), Object.entries(tagNames).map(([key, name]) => [name, originalTags.get(key)]));
        section('audio', t('音频规格'), [
            [t('时长'), fmt(source.duration || item.duration)],
            [t('采样率'), value(source.sample_rate || item.sample_rate, 'Hz')],
            [t('声道'), source.channels || item.channels],
            [t('声道布局'), source.channel_layout],
            [t('位深'), value(source.bit_depth, 'bit')],
            [t('码率'), source.bit_rate ? value(Math.round(source.bit_rate / 1000), 'kbps') : ''],
            [t('编码'), source.codec],
            [t('容器'), source.container || item.format?.toUpperCase()],
            [t('音频流数'), source.audio_streams]
        ]);
        section('file', t('文件信息'), [
            [t('文件名'), item.filename],
            [t('大小'), formatBytes(file.size ?? item.size)],
            [t('修改时间'), file.modified_at ? date(file.modified_at * 1000) : ''],
            [t('位置'), item.path]
        ]);
        const bwfNames = new Map([
            ['description', t('描述')], ['originator', t('制作方')],
            ['originator_reference', t('制作方参考编号')],
            ['origination_date', t('录制日期')], ['origination_time', t('录制时间')],
            ['time_reference', t('时间参考（采样点）')], ['version', t('版本')],
            ['umid', 'UMID'], ['coding_history', t('编码历史')],
            ['loudness_value', t('综合响度 LUFS')],
            ['loudness_range', t('响度范围 LU')],
            ['max_true_peak', t('最大真峰值 dBTP')],
            ['max_momentary', t('最大瞬时响度 LUFS')],
            ['max_short_term', t('最大短时响度 LUFS')]
        ]);
        const ixmlNames = new Map([
            ['PROJECT', t('工程')], ['SCENE', t('场次')], ['TAKE', t('拍次')],
            ['TAPE', t('卷号')], ['NOTE', t('备注')]
        ]);
        const groupedTags = [
            ['container', t('容器标签'), details?.tags?.container],
            ['stream', t('音频流标签'), details?.tags?.stream],
            ['embedded', t('内嵌标签'), details?.tags?.embedded],
            ['bwf', t('BWF 广播扩展'), details?.bwf, bwfNames],
            ['ixml', t('iXML 录音信息'), details?.ixml, ixmlNames]
        ];
        for (const [key, title, tags, names] of groupedTags) {
            if (tags) section(key, title, Object.entries(tags).map(([field, entry]) => [names?.get(field) || field, entry]), true);
        }
        const rate = source.sample_rate || item.sample_rate;
        const sampleTime = sample => rate ? `${fmt(sample / rate)} (${number(sample)})` : number(sample);
        section('markers', t('WAV 标记'), (details?.markers || [])
            .map(marker => [`#${marker.id}`, sampleTime(marker.sample)]), true);
        section('loops', t('WAV 循环'), (details?.loops || [])
            .map(loop => [`#${loop.id}`, `${sampleTime(loop.start)} → ${sampleTime(loop.end)} · ${loop.count || '∞'}`]), true);
    }

    function loadAssetDetails() {
        const item = state.selected;
        if (item?.automation_result) return;
        if (!isLibrary() || !item || $('detailPanel').classList.contains('hidden')) return;
        const status = $('assetDetailsStatus');
        status.hidden = true;
        if (item.missing) {
            status.hidden = false;
            status.textContent = t('素材离线');
            return;
        }
        const key = previewKey(item);
        const cover = $('assetArtworkImage').querySelector('.asset-cover');
        requestArtwork(item).then(artwork => {
            if (cover?.isConnected) showArtwork(cover, artwork);
        }).catch(() => {
            if (cover?.isConnected) $('artworkMetadata').textContent = t('封面暂时无法读取');
        });
        if (sourceDetails?.key === key) return;
        status.hidden = false;
        status.textContent = t('正在读取源文件信息…');
        if (detailsRequest?.key === key) return;
        const controller = new AbortController();
        detailsRequest = { key, controller };
        api.get(fileRoute(item.id, 'details'), { signal: controller.signal }).then(data => {
            if (controller.signal.aborted || !isLibrary() || state.selected !== item) return;
            sourceDetails = { key, data };
            status.hidden = true;
            renderAssetDetails(item, data);
        }).catch(() => {
            if (!controller.signal.aborted && isLibrary() && state.selected === item) {
                status.textContent = t('源文件信息暂时无法读取');
            }
        }).finally(() => {
            if (detailsRequest?.controller === controller) detailsRequest = null;
        });
    }

    async function openDockEditor(item) {
        if (state.workspace !== 'wwise') return;
        if (!state.dockEditing) {
            timelinePosition = playback.active ? playback.currentTime() : state.position;
            state.dockEditing = true;
            syncBottomStage();
        }
        await select(item, true);
    }

    function closeDockEditor() {
        if (!state.dockEditing) return;
        keepClip();
        previewRevision++;
        peakRequest?.abort();
        playback.stop();
        state.dockEditing = false;
        state.selected = null;
        state.waveform = state.range = null;
        state.position = timelinePosition;
        syncBottomStage();
        syncTransport();
    }

    function syncBottomStage() {
        const dockVisible = !isLibrary() && !state.dockEditing;
        $('bottomStage').classList.toggle('dock-editing', state.dockEditing);
        $('sourceEditor').inert = dockVisible;
        $('miniLibrary').inert = !dockVisible;
        $('btnBackDock').classList.toggle('hidden', !state.dockEditing);
        $('btnEditorInsert').classList.toggle('hidden', !state.dockEditing);
        $('btnDawDrag').classList.toggle('hidden', state.dockEditing);
        $('clipOptions').open = false;
        showRange();
        positionRangeHandles();
        updateDragHandle();
        scheduleMiniPeaks();
    }

    function bindWave() {
        const canvas = $('wave');
        const waveArea = canvas.closest('.wave-gesture');
        let gesture;
        let moving;
        const move = $('moveRange');
        const drag = $('dragRange');
        const moveBy = (range, delta) => {
            const length = range[1] - range[0];
            const start = Math.max(0, Math.min(state.selected.duration - length, range[0] + delta));
            state.range = [start, start + length];
            state.position = start;
            updateRange();
        };
        move.onpointerdown = event => {
            if (event.button !== 0 || !state.range) return;
            event.preventDefault();
            event.stopPropagation();
            previewRevision++;
            stop();
            const controller = new AbortController();
            const pointerId = event.pointerId;
            const origin = { range: [...state.range], x: event.clientX };
            moving = { pointer: pointerId, controller };
            try { move.setPointerCapture(pointerId); } catch { /* window listeners track drag */ }
            const opts = { signal: controller.signal };
            const endMove = pointer => {
                if (pointer && pointer.pointerId !== pointerId) return;
                controller.abort();
                if (moving?.pointer === pointerId) moving = null;
            };
            window.addEventListener('pointermove', pointer => {
                if (pointer.pointerId !== pointerId) return;
                const width = canvas.clientWidth || 1;
                moveBy(origin.range, (pointer.clientX - origin.x) / width * waveDuration() / state.zoom);
            }, opts);
            window.addEventListener('pointerup', endMove, opts);
            window.addEventListener('pointercancel', endMove, opts);
            window.addEventListener('blur', () => endMove(), opts);
        };
        move.onkeydown = event => {
            if (!state.range || !['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
            event.preventDefault();
            stop();
            moveBy(state.range, (event.key === 'ArrowLeft' ? -1 : 1) * (event.shiftKey ? 0.1 : 0.01));
        };
        bindAudioDrag(drag, rangeDrag);
        bindAudioDrag($('btnDawDrag'), selectedDelivery, null, true);
        const timeAt = (event, duration = waveDuration()) => {
            const rect = canvas.getBoundingClientRect();
            if (!rect.width) return 0;
            const fraction = Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width));
            return duration * (fraction + state.pan) / state.zoom;
        };
        const edgeIndexAt = event => {
            if (!state.range || !state.selected?.duration) return -1;
            const width = canvas.clientWidth;
            if (!width) return -1;
            const t = timeAt(event);
            const threshold = waveDuration() / width / state.zoom * 10;
            return state.range.findIndex(value => Math.abs(t - value) < threshold);
        };
        const cancelGesture = () => {
            if (!gesture) return;
            const active = gesture;
            gesture = null;
            active.controller.abort();
            if (active.moved) {
                state.range = active.previous;
                updateRange();
            }
        };
        const finishGesture = (event, commitOnly = false) => {
            if (!gesture) return;
            const active = gesture;
            gesture = null;
            active.controller.abort();
            if (!active.moved) {
                if (commitOnly || !event) return;
                const wasPlaying = playback.active;
                previewRevision++;
                stop();
                const time = timeAt(event);
                state.position = time;
                if (time <= (state.range?.[1] ?? state.selected.duration)) {
                    state.range = null;
                    updateRange();
                } else if (time < (renderedWave?.duration || 0)) syncTransport();
                else {
                    state.range = null;
                    state.position = Math.min(time, state.selected.duration);
                    updateRange();
                }
                if (wasPlaying) attempt(playLibrary);
            } else {
                if (event) {
                    const current = timeAt(event, active.duration);
                    state.range = [active.anchor, current]
                        .map(time => Math.max(0, Math.min(state.selected.duration, time)))
                        .sort((a, b) => a - b);
                }
                if (!state.range || state.range[1] - state.range[0] <= 0.001) {
                    state.range = null;
                } else {
                    state.position = state.range[0];
                }
                updateRange();
            }
        };
        waveArea.onpointermove = event => {
            if (gesture || moving) return;
            if (event.target.closest('.range-handle')) return;
            waveArea.style.cursor = edgeIndexAt(event) >= 0 ? 'ew-resize' : 'crosshair';
        };
        waveArea.onpointerdown = event => {
            if (!state.selected?.duration || event.button !== 0 || !event.isPrimary) return;
            if (event.target.closest('.range-handle')) return;
            event.preventDefault();
            canvas.focus({ preventScroll: true });
            if (gesture) finishGesture(null, true);
            const t = timeAt(event);
            const edge = edgeIndexAt(event);
            const controller = new AbortController();
            const pointerId = event.pointerId;
            gesture = {
                pointerId,
                x: event.clientX,
                anchor: edge < 0 ? Math.min(state.selected.duration, t) : state.range[1 - edge],
                previous: state.range ? [...state.range] : null,
                duration: waveDuration(),
                moved: false,
                controller
            };
            try { waveArea.setPointerCapture(pointerId); } catch { /* window listeners track drag */ }
            const opts = { signal: controller.signal };
            window.addEventListener('pointermove', pointer => {
                if (!gesture || pointer.pointerId !== pointerId) return;
                if (!(pointer.buttons & 1)) {
                    finishGesture(pointer, true);
                    return;
                }
                if (!gesture.moved && Math.abs(pointer.clientX - gesture.x) < 2) return;
                if (!gesture.moved) {
                    previewRevision++;
                    stop();
                    gesture.moved = true;
                }
                state.range = [gesture.anchor, timeAt(pointer, gesture.duration)]
                    .map(time => Math.max(0, Math.min(state.selected.duration, time)))
                    .sort((a, b) => a - b);
                updateRange();
            }, opts);
            window.addEventListener('pointerup', pointer => {
                if (!gesture || pointer.pointerId !== pointerId) return;
                finishGesture(pointer, false);
            }, opts);
            window.addEventListener('pointercancel', pointer => {
                if (!gesture || pointer.pointerId !== pointerId) return;
                finishGesture(pointer, true);
            }, opts);
            window.addEventListener('blur', () => finishGesture(null, true), opts);
            window.addEventListener('keydown', key => {
                if (key.key === 'Escape') {
                    key.preventDefault();
                    cancelGesture();
                }
            }, { ...opts, capture: true });
        };
        canvas.onkeydown = event => {
            if (event.key === 'Escape') { state.range = null; updateRange(); }
        };
        $('zoomIn').onclick = () => { state.zoom = Math.min(state.zoom * 1.5, MAX_WAVE_ZOOM); updateZoom(); };
        $('zoomOut').onclick = () => { state.zoom = Math.max(state.zoom / 1.5, 1); updateZoom(); };
        $('zoomReset').onclick = () => { state.zoom = 1; updateZoom(); };
        let wheelFrame = null;
        canvas.closest('.wave-plot').parentElement.addEventListener('wheel', event => {
            const rect = canvas.getBoundingClientRect();
            if (!state.selected?.duration || !rect.width || (!event.deltaY && !event.deltaX)) return;
            event.preventDefault();
            const scale = event.deltaMode === 1 ? 16 : event.deltaMode === 2 ? rect.width : 1;
            if (event.shiftKey || Math.abs(event.deltaX) > Math.abs(event.deltaY)) {
                state.pan += (event.deltaX || event.deltaY) * scale / rect.width;
            } else {
                const pointer = Math.max(0, Math.min(1, (event.clientX - rect.left) / rect.width));
                const anchor = (state.pan + pointer) / state.zoom;
                const delta = Math.max(-320, Math.min(320, event.deltaY * scale));
                state.zoom = Math.max(1, Math.min(MAX_WAVE_ZOOM, state.zoom * Math.exp(-delta * 0.003)));
                state.pan = anchor * state.zoom - pointer;
            }
            state.pan = Math.max(0, Math.min(state.zoom - 1, state.pan));
            if (wheelFrame === null) wheelFrame = requestAnimationFrame(() => {
                wheelFrame = null;
                refreshZoom();
            });
        }, { passive: false });
        function updateZoom() {
            const duration = waveDuration() || 1;
            const center = state.range ? (state.range[0] + state.range[1]) / 2 : state.position;
            state.pan = Math.max(0, Math.min(state.zoom - 1, center / duration * state.zoom - 0.5));
            refreshZoom();
        }
        function refreshZoom() {
            $('zoomLevel').textContent = `${Math.round(state.zoom * 100)}%`;
            positionRangeHandles();
            syncTransport();
            scheduleWaveDetail();
        }
        new ResizeObserver(() => {
            if (isSourceEditing()) {
                drawWave(playback.active ? playback.currentTime() : state.position);
                scheduleWaveDetail();
            }
        }).observe(canvas);
        for (const id of ['fadeIn', 'fadeOut', 'clipGain', 'clipName', 'dawRate', 'dawBits', 'dawChannels']) $(id).oninput = () => {
            updateDragHandle();
            if (['fadeIn', 'fadeOut', 'clipGain'].includes(id)) {
                renderedWave = null;
                refreshAudition();
                syncTransport();
            }
        };
    }

    async function loadLibraries(preferred = state.library?.id, expectedRevision = libraryRevision) {
        const { projects } = await api.get('/api/v1/projects');
        if (expectedRevision !== libraryRevision) return;
        state.libraries = projects;
        const active = projects.find(item => item.id === preferred) || projects[0] || null;
        if (active?.id !== state.library?.id) await switchLibrary(active);
        else {
            state.library = active;
            renderLibraryPicker();
            if (!active) { renderRows(); await renderTree(); }
        }
    }

    function renderLibraryPicker() {
        const picker = $('contextPill');
        picker.replaceChildren(...state.libraries.map(project => {
            const option = el('option', `${libraryName(project)} · ${number(project.file_count)}`);
            option.value = project.id;
            return option;
        }));
        if (state.library) picker.value = state.library.id;
        picker.disabled = !state.libraries.length;
        if (picker.disabled) picker.append(el('option', t('暂无音效库')));
        for (const id of ['btnRenameLib', 'btnRemoveLib', 'btnRebuild', 'btnCreateGroup', 'aiSend']) {
            $(id).disabled = !state.library;
        }
    }

    async function switchLibrary(library) {
        if (timeline()?.hasLibraryClips() && !await timeline().discard()) {
            renderLibraryPicker();
            return;
        }
        const revision = ++libraryRevision;
        assistantRequest?.abort();
        clearTimeout(searchTimer);
        listRequest?.abort();
        previewBatch?.abort();
        artworkBatch?.abort();
        artworkBatch = null;
        await select(null);
        if (!library || !state.library) {
            state.search = '';
            state.view = 'folder';
            if (isLibrary()) $('searchInput').value = '';
            for (const id of ['filterFormat', 'filterChannels', 'filterDuration']) $(id).value = '';
            renderSortControls();
        }
        state.library = library;
        state.aiStage = null;
        clearRowPool();
        clearArtCache();
        peakCache.clear();
        miniPeaks.clear();
        failedPeaks.clear();
        failedArtwork.clear();
        detailsRequest?.controller.abort();
        detailsRequest = null;
        sourceDetails = null;
        renderedWave = null;
        clearWaveDetail();
        waveform.invalidate($('wave'));
        hiddenFolderEntries = library ? loadHiddenFolderEntries(library.id) : [];
        state.filter = {};
        expandedFolders.clear();
        folderNodeByKey.clear();
        treeRequest?.abort();
        treeRequest = null;
        treeView = null;
        renderedTreeView = null;
        renderedTreeLibrary = null;
        clearTimeout(folderSearchTimer);
        folderSearchTimer = null;
        folderSearchRequest?.abort();
        folderSearchRequest = null;
        folderLocateRevision++;
        folderSearchQuery = '';
        tagSearchQuery = '';
        folderMatches = [];
        folderMatchIndex = -1;
        if ($('treeSearch')) $('treeSearch').value = '';
        syncTreeSearchNav();
        state.facets = null;
        facetsLibrary = null;
        renderFilterSummary();
        state.selectedIds.clear();
        state.jobs = [];
        emitWorkspaceChange();
        state.items = [];
        state.displayRows = [];
        listQueryKey = null;
        state.cursor = null;
        state.total = 0;
        invalidateDelivery();
        state.dockEditing = false;
        libraryEditor = null;
        clipSessions.clear();
        syncBottomStage();
        if (library) localStorage.setItem('soundbot-library', library.id);
        else localStorage.removeItem('soundbot-library');
        renderLibraryPicker();
        renderRows();
        await Promise.all([loadItems(true), renderTree(), refreshJobs(revision), timeline()?.loadDock(true)]);
    }

    function renderSortControls() {
        const hasQuery = Boolean(state.search.trim());
        document.querySelectorAll('[data-sort]').forEach(button => {
            button.disabled = hasQuery || state.groupByFolder;
            button.title = hasQuery ? t('搜索结果按相关性排序') : state.groupByFolder ? t('关闭按目录分组后可调整排序') : '';
        });
        $('groupToggle').disabled = hasQuery;
    }

    function catalogFilters() {
        const grouped = state.groupByFolder && !state.search.trim();
        const params = new URLSearchParams({ q: state.search.trim(), sort: grouped ? 'folder' : state.sort, ...state.filter });
        if (state.view === 'fav') params.set('favorite', 'true');
        if ($('filterFormat').value) params.set('format', $('filterFormat').value);
        if ($('filterChannels').value) params.set('channels', $('filterChannels').value);
        const [min, max] = $('filterDuration').value.split(',');
        if (min) params.set('min_duration', min);
        if (max) params.set('max_duration', max);
        return params;
    }

    const catalogKey = () => `${state.library?.id || ''}?${catalogFilters()}`;

    function browseCatalog(limit, cursor, signal, total = false) {
        const params = catalogFilters();
        params.set('limit', limit);
        params.set('include_total', String(total));
        if (cursor) params.set('cursor', typeof cursor === 'string' ? cursor : JSON.stringify(cursor));
        return api.get(route(`/catalog?${params}`), { signal });
    }

    function releasePooledEntry(entry) {
        if (entry?.canvas) {
            waveform.invalidate(entry.canvas);
            entry.canvas.width = 0;
            entry.canvas.height = 0;
        }
        if (entry?.node) {
            for (const img of entry.node.querySelectorAll('img')) {
                img.removeAttribute('src');
                img.remove();
            }
        }
    }

    function clearRowPool() {
        clearTimeout(poolSweepTimer);
        poolSweepTimer = null;
        for (const entry of rowPool.values()) releasePooledEntry(entry);
        rowPool.clear();
        rowWindow = null;
    }

    function schedulePoolSweep() {
        if (poolSweepTimer !== null) return;
        poolSweepTimer = setTimeout(() => {
            poolSweepTimer = null;
            const now = Date.now();
            let hasPending = false;
            for (const [key, entry] of rowPool.entries()) {
                if (!entry.leftAt) continue;
                if (now - entry.leftAt >= ROW_UNLOAD_DELAY_MS) {
                    releasePooledEntry(entry);
                    rowPool.delete(key);
                } else {
                    hasPending = true;
                }
            }
            if (hasPending) schedulePoolSweep();
        }, 1200);
    }

    function maybePrefetchAhead() {
        if (!isLibrary() || state.aiStage || !state.cursor || listRequest) return;
        const box = $('rows');
        if (!box || box.scrollTop <= 0) return;
        const remaining = box.scrollHeight - box.scrollTop - box.clientHeight;
        const threshold = Math.max(ROW * 28, box.clientHeight * 2.0);
        if (remaining < threshold) attempt(() => loadItems(false));
    }

    async function loadItems(reset = false) {
        if (!isLibrary()) {
            if (reset) listQueryKey = null;
            return;
        }
        if (reset && state.aiStage) {
            state.aiStage = null;
            renderFilterSummary();
        }
        if (state.aiStage) return;
        if (!state.library || (!reset && (listRequest || !state.cursor))) return;
        // While a new query is debouncing, the visible cursor still belongs to the previous
        // result set. Paging with it would mix old positions into the new query.
        if (!reset && listQueryKey !== catalogKey()) return;
        if (reset) {
            listRequest?.abort();
            if (listQueryKey !== catalogKey()) {
                previewBatch?.abort();
                artworkBatch?.abort();
                artworkBatch = null;
            }
        }
        const request = listRequest = new AbortController();
        const key = catalogKey();
        renderSortControls();
        const cursor = reset ? null : state.cursor;
        try {
            const result = await browseCatalog(120, cursor, request.signal, reset);
            if (request.signal.aborted || key !== catalogKey()) return;
            listQueryKey = key;
            state.items = reset ? result.files : [...state.items, ...result.files];
            state.displayRows = state.groupByFolder && !state.search.trim() ? state.items.flatMap((item, index) =>
                state.items[index - 1]?.folder_key === item.folder_key ? [item] : [{ folder: item.folder_key }, item]
            ) : state.items;
            state.cursor = result.next_cursor;
            state.total = result.total ?? state.total;
            if (reset && result.total != null && state.library && !state.search.trim()
                && !Object.keys(state.filter).length && state.view !== 'fav'
                && !$('filterFormat').value && !$('filterChannels').value && !$('filterDuration').value
                && state.library.file_count !== result.total) {
                state.library.file_count = result.total;
                renderLibraryPicker();
            }
            if (reset) $('rows').scrollTop = 0;
            renderRows(!reset);
            emitWorkspaceChange();
        } catch (error) {
            if (error.name !== 'AbortError') throw error;
        } finally {
            if (listRequest === request) listRequest = null;
            maybePrefetchAhead();
        }
    }

    function renderBulkActions() {
        const count = state.selectedIds.size;
        $('btnBulk').disabled = !count;
        $('btnBulk').textContent = count ? t('批量操作 ({count})', { count }) : t('批量操作');
    }

    function renderRows(scrolling = false) {
        if (clipDrag) { refreshRowsAfterDrag = true; return; }
        refreshRowsAfterDrag = false;
        $('rowCount').textContent = state.aiStage
            ? t('AI 精选：{count}', { count: state.displayRows.length })
            : t('结果：{count}', { count: state.total });
        if (!scrolling) renderBulkActions();
        const box = $('rows');
        const viewportRows = Math.max(12, Math.ceil((box.clientHeight || 600) / ROW));
        const overscan = Math.min(10, Math.max(4, Math.floor((MAX_VISIBLE_ROWS - viewportRows) / 2)));
        const first = Math.max(0, Math.floor(box.scrollTop / ROW) - overscan);
        const count = Math.min(MAX_VISIBLE_ROWS, viewportRows + overscan * 2);
        const last = Math.min(first + count, state.displayRows.length);
        if (scrolling && rowWindow?.first === first && rowWindow?.last === last) {
            scheduleMiniPeaks();
            return;
        }
        if (!scrolling) clearRowPool();
        rowWindow = { first, last };
        const now = Date.now();
        if (!topSpacer) {
            topSpacer = el('div');
            topSpacer.setAttribute('aria-hidden', 'true');
        }
        if (!bottomSpacer) {
            bottomSpacer = el('div');
            bottomSpacer.setAttribute('aria-hidden', 'true');
        }
        const visibleSet = new Set();
        const parts = [];
        const canvasesToPaint = [];
        if (first > 0) {
            topSpacer.style.height = `${first * ROW}px`;
            parts.push(topSpacer);
        }
        for (let idx = first; idx < last; idx++) {
            const item = state.displayRows[idx];
            visibleSet.add(item);
            const pooled = rowPool.get(item);
            if (pooled) {
                pooled.leftAt = 0;
                rowPool.delete(item);
                rowPool.set(item, pooled);
                if (!item.folder) {
                    pooled.node.classList.toggle('sel', state.selected?.id === item.id);
                    const checkbox = pooled.checkbox;
                    if (checkbox) checkbox.checked = state.selectedIds.has(item.id);
                    if (pooled.canvas) canvasesToPaint.push(pooled.canvas);
                    if (pooled.cover && !item.missing) {
                        const key = previewKey(item);
                        if (artCache.has(key)) showArtwork(pooled.cover, artCache.get(key));
                    }
                }
                parts.push(pooled.node);
                continue;
            }
            if (item.folder) {
                const label = item.folder.split('/').filter(Boolean).at(-1) || item.folder;
                const heading = button(label, () => setFilter({ folder: item.folder }), 'folder-hdr');
                heading.title = item.folder;
                rowPool.set(item, { node: heading, canvas: null, cover: null, checkbox: null, leftAt: 0 });
                parts.push(heading);
                continue;
            }
            const row = el('div', null, `row ${state.selected?.id === item.id ? 'sel' : ''}`);
            row.dataset.fileId = item.id;
            const playable = item.duration > 0 && !item.missing;
            const name = el('div', null, 'name');
            const check = el('input');
            check.type = 'checkbox';
            check.checked = state.selectedIds.has(item.id);
            check.setAttribute('aria-label', t('选择 {name}', { name: item.filename }));
            check.onclick = event => event.stopPropagation();
            check.onchange = () => {
                if (check.checked) state.selectedIds.add(item.id); else state.selectedIds.delete(item.id);
                renderBulkActions();
                emitWorkspaceChange();
            };
            const coverNode = assetCover(item);
            const thumb = miniCanvas(item);
            let waveHandle = thumb;
            if (playable) {
                const handle = waveHandle = el('button', null, 'wave-drag');
                handle.type = 'button';
                handle.append(thumb);
                bindAudioDrag(handle, () => wholeDrag(item));
            }
            name.append(check, coverNode, waveHandle, el('span', item.title || item.filename, 'file-title'));
            row.append(name, el('span', fmt(item.duration), 'meta'),
                el('span', item.sample_rate ? `${item.sample_rate / 1000}k` : '—', 'meta'),
                el('span', item.channels === 1 ? 'M' : item.channels === 2 ? 'ST' : item.channels || '—', 'meta'),
                el('span', [item.ucs, ...item.tags].filter(Boolean).join(' · '), 'tags'),
                el('span', t(item.missing ? '离线' : item.probe_error ? '读取异常' : item.favorite ? '已收藏' : ''), 'state'));
            row.title = item.path;
            row.onclick = () => {
                if (state.selected?.id !== item.id) attempt(() => select(item, true));
                else if (!playback.active) attempt(playLibrary);
            };
            rowPool.set(item, { node: row, canvas: thumb, cover: coverNode, checkbox: check, leftAt: 0 });
            canvasesToPaint.push(thumb);
            parts.push(row);
        }
        // Mark off-screen rows for delayed unloading instead of immediately destroying them.
        let hasOffscreen = false;
        for (const [key, entry] of rowPool.entries()) {
            if (!visibleSet.has(key)) {
                if (!entry.leftAt) entry.leftAt = now;
                hasOffscreen = true;
            }
        }
        if (rowPool.size > ROW_POOL_MAX) {
            for (const [key, entry] of rowPool.entries()) {
                if (rowPool.size <= ROW_POOL_MAX) break;
                if (!visibleSet.has(key)) {
                    releasePooledEntry(entry);
                    rowPool.delete(key);
                }
            }
        }
        if (hasOffscreen) schedulePoolSweep();
        if (state.displayRows.length > last) {
            bottomSpacer.style.height = `${(state.displayRows.length - last) * ROW}px`;
            parts.push(bottomSpacer);
        }
        if (!state.aiStage && state.cursor) {
            parts.push(button(t(listRequest ? '正在加载更多…' : '滚动自动加载更多…'), () => loadItems(false), 'more'));
        }
        if (!parts.length) parts.push(state.library
            ? el('div', state.search ? t('没有匹配的素材') : t('将音频或文件夹拖到这里'), 'empty')
            : button(t('新建音效库…'), createLibrary, 'empty empty-library'));
        const offset = box.scrollTop;
        const keep = new Set(parts);
        for (const child of [...box.children]) if (!keep.has(child)) child.remove();
        let current = box.firstElementChild;
        for (const part of parts) {
            if (part === current) current = current.nextElementSibling;
            else box.insertBefore(part, current);
        }
        if (box.scrollTop !== offset) box.scrollTop = offset;
        paintMiniPreviews(canvasesToPaint);
        scheduleMiniPeaks();
    }

    const previewKey = item => JSON.stringify([state.library?.id, item.id, item.path, item.source_fingerprint, item.missing]);
    const cachedPeaks = item => peakCache.get(previewKey(item));

    const miniFor = item => miniPeaks.get(previewKey(item)) || cachedPeaks(item);

    function paintMiniPreviews(canvases) {
        if (!canvases.length) return;
        const waveColor = color('--tx2');
        for (const node of canvases) {
            const item = previewItems.get(node);
            if (!item || item.missing) continue;
            const peaks = miniFor(item);
            if (peaks) waveform.drawMini(node, { waveformData: peaks, inactiveColor: waveColor });
        }
    }

    function releaseArtworkEntry(cover) {
        if (!cover?.objectUrl) return;
        if (cover.hash && artBlobByHash.has(cover.hash)) {
            const shared = artBlobByHash.get(cover.hash);
            shared.refs--;
            if (shared.refs <= 0) {
                artBlobByHash.delete(cover.hash);
                if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
                    URL.revokeObjectURL(shared.url);
                }
            }
            return;
        }
        if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
            URL.revokeObjectURL(cover.url);
        }
    }

    function clearArtCache() {
        artworkBatch?.abort();
        artworkBatch = null;
        for (const cover of artCache.values()) releaseArtworkEntry(cover);
        artCache.clear();
        for (const shared of artBlobByHash.values()) {
            if (typeof URL !== 'undefined' && typeof URL.revokeObjectURL === 'function') {
                URL.revokeObjectURL(shared.url);
            }
        }
        artBlobByHash.clear();
    }

    function rememberPreview(cache, key, value, limit, onEvict = null) {
        if (cache.has(key)) {
            const previous = cache.get(key);
            cache.delete(key);
            if (onEvict && previous && previous !== value) onEvict(previous);
        } else if (cache.size >= limit) {
            const oldestKey = cache.keys().next().value;
            const oldest = cache.get(oldestKey);
            cache.delete(oldestKey);
            if (onEvict && oldest) onEvict(oldest);
        }
        cache.set(key, value);
    }

    function assetCover(item) {
        const cover = el('span', null, 'asset-cover');
        cover.classList.toggle('pending', !item.missing);
        cover.setAttribute('aria-hidden', 'true');
        cover.innerHTML = '<svg viewBox="0 0 20 20" fill="none" aria-hidden="true"><path d="M3 8v4m3.5-6v8M10 3v14m3.5-11v8M17 8v4" stroke="currentColor" stroke-width="1.5" stroke-linecap="round"/></svg>';
        previewItems.set(cover, item);
        if (!item.missing) {
            const key = previewKey(item);
            if (artCache.has(key)) showArtwork(cover, artCache.get(key));
        }
        return cover;
    }

    function miniCanvas(item) {
        const canvas = el('canvas', null, 'mini-preview');
        canvas.setAttribute('aria-hidden', 'true');
        previewItems.set(canvas, item);
        return canvas;
    }

    let miniFrame;
    let previewBatch;
    const failedPeaks = new Map();
    const failedArtwork = new Map();

    function visiblePreviews() {
        const box = isLibrary() ? $('rows')
            : !state.dockEditing && !$('bottomStage').classList.contains('dock-collapsed') ? $('miniRows') : null;
        if (!box) return [];
        if (isLibrary()) {
            const first = rowWindow?.first ?? 0;
            const last = rowWindow?.last ?? 0;
            const previews = [];
            for (let idx = first; idx < last; idx++) {
                const entry = rowPool.get(state.displayRows[idx]);
                if (!entry) continue;
                if (entry.canvas) previews.push(entry.canvas);
                if (entry.cover) previews.push(entry.cover);
            }
            return previews;
        }
        const bounds = box.getBoundingClientRect();
        if (!bounds.width || !bounds.height) return [];
        const previews = [];
        for (const row of box.children) {
            if (!row.matches('.mini-row')) continue;
            const rect = row.getBoundingClientRect();
            if (rect.bottom > bounds.top && rect.top < bounds.bottom && rect.right > bounds.left && rect.left < bounds.right) {
                previews.push(...row.querySelectorAll('.mini-preview,.asset-cover'));
            }
        }
        return previews;
    }

    async function loadArtwork(item, signal) {
        const response = await api.fetch(fileRoute(item.id, 'artwork'), signal ? { signal } : undefined);
        if (response.status === 204) return null;
        if (!response.ok) throw new Error('封面暂时无法读取');
        const info = JSON.parse(response.headers.get('X-SoundBot-Artwork') || '{}');
        const hash = response.headers.get('X-SoundBot-Artwork-Hash') || null;
        if (hash && artBlobByHash.has(hash)) {
            const shared = artBlobByHash.get(hash);
            shared.refs++;
            // Drain body cleanly to reuse HTTP keep-alive connection.
            await response.arrayBuffer().catch(() => {});
            return { format: 'PNG', ...info, url: shared.url, hash, objectUrl: true };
        }
        const blob = await response.blob();
        const formats = { 'image/png': 'PNG', 'image/jpeg': 'JPEG', 'image/webp': 'WEBP', 'image/gif': 'GIF', 'image/bmp': 'BMP' };
        if (!formats[blob.type] || blob.size > 1024 * 1024) throw new Error('无法显示封面');
        if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
            if (hash && artBlobByHash.has(hash)) {
                const shared = artBlobByHash.get(hash);
                shared.refs++;
                return { format: formats[blob.type], ...info, url: shared.url, hash, objectUrl: true };
            }
            const url = URL.createObjectURL(blob);
            if (hash) artBlobByHash.set(hash, { url, refs: 1 });
            return { format: formats[blob.type], ...info, url, hash, objectUrl: true };
        }
        return new Promise((resolve, reject) => {
            const reader = new FileReader();
            reader.onload = () => resolve({ format: formats[blob.type], ...info, url: reader.result, hash, objectUrl: false });
            reader.onerror = () => reject(reader.error);
            reader.readAsDataURL(blob);
        });
    }

    function requestArtwork(item, signal) {
        const key = previewKey(item);
        if (artCache.has(key)) {
            const hit = artCache.get(key);
            artCache.delete(key);
            artCache.set(key, hit);
            return Promise.resolve(hit);
        }
        if (artworkRequests.has(key)) return artworkRequests.get(key);
        const library = state.library.id;
        const request = loadArtwork(item, signal).then(cover => {
            if (library === state.library?.id) {
                rememberPreview(artCache, key, cover, artCacheLimit, releaseArtworkEntry);
            } else {
                releaseArtworkEntry(cover);
            }
            return cover;
        }).finally(() => artworkRequests.delete(key));
        artworkRequests.set(key, request);
        return request;
    }

    function showArtwork(node, cover) {
        const metadata = node.closest('#assetArtwork') ? $('artworkMetadata') : null;
        if (!cover) {
            node.classList.remove('pending');
            if (metadata) metadata.textContent = t('无内嵌封面');
            return;
        }
        if (node.querySelector('img')) return;
        const img = el('img');
        img.alt = '';
        img.decoding = 'async';
        img.onload = () => {
            node.classList.remove('pending');
            if (metadata && node.isConnected) {
                const dimensions = `${cover.width || img.naturalWidth} × ${cover.height || img.naturalHeight}`;
                const size = formatBytes(cover.size);
                const role = { 3: t('正面封面'), 4: t('背面封面'),
                    8: t('艺术家图片') }[cover.role];
                metadata.textContent = [`${cover.format} · ${dimensions}`,
                    [role, size].filter(Boolean).join(' · '), cover.description
                ].filter(Boolean).join('\n');
            }
        };
        img.onerror = () => {
            img.remove();
            if (metadata && node.isConnected) metadata.textContent = t('无法显示封面');
        };
        img.src = cover.url;
        node.append(img);
    }

    function scheduleMiniPeaks() {
        if (miniFrame != null) return;
        miniFrame = requestAnimationFrame(() => {
            miniFrame = null;
            const library = state.library?.id;
            if (!library) return;
            const now = Date.now();
            const waves = new Map();
            const covers = new Map();
            const waveColor = color('--tx2');

            // Priority 1: Paint/queue currently mounted visible rows immediately (zero layout thrash).
            for (const node of visiblePreviews()) {
                const item = previewItems.get(node);
                if (!item || item.missing) continue;
                const key = previewKey(item);
                if (node.tagName === 'CANVAS') {
                    const peaks = miniPeaks.get(key) || peakCache.get(key);
                    if (peaks) {
                        waveform.drawMini(node, { waveformData: peaks, inactiveColor: waveColor });
                        if (miniPeaks.has(key)) {
                            miniPeaks.delete(key);
                            miniPeaks.set(key, peaks);
                        }
                    } else if (now - (failedPeaks.get(key) || 0) > 20000) {
                        waves.set(key, item);
                    }
                } else if (artCache.has(key)) {
                    showArtwork(node, artCache.get(key));
                } else if (now - (failedArtwork.get(key) || 0) > 20000) {
                    covers.set(key, item);
                }
            }

            // Priority 2: Proactively preload waveforms & cover art for upcoming + nearby rows
            // in the scroll buffer so assets are ready BEFORE scrolling into view.
            if (isLibrary() && state.displayRows.length && rowWindow) {
                const total = state.displayRows.length;
                const aheadEnd = Math.min(total, rowWindow.last + PRELOAD_AHEAD_ROWS);
                const behindStart = Math.max(0, rowWindow.first - PRELOAD_BEHIND_ROWS);
                const queuePreload = item => {
                    if (!item || item.folder || item.missing) return;
                    const key = previewKey(item);
                    if (!miniPeaks.has(key) && !peakCache.has(key) && now - (failedPeaks.get(key) || 0) > 20000) {
                        waves.set(key, item);
                    }
                    if (!artCache.has(key) && !artworkRequests.has(key) && now - (failedArtwork.get(key) || 0) > 20000) {
                        covers.set(key, item);
                    }
                };
                for (let idx = rowWindow.last; idx < aheadEnd; idx++) queuePreload(state.displayRows[idx]);
                for (let idx = rowWindow.first - 1; idx >= behindStart; idx--) queuePreload(state.displayRows[idx]);
            }

            if (!previewBatch && waves.size) {
                const request = previewBatch = new AbortController();
                const cached = [...waves].filter(([, item]) => item.waveform_fingerprint);
                const cachedOnly = cached.length > 0;
                const waveBatch = cachedOnly ? cached.slice(0, 64) : [...waves].slice(0, 8);
                api.post('/api/v1/waveforms/batch', {
                    project_id: library, points: 256, cached_only: cachedOnly,
                    file_ids: waveBatch.map(([, item]) => item.id)
                }, { signal: request.signal }).then(result => {
                    if (request.signal.aborted) return;
                    const byId = new Map(result.items.map(item => [item.file_id, item]));
                    for (const [key, item] of waveBatch) {
                        const entry = byId.get(item.id);
                        if (entry?.ok && (!item.source_fingerprint || entry.source_fingerprint === item.source_fingerprint)) {
                            const peaks = Float32Array.from(entry.peaks);
                            const channelPeaks = Array.isArray(entry.channel_peaks) && entry.channel_peaks.length >= 2
                                ? entry.channel_peaks.map(ch => Float32Array.from(ch)) : null;
                            rememberPreview(miniPeaks, key, { peaks, channelPeaks }, miniLimit);
                            item.waveform_fingerprint = entry.source_fingerprint || item.waveform_fingerprint;
                        } else if (cachedOnly && entry?.error?.code === 'waveform_not_cached') {
                            item.waveform_fingerprint = null;
                        } else rememberPreview(failedPeaks, key, Date.now(), 256);
                    }
                }).catch(() => {
                    if (!request.signal.aborted) waveBatch.forEach(([key]) => rememberPreview(failedPeaks, key, Date.now(), 256));
                }).finally(() => {
                    if (previewBatch === request) previewBatch = null;
                    scheduleMiniPeaks();
                });
            }

            if (activeArtworkLoads < MAX_CONCURRENT_ARTWORK && covers.size) {
                const batch = artworkBatch ||= new AbortController();
                for (const [key, item] of covers) {
                    if (activeArtworkLoads >= MAX_CONCURRENT_ARTWORK) break;
                    if (artworkRequests.has(key)) continue;
                    activeArtworkLoads++;
                    requestArtwork(item, batch.signal).then(cover => {
                        if (batch.signal.aborted) return;
                        const entry = rowPool.get(item);
                        if (entry?.cover) showArtwork(entry.cover, cover);
                    }).catch(error => {
                        if (error?.name !== 'AbortError' && !batch.signal.aborted) {
                            rememberPreview(failedArtwork, key, Date.now(), 256);
                        }
                    }).finally(() => {
                        activeArtworkLoads--;
                        if (!batch.signal.aborted) scheduleMiniPeaks();
                    });
                }
            }
        });
    }

    $('rows').onscroll = () => {
        if (renderFrame !== null) return;
        renderFrame = requestAnimationFrame(() => {
            renderFrame = null;
            renderRows(true);
            maybePrefetchAhead();
        });
    };

    function applyFilter(filter) {
        state.filter = filter;
        $('tree').querySelectorAll('[data-folder]').forEach(row => row.classList.toggle('sel',
            Boolean(filter.folder) && folderKey(row.dataset.folder) === folderKey(filter.folder)));
        $('tree').querySelectorAll('[data-group]').forEach(row => {
            const selected = Boolean(filter.group) && row.dataset.group === filter.group;
            row.classList.toggle('sel', selected);
            row.querySelector('.tree-label')?.setAttribute('aria-pressed', String(selected));
        });
        updateTagSelection();
        renderFilterSummary();
        emitWorkspaceChange();
    }

    async function setFilter(filter) {
        previewBatch?.abort();
        applyFilter(filter);
        if (isLibrary()) return loadItems(true);
        return timeline()?.loadDock();
    }

    const libraryViews = Object.freeze({ folder: '文件夹', tag: '标签', group: '分组', fav: '收藏' });
    const filenameCategories = new Map(Object.entries({
        footsteps: '脚步声', doors: '门和栅栏', ambience: '环境音', weather: '天气',
        water: '水声', vehicles: '车辆', weapons: '武器', impacts: '撞击',
        whooshes: '呼啸音', interface: '界面音效'
    }));
    const filenameCategoryLabel = id => t(filenameCategories.get(id) ?? id);

    function renderFilterSummary() {
        const container = $('queryEcho');
        const chips = [];
        const addChip = (kind, value, remove, title = value) => {
            const chip = el('span', null, 'filter-chip');
            chip.title = title;
            const label = el('span', null, 'filter-chip-label');
            if (kind) label.append(el('span', `${kind}:`, 'filter-chip-kind'));
            label.append(document.createTextNode(value));
            const close = button('×', () => attempt(remove), 'filter-chip-remove');
            close.setAttribute('aria-label', t('移除筛选：{label}', { label: kind ? `${kind} ${value}` : value }));
            close.title = close.getAttribute('aria-label');
            chip.append(label, close);
            chips.push(chip);
        };
        const removeKey = key => {
            const next = { ...state.filter };
            delete next[key];
            return setFilter(next);
        };
        if (state.aiStage) {
            addChip(t('AI 精选'), state.aiStage.note || state.aiStage.clientName || t('精选结果'), () => {
                state.aiStage = null;
                renderFilterSummary();
                return loadItems(true);
            }, state.aiStage.note || t('恢复全部检索视图'));
        }
        for (const [type, value] of Object.entries(state.filter)) {
            if (type === 'folder') {
                const name = String(value).split(/[/\\]/).filter(Boolean).at(-1) || String(value);
                addChip(t('文件夹'), name, () => removeKey('folder'), String(value));
            } else if (type === 'filename_category') {
                addChip(t('分类'), filenameCategoryLabel(value), () => removeKey('filename_category'));
            } else if (type === 'ucs') {
                addChip('UCS', String(value), () => removeKey('ucs'));
            } else if (type === 'tag') {
                addChip(t('标签'), String(value), () => removeKey('tag'));
            } else if (type === 'group') {
                const groupName = state.facets?.groups?.find(group => group.id === value)?.name || String(value);
                addChip(t('分组'), groupName, () => removeKey('group'));
            } else if (type === 'favorite' && value) {
                addChip('', t('收藏'), () => removeKey('favorite'));
            } else if (type === 'format' && !$('filterFormat').value) {
                addChip(t('格式'), String(value).toUpperCase(), () => removeKey('format'));
            } else if (type === 'channels' && !$('filterChannels').value) {
                addChip(t('声道'), String(value) === '1' ? t('单声道') : String(value) === '2' ? t('立体声') : String(value), () => removeKey('channels'));
            } else if (value != null && value !== '') {
                addChip('', String(value), () => removeKey(type));
            }
        }
        if (state.view === 'fav' && !state.filter.favorite) {
            addChip('', t('收藏'), async () => {
                state.view = 'folder';
                await Promise.all([setFilter({ ...state.filter }), renderTree()]);
            });
        }
        for (const [id, kind] of [['filterFormat', '格式'], ['filterChannels', '声道'], ['filterDuration', '时长']]) {
            const select = $(id);
            if (!select.value) continue;
            const label = select.selectedOptions?.[0]?.textContent || select.value;
            addChip(t(kind), label, () => {
                select.value = '';
                renderFilterSummary();
                return loadItems(true);
            });
        }
        if (chips.length > 1) {
            const clearAll = button(t('清除筛选'), async () => {
                const viewChanged = state.view === 'fav';
                if (viewChanged) state.view = 'folder';
                for (const id of ['filterFormat', 'filterChannels', 'filterDuration']) $(id).value = '';
                await Promise.all([setFilter({}), viewChanged && renderTree()]);
            }, 'filter-clear');
            chips.push(clearAll);
        }
        container.replaceChildren(...chips);
    }
    const folderKey = path => {
        const normalized = path.replaceAll('\\', '/').replace(/\/$/, '');
        return desktop.platform === 'win32' ? normalized.toLowerCase() : normalized;
    };

    const hiddenFolderStorageKey = library => `soundbot-hidden-folders-${library}`;
    const folderEntryKey = (path, root) => JSON.stringify([root === null ? null : folderKey(root), folderKey(path)]);

    function loadHiddenFolderEntries(library) {
        try {
            const saved = JSON.parse(localStorage.getItem(hiddenFolderStorageKey(library)));
            return Array.isArray(saved) ? saved.filter(entry => typeof entry?.path === 'string' &&
                (entry.root === null || typeof entry.root === 'string')) : [];
        } catch { return []; }
    }

    function saveHiddenFolderEntries(library, entries) {
        localStorage.setItem(hiddenFolderStorageKey(library), JSON.stringify(entries));
        if (state.library?.id === library) hiddenFolderEntries = entries;
    }

    const tagSectionsKey = 'soundbot-tag-sections';
    const tagSectionNames = new Map([
        ['folders', '标签夹'], ['filename_category', '文件名分类'], ['ucs', 'UCS'], ['tag', '自定义标签']
    ]);

    function loadTagLayout() {
        let saved;
        try { saved = JSON.parse(localStorage.getItem(tagSectionsKey)); } catch { /* Use the default layout. */ }
        const keys = [...tagSectionNames.keys()];
        const known = values => Array.isArray(values) ? values.filter(key => tagSectionNames.has(key)) : [];
        return {
            order: [...new Set([...known(saved?.order), ...keys])],
            closed: new Set(known(saved?.closed)),
            countSort: new Set(known(saved?.countSort ?? ['tag'])),
            expandedFolders: new Set(Array.isArray(saved?.expandedFolders)
                ? saved.expandedFolders.filter(id => typeof id === 'string' && /^[0-9a-f]{32}$/.test(id)) : [])
        };
    }
    const tagLayout = loadTagLayout();

    function saveTagLayout() {
        localStorage.setItem(tagSectionsKey, JSON.stringify({
            order: tagLayout.order, closed: [...tagLayout.closed], countSort: [...tagLayout.countSort],
            expandedFolders: [...tagLayout.expandedFolders]
        }));
    }

    function updateTagSelection() {
        for (const entry of $('tree').querySelectorAll('[data-tag-type]')) {
            const selected = state.filter[entry.dataset.tagType] === entry.dataset.tagName;
            entry.classList.toggle('sel', selected);
            entry.setAttribute('aria-pressed', String(selected));
        }
    }

    function tagBranch(label, count, content, expanded, toggle, onExpand) {
        const switcher = button(null, () => {
            const opening = content.hidden;
            if (opening && onExpand) onExpand();
            content.hidden = !opening;
            switcher.setAttribute('aria-expanded', String(opening));
            toggle(opening);
            saveTagLayout();
        }, 'tag-tree-toggle tree-label');
        const arrow = el('span', null, 'tree-expand');
        arrow.setAttribute('aria-hidden', 'true');
        switcher.title = label;
        switcher.setAttribute('aria-expanded', String(expanded));
        switcher.setAttribute('aria-controls', content.id);
        switcher.append(arrow, el('span', label, 'tree-name'), el('span', number(count), 'tree-count'));
        content.hidden = !expanded;
        return switcher;
    }

    function tagEntry(type, record) {
        const name = type === 'filename_category' ? filenameCategoryLabel(record.name) : record.name;
        const entry = button(null, () => (state.filter[type] === record.name
            ? setFilter({}) : setFilter({ [type]: record.name })), 'tree-row tag-entry');
        entry.title = name;
        entry.dataset.tagType = type;
        entry.dataset.tagName = record.name;
        entry.append(el('span', name, 'tree-name'), el('span', number(record.count), 'tree-count'));
        if (type === 'tag') {
            entry.draggable = true;
            entry.addEventListener('dragstart', event => {
                event.dataTransfer.setData('application/x-soundbot-tag', record.name);
                event.dataTransfer.effectAllowed = 'move';
            });
            entry.setAttribute('aria-haspopup', 'menu');
            entry.setAttribute('aria-expanded', 'false');
            bindTreeMenu(entry, entry, event => {
                const actions = [];
                if (state.facets?.tag_folders?.length) {
                    actions.push([t('移动到标签夹…'), () => moveTag(record)]);
                }
                if (record.folder_id) {
                    actions.push([t('移出标签夹'), () => assignTagToFolder(record.name, null)]);
                }
                actions.push([t('新建标签夹并移入…'), () => createTagFolder(record.name)]);
                openTreeMenu(entry, actions, event, t('标签操作'));
            });
        }
        return entry;
    }

    function appendTagEntriesChunked(container, type, records, offset = 0) {
        const slice = records.slice(offset, offset + TAG_CHUNK_SIZE);
        const fragment = document.createDocumentFragment();
        for (const record of slice) fragment.append(tagEntry(type, record));
        const remaining = records.length - (offset + slice.length);
        if (remaining > 0) {
            const more = button(t('显示其余 {count} 项…', { count: remaining }), () => {
                more.remove();
                appendTagEntriesChunked(container, type, records, offset + slice.length);
                updateTagSelection();
            }, 'tag-show-more');
            fragment.append(more);
        }
        container.append(fragment);
    }

    function bindTagDropZone(target, folderId) {
        target.addEventListener('dragover', event => {
            if (!event.dataTransfer?.types?.includes('application/x-soundbot-tag')) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = 'move';
            target.classList.add('drop-target');
        });
        target.addEventListener('dragleave', event => {
            if (!target.contains(event.relatedTarget)) target.classList.remove('drop-target');
        });
        target.addEventListener('drop', event => {
            target.classList.remove('drop-target');
            const tagName = event.dataTransfer?.getData('application/x-soundbot-tag');
            if (!tagName) return;
            event.preventDefault();
            event.stopPropagation();
            attempt(() => assignTagToFolder(tagName, folderId));
        });
    }

    function renderTagSections(focusSection) {
        const box = $('tagSections');
        if (!box || !state.facets) return;
        const treeBox = $('tree');
        const savedScroll = treeBox ? treeBox.scrollTop : 0;
        const facets = state.facets;
        const filterNeedle = tagSearchQuery.trim().toLowerCase();
        const matchesQuery = (text, alt = '') => !filterNeedle
            || text.toLowerCase().includes(filterNeedle)
            || (alt && alt.toLowerCase().includes(filterNeedle));
        const unfiled = [];
        const folderTags = new Map(facets.tag_folders.map(folder => [folder.id, []]));
        for (const tag of facets.tags) (folderTags.get(tag.folder_id) || unfiled).push(tag);
        const collator = new Intl.Collator(i18n.language, { numeric: true });
        const sorted = (records, key) => {
            const displayName = key === 'filename_category' ? record => filenameCategoryLabel(record.name) : record => record.name;
            return [...records].sort((a, b) => (tagLayout.countSort.has(key) ? b.count - a.count : 0) ||
                collator.compare(displayName(a), displayName(b)));
        };
        const filteredFolders = facets.tag_folders
            .map(folder => {
                const allInFolder = folderTags.get(folder.id) || [];
                const matchedInFolder = filterNeedle
                    ? (matchesQuery(folder.name) ? allInFolder : allInFolder.filter(tag => matchesQuery(tag.name)))
                    : allInFolder;
                return { ...folder, count: matchedInFolder.length, _tags: matchedInFolder, _matched: !filterNeedle || matchesQuery(folder.name) || matchedInFolder.length > 0 };
            })
            .filter(folder => folder._matched);
        const groups = {
            tag: filterNeedle ? unfiled.filter(record => matchesQuery(record.name)) : unfiled,
            ucs: filterNeedle ? facets.ucs.filter(record => matchesQuery(record.name)) : facets.ucs,
            filename_category: filterNeedle
                ? facets.filename_categories.filter(record => matchesQuery(filenameCategoryLabel(record.name), record.name))
                : facets.filename_categories,
            folders: filteredFolders
        };
        const totalFilteredMatches = filterNeedle
            ? groups.tag.length + groups.ucs.length + groups.filename_category.length +
              filteredFolders.reduce((sum, folder) => sum + Math.max(1, folder._tags.length), 0)
            : 0;
        let focus;
        const fragment = document.createDocumentFragment();
        for (let index = 0; index < tagLayout.order.length; index++) {
            const key = tagLayout.order[index];
            const label = key === 'ucs' ? 'UCS' : t(tagSectionNames.get(key));
            const records = sorted(groups[key], key);
            if (filterNeedle && !records.length) continue;
            const section = el('section', null, 'tag-section');
            section.dataset.tagSection = key;
            const header = el('div', null, 'tag-section-head tree-row');
            const content = el('div', null, 'tree-children');
            content.id = `tag-section-content-${key}`;
            let populated = false;
            const populate = () => {
                if (populated) return;
                populated = true;
                if (key === 'folders') {
                    const folderFrag = document.createDocumentFragment();
                    for (const folder of records) {
                        folderFrag.append(tagFolderNode(folder, sorted(folder._tags, 'tag'), Boolean(filterNeedle)));
                    }
                    content.replaceChildren(folderFrag);
                } else {
                    content.replaceChildren();
                    appendTagEntriesChunked(content, key, records, 0);
                }
                updateTagSelection();
            };
            const expanded = filterNeedle ? true : !tagLayout.closed.has(key);
            const open = tagBranch(label, records.length, content, expanded, isOpen => {
                if (filterNeedle) return;
                if (isOpen) tagLayout.closed.delete(key); else tagLayout.closed.add(key);
            }, populate);
            if (expanded) populate();
            const update = change => { change(); saveTagLayout(); renderTagSections(key); };
            const move = by => update(() => {
                const order = tagLayout.order;
                [order[index], order[index + by]] = [order[index + by], order[index]];
            });
            const showMenu = event => {
                const actions = [];
                if (index > 0) actions.push([t('上移分类'), () => move(-1)]);
                if (index + 1 < tagLayout.order.length) actions.push([t('下移分类'), () => move(1)]);
                if (tagLayout.countSort.has(key)) actions.push([t('按名称排序'), () => update(() => tagLayout.countSort.delete(key))]);
                else actions.push([t(key === 'folders' ? '按标签数量排序' : '按素材数量排序'),
                    () => update(() => tagLayout.countSort.add(key))]);
                openTreeMenu(menu, actions, event, t('标签分类排序'));
            };
            const menu = button('↕', () => showMenu(), 'icon-btn tag-tree-action');
            menu.title = t('标签分类排序');
            menu.setAttribute('aria-label', menu.title);
            menu.setAttribute('aria-haspopup', 'menu');
            menu.setAttribute('aria-expanded', 'false');
            bindTreeMenu(header, menu, showMenu);
            if (key === 'tag') bindTagDropZone(header, null);
            header.append(open);
            if (key === 'folders') {
                const add = button('＋', () => createTagFolder(), 'icon-btn tag-tree-action');
                add.title = t('新建标签夹');
                add.setAttribute('aria-label', add.title);
                header.append(add);
            }
            header.append(menu);
            section.append(header, content);
            if (focusSection === key) focus = menu;
            fragment.append(section);
        }
        if (filterNeedle && !fragment.childElementCount) {
            fragment.append(el('div', t('未找到匹配标签'), 'tree-empty'));
        }
        box.replaceChildren(fragment);
        updateTagSelection();
        if (state.view === 'tag') syncTreeSearchNav(totalFilteredMatches);
        if (treeBox) treeBox.scrollTop = savedScroll;
        focus?.focus({ preventScroll: true });
    }

    function tagFolderNode(folder, tags, forceOpen = false) {
        const node = el('div', null, 'tag-folder');
        node.dataset.tagFolder = folder.id;
        const head = el('div', null, 'tree-row');
        const content = el('div', null, 'tree-children');
        content.id = `tag-folder-content-${folder.id}`;
        let populated = false;
        const populate = () => {
            if (populated) return;
            populated = true;
            content.replaceChildren();
            appendTagEntriesChunked(content, 'tag', tags, 0);
            updateTagSelection();
        };
        const expanded = forceOpen || tagLayout.expandedFolders.has(folder.id);
        const open = tagBranch(folder.name, tags.length, content, expanded, isOpen => {
            if (forceOpen) return;
            if (isOpen) tagLayout.expandedFolders.add(folder.id); else tagLayout.expandedFolders.delete(folder.id);
        }, populate);
        if (expanded) populate();
        bindTreeMenu(head, open, event => openTreeMenu(open, [
            [t('重命名标签夹…'), () => renameTagFolder(folder)],
            [t('删除标签夹…'), () => removeTagFolder(folder)]
        ], event, t('标签夹操作')));
        bindTagDropZone(node, folder.id);
        head.append(open);
        node.append(head, content);
        return node;
    }

    async function assignTagToFolder(tagName, folderId) {
        const library = state.library?.id;
        if (!library) return;
        const record = state.facets?.tags?.find(item => item.name === tagName);
        if (record && (record.folder_id || null) === (folderId || null)) return;
        await api.put(route('/catalog/tag-folder-assignment', library), { tag: tagName, folder_id: folderId || null });
        if (state.library?.id !== library) return;
        if (record) record.folder_id = folderId || null;
        if (folderId) {
            tagLayout.closed.delete('folders');
            tagLayout.expandedFolders.add(folderId);
            saveTagLayout();
        }
        if (state.view === 'tag' && $('tagSections')) renderTagSections();
        else state.facets = null;
    }

    async function createTagFolder(initialTag = null) {
        const library = state.library?.id;
        if (!library) return;
        const name = await promptText(t('标签夹名称'));
        if (!name) return;
        if ([...name].length > 100) throw new Error(t('请输入 1 至 100 个字符的标签夹名称'));
        const folder = await api.post(route('/catalog/tag-folders', library), { name });
        tagLayout.closed.delete('folders');
        tagLayout.expandedFolders.add(folder.id);
        saveTagLayout();
        if (state.library?.id !== library) return;
        if (state.facets?.tag_folders) {
            state.facets.tag_folders = [...state.facets.tag_folders, folder];
        }
        if (initialTag) {
            await assignTagToFolder(initialTag, folder.id);
        } else if (state.view === 'tag' && $('tagSections')) {
            renderTagSections();
        } else {
            await renderTree();
        }
    }

    async function renameTagFolder(folder) {
        const library = state.library?.id;
        if (!library) return;
        const name = await promptText(t('重命名标签夹'), folder.name);
        if (!name || name === folder.name) return;
        if ([...name].length > 100) throw new Error(t('请输入 1 至 100 个字符的标签夹名称'));
        const updated = await api.patch(route(`/catalog/tag-folders/${encodeURIComponent(folder.id)}`, library), { name });
        if (state.library?.id !== library) return;
        const target = state.facets?.tag_folders?.find(item => item.id === folder.id);
        if (target) target.name = updated.name;
        if (state.view === 'tag' && $('tagSections')) renderTagSections();
        else state.facets = null;
    }

    async function removeTagFolder(folder) {
        const library = state.library?.id;
        if (!library) return;
        if (!await actionDialog({
            message: t('删除标签夹「{name}」？', { name: folder.name }),
            detail: t('夹内标签会回到自定义标签，素材和原有标签会保留。'),
            confirm: t('删除')
        })) return;
        await api.delete(route(`/catalog/tag-folders/${encodeURIComponent(folder.id)}`, library));
        tagLayout.expandedFolders.delete(folder.id);
        saveTagLayout();
        if (state.library?.id !== library) return;
        if (state.facets) {
            state.facets.tag_folders = state.facets.tag_folders.filter(item => item.id !== folder.id);
            for (const tag of state.facets.tags) {
                if (tag.folder_id === folder.id) tag.folder_id = null;
            }
        }
        if (state.view === 'tag' && $('tagSections')) renderTagSections();
        else await renderTree();
    }

    async function moveTag(record) {
        const library = state.library?.id;
        if (!library || !state.facets) return;
        const dialog = $('tagFolderDialog');
        const select = $('tagFolderDestination');
        $('tagFolderPrompt').textContent = t('为「{name}」选择标签夹', { name: record.name });
        const choices = [{ id: '', name: t('未归入标签夹') }, ...state.facets.tag_folders];
        select.replaceChildren(...choices.map(folder => {
            const option = el('option', folder.name);
            option.value = folder.id;
            return option;
        }));
        select.value = record.folder_id || '';
        dialog.returnValue = 'cancel';
        if (dialog.open) dialog.close();
        dialog.showModal();
        await new Promise(resolve => dialog.addEventListener('close', resolve, { once: true }));
        const folderId = select.value || null;
        if (dialog.returnValue !== 'ok' || folderId === (record.folder_id || null)) return;
        await assignTagToFolder(record.name, folderId);
    }

    function renderViewTabs() {
        const caption = $('activeViewLabel');
        const label = t(libraryViews[state.view]);
        caption.textContent = label;
        caption.title = label;
        for (const button of $('viewTabs').querySelectorAll('button')) {
            const selected = button.dataset.view === state.view;
            button.classList.toggle('on', selected);
            button.setAttribute('aria-pressed', String(selected));
        }
    }

    function toggleFolderFilter(path) {
        const current = state.filter.folder ? folderKey(state.filter.folder) : null;
        return current === folderKey(path) ? setFilter({}) : setFilter({ folder: path });
    }

    function syncTreeSearchNav(tagCount = 0) {
        const nav = $('treeSearchNav');
        const countEl = $('treeSearchCount');
        const prevBtn = $('treeSearchPrev');
        const nextBtn = $('treeSearchNext');
        if (!nav || !countEl) return;
        if (state.view === 'folder') {
            const hasQuery = Boolean(folderSearchQuery.trim());
            nav.classList.toggle('hidden', !hasQuery);
            if (!hasQuery) return;
            const total = folderMatches.length;
            countEl.textContent = total ? `${folderMatchIndex + 1}/${total}` : '0/0';
            countEl.classList.toggle('empty', total === 0);
            if (prevBtn) { prevBtn.hidden = false; prevBtn.disabled = total <= 1; }
            if (nextBtn) { nextBtn.hidden = false; nextBtn.disabled = total <= 1; }
        } else if (state.view === 'tag') {
            const hasQuery = Boolean(tagSearchQuery.trim());
            nav.classList.toggle('hidden', !hasQuery);
            if (!hasQuery) return;
            countEl.textContent = String(tagCount);
            countEl.classList.toggle('empty', tagCount === 0);
            if (prevBtn) prevBtn.hidden = true;
            if (nextBtn) nextBtn.hidden = true;
        } else {
            nav.classList.add('hidden');
        }
    }

    function refreshFolderMatchHighlights(pulse = false) {
        const matchKeys = new Set(folderMatches.map(item => folderKey(item.path)));
        const activeKey = folderMatchIndex >= 0 && folderMatches[folderMatchIndex]
            ? folderKey(folderMatches[folderMatchIndex].path) : null;
        for (const [key, entry] of folderNodeByKey) {
            if (!entry.line.isConnected) continue;
            entry.line.classList.toggle('tree-match', matchKeys.has(key));
            const isLocated = key === activeKey;
            if (isLocated && pulse) {
                entry.line.classList.remove('tree-located');
                void entry.line.offsetWidth;
            }
            entry.line.classList.toggle('tree-located', isLocated);
        }
    }

    async function locateFolderMatch(index, selectMatch = false) {
        if (!folderMatches.length || state.view !== 'folder') {
            folderMatchIndex = -1;
            refreshFolderMatchHighlights(false);
            syncTreeSearchNav();
            return;
        }
        const total = folderMatches.length;
        const nextIndex = ((index % total) + total) % total;
        folderMatchIndex = nextIndex;
        syncTreeSearchNav();
        const rev = ++folderLocateRevision;
        const match = folderMatches[nextIndex];
        const ancestors = Array.isArray(match.ancestors) && match.ancestors.length ? match.ancestors : [match.path];
        for (let i = 0; i < ancestors.length - 1; i++) {
            const entry = folderNodeByKey.get(folderKey(ancestors[i]));
            if (!entry || !entry.wrapper.isConnected) break;
            await entry.ensureExpanded();
            if (rev !== folderLocateRevision || state.view !== 'folder') return;
        }
        refreshFolderMatchHighlights(true);
        const located = folderNodeByKey.get(folderKey(match.path));
        if (located?.line?.isConnected) {
            located.line.scrollIntoView({ block: 'center', behavior: 'smooth' });
        }
        if (selectMatch) {
            await setFilter({ folder: match.path });
        }
    }

    async function runFolderSearch(selectOnLocate = false) {
        folderSearchRequest?.abort();
        folderSearchRequest = null;
        const query = folderSearchQuery.trim();
        const library = state.library?.id;
        if (!library || state.view !== 'folder' || !query) {
            folderLocateRevision++;
            folderMatches = [];
            folderMatchIndex = -1;
            refreshFolderMatchHighlights(false);
            syncTreeSearchNav();
            return;
        }
        const controller = folderSearchRequest = new AbortController();
        try {
            const folders = await api.get(
                route(`/catalog/folders?${new URLSearchParams({ q: query })}`, library),
                { signal: controller.signal }
            );
            if (controller.signal.aborted || state.library?.id !== library || state.view !== 'folder') return;
            folderMatches = folders.filter(entry => !isHiddenFolder(entry.path, null));
            folderMatchIndex = folderMatches.length ? 0 : -1;
            syncTreeSearchNav();
            if (folderMatches.length) {
                await locateFolderMatch(0, selectOnLocate);
            } else {
                refreshFolderMatchHighlights(false);
            }
        } catch (error) {
            if (error?.name !== 'AbortError') throw error;
        } finally {
            if (folderSearchRequest === controller) folderSearchRequest = null;
        }
    }

    function normalizeFacets(facets) {
        return {
            tags: Array.isArray(facets?.tags) ? facets.tags : [],
            groups: Array.isArray(facets?.groups) ? facets.groups : [],
            tag_folders: Array.isArray(facets?.tag_folders) ? facets.tag_folders : [],
            ucs: Array.isArray(facets?.ucs) ? facets.ucs : [],
            filename_categories: Array.isArray(facets?.filename_categories) ? facets.filename_categories : []
        };
    }

    function renderGroupTree(box, facets, scrollTop = 0) {
        const fragment = document.createDocumentFragment();
        fragment.append(button(t('新建分组…'), createGroup, 'view-item tree-command'));
        const groups = Array.isArray(facets?.groups) ? facets.groups : [];
        for (const group of groups) {
            const row = el('div', null, 'tree-row group-row');
            row.dataset.group = group.id;
            const selected = state.filter.group === group.id;
            row.classList.toggle('sel', selected);
            const label = button(null, () => (state.filter.group === group.id
                ? setFilter({}) : setFilter({ group: group.id })), 'tree-label');
            label.append(el('span', group.name, 'tree-name'));
            label.title = group.name;
            label.setAttribute('aria-pressed', String(selected));
            label.setAttribute('aria-haspopup', 'menu');
            label.setAttribute('aria-expanded', 'false');
            bindTreeMenu(row, label, event => openTreeMenu(label, [
                [t('重命名分组…'), () => renameGroup(group)],
                [t('删除分组…'), () => removeGroup(group)]
            ], event, t('分组操作')));
            const del = button('×', () => removeGroup(group), 'tree-nav-btn group-delete-btn');
            del.title = t('删除分组');
            del.setAttribute('aria-label', t('删除分组：{name}', { name: group.name }));
            row.append(label, del);
            fragment.append(row);
        }
        if (!groups.length) {
            fragment.append(el('div', t('还没有分组'), 'tree-empty'));
        }
        box.replaceChildren(fragment);
        box.scrollTop = scrollTop;
    }

    async function renderTree() {
        const view = state.view;
        const library = state.library?.id || null;
        renderViewTabs();
        closeFolderMenu();
        treeRequest?.abort();
        treeRequest = null;
        const generation = ++directoryRevision;
        const box = $('tree');
        const viewChanged = renderedTreeView !== view || renderedTreeLibrary !== library;
        const savedScroll = (!viewChanged && box) ? box.scrollTop : 0;
        const searchWrap = $('treeSearchWrap');
        const searchInput = $('treeSearch');
        if (view !== 'folder') {
            clearTimeout(folderSearchTimer);
            folderSearchTimer = null;
            folderSearchRequest?.abort();
            folderSearchRequest = null;
            folderLocateRevision++;
        }
        if (!library) {
            $('treeLabel').hidden = true;
            if (searchWrap) searchWrap.hidden = true;
            folderNodeByKey.clear();
            box.replaceChildren();
            treeView = renderedTreeView = view;
            renderedTreeLibrary = null;
            return;
        }
        const section = $('treeLabel');
        const label = { folder: '来源目录' }[view];
        section.hidden = !label;
        section.textContent = label ? t(label) : '';
        const showSearch = view === 'folder' || view === 'tag';
        if (searchWrap) searchWrap.hidden = !showSearch;
        if (searchInput && showSearch) {
            const nextPlaceholder = view === 'folder' ? t('定位文件夹…') : t('筛选标签、UCS…');
            searchInput.placeholder = nextPlaceholder;
            searchInput.setAttribute('aria-label', nextPlaceholder);
            const expectedVal = view === 'folder' ? folderSearchQuery : tagSearchQuery;
            if (searchInput.value !== expectedVal) searchInput.value = expectedVal;
        }
        syncTreeSearchNav();

        const isCurrent = controller => !controller.signal.aborted
            && generation === directoryRevision
            && state.library?.id === library
            && state.view === view;

        const renderFacetsView = (facets, scrollTop) => {
            if (view === 'tag') {
                const tagSections = el('div', null, 'tag-sections');
                tagSections.id = 'tagSections';
                box.replaceChildren(tagSections);
                renderTagSections();
                box.scrollTop = scrollTop;
            } else {
                renderGroupTree(box, facets, scrollTop);
            }
            treeView = renderedTreeView = view;
            renderedTreeLibrary = library;
        };

        if (view === 'fav') {
            folderNodeByKey.clear();
            box.replaceChildren();
            box.scrollTop = 0;
            treeView = renderedTreeView = 'fav';
            renderedTreeLibrary = library;
            return;
        }

        let showedCachedFacets = false;
        if (viewChanged) {
            folderNodeByKey.clear();
            box.scrollTop = 0;
            if ((view === 'tag' || view === 'group') && state.facets && facetsLibrary === library) {
                renderFacetsView(state.facets, 0);
                showedCachedFacets = true;
            } else {
                treeView = renderedTreeView = null;
                renderedTreeLibrary = null;
                box.replaceChildren(el('div', t('正在加载…'), 'tree-empty'));
            }
        } else if (view !== 'folder') {
            folderNodeByKey.clear();
        }

        const controller = treeRequest = new AbortController();
        try {
            if (view === 'folder') {
                const folders = await api.get(route('/catalog/folders', library), { signal: controller.signal });
                if (!isCurrent(controller)) return;
                folderNodeByKey.clear();
                const visible = (Array.isArray(folders) ? folders : []).filter(entry => !isHiddenFolder(entry.path, null));
                const fragment = document.createDocumentFragment();
                for (const entry of visible) fragment.append(folderNode(entry));
                box.replaceChildren(fragment);
                box.scrollTop = savedScroll;
                treeView = renderedTreeView = 'folder';
                renderedTreeLibrary = library;
                if (folderSearchQuery.trim()) {
                    void attempt(() => runFolderSearch(false));
                }
            } else {
                const facets = normalizeFacets(await api.get(route('/catalog/facets', library), { signal: controller.signal }));
                if (!isCurrent(controller)) return;
                state.facets = facets;
                facetsLibrary = library;
                renderFilterSummary();
                const targetScroll = showedCachedFacets ? box.scrollTop : savedScroll;
                renderFacetsView(facets, targetScroll);
            }
        } catch (error) {
            if (error?.name === 'AbortError' || controller.signal.aborted) return;
            if (generation === directoryRevision && state.library?.id === library && state.view === view && !showedCachedFacets && viewChanged) {
                const retry = el('div', null, 'tree-empty');
                retry.append(el('div', t('加载失败')), button(t('重试'), renderTree, 'ghost-btn tree-retry-btn'));
                box.replaceChildren(retry);
            }
            throw error;
        } finally {
            if (treeRequest === controller) treeRequest = null;
        }
    }

    function isHiddenFolder(path, root) {
        const key = folderEntryKey(path, root);
        return hiddenFolderEntries.some(entry => folderEntryKey(entry.path, entry.root) === key);
    }

    function folderNode(item, root = null) {
        const pathKey = folderKey(item.path);
        const library = state.library.id;
        const wrapper = el('div');
        const line = el('div', null, 'tree-row');
        line.dataset.folder = item.path;
        const selected = state.filter.folder ? folderKey(state.filter.folder) : null;
        line.classList.toggle('sel', selected === pathKey);
        const children = el('div', null, 'tree-children');
        children.hidden = true;
        let loaded = false;
        let loadingPromise = null;
        const showChildren = async (open, focusLeaf = false) => {
            if (state.view !== 'folder' || state.library?.id !== library || !wrapper.isConnected) return;
            if (!loaded) {
                if (loadingPromise) {
                    await loadingPromise;
                } else {
                    expand.disabled = true;
                    loadingPromise = (async () => {
                        try {
                            const rows = await api.get(route(`/catalog/folders?${new URLSearchParams({ folder: item.path })}`, library));
                            if (state.view !== 'folder' || state.library?.id !== library || !wrapper.isConnected) return;
                            const origin = root ?? item.path;
                            const visible = rows.filter(row => !isHiddenFolder(row.path, origin));
                            const fragment = document.createDocumentFragment();
                            for (const row of visible) fragment.append(folderNode(row, origin));
                            children.append(fragment);
                            loaded = true;
                            if (!visible.length) {
                                expand.classList.add('leaf');
                                if (focusLeaf) title.focus({ preventScroll: true });
                            }
                        } finally {
                            expand.disabled = false;
                            loadingPromise = null;
                        }
                    })();
                    await loadingPromise;
                }
                if (!loaded || expand.classList.contains('leaf') || state.view !== 'folder' || !wrapper.isConnected) return;
            }
            children.hidden = !open;
            if (open) expandedFolders.add(pathKey); else expandedFolders.delete(pathKey);
            expand.setAttribute('aria-expanded', String(open));
            expand.setAttribute('aria-label', open ? t('折叠目录') : t('展开目录'));
            if (open && folderMatches.length) refreshFolderMatchHighlights(false);
        };
        const expand = button('', () => showChildren(children.hidden, true), 'tree-expand');
        expand.setAttribute('aria-expanded', 'false');
        expand.setAttribute('aria-label', t('展开目录'));
        const name = item.path.split(/[/\\]/).filter(Boolean).at(-1) || item.path;
        const title = button(null, () => toggleFolderFilter(item.path), 'tree-label');
        title.append(el('span', name, 'tree-name'), el('span', item.count == null ? '' : number(item.count), 'tree-count'));
        title.title = item.path;
        title.setAttribute('aria-haspopup', 'menu');
        title.setAttribute('aria-expanded', 'false');
        bindTreeMenu(line, title, event => openFolderMenu(item, root, title, event));
        line.append(expand, title);
        wrapper.append(line, children);
        const nodeHandle = { wrapper, line, ensureExpanded: () => showChildren(true, false) };
        folderNodeByKey.set(pathKey, nodeHandle);
        if (item.canonical_path) folderNodeByKey.set(folderKey(item.canonical_path), nodeHandle);
        if (expandedFolders.has(pathKey) || selected?.startsWith(`${pathKey}/`)) {
            queueMicrotask(() => {
                if (wrapper.isConnected && state.view === 'folder' && state.library?.id === library) {
                    attempt(() => showChildren(true));
                }
            });
        }
        return wrapper;
    }

    let folderMenu;
    function openFolderMenu(item, root, anchor, event) {
        const library = state.library.id;
        const actions = [[t('移除文件夹…'), () => dismissFolder(item, root, library)],
            [t('在文件管理器中显示'), () => desktop.revealFile(item.path)]];
        openTreeMenu(anchor, actions, event, t('文件夹操作'));
    }

    function bindTreeMenu(node, anchor, show) {
        node.oncontextmenu = event => {
            event.preventDefault();
            show(event);
        };
        anchor.onkeydown = event => {
            if (event.key !== 'ContextMenu' && !(event.shiftKey && event.key === 'F10')) return;
            event.preventDefault();
            show();
        };
    }

    function openTreeMenu(anchor, actions, event, label) {
        closeFolderMenu();
        const menu = $('folderMenu');
        const controller = new AbortController();
        folderMenu = { anchor, controller };
        if (anchor.getAttribute('aria-haspopup') === 'menu') anchor.setAttribute('aria-expanded', 'true');
        menu.setAttribute('aria-label', label);
        const options = actions.map(([label, action]) => {
            const option = button(label, () => {
                closeFolderMenu(true);
                return action();
            }, 'folder-menu-item');
            option.setAttribute('role', 'menuitem');
            option.tabIndex = -1;
            return option;
        });
        menu.replaceChildren(...options);
        menu.hidden = false;
        const box = anchor.getBoundingClientRect();
        menu.style.left = `${Math.max(8, Math.min(event?.clientX ?? box.left, innerWidth - menu.offsetWidth - 8))}px`;
        menu.style.top = `${Math.max(8, Math.min(event?.clientY ?? box.bottom, innerHeight - menu.offsetHeight - 8))}px`;
        options[0].focus({ preventScroll: true });
        menu.onfocusout = focus => { if (!menu.contains(focus.relatedTarget)) closeFolderMenu(); };
        menu.onkeydown = key => {
            const index = options.indexOf(document.activeElement);
            if (key.key === 'Escape' || key.key === 'Tab') {
                if (key.key === 'Escape') key.preventDefault();
                key.stopPropagation();
                closeFolderMenu(true);
                return;
            }
            const next = { ArrowDown: (index + 1) % options.length,
                ArrowUp: (index + options.length - 1) % options.length, Home: 0, End: options.length - 1 }[key.key];
            if (next == null) return;
            key.preventDefault();
            options[next].focus({ preventScroll: true });
        };
        const listener = { signal: controller.signal, capture: true };
        document.addEventListener('pointerdown', pointer => {
            if (!menu.contains(pointer.target)) closeFolderMenu();
        }, listener);
        document.addEventListener('scroll', () => closeFolderMenu(), listener);
        window.addEventListener('resize', () => closeFolderMenu(), listener);
        window.addEventListener('blur', () => closeFolderMenu(), listener);
    }

    function closeFolderMenu(restoreFocus = false) {
        if (!folderMenu) return;
        const { anchor, controller } = folderMenu;
        folderMenu = null;
        controller.abort();
        const menu = $('folderMenu');
        menu.onkeydown = menu.onfocusout = null;
        menu.hidden = true;
        if (anchor.getAttribute('aria-haspopup') === 'menu') anchor.setAttribute('aria-expanded', 'false');
        if (restoreFocus) anchor.focus({ preventScroll: true });
    }

    let jobsTimer;
    let jobRequest = 0;
    let lastImportRefresh = 0;
    let catalogOperation = null;

    async function withCatalogProgress(library, message, operation) {
        if (state.library?.id !== library) return;
        if (catalogOperation) { say(t('请等待当前音效库操作完成。')); return; }
        catalogOperation = { library, message };
        renderJobTray();
        try {
            return await operation();
        } finally {
            catalogOperation = null;
            renderJobTray();
            attempt(refreshJobs);
        }
    }
    const showJobs = () => $('ovJobs').classList.contains('show');

    function scheduleJobPoll() {
        clearTimeout(jobsTimer);
        if (!activeJobs.length && !showJobs()) return;
        jobsTimer = setTimeout(() => attempt(refreshJobs), 1600);
    }

    async function refreshJobs(revision = libraryRevision, submitted = false) {
        clearTimeout(jobsTimer);
        const request = ++jobRequest;
        const library = state.library?.id;
        if (catalogOperation && !showJobs()) return;
        try {
            const [running, history] = await Promise.all([
                api.get('/api/v1/jobs/active'),
                library && showJobs() ? api.get(route('/jobs', library)) : null
            ]);
            if (request !== jobRequest || revision !== libraryRevision) return;
            const currentImports = running.filter(job => job.kind === 'catalog_import' && job.project_id === library);
            const earlierImports = activeJobs.filter(job => job.kind === 'catalog_import' && job.project_id === library);
            const finished = submitted || earlierImports.some(job => !currentImports.some(item => item.id === job.id));
            const now = performance.now();
            const progressing = now - lastImportRefresh > 3000 && currentImports.some(job =>
                job.imported > (earlierImports.find(previous => previous.id === job.id)?.imported || 0));
            activeJobs = running;
            if (history) state.jobs = history;
            renderJobTray();
            if (showJobs()) renderJobs();
            if (!catalogOperation && library && (finished || progressing)) {
                lastImportRefresh = now;
                if ($('rows').scrollTop < ROW && !listRequest || !isLibrary()) await loadItems(true);
                if (finished && revision === libraryRevision) {
                    await Promise.all([renderTree(), loadLibraries(library, revision), timeline()?.loadDock(true)]);
                } else if (!isLibrary()) {
                    await timeline()?.refreshDockResults();
                }
            }
        } catch (error) {
            if (request === jobRequest && revision === libraryRevision && !catalogOperation) throw error;
        } finally {
            if (request === jobRequest) scheduleJobPoll();
        }
    }

    function renderJobTray() {
        $('jobTray').hidden = !catalogOperation && !activeJobs.length;
        const settingsStatus = $('libraryOperationStatus');
        settingsStatus.hidden = !catalogOperation || catalogOperation.library !== state.library?.id;
        const progress = $('jobProgress');
        if (catalogOperation) {
            $('jobName').textContent = catalogOperation.message;
            $('jobCount').textContent = catalogOperation.total
                ? `${number(catalogOperation.processed)} / ${number(catalogOperation.total)}` : t('处理中');
            settingsStatus.textContent = `${catalogOperation.message} ${$('jobCount').textContent}`;
            if (catalogOperation.total) {
                progress.max = catalogOperation.total;
                progress.value = catalogOperation.processed;
            } else progress.removeAttribute('value');
            return;
        }
        if (!activeJobs.length) return;
        const job = activeJobs.find(item => item.state === 'running') || activeJobs[0];
        const label = jobLabel(job.kind);
        $('jobName').textContent = `${label} · ${job.library_name}${activeJobs.length > 1 ? ` (+${number(activeJobs.length - 1)})` : ''}`;
        const expected = job.kind?.startsWith('automation_') ? job.total : job.expected;
        if (expected > 0) {
            progress.max = expected;
            progress.value = Math.min(job.processed, expected);
        } else progress.removeAttribute('value');
        $('jobCount').textContent = expected > 0
            ? job.kind?.startsWith('automation_')
                ? number(Math.min(1, job.processed / expected), { style: 'percent', maximumFractionDigits: 0 })
                : `${number(Math.min(job.processed, expected))} / ${number(expected)}`
            : job.processed ? number(job.processed) : t(job.state === 'pending' ? '排队中' : '处理中');
    }

    const jobLabel = kind => t({ keyword_rebuild: '关键词索引', metadata_refresh: '刷新素材元数据',
        automation_preview: '自动化试听', automation_render: '自动化渲染', automation_export: '自动化导出' }[kind] || '导入');

    function renderJobs() {
        const status = { pending: '排队中', running: '处理中', completed: '已完成', cancelled: '已暂停', failed: '已中断' };
        const rows = [...activeJobs.filter(job => job.project_id !== state.library?.id), ...state.jobs].map(job => {
            const node = el('div', null, 'jobs-item');
            const title = jobLabel(job.kind);
            const statusLabel = job.state === 'cancelled' && job.kind?.startsWith('automation_') ? '请求已取消' : status[job.state];
            node.append(el('div', `${title} · ${t(job.stage === 'partial' ? '已完成，有失败项' : statusLabel || '处理中，尚无状态')}${job.library_name ? ` · ${job.library_name}` : ''}`));
            if (job.discovered != null) node.append(el('div',
                t('已发现 {discovered} · 入库 {imported} · 未变更 {unchanged} · 失败 {failed}', { discovered: job.discovered, imported: job.imported, unchanged: job.unchanged, failed: job.failures })));
            if (job.error_message) {
                const reason = el('p', describeError(job.error_message));
                reason.title = job.error_message;
                node.append(reason);
            }
            if (job.failed_items?.length) {
                const details = el('details');
                details.append(el('summary', t('失败详情')), ...job.failed_items.map(item => {
                    const failure = el('div', `${item.path} · ${describeError(item.message)}`);
                    failure.title = item.message;
                    return failure;
                }));
                node.append(details);
            }
            if ((job.kind === 'catalog_import' || job.kind?.startsWith('automation_')) && ['pending', 'running'].includes(job.state)) {
                node.append(button(t(job.kind === 'catalog_import' ? '暂停' : '取消'), async () => { await api.delete(`/api/v1/jobs/${job.id}`); await refreshJobs(); }));
            }
            if (job.kind === 'catalog_import' && ['cancelled', 'failed'].includes(job.state)) {
                node.append(button(t('继续'), async () => { await api.post(`/api/v1/jobs/${job.id}/resume`, {}); await refreshJobs(libraryRevision, true); }));
            }
            if (job.kind === 'catalog_import' && job.state === 'completed' && job.failed_items?.length) {
                node.append(button(t('重试失败项'), async () => { await api.post(`/api/v1/jobs/${job.id}/retry`, {}); await refreshJobs(libraryRevision, true); }));
            }
            if (job.kind === 'automation_render' && job.state === 'completed') {
                node.append(button(t('查看'), async () => {
                    const result = await api.post(`/api/v1/automation/admin/jobs/${job.id}/presentation`, {});
                    const item = await api.get(`/api/v1/automation/admin/presentations/${result.presentation_id}`);
                    modal('ovJobs', false);
                    await showAutomationPresentation(item);
                }));
            }
            return node;
        });
        $('jobsList').replaceChildren(...(rows.length ? rows : [el('p', t('当前音效库暂无任务'))]));
    }

    let creatingLibrary;
    async function createLibrary() {
        if (creatingLibrary) return creatingLibrary;
        creatingLibrary = (async () => {
            const name = await promptText(t('音效库名称'));
            if (!name) return;
            const data = await api.post('/api/v1/projects', { name });
            await loadLibraries(data.project_id);
            return data.project_id;
        })();
        try { return await creatingLibrary; }
        finally { creatingLibrary = null; }
    }

    async function addFiles(files, libraryId = state.library?.id) {
        if (!files.length) return;
        libraryId ||= await createLibrary();
        if (!libraryId) return;
        const directories = files.filter(item => item.isDirectory);
        for (const dir of directories) await api.post(route('/imports', libraryId), { folder_path: dir.path });
        const paths = files.filter(item => !item.isDirectory).map(item => item.path);
        for (let i = 0; i < paths.length; i += 1000) {
            const result = await api.post(route('/imports', libraryId), { file_paths: paths.slice(i, i+1000) });
            if (result.rejected?.length) say(t('跳过 {count} 个不支持的文件', { count: result.rejected.length }));
        }
        await refreshJobs(libraryRevision, true);
    }

    async function importFiles(folder) {
        const libraryId = state.library?.id;
        const picker = folder ? desktop.fileImport.selectFolder : desktop.fileImport.selectAudioFiles;
        const result = await picker({});
        if (result.canceled) return;
        if (!result.success) throw new Error(result.error || '无法打开文件选择器');
        return addFiles(folder ? [{ path: result.folder, isDirectory: true }] : result.files, libraryId);
    }

    async function dismissFolder(item, root, library) {
        const name = item.path.split(/[/\\]/).filter(Boolean).at(-1) || item.path;
        async function hide() {
            const entries = loadHiddenFolderEntries(library);
            const key = folderEntryKey(item.path, root);
            if (!entries.some(entry => folderEntryKey(entry.path, entry.root) === key)) {
                saveHiddenFolderEntries(library, [...entries, { path: item.path, root }]);
            }
            if (state.library?.id === library) await renderTree();
            say(t('已隐藏目录条目，素材仍可搜索和试听。'));
        }
        const endpoint = route('/catalog/dismiss-folder', library);
        const plan = await withCatalogProgress(library, t('正在检查文件夹来源…'), async () => {
            const result = await api.post(endpoint, { path: item.path });
            if (result.shared) await hide();
            return result;
        });
        if (!plan || plan.shared || state.library?.id !== library) return;
        if (!await actionDialog({
            message: t('从音效库移除文件夹「{name}」？', { name }),
            detail: t('会移除夹内的库记录和来源登记。重扫上级目录时将跳过此文件夹。磁盘文件不会删除。'),
            confirm: t('移除')
        })) return;
        await withCatalogProgress(library, t('正在移除文件夹「{name}」…', { name }), async () => {
            const result = await api.post(endpoint, { path: item.path, remove_import: true });
            if (result.shared) { await hide(); return; }
            await refreshAfterSourceChange(library);
            say(t('已从音效库移除文件夹'));
        });
    }

    async function refreshAfterSourceChange(library) {
        if (state.library?.id !== library) return;
        const selected = state.selected;
        const checkSelection = async () => {
            if (!selected) return;
            try { await api.get(route(`/catalog/items/${encodeURIComponent(selected.id)}`, library)); }
            catch (error) {
                if (error.code !== 'file_not_found') throw error;
                if (state.library?.id !== library) return;
                if (state.selected === selected) await select(null);
                clipSessions.delete(selected.id);
            }
        };
        state.selectedIds.clear();
        await Promise.all([state.filter.folder ? setFilter({}) : loadItems(true), renderTree(),
            loadLibraries(library), timeline()?.loadDock(true), checkSelection()]);
    }

    async function removeFolderSource(item, library) {
        const name = item.path.split(/[/\\]/).filter(Boolean).at(-1) || item.path;
        if (!await actionDialog({
            message: t('撤销「{name}」的来源目录登记？', { name }),
            detail: t('仍由其他来源收录的素材和单独导入的素材会保留。磁盘文件不会删除。'),
            confirm: t('移除')
        })) return;
        await withCatalogProgress(library, t('正在移除文件夹「{name}」…', { name }), async () => {
            await api.delete(route(`/sources/${encodeURIComponent(item.id)}`, library));
            await refreshAfterSourceChange(library);
            await refreshOpenLibrarySettings();
            say(t('已移除来源文件夹'));
        });
    }

    async function relocateItem(payload, directory) {
        const libraryId = state.library.id;
        const pick = directory ? desktop.fileImport.selectFolder : desktop.fileImport.selectAudioFiles;
        const result = await pick({ title: directory ? t('选择来源目录的新位置') : t('选择音频源的新位置') });
        if (result.canceled) return;
        if (!result.success) throw new Error(result.error || '请选择新位置');
        await api.post(route('/catalog/relocate', libraryId), { ...payload, destination: result.filePaths[0] });
        if (state.library.id !== libraryId) return;
        await Promise.all([loadItems(true), renderTree()]);
        if (directory) await refreshOpenLibrarySettings();
        const replacement = state.items.find(item => item.id === payload.file_id);
        if (replacement) await select(replacement);
        say(t('已更新源文件位置'));
    }

    function promptText(label, initial = '') {
        const dialog = $('textDialog');
        $('textPrompt').textContent = label;
        $('textValue').value = initial;
        dialog.returnValue = '';
        if (dialog.open) dialog.close();
        dialog.showModal();
        $('textValue').select();
        return new Promise(resolve => {
            dialog.addEventListener('close', () => resolve(dialog.returnValue === 'ok' ? $('textValue').value.trim() : null), { once: true });
        });
    }

    async function createGroup() {
        const library = state.library?.id;
        if (!library) return;
        const name = await promptText(t('分组名称'));
        if (!name) return;
        const created = await api.post(route('/folders', library), { name });
        if (state.library?.id !== library) return;
        if (state.facets && facetsLibrary === library && created?.folder_id) {
            state.facets.groups = [...state.facets.groups, { id: created.folder_id, name: created.name || name }];
        } else {
            state.facets = null;
            facetsLibrary = null;
        }
        await Promise.all([renderTree(), fillBulkGroups(), renderAssetGroups()]);
    }

    async function renameGroup(group) {
        const library = state.library?.id;
        if (!library || !group?.id) return;
        const name = await promptText(t('重命名分组'), group.name);
        if (!name || name === group.name) return;
        await api.put(route(`/folders/${encodeURIComponent(group.id)}`, library), { name });
        if (state.library?.id !== library) return;
        if (state.facets && facetsLibrary === library) {
            const target = state.facets.groups.find(item => item.id === group.id);
            if (target) target.name = name;
        }
        renderFilterSummary();
        await Promise.all([
            state.view === 'group' ? renderTree() : Promise.resolve(),
            fillBulkGroups(),
            renderAssetGroups()
        ]);
        say(t('已重命名分组'));
    }

    async function removeGroup(group) {
        const library = state.library?.id;
        if (!library || !group?.id) return;
        if (!await actionDialog({
            message: t('删除分组「{name}」？', { name: group.name }),
            detail: t('仅移除该分组，素材和原音频文件会保留。'),
            confirm: t('删除')
        })) return;
        await api.delete(route(`/folders/${encodeURIComponent(group.id)}`, library));
        if (state.library?.id !== library) return;
        if (state.facets && facetsLibrary === library) {
            state.facets.groups = state.facets.groups.filter(item => item.id !== group.id);
        }
        const clearingFilter = state.filter.group === group.id;
        const tasks = [fillBulkGroups(), renderAssetGroups()];
        if (clearingFilter) {
            const next = { ...state.filter };
            delete next.group;
            tasks.push(setFilter(next));
        } else {
            renderFilterSummary();
        }
        if (state.view === 'group') tasks.push(renderTree());
        await Promise.all(tasks);
        say(t('已删除分组'));
    }

    async function renderAssetGroups() {
        const revision = ++groupRevision;
        if (!state.library || !isLibrary() || !$('tabGroups').classList.contains('on')) return;
        const library = state.library.id;
        const selected = state.selected;
        const box = $('assetGroups');
        box.textContent = t('正在读取分组…');
        const groups = selected
            ? await api.get(route(`/catalog/items/${encodeURIComponent(selected.id)}/groups`, library))
            : normalizeFacets(await api.get(route('/catalog/facets', library))).groups;
        if (revision !== groupRevision || state.library?.id !== library || state.selected !== selected || !isLibrary()) return;
        const rows = [];
        if (!selected && groups.length) rows.push(el('div', t('选择素材后可加入或移出分组'), 'sub group-hint'));
        for (const group of groups) {
            const entry = el('div', null, 'group-entry');
            const actions = el('div', null, 'group-entry-actions');
            if (selected) {
                const action = button(group.member ? t('移出') : t('加入'), async () => {
                    action.disabled = true;
                    try {
                        await api.post(route('/catalog/update', library), {
                            ids: [selected.id], action: group.member ? 'ungroup' : 'group', value: group.id
                        });
                        await Promise.all([renderAssetGroups(), state.filter.group === group.id && loadItems(true)]);
                    } finally { action.disabled = false; }
                }, 'pill-btn');
                actions.append(action);
            }
            const del = button(t('删除'), () => removeGroup(group), 'ghost-btn');
            del.setAttribute('aria-label', t('删除分组：{name}', { name: group.name }));
            actions.append(del);
            entry.append(el('span', group.name), actions);
            rows.push(entry);
        }
        if (rows.length) box.replaceChildren(...rows);
        else box.textContent = t('还没有分组');
    }

    async function editAssetInfo() {
        const item = state.selected;
        if (!item) return;
        const dialog = $('assetInfoDialog');
        $('assetTitle').value = item.title || '';
        $('assetNotes').value = item.description || '';
        $('assetTags').value = (item.tags || []).join(', ');
        dialog.returnValue = '';
        if (dialog.open) dialog.close();
        dialog.showModal();
        await new Promise(resolve => dialog.addEventListener('close', resolve, { once: true }));
        if (dialog.returnValue !== 'ok') return;
        const value = {
            title: $('assetTitle').value.trim(),
            description: $('assetNotes').value.trim(),
            tags: [...new Set($('assetTags').value.split(/[,，]/).map(tag => tag.trim()).filter(Boolean))]
        };
        await mutate('metadata', value, [item.id]);
        if (state.selected?.id === item.id) {
            Object.assign(state.selected, value);
            $('editorFileName').textContent = value.title || item.filename;
            updateAssetDetails(state.selected);
        }
    }

    async function fillBulkGroups() {
        const library = state.library?.id;
        if (!library) {
            $('bulkGroups').replaceChildren();
            return;
        }
        const facets = normalizeFacets(await api.get(route('/catalog/facets', library)));
        if (state.library?.id !== library) return;
        state.facets = facets;
        facetsLibrary = library;
        $('bulkGroups').replaceChildren(...facets.groups.map(group => {
            const option = el('option', group.name); option.value = group.id; return option;
        }));
    }

    let resolveAction;
    function actionDialog({ message, detail, cancel = t('取消'), confirm: label = t('继续操作') }, priority = false) {
        const dialog = $('actionDialog');
        if (resolveAction) {
            if (!priority) return Promise.resolve(false);
            resolveAction(false);
        }
        $('actionMessage').textContent = message;
        $('actionDetail').textContent = detail || '';
        $('actionDetail').hidden = !detail;
        $('actionCancel').textContent = cancel;
        $('actionConfirm').textContent = label;
        dialog.returnValue = 'cancel';
        if (!dialog.open) dialog.showModal();
        $('actionCancel').focus();
        return new Promise(resolve => { resolveAction = resolve; });
    }
    const confirm = message => actionDialog({ message });

    async function mutate(action, value, ids) {
        const bulk = ids === undefined;
        const targets = bulk ? [...state.selectedIds] : ids;
        if (!targets.length) return;
        if (action === 'remove' && !await confirm(t('从当前音效库移除 {count} 条记录？原音频文件会保留。', { count: targets.length }))) return;
        const result = await api.post(route('/catalog/update'), { ids: targets, action, value });
        if (action === 'remove' && targets.includes(state.selected?.id)) await select(null);
        if (action === 'remove') targets.forEach(id => { clipSessions.delete(id); state.selectedIds.delete(id); });
        if (action === 'favorite' && targets.includes(state.selected?.id)) {
            state.selected.favorite = value;
            $('btnFavorite').textContent = value ? t('取消收藏') : t('添加到收藏');
        }
        if (bulk) {
            state.selectedIds.clear();
            $('bulkDialog').close();
        }
        renderBulkActions();
        const needsTreeRefresh = action === 'remove'
            || ((action === 'tags' || action === 'metadata') && state.view === 'tag')
            || ((action === 'group' || action === 'ungroup') && state.view === 'group');
        if (!needsTreeRefresh && action !== 'favorite') state.facets = null;
        await Promise.all([loadItems(true), needsTreeRefresh && renderTree()]);
        say(t('已更新 {count} 条记录', { count: result.updated }));
    }

    function wholeDrag(item) {
        if (!item?.duration || item.missing) return null;
        const preview = miniFor(item);
        const peaks = preview?.peaks || (ArrayBuffer.isView(preview) || Array.isArray(preview) ? preview : null);
        const channelPeaks = Array.isArray(preview?.channelPeaks) && preview.channelPeaks.length >= 2
            ? preview.channelPeaks : null;
        const peaksLowRes = Boolean(peaks && peaks.length < 1000);
        return {
            item: { ...item, peaks, channelPeaks, peaksLowRes },
            clip: { file_id: item.id, offset: 0, duration: item.duration, gain: 0, fade_in: 0, fade_out: 0 }
        };
    }

    function rangeDrag() {
        const edit = state.range && editorClip();
        return edit ? { ...edit, name: $('clipName').value.trim() || null } : null;
    }

    function selectedDelivery() {
        return rangeDrag() || wholeDrag(state.selected);
    }

    function deliverySignature({ item, clip, name }) {
        return JSON.stringify([deliveryRevision, state.dawDirectory, previewKey(item), clip,
            $('dawRate').value, $('dawChannels').value, $('dawBits').value, name]);
    }

    function chooseDaw() {
        if (!dawPicker) {
            dawPicker = desktop.chooseDawDirectory().then(directory => {
                if (!directory) return null;
                setDawDirectory(directory.directory);
                if (!directory.saved) say(t('本次已切换目录，但未能保存路径。'));
                return directory.directory;
            }).finally(() => { dawPicker = null; });
        }
        return dawPicker;
    }

    function setDawDirectory(directory) {
        state.dawDirectory = directory;
        $('btnDawDirectory').textContent = directory.split(/[/\\]/).filter(Boolean).at(-1) || directory;
        $('btnDawDirectory').title = directory;
        invalidateDelivery();
    }

    async function askAboutDawDirectory() {
        const { directory, previous } = await desktop.restoreDawDirectory();
        if (dawPicker || state.dawDirectory) return;
        if (directory) setDawDirectory(directory);
        if (!previous) return;
        const change = await actionDialog({
            message: t(directory ? '是否更改上次使用的剪辑存储目录？' : '上次的剪辑存储目录当前不可用'),
            detail: previous,
            cancel: t(directory ? '继续使用' : '稍后设置'),
            confirm: t('更改目录…')
        });
        if (change) await chooseDaw();
    }

    function finishClipDrag() {
        audioPress = null;
        const drag = clipDrag;
        if (!drag) return;
        clipDrag = null;
        clearTimeout(drag.tabHover);
        drag.ghost.remove();
        drag.lane?.classList.remove('drop-target');
        if (document.body.hasPointerCapture(drag.pointer)) document.body.releasePointerCapture(drag.pointer);
        $('mainWorkspace').classList.remove('library-dragging');
        if (drag.waiting && $('toast').textContent === t(dawWaitingMessage)) {
            clearTimeout(toastTimer);
            $('toast').classList.remove('show');
        }
        if (refreshRowsAfterDrag) renderRows();
        timeline()?.refreshDockRows();
    }

    const outsideWindow = event => event.clientX < 0 || event.clientY < 0 ||
        event.clientX >= innerWidth || event.clientY >= innerHeight;

    function startPreparedDrag(drag, delivery) {
        if (!delivery || clipDrag !== drag || drag.library !== state.library?.id ||
            (!drag.outside && (drag.leftWindow || !drag.dawOnly)) ||
            !document.body.hasPointerCapture(drag.pointer)) return;
        finishClipDrag();
        desktop.startDrag(delivery);
    }

    function requestDawDrag(drag) {
        if (drag.waiting || !state.dawDirectory) return;
        const ready = preparedDrags.get(deliverySignature(drag.edit));
        if (ready) { startPreparedDrag(drag, ready); return; }
        drag.waiting = true;
        say(t(dawWaitingMessage));
        attempt(async () => {
            try { startPreparedDrag(drag, await prepareAudioDrag(drag)); }
            finally { drag.waiting = false; }
        });
    }

    function leaveForDaw(drag) {
        drag.outside = drag.leftWindow = true;
        drag.ghost.hidden = true;
        drag.lane?.classList.remove('drop-target');
        drag.lane = null;
        clearTimeout(drag.tabHover);
        drag.tabHover = null;
        requestDawDrag(drag);
    }

    function bindAudioDrag(handle, editForDrag, openEditor, dawOnly = false) {
        handle.dataset.audioDrag = '';
        handle.title = t(dawOnly ? '拖出到 DAW' : '拖动音频到 DAW 或工作台');
        handle.setAttribute('aria-label', handle.title);
        handle.ondragstart = event => event.preventDefault();
        handle.onpointerdown = event => {
            if (event.button !== 0 || !event.isPrimary || clipDrag) return;
            const edit = editForDrag();
            if (edit && state.library) audioPress = {
                edit, dawOnly, library: state.library.id, pointer: event.pointerId,
                x: event.clientX, y: event.clientY
            };
        };
        handle.onclick = event => {
            if (openEditor) return attempt(openEditor);
            if (!dawOnly && event.detail !== 0) return;
            event.stopPropagation();
            if (!state.dawDirectory) attempt(chooseDaw);
        };
    }

    function bindAudioGesture() {
        const tab = document.querySelector('#workspaceSwitch [data-ws="wwise"]');
        const overTab = node => node?.closest('#workspaceSwitch [data-ws="wwise"]') === tab;
        const hit = event => document.elementFromPoint(event.clientX, event.clientY);
        document.addEventListener('pointermove', event => {
            if (audioPress?.pointer !== event.pointerId) return;
            if (!(event.buttons & 1) || audioPress.library !== state.library?.id) { finishClipDrag(); return; }
            if (!clipDrag) {
                if (Math.hypot(event.clientX - audioPress.x, event.clientY - audioPress.y) < 5) return;
                const ghost = el('div', null, 'audio-drag-ghost');
                ghost.setAttribute('aria-hidden', 'true');
                document.body.append(ghost);
                clipDrag = { ...audioPress, ghost, leftWindow: false, lane: null };
                $('mainWorkspace').classList.add('library-dragging');
            }
            if (!document.body.hasPointerCapture(event.pointerId)) document.body.setPointerCapture(event.pointerId);
            const drag = clipDrag;
            drag.outside = outsideWindow(event);
            if (drag.outside) { leaveForDaw(drag); return; }
            drag.ghost.hidden = false;
            drag.ghost.style.transform = `translate(${event.clientX - 10}px,${event.clientY - 10}px)`;
            if (drag.dawOnly) {
                if (!drag.leftWindow) requestDawDrag(drag);
                return;
            }
            const node = drag.leftWindow ? null : hit(event);
            if (isLibrary() && overTab(node)) {
                drag.tabHover ??= setTimeout(() => {
                    if (clipDrag === drag) attempt(() => switchWorkspace('wwise'));
                }, 160);
            } else {
                clearTimeout(drag.tabHover);
                drag.tabHover = null;
            }
            const lane = timeline()?.audioDropLane(node);
            if (drag.lane !== lane) {
                drag.lane?.classList.remove('drop-target');
                lane?.classList.add('drop-target');
                drag.lane = lane;
            }
        });
        document.addEventListener('pointerup', event => {
            if (audioPress?.pointer !== event.pointerId) return;
            const drag = clipDrag;
            const node = drag && !drag.leftWindow && !outsideWindow(event) ? hit(event) : null;
            finishClipDrag();
            if (!drag || drag.library !== state.library?.id) return;
            if (drag.leftWindow || drag.dawOnly) {
                if (!state.dawDirectory && (drag.dawOnly || outsideWindow(event))) attempt(chooseDaw);
                return;
            }
            if (overTab(node)) {
                attempt(async () => { await switchWorkspace('wwise'); timeline()?.stageClip(drag.edit.clip, drag.edit.item); });
            } else {
                attempt(() => timeline()?.dropAudio(drag.edit, node, event.clientX));
            }
        });
        const cancel = event => { if (audioPress?.pointer === event.pointerId) finishClipDrag(); };
        document.addEventListener('pointercancel', cancel);
        document.body.addEventListener('lostpointercapture', event => {
            const drag = clipDrag;
            if (drag?.pointer !== event.pointerId || !(event.buttons & 1) || !outsideWindow(event)) {
                cancel(event);
                return;
            }
            // Chromium may release capture at the edge of the native content view.
            // Reacquire it while the pointer is still down so an outside release cancels the pending render handoff.
            document.body.setPointerCapture(event.pointerId);
            leaveForDaw(drag);
        });
        document.addEventListener('keydown', event => {
            if (event.key !== 'Escape' || !audioPress) return;
            if (clipDrag) { event.preventDefault(); event.stopPropagation(); }
            finishClipDrag();
        }, { capture: true });
        window.addEventListener('blur', event => { if (event.target === window) finishClipDrag(); });
    }

    async function prepareAudioDrag(drag) {
        const { edit, library } = drag;
        await fx().finishEditing([libraryEffects || []]);
        const signature = deliverySignature(edit);
        const valid = () => library === state.library?.id && signature === deliverySignature(edit);
        while (preparingDrag) {
            if (preparingDrag.signature === signature) return preparingDrag.promise;
            await preparingDrag.promise.catch(() => {});
        }
        if (clipDrag !== drag || !valid()) return;
        const ready = preparedDrags.get(signature);
        if (ready) return ready;
        const pending = preparingDrag = { signature };
        pending.promise = renderDawDelivery(edit, library).then(result => {
            if (!valid()) return;
            rememberPreview(preparedDrags, signature, result.id, 24);
            return result.id;
        }).finally(() => {
            preparingDrag = null;
            updateDragHandle();
        });
        updateDragHandle();
        return pending.promise;
    }

    function renderDawDelivery(edit, library) {
        return desktop.desktopMedia('prepare', {
            project_id: library,
            source_fingerprint: edit.item.source_fingerprint || null,
            clip: { ...edit.clip, effects: libraryEffects ? fx().enabled(libraryEffects) : [] },
            rate: Number($('dawRate').value) || null,
            channels: Number($('dawChannels').value) || null,
            bits: Number($('dawBits').value),
            name: edit.name || null
        });
    }

    function showInspector(tabId) {
        if (!isLibrary() && !['tabDetail', 'tabVst'].includes(tabId)) tabId = 'tabDetail';
        if (isLibrary()) libraryPanel = tabId;
        else wwisePanel = tabId;
        for (const tab of document.querySelectorAll('.insp-tab')) {
            const active = tab.id === tabId;
            tab.classList.toggle('on', active);
            tab.setAttribute('aria-selected', String(active));
            $(tab.getAttribute('aria-controls')).classList.toggle('hidden', !active);
        }
        if (tabId === 'tabGroups') attempt(renderAssetGroups);
        if (tabId === 'tabVst') {
            requestAnimationFrame(() => fx()?.refreshLayout());
            if (fx()) attempt(() => fx().discover());
        }
        if (tabId === 'tabDetail') loadAssetDetails();
    }

    function labelInspector() {
        $('tabDetail').textContent = isLibrary() ? t('详情') : t('工作台详情');
        $('tabVst').textContent = isLibrary() ? 'VST' : t('VST 效果');
        for (const tab of document.querySelectorAll('.insp-tab')) tab.title = tab.textContent;
    }

    async function switchWorkspace(which) {
        if (state.workspace === which) return;
        if (timeline()?.isBusy()) return say(t('工作台正在处理当前操作'));
        assistantRequest?.abort();
        clearTimeout(searchTimer);
        previewRevision++;
        if (isLibrary()) {
            keepClip();
            libraryEditor = state.selected;
        } else {
            closeDockEditor();
            timelinePosition = playback.active ? playback.currentTime() : state.position;
        }
        peakRequest?.abort();
        previewBatch?.abort();
        artworkBatch?.abort();
        artworkBatch = null;
        listRequest?.abort();
        playback.stop();
        state.selected = state.range = state.waveform = renderedWave = null;
        state.workspace = which;
        $('mainWorkspace').classList.toggle('wwise', !isLibrary());
        $('bottomStage').classList.toggle('wwise', !isLibrary());
        $('importWrap').classList.toggle('hidden', !isLibrary());
        $('wwiseObjectInfo').classList.toggle('hidden', isLibrary());
        $('wwiseActions').classList.toggle('hidden', isLibrary());
        $('assetActions').classList.toggle('hidden', !isLibrary());
        $('fileLoudness').classList.toggle('hidden', !isLibrary());
        for (const id of ['tabAi', 'tabGroups']) $(id).classList.toggle('hidden', !isLibrary());
        labelInspector();
        showInspector(isLibrary() ? libraryPanel : wwisePanel);
        document.querySelectorAll('#workspaceSwitch button').forEach(button => {
            button.classList.toggle('on', button.dataset.ws === which);
            button.setAttribute('aria-selected', String(button.dataset.ws === which));
        });
        $('searchInput').value = isLibrary() ? state.search : $('wwiseFilter').value;
        $('searchInput').placeholder = t(isLibrary() ? '搜索音效、标签、UCS…' : '筛选工程素材…');
        syncBottomStage();
        fx()?.resetLoudness();
        syncTransport();
        if (isLibrary()) {
            timeline()?.hideDock();
            const item = libraryEditor;
            libraryEditor = null;
            if (item) attempt(() => select(item));
            if (listQueryKey !== catalogKey()) await Promise.all([loadItems(true), renderTree()]);
            else if (treeView !== state.view) await renderTree();
            else scheduleMiniPeaks();
        } else {
            state.position = timelinePosition;
            // Let the switched layout paint on the very first frame before hydrating the dock.
            await new Promise(resolve => requestAnimationFrame(resolve));
            if (state.workspace === 'wwise') await timeline()?.show();
        }
    }

    function showLibraryEffects() {
        if (!isLibrary()) return;
        libraryEffects ||= fx()?.create();
        fx()?.useRack(libraryEffects, t('音效库试听主输出'), ({ live } = {}) => {
            invalidateDelivery();
            if (!live && isLibrary()) {
                renderedWave = null;
                refreshAudition();
                syncTransport();
            }
        }, state.selected?.sample_rate || 48000);
    }

    async function locateLibraryItem(id) {
        const item = await api.get(route(`/catalog/items/${encodeURIComponent(id)}`));
        await switchWorkspace('library');
        state.view = 'folder';
        state.filter = {};
        state.search = item.filename;
        $('searchInput').value = item.filename;
        $('queryEcho').textContent = '';
        for (const name of ['filterFormat', 'filterChannels', 'filterDuration']) $(name).value = '';
        await Promise.all([loadItems(true), renderTree(), select(item)]);
        const index = state.items.findIndex(row => row.id === id);
        if (index >= 0) {
            $('rows').scrollTop = index * ROW;
            renderRows();
        }
    }

    async function showAutomationPresentation(item) {
        const library = state.libraries.find(row => row.id === item.library_id);
        if (!library) throw new Error('素材不存在');
        if (state.library?.id !== library.id) await switchLibrary(library);
        if (state.library?.id !== library.id) return;
        await switchWorkspace('library');
        if (state.workspace !== 'library') return;
        const autoplay = Boolean(item.autoplay);
        if (item.audio) {
            await select({ ...item.audio, id: `automation:${item.result_id}`, automation_result: item.result_id, format: 'wav' }, autoplay);
        } else if (Array.isArray(item.assets) && item.assets.length) {
            state.aiStage = { note: item.note || '', clientName: item.client_name || 'MCP', items: item.assets };
            state.items = item.assets;
            state.displayRows = item.assets;
            state.cursor = null;
            state.total = item.assets.length;
            clearRowPool();
            $('rows').scrollTop = 0;
            renderFilterSummary();
            renderRows(false);
            const focusItem = (item.asset_id && item.assets.find(a => a.id === item.asset_id)) || item.assets[0];
            if (focusItem) await select(focusItem, autoplay);
        } else if (item.asset_id) {
            state.aiStage = null;
            await locateLibraryItem(item.asset_id);
            if (autoplay && state.selected) attempt(playLibrary);
        } else {
            state.aiStage = null;
            const query = item.query || {};
            state.search = query.query || '';
            $('searchInput').value = state.search;
            $('queryEcho').textContent = '';
            $('filterFormat').value = query.audio_format || '';
            $('filterChannels').value = query.channels ? String(query.channels) : '';
            $('filterDuration').value = '';
            state.view = query.tag || query.ucs ? 'tag' : query.group ? 'group' : query.favorite ? 'fav' : 'folder';
            state.filter = Object.fromEntries(Object.entries(query).filter(([key, value]) => key !== 'query' && value != null && value !== false)
                .map(([key, value]) => [key === 'audio_format' ? 'format' : key, value]));
            renderSortControls();
            renderFilterSummary();
            await Promise.all([loadItems(true), renderTree()]);
        }
    }

    let cleanupData;
    function formatDate(value) {
        const timestamp = Date.parse(value);
        return Number.isFinite(timestamp) ? date(timestamp) : value;
    }

    async function openCleanup(execute = false) {
        modal('ovGc');
        const selected = [...$('gcList').querySelectorAll('input[data-cleanup]:checked')].map(input => input.value);
        const data = execute ? await desktop.desktopMedia('cleanup', { paths: selected }) : await api.get('/api/v1/cleanup');
        renderCleanup(data);
    }

    function renderCleanup(data, preserveSelection = false) {
        const selected = new Set([...$('gcList').querySelectorAll('input[data-cleanup]:checked')].map(input => input.value));
        const files = data.files.map(file => {
            const row = el('label', null, 'gc-row');
            const checkbox = el('input');
            checkbox.type = 'checkbox';
            checkbox.dataset.cleanup = '';
            checkbox.value = file.path;
            checkbox.disabled = !file.eligible || file.removed;
            checkbox.checked = !checkbox.disabled && (!preserveSelection || selected.has(file.path));
            checkbox.onchange = () => {
                $('btnGcRun').disabled = !$('gcList').querySelector('input[data-cleanup]:checked');
            };
            row.append(checkbox, el('span', `${file.path} · ${formatBytes(file.bytes)} · ${t(file.removed ? '已清理' : file.reason)}`));
            return row;
        });
        const backups = data.backups.map(file => {
            const row = el('div', null, 'gc-row');
            row.append(el('span', `${file.target} · ${formatDate(file.created_at)}`), button(t('恢复'), async () => {
                if (!await confirm(t('用备份恢复上次写回前的 Wwise 源 WAV？'))) return;
                await desktop.desktopMedia('restore', { id: file.id });
                say(t('已恢复 Wwise 源文件'));
                await Promise.all([
                    timeline()?.resetSelection(),
                    api.get('/api/v1/cleanup').then(refreshed => renderCleanup(refreshed, true))
                ]);
            }));
            return row;
        });
        const recovery = data.recovery.map(file => el('p', t('待恢复 · {target} · 备份 {backup}', { target: file.target, backup: file.backup }), 'gc-row'));
        $('gcList').replaceChildren(...files, ...backups, ...recovery);
        $('gcHint').textContent = files.length || backups.length || recovery.length ? '' : t('暂无可清理的暂存或恢复备份');
        $('btnGcRun').disabled = !$('gcList').querySelector('input[data-cleanup]:checked');
        cleanupData = data;
    }

    let aiSettings;
    function showProvider() {
        const provider = $('llmProvider').value;
        const config = aiSettings?.llm?.config?.[provider] || {};
        $('llmModel').value = config.model || '';
        $('llmUrl').value = config.base_url || '';
        $('llmKey').value = '';
        $('llmKey').placeholder = config.has_api_key ? t('已保存密钥') : '';
        $('llmClearKey').checked = false;
    }

    let settingsAssistantLoad;

    function renderHiddenFolderSettings() {
        const library = state.library?.id;
        const rows = hiddenFolderEntries.map(entry => {
            const row = el('div', null, 'library-settings-entry');
            const label = entry.root === null ? entry.path : `${entry.root} › ${entry.path}`;
            const path = el('span', label, 'library-settings-path');
            path.title = label;
            row.append(path, button(t('恢复显示'), async () => {
                if (state.library?.id !== library) return;
                saveHiddenFolderEntries(library, hiddenFolderEntries.filter(saved =>
                    folderEntryKey(saved.path, saved.root) !== folderEntryKey(entry.path, entry.root)));
                renderHiddenFolderSettings();
                await renderTree();
            }));
            return row;
        });
        $('libraryHiddenFolders').replaceChildren(...(rows.length ? rows : [el('p', t('没有隐藏的文件夹条目。'), 'sub')]));
    }

    async function renderLibrarySettings() {
        const library = state.library?.id;
        renderHiddenFolderSettings();
        const summary = $('libraryIndexSummary');
        const directoryList = $('librarySources');
        $('btnRefreshMetadata').disabled = $('btnRebuild').disabled = !library;
        directoryList.replaceChildren();
        summary.textContent = t(library ? '正在读取音效库状态…' : '暂无音效库');
        if (!library) return;
        const [status, sources] = await Promise.all([
            api.get(route('/index/status', library)), api.get(route('/sources', library))
        ]);
        if (state.library?.id !== library) return;
        summary.textContent = t('素材 {total} 条，已建立关键词索引 {indexed} 条', {
            total: number(status.total_files), indexed: number(status.keyword.indexed)
        });
        const rows = sources.map(source => {
            const row = el('div', null, 'library-settings-entry');
            const path = el('span', source.path, 'library-settings-path');
            path.title = source.path;
            row.append(path, button(t('检查变更'), () => runLibraryMaintenance(library,
                `/sources/${encodeURIComponent(source.id)}/scan`, '正在检查来源目录…')),
                button(t('重定位…'), () => relocateItem({ source_id: source.id }, true)),
                button(t('撤销此来源目录的导入…'), () => removeFolderSource(source, library)));
            return row;
        });
        directoryList.replaceChildren(...(rows.length ? rows : [el('p', t('没有登记的来源目录。'), 'sub')]));
    }

    function refreshOpenLibrarySettings() {
        if ($('ovSettings').classList.contains('show') && !$('settings-library').classList.contains('hidden')) {
            return renderLibrarySettings();
        }
    }

    async function runLibraryMaintenance(library, endpoint, label) {
        if (!library) return;
        await withCatalogProgress(library, t(label), async () => {
            const { job_id } = await api.post(route(endpoint, library), {});
            for (;;) {
                const job = await api.get(`/api/v1/jobs/${encodeURIComponent(job_id)}`);
                if (job.state === 'completed') {
                    if (state.library?.id === library) {
                        await Promise.all([loadItems(true), renderTree(), loadLibraries(library),
                            timeline()?.loadDock(true), refreshOpenLibrarySettings()]);
                    }
                    say(t(job.stage === 'partial' ? '已完成，有失败项' : '已完成'));
                    return;
                }
                if (job.state === 'cancelled') { say(t('已暂停')); return; }
                if (job.state === 'failed') throw new Error(job.error_message || t('任务失败'));
                catalogOperation.total = job.total || 0;
                catalogOperation.processed = job.processed || 0;
                renderJobTray();
                await new Promise(resolve => setTimeout(resolve, 800));
            }
        });
    }

    async function showSettingsPage(category) {
        for (const item of document.querySelectorAll('[data-settings]')) {
            const active = item.dataset.settings === category;
            item.classList.toggle('on', active);
            item.setAttribute('aria-pressed', String(active));
            $(`settings-${item.dataset.settings}`).classList.toggle('hidden', !active);
        }
        if (category === 'vst') await fx()?.settings();
        if (category === 'library') await renderLibrarySettings();
        if (category === 'ai') {
            settingsAssistantLoad ??= desktop.aiConfig.get().then(settings => {
                aiSettings = settings;
                $('llmProvider').value = settings.llm.provider;
                showProvider();
            }).catch(error => {
                settingsAssistantLoad = null;
                throw error;
            });
            await settingsAssistantLoad;
        }
        if (category === 'automation') await window.SoundBotAutomation.settings();
    }

    function openSettings() {
        settingsAssistantLoad = null;
        modal('ovSettings');
        return showSettingsPage('general');
    }

    async function updateAssistant(action) {
        const provider = $('llmProvider').value;
        const key = $('llmKey').value.trim();
        const clearKey = $('llmClearKey').checked;
        const embed = aiSettings?.embedding?.provider || 'default';
        const result = await desktop.aiConfig[action]({
            llm_provider: provider, llm_config: { model: $('llmModel').value, base_url: $('llmUrl').value },
            embedding_provider: embed, embedding_config: aiSettings?.embedding?.config?.[embed] || {},
            llm_secret: key ? { action: 'set', value: key } : { action: clearKey ? 'clear' : 'keep' }
        });
        if (action === 'save') {
            if (!result?.success) {
                say(result?.error ? describeError(result.error) : t('助手设置保存失败'));
                return;
            }
            $('llmKey').value = '';
            $('llmClearKey').checked = false;
            if (aiSettings?.llm?.config) {
                const next = aiSettings.llm.config[provider] ||= {};
                next.model = $('llmModel').value;
                next.base_url = $('llmUrl').value;
                if (key) next.has_api_key = true;
                else if (clearKey) next.has_api_key = false;
                $('llmKey').placeholder = next.has_api_key ? t('已保存密钥') : '';
            }
            say(t('助手设置已保存'));
        } else {
            say(result?.success ? t('助手服务连接成功') : t('助手服务连接失败'));
        }
    }

    async function askAssistant() {
        if (!isLibrary() || !state.library) return;
        const input = $('aiInput');
        const message = input.value.trim();
        if (!message) return;
        input.value = '';
        assistantRequest?.abort();
        const request = assistantRequest = new AbortController();
        const library = state.library.id;
        const messages = $('aiMsgs');
        const bubble = el('div', null, 'ai-msg bot');
        setText(bubble, () => t('正在检索…'));
        messages.append(el('div', message, 'ai-msg user'), bubble);
        while (messages.childElementCount > 80) messages.firstElementChild?.remove();
        messages.scrollTop = messages.scrollHeight;
        const current = () => !request.signal.aborted && state.library?.id === library && isLibrary();
        const lockedFolder = window.SoundBotAutomation?.scopedFolder?.() || null;
        const showResults = async (text, folder = lockedFolder) => {
            if (!current()) return;
            const query = Array.from(text.trim()).slice(0, 300).join('');
            const viewChanged = state.view !== 'folder';
            clearTimeout(searchTimer);
            state.search = $('searchInput').value = query;
            state.view = 'folder';
            for (const id of ['filterFormat', 'filterChannels', 'filterDuration']) $(id).value = '';
            const nextFilter = folder ? { folder } : {};
            const listing = setFilter(nextFilter);
            const key = catalogKey();
            await Promise.all([listing, viewChanged && renderTree()]);
            if (!current()) return;
            if (listQueryKey !== key || key !== catalogKey()) {
                bubble.remove();
                return;
            }
            const count = state.total;
            setText(bubble, () => count ? t('相关素材：{count}', { count }) : t('找不到相关素材'));
        };
        let reader;
        try {
            try {
                await desktop.aiConfig.prepareChat();
            } catch {
                await showResults(message, lockedFolder);
                return;
            }
            if (!current()) return;
            const response = await api.fetch('/api/v1/ai/chat', {
                method: 'POST', headers: { 'Content-Type': 'application/json' }, signal: request.signal,
                body: JSON.stringify({
                    message, project_id: library, locale: i18n.language, catalog_view: true,
                    ...(lockedFolder ? { folder: lockedFolder } : {})
                })
            });
            if (!response.ok) throw new Error('助手请求失败');
            reader = response.body.pipeThrough(new TextDecoderStream()).getReader();
            let pending = '';
            while (current()) {
                const { value, done } = await reader.read();
                if (done) break;
                pending += value;
                let lineEnd;
                while ((lineEnd = pending.indexOf('\n')) >= 0) {
                    const line = pending.slice(0, lineEnd);
                    pending = pending.slice(lineEnd + 1);
                    if (!line.startsWith('data:')) continue;
                    const data = line.slice(5).trim();
                    if (data === '[DONE]') break;
                    const event = JSON.parse(data);
                    if (event.type === 'catalog_query' && event.project_id === library) {
                        await showResults(event.query, event.folder ?? lockedFolder);
                        return;
                    }
                    if (event.type === 'chat' && current()) {
                        setText(bubble, event.content);
                        return;
                    }
                    if (event.type === 'error') throw new Error('助手请求失败');
                }
            }
            if (current()) throw new Error('助手请求失败');
        } catch (error) {
            if (!current()) return;
            setText(bubble, () => `${t('助手请求失败')} · ${t('使用关键词搜索仍可查找素材。')}`);
            throw error;
        } finally {
            if (!current()) bubble.remove();
            if (assistantRequest === request) assistantRequest = null;
            messages.scrollTop = messages.scrollHeight;
            await reader?.cancel().catch(() => {});
        }
    }

    function bindRail() {
        for (const handle of document.querySelectorAll('.rail-resize')) {
            const key = `soundbot-rail-width-${handle.dataset.rail}`;
            const rail = handle.previousElementSibling;
            const initial = handle.dataset.rail === 'library' ? 232 : 275;
            let width = Number(localStorage.getItem(key)) || initial;
            let start;
            const apply = desired => {
                const limit = Math.max(135, Math.min(580, window.innerWidth - 545));
                const value = Math.max(135, Math.min(limit, Math.round(desired)));
                rail.style.setProperty('--rail-width', `${value}px`);
                handle.setAttribute('aria-valuemin', '135');
                handle.setAttribute('aria-valuemax', String(limit));
                handle.setAttribute('aria-valuenow', String(value));
                return value;
            };
            handle.onpointerdown = event => {
                if (event.button !== 0) return;
                event.preventDefault();
                start = { x: event.clientX, width: rail.clientWidth };
                handle.setPointerCapture(event.pointerId);
                handle.classList.add('resizing');
            };
            handle.onpointermove = event => {
                if (start) width = apply(start.width + event.clientX - start.x);
            };
            handle.onlostpointercapture = () => {
                start = null;
                handle.classList.remove('resizing');
                localStorage.setItem(key, String(width));
                scheduleMiniPeaks();
            };
            handle.ondblclick = () => {
                width = apply(initial);
                localStorage.removeItem(key);
                scheduleMiniPeaks();
            };
            handle.onkeydown = event => {
                if (!['ArrowLeft', 'ArrowRight', 'Home'].includes(event.key)) return;
                event.preventDefault();
                width = apply(event.key === 'Home' ? initial : rail.clientWidth + (event.key === 'ArrowLeft' ? -16 : 16));
                localStorage.setItem(key, String(width));
                scheduleMiniPeaks();
            };
            window.addEventListener('resize', () => apply(width));
            apply(width);
        }
        let listHeight = 0;
        new ResizeObserver(([entry]) => {
            if (entry.contentRect.height !== listHeight && isLibrary()) renderRows();
            else scheduleMiniPeaks();
            listHeight = entry.contentRect.height;
        }).observe($('rows'));
        new ResizeObserver(scheduleMiniPeaks).observe($('miniRows'));
        $('miniRows').addEventListener('scroll', scheduleMiniPeaks, { passive: true });
    }

    function bind() {
        const on = (id, fn) => { $(id).onclick = () => attempt(fn); };
        bindWave();
        bindRail();
        labelInspector();
        syncBottomStage();
        const searchInput = $('searchInput');
        const updateSearch = (delay = 90, force = false) => {
            clearTimeout(searchTimer);
            if (!isLibrary()) {
                const filter = $('wwiseFilter');
                filter.value = searchInput.value;
                filter.dispatchEvent(new Event('input'));
                return;
            }
            const previous = state.search.trim();
            const next = searchInput.value.trim();
            state.search = searchInput.value;
            // Avoid duplicate reloads (input + compositionend, whitespace-only edits).
            if (!force && previous === next && listQueryKey === catalogKey() && !listRequest) {
                renderSortControls();
                return;
            }
            assistantRequest?.abort();
            listRequest?.abort();
            previewBatch?.abort();
            artworkBatch?.abort();
            artworkBatch = null;
            searchTimer = setTimeout(() => attempt(() => loadItems(true)), delay);
        };
        searchInput.oninput = event => { if (!event.isComposing) updateSearch(); };
        searchInput.addEventListener('compositionend', () => updateSearch());
        searchInput.onkeydown = event => {
            if (event.key === 'Enter' && !event.isComposing) updateSearch(0, true);
        };
        for (const id of ['filterFormat', 'filterChannels', 'filterDuration']) $(id).onchange = () => {
            renderFilterSummary();
            attempt(() => loadItems(true));
        };
        on('groupToggle', async () => {
            state.groupByFolder = !state.groupByFolder;
            $('groupToggle').setAttribute('aria-pressed', String(state.groupByFolder));
            $('groupToggle').classList.toggle('on', state.groupByFolder);
            await loadItems(true);
        });
        document.querySelectorAll('#viewTabs button').forEach(node => {
            node.onclick = () => attempt(async () => {
                const previousView = state.view;
                const nextView = node.dataset.view;
                if (!nextView) return;
                const hadFilter = Object.keys(state.filter).length > 0;
                const needsListReload = hadFilter || Boolean(state.aiStage)
                    || previousView === 'fav' || nextView === 'fav'
                    || listQueryKey !== catalogKey();
                state.view = nextView;
                if (hadFilter) applyFilter({});
                const treeTask = renderTree();
                const listTask = needsListReload ? setFilter({}) : Promise.resolve();
                await Promise.all([treeTask, listTask]);
            });
        });
        const treeSearch = $('treeSearch');
        if (treeSearch) {
            const applyTreeSearch = (delay = 90, selectMatch = false) => {
                clearTimeout(folderSearchTimer);
                folderSearchTimer = setTimeout(() => {
                    folderSearchTimer = null;
                    if (state.view === 'folder') {
                        folderSearchQuery = treeSearch.value;
                        attempt(() => runFolderSearch(selectMatch));
                    } else if (state.view === 'tag') {
                        tagSearchQuery = treeSearch.value;
                        renderTagSections();
                    }
                }, delay);
            };
            const clearTreeSearch = () => {
                clearTimeout(folderSearchTimer);
                folderSearchTimer = null;
                treeSearch.value = '';
                if (state.view === 'folder') {
                    folderSearchQuery = '';
                    attempt(() => runFolderSearch(false));
                } else if (state.view === 'tag') {
                    tagSearchQuery = '';
                    renderTagSections();
                }
            };
            treeSearch.oninput = event => {
                if (event.isComposing) return;
                applyTreeSearch(state.view === 'tag' ? 40 : 90, false);
            };
            treeSearch.addEventListener('compositionend', () => applyTreeSearch(40, false));
            treeSearch.onkeydown = event => {
                if (event.isComposing) return;
                if (event.key === 'Escape' && treeSearch.value) {
                    event.stopPropagation();
                    clearTreeSearch();
                } else if (event.key === 'Enter' && state.view === 'folder') {
                    event.preventDefault();
                    if (folderMatches.length && folderSearchQuery.trim() === treeSearch.value.trim()) {
                        const current = folderMatches[folderMatchIndex];
                        const alreadySelected = current && state.filter.folder && folderKey(state.filter.folder) === folderKey(current.path);
                        if (alreadySelected && folderMatches.length > 1) {
                            attempt(() => locateFolderMatch(folderMatchIndex + (event.shiftKey ? -1 : 1), true));
                        } else if (current) {
                            attempt(() => locateFolderMatch(folderMatchIndex, true));
                        }
                    } else {
                        applyTreeSearch(0, true);
                    }
                } else if ((event.key === 'ArrowDown' || event.key === 'F3') && state.view === 'folder' && folderMatches.length) {
                    event.preventDefault();
                    attempt(() => locateFolderMatch(folderMatchIndex + (event.shiftKey ? -1 : 1), false));
                } else if (event.key === 'ArrowUp' && state.view === 'folder' && folderMatches.length) {
                    event.preventDefault();
                    attempt(() => locateFolderMatch(folderMatchIndex - 1, false));
                }
            };
            on('treeSearchPrev', () => folderMatches.length && locateFolderMatch(folderMatchIndex - 1, false));
            on('treeSearchNext', () => folderMatches.length && locateFolderMatch(folderMatchIndex + 1, false));
            on('treeSearchClear', () => { clearTreeSearch(); treeSearch.focus({ preventScroll: true }); });
        }
        document.querySelectorAll('[data-sort]').forEach(node => {
            node.onclick = () => attempt(async () => {
                const sort = node.dataset.sort;
                state.sort = state.sort === sort ? `${sort}_desc` : sort;
                document.querySelectorAll('[data-sort]').forEach(item => {
                    const selected = state.sort.split('_')[0] === item.dataset.sort;
                    item.setAttribute('aria-pressed', String(selected));
                    item.querySelector('.arrow').textContent = selected ? (state.sort.endsWith('_desc') ? '▼' : '▲') : '';
                });
                await loadItems(true);
            });
        });
        document.querySelectorAll('#workspaceSwitch button').forEach(node => node.onclick = () => attempt(() => switchWorkspace(node.dataset.ws)));
        bindAudioGesture();
        document.querySelectorAll('[data-close]').forEach(node => node.onclick = () => modal(node.dataset.close, false));
        document.querySelectorAll('.overlay').forEach(node => node.addEventListener('click', event => {
            if (event.target === node) modal(node.id, false);
        }));
        const topMenus = [['btnFile', 'fileMenu'], ['btnImport', 'importMenu']];
        const closeMenus = () => {
            for (const [buttonId, menuId] of topMenus) {
                $(menuId).classList.remove('show');
                $(buttonId).setAttribute('aria-expanded', 'false');
            }
        };
        for (const [buttonId, menuId] of topMenus) {
            $(buttonId).setAttribute('aria-haspopup', 'menu');
            $(buttonId).setAttribute('aria-expanded', 'false');
            $(buttonId).onclick = () => {
                const opening = !$(menuId).classList.contains('show');
                closeMenus();
                if (opening) {
                    $(menuId).classList.add('show');
                    $(buttonId).setAttribute('aria-expanded', 'true');
                }
            };
        }
        document.addEventListener('click', event => {
            if (!event.target.closest('.menu-wrap') || event.target.closest('.dropdown button')) closeMenus();
        });
        document.addEventListener('keydown', event => {
            if (event.key !== 'Escape' || event.defaultPrevented) return;
            if (document.querySelector('.dropdown.show')) {
                event.preventDefault();
                closeMenus();
                return;
            }
            if (document.querySelector('dialog[open]')) return;
            const openOverlays = [...document.querySelectorAll('.overlay.show')];
            if (openOverlays.length) {
                event.preventDefault();
                modal(openOverlays.at(-1).id, false);
            }
        });
        $('contextPill').onchange = () => attempt(() => switchLibrary(state.libraries.find(item => item.id === $('contextPill').value)));
        on('btnNewLib', createLibrary);
        on('btnRenameLib', async () => {
            const name = await promptText(t('音效库名称'), state.library.name);
            if (!name) return;
            await api.put(route(), { name });
            await loadLibraries(state.library.id);
        });
        on('btnRemoveLib', async () => {
            const library = state.library;
            if (catalogOperation || !library || !await confirm(t('移除音效库「{name}」？原音频文件会保留。', { name: libraryName(library) }))) return;
            if (timeline()?.hasLibraryClips() && !await timeline().discard()) return;
            await withCatalogProgress(library.id, t('正在移除音效库「{name}」…', { name: libraryName(library) }), async () => {
                await api.delete(route('', library.id));
                await loadLibraries(state.library?.id === library.id ? undefined : state.library?.id);
                localStorage.removeItem(hiddenFolderStorageKey(library.id));
                say(t('已移除音效库'));
            });
        });
        on('impFile', () => importFiles(false));
        on('impFolder', () => importFiles(true));
        $('libraryView').addEventListener('dragover', event => { if (event.dataTransfer.types.includes('Files')) event.preventDefault(); });
        desktop.fileImport.onLibraryDrop(result => {
            const library = state.library?.id;
            attempt(async () => {
                if (!result.success) throw new Error(result.error);
                await addFiles(result.files, library);
            });
        });
        on('btnBulk', async () => {
            await fillBulkGroups();
            const dialog = $('bulkDialog');
            if (dialog.open) dialog.close();
            dialog.showModal();
        });
        on('closeBulk', () => $('bulkDialog').close());
        on('bulkFavorite', () => mutate('favorite', true));
        on('bulkUnfavorite', () => mutate('favorite', false));
        on('bulkRemove', () => mutate('remove', null));
        on('bulkTags', async () => {
            const text = await promptText(t('标签，用逗号分隔'));
            if (!text) return;
            const tags = [...new Set(text.split(/[,，]/).map(value => value.trim()).filter(Boolean))];
            if (tags.length) await mutate('tags', tags);
        });
        on('bulkAddGroup', () => $('bulkGroups').value && mutate('group', $('bulkGroups').value));
        on('btnNewGroup', createGroup);
        on('btnFavorite', () => state.selected && mutate('favorite', !state.selected.favorite, [state.selected.id]));
        on('btnReveal', () => state.selected && desktop.revealFile(state.selected.path));
        on('btnRelocate', () => state.selected && relocateItem({ file_id: state.selected.id }, false));
        on('btnAssetInfo', editAssetInfo);
        on('btnDawDirectory', chooseDaw);
        on('btnBackDock', closeDockEditor);
        on('btnEditorInsert', () => timeline()?.insertFromEditor(false));
        on('btnCreateGroup', createGroup);
        desktop.onDeliveryError(message => { invalidateDelivery(); say(describeError(message)); });
        $('actionDialog').onclose = event => {
            const resolve = resolveAction;
            resolveAction = null;
            resolve?.(event.currentTarget.returnValue === 'ok');
        };
        desktop.onAppConfirmation(async options => {
            const accepted = await actionDialog(options, true);
            desktop.respondToConfirmation(options.id, accepted);
        });
        on('btnUseWwise', async () => {
            const editing = editorClip();
            if (!editing || timeline()?.isBusy()) return;
            await switchWorkspace('wwise');
            timeline()?.stageClip(editing.clip, editing.item);
        });
        on('btnJobs', async () => { modal('ovJobs'); await refreshJobs(); });
        on('btnJobHistory', async () => { modal('ovJobs'); await refreshJobs(); });
        on('btnRebuild', () => runLibraryMaintenance(state.library?.id, '/index/rebuild', '正在重建关键词索引…'));
        on('btnRefreshMetadata', () => runLibraryMaintenance(state.library?.id, '/catalog/refresh-metadata', '正在刷新素材元数据…'));
        on('btnGc', () => openCleanup());
        on('btnGcRun', () => openCleanup(true));
        on('btnSettings', openSettings);
        for (const item of document.querySelectorAll('[data-settings]')) {
            item.onclick = () => attempt(() => showSettingsPage(item.dataset.settings));
        }
        $('languageSelect').replaceChildren(...i18n.languages.map(({ id, name }) => {
            const option = el('option', name);
            option.value = option.lang = id;
            return option;
        }));
        $('languageSelect').value = i18n.language;
        if (localStorage.getItem('soundbot_language')) desktop.setLanguage(i18n.language);
        $('languageSelect').onchange = event => i18n.setLanguage(event.target.value);
        window.addEventListener('soundbot-language', () => {
            renderJobTray();
            attempt(refreshOpenLibrarySettings);
            desktop.setLanguage(i18n.language);
            $('searchInput').placeholder = t(isLibrary() ? '搜索音效、标签、UCS…' : '筛选工程素材…');
            $('btnFavorite').textContent = state.selected?.favorite ? t('取消收藏') : t('添加到收藏');
            $('languageSelect').value = i18n.language;
            renderLibraryPicker();
            $('editorSourceBadge').textContent = libraryName(state.library);
            renderSortControls();
            renderFilterSummary();
            $('sampleRateInfo').textContent = state.selected?.sample_rate
                ? `${number(state.selected.sample_rate)} Hz · ${state.selected.channels === 1 ? 'Mono' : state.selected.channels ? `${state.selected.channels}ch` : ''}`.replace(/ · $/, '')
                : '';
            updateDragHandle();
            showRange();
            labelInspector();
            $('llmKey').placeholder = aiSettings?.llm?.config?.[$('llmProvider').value]?.has_api_key ? t('已保存密钥') : '';
            if (isLibrary()) updateAssetDetails(state.selected);
            attempt(renderTree);
            renderRows();
            if (isLibrary()) {
                showLibraryEffects();
                attempt(renderAssetGroups);
            } else timeline()?.refreshLabels();
            if ($('ovJobs').classList.contains('show')) renderJobs();
            if ($('ovGc').classList.contains('show') && cleanupData) renderCleanup(cleanupData, true);
            if ($('ovSettings').classList.contains('show') && !$('settings-vst').classList.contains('hidden')) attempt(() => fx()?.settings());
        });
        on('btnOpenLogs', () => desktop.backendStatus.openLogs());
        for (const button of document.querySelectorAll('[data-credit-link]')) {
            button.onclick = () => attempt(() => desktop.openCreditLink(button.dataset.creditLink));
        }
        on('btnSaveAI', () => updateAssistant('save'));
        on('btnTestAI', () => updateAssistant('test'));
        $('llmProvider').onchange = showProvider;
        on('btnPlay', togglePlay);
        on('btnStop', () => { previewRevision++; stop(true); });
        on('btnLoop', () => { state.loop = !state.loop; $('btnLoop').classList.toggle('loop-on', state.loop); });
        const step = direction => {
            if (state.dockEditing) return timeline()?.stepDock(direction);
            if (!isLibrary()) return timeline()?.step(direction);
            const index = state.items.findIndex(item => item.id === state.selected?.id);
            const item = state.items[index + direction];
            if (isLibrary() && item) return select(item, playback.active);
        };
        on('btnPrev', () => step(-1));
        on('btnNext', () => step(1));
        $('volRange').oninput = () => {
            $('volVal').textContent = `${$('volRange').value}%`;
            playback.setVolume(Number($('volRange').value) / 100, state.muted);
        };
        on('btnMute', () => {
            state.muted = !state.muted;
            playback.setVolume(Number($('volRange').value) / 100, state.muted);
            $('volWrap').classList.toggle('muted', state.muted);
        });
        for (const tab of document.querySelectorAll('.insp-tab')) on(tab.id, () => showInspector(tab.id));
        on('aiSend', askAssistant);
        $('aiInput').onkeydown = event => { if (event.key === 'Enter' && !event.isComposing) attempt(askAssistant); };
        document.addEventListener('keydown', event => {
            if (event.code !== 'Space' || event.isComposing) return;
            const target = event.target;
            const textInput = target instanceof HTMLInputElement &&
                ['text', 'search', 'email', 'tel', 'url', 'password', 'number'].includes(target.type);
            if (textInput || target instanceof HTMLTextAreaElement || target.isContentEditable) return;
            // Focused buttons, tabs and switches otherwise consume Space on keyup.
            event.preventDefault();
            event.stopPropagation();
            if (!event.repeat && !event.ctrlKey && !event.altKey && !event.metaKey && !event.shiftKey &&
                !document.querySelector('dialog[open], .overlay.show')) togglePlay();
        }, { capture: true });
        const themes = window.matchMedia('(prefers-color-scheme: light)');
        const applyTheme = theme => {
            localStorage.setItem('soundbot-theme', theme);
            const resolved = theme === 'system' ? (themes.matches ? 'light' : 'dark') : theme;
            document.documentElement.dataset.theme = resolved;
            $('iconSun').style.display = resolved === 'dark' ? '' : 'none';
            $('iconMoon').style.display = resolved === 'light' ? '' : 'none';
            document.querySelectorAll('#themeSeg button').forEach(item => item.classList.toggle('on', item.dataset.t === theme));
            renderRows();
            syncTransport();
        };
        document.querySelectorAll('#themeSeg button').forEach(item => item.onclick = () => applyTheme(item.dataset.t));
        $('btnTheme').onclick = () => applyTheme(document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark');
        themes.onchange = () => { if (localStorage.getItem('soundbot-theme') === 'system') applyTheme('system'); };
        applyTheme(localStorage.getItem('soundbot-theme') || 'system');
        desktop.onMenuEvent(action => {
            const buttons = { 'menu-new-project': 'btnNewLib', 'menu-import-file': 'impFile', 'menu-import-folder': 'impFolder' };
            if (buttons[action]) $(buttons[action]).click();
        });
    }

    window.SoundBotWorkspace = { $, state, api, desktop, playback, route, say, fmt, attempt, el, button, modal,
        confirm, syncTransport, stop, togglePlay, refreshAudition, switchWorkspace, select, locateLibraryItem, openDockEditor, closeDockEditor,
        editorClip, miniCanvas, assetCover, scheduleMiniPeaks, cachedPeaks, switchLibrary, showAutomationPresentation,
        catalogKey, browseCatalog, setFilter, loadItems, renderTree, loadLibraries, libraryName, folderKey, filenameCategoryLabel,
        bindAudioDrag, wholeDrag,
        get draggingAudio() { return Boolean(clipDrag); } };
    document.addEventListener('DOMContentLoaded', () => attempt(async () => {
        if (!desktop) throw new Error('请在 SoundBot 桌面应用中打开');
        bind();
        const runtime = await desktop.runtime.getConfig();
        api.configure(runtime);
        const caps = await desktop.fileImport.getCapabilities();
        for (const [ext, format] of Object.entries(caps.formats || {})) {
            const option = el('option', format.name); option.value = ext.slice(1); $('filterFormat').append(option);
        }
        await loadLibraries(localStorage.getItem('soundbot-library') || 'default');
        window.dispatchEvent(new Event('soundbot-ready'));
        attempt(askAboutDawDirectory);
        const meterTimer = setInterval(() => {
            if (document.hidden && !playback.active) return;
            if (playback.active) syncTransport();
            fx()?.meters(playback.levels());
        }, 45);
        window.addEventListener('beforeunload', () => {
            clearInterval(meterTimer);
            clearRowPool();
            clearArtCache();
            waveform.invalidate($('wave'));
        });
    }));
})();
