/* Shared multi-track session for a selected middleware audio source. */
(() => {
    const ui = window.SoundBotWorkspace;
    const { $, state, api, desktop, playback, route, fmt, say, attempt, el, button, confirm, stop, syncTransport } = ui;
    const { waveform } = window.SoundBotRenderer;
    const fx = window.SoundBotEffects;
    const { t, number, describeError, setText } = window.SoundBotI18n;
    const hosts = Object.freeze({ wwise: 'Wwise', audiomesh: 'AudioMesh', fmod: 'FMOD Studio', cri: 'CRI Atom Craft' });
    const rawSavedHost = localStorage.getItem('soundbot-workbench-host');
    const savedHost = rawSavedHost === 'audivren' ? 'audiomesh' : rawSavedHost;
    let host = Object.hasOwn(hosts, savedHost) ? savedHost : 'wwise';
    let connection;
    let deliveredFile;
    let source;
    let target;
    let activeWorkUnitId = null;
    let tracks = [];
    let selectedTrack;
    let selectedClip;
    let dockSelection;
    let dockItems = [];
    const pendingClips = [];
    let customAssetName = false;
    let dockRequest;
    let dockQueryKey;
    let dockCursor = null;
    let dockNextCursor = null;
    const dockPrevious = [];
    let dockFilterRequest;
    let dockFilters;
    let dockControlsKey;
    let dockRowsDirty = false;
    let dirty = false;
    let busy = false;
    let autoConnecting = false;
    let aapiAutoConnect = true;
    let grid = 0.25;
    let snap = true;
    let autoCrossfade = true;
    let crossfadeCurve = 'equal_power';
    let crossfadeShape = 0;
    let zoom = 1;
    let zoomReference = 8;
    let editingClip = false;
    let panClip;
    const expanded = new Map();
    const filteredExpansion = new Map();
    let previewGeneration = 0;
    let renderedMix;
    const clipRepainters = [];
    let clipRepaintFrame = null;
    function scheduleClipRepaint() {
        if (clipRepaintFrame != null || !clipRepainters.length) return;
        clipRepaintFrame = requestAnimationFrame(() => {
            clipRepaintFrame = null;
            for (const repaint of clipRepainters) repaint();
        });
    }
    const minClip = 0.01;
    const limit = (value, lo, hi) => Math.max(lo, Math.min(hi, value));
    const startAt = time => Math.max(0, snap ? Math.round(time / grid) * grid : time);
    const makeTrack = ({ name, label, number: trackNumber, clips = [] }) => ({
        id: crypto.randomUUID(), name, label, trackNumber, clips, mute: false, solo: false,
        gain: 0, channels: null, effects: fx.create(), crossfades: new Map(), crossfadeShapes: new Map()
    });
    const trackName = track => track.name || t(track.label, { count: track.trackNumber });
    const duration = () => Math.max(0, ...tracks.flatMap(track => track.clips.map(clip => clip.start + clip.duration)));
    const auditionEnd = () => Math.max(duration(), renderedMix?.duration || 0);
    const timelineLength = () => Math.max(8, Math.ceil(duration() + 1));
    const active = () => tracks.find(track => track.id === selectedTrack);
    const countClips = () => tracks.reduce((count, track) => count + track.clips.length, 0);
    const hasLibraryClips = () => Boolean(pendingClips.length || tracks.some(track => track.clips.some(clip => clip.file_id)));
    const newAssetDraft = () => target?.delivery === 'audiomesh_new' || target?.delivery === 'wwise_new';
    const projectSources = () => (connection?.sources || []).filter(item => !item.new);
    const newAssetDestinations = () => (host === 'audiomesh' || host === 'wwise')
        ? (connection?.sources || []).filter(item => item.new) : [];
    const readyWorkUnit = () => {
        const destinations = newAssetDestinations();
        if (!destinations.length) return null;
        return destinations.find(item => item.id === activeWorkUnitId) || destinations[0];
    };

    function deliverReadiness() {
        const solo = tracks.some(track => track.solo && !track.mute);
        const audible = tracks.some(track => !track.mute && (!solo || track.solo) && track.clips.length);
        const missingUnit = Boolean(newAssetDraft() && !newAssetDestinations().some(item => item.id === source?.id));
        const readOnly = Boolean(host === 'audiomesh' && connection && !connection.write);
        const ready = Boolean(dirty && target && !busy && audible && !missingUnit && !readOnly);
        let reason = '';
        if (readOnly) reason = t('Studio 当前为只读权限，请在 Studio 的「自动化与 AAPI」中允许写入后刷新');
        else if (!target) reason = '';
        else if (!audible) reason = t(newAssetDraft() ? '请从下方音效库点击「＋」或拖入音频片段' : '编辑或添加片段后点击交付');
        else if (missingUnit) reason = t(host === 'wwise' ? '请在左侧选择一个目标容器或工作单元' : '请在左侧选择一个目标工作单元');
        else if (!dirty) reason = t('编辑或添加片段后点击交付');
        else if (newAssetDraft()) reason = t(host === 'wwise'
            ? '就绪 · 点击「导入新音频到 Wwise」即可创建 Sound SFX'
            : '就绪 · 点击「交付新素材」即可导入到 AudioMesh');
        return { ready, reason, audible, missingUnit, readOnly };
    }

    function canDeliver() {
        return deliverReadiness().ready;
    }

    function syncDeliveryUI() {
        const readiness = deliverReadiness();
        const aapi = host === 'audiomesh';
        const local = host !== 'wwise';
        const deliverText = t(aapi
            ? (newAssetDraft() ? '交付新素材' : '交付到 AudioMesh')
            : host === 'wwise'
                ? (newAssetDraft() ? '导入新音频到 Wwise' : '渲染并导回 Wwise')
                : '渲染新 WAV');
        const btn = $('btnExportWwise');
        if (btn) {
            btn.textContent = deliverText;
            btn.disabled = !readiness.ready;
            btn.title = readiness.reason || deliverText;
        }
        const badge = $('dawModeBadge');
        if (badge) {
            badge.classList.toggle('hidden', !target);
            badge.classList.toggle('new-asset', newAssetDraft());
            if (target) {
                badge.textContent = t(newAssetDraft() ? '新建素材' : local && !aapi ? '导出 WAV' : '替换音源');
            }
        }
        const status = $('aapiDeliverStatus');
        if (status) {
            status.textContent = readiness.reason;
            status.classList.toggle('ready', readiness.ready);
        }
        const discardBtn = $('btnDiscardDraft');
        if (discardBtn) discardBtn.disabled = busy || !target;
    }

    function assetName() {
        return $('aapiAssetName').value.trim() || 'SoundBot';
    }

    function dirtyState(value) {
        dirty = value;
        desktop?.editingDirty(value);
        $('wwiseWriteState').textContent = value ? t(host === 'wwise' ? '有未写回编辑' : '有未交付编辑') : t('未修改');
        $('aapiAssetName').disabled = busy;
        $('dawTracks').inert = busy;
        if (busy) closeClipMenu();
        $('crossfadeCurve').disabled = busy || !autoCrossfade;
        if (state.workspace === 'wwise') $('rack').parentElement.inert = busy;
        syncDeliveryUI();
    }

    function pause(reset = false) {
        previewGeneration++;
        renderedMix = null;
        $('dawRendered').classList.add('hidden');
        waveform?.invalidate?.($('dawRenderedWave'));
        stop(reset);
    }

    function emptySession() {
        pause(true);
        target = null;
        source = null;
        tracks = [];
        customAssetName = false;
        selectedTrack = selectedClip = panClip = null;
        zoom = 1;
        zoomReference = 8;
        autoCrossfade = true;
        crossfadeCurve = 'equal_power';
        crossfadeShape = 0;
        $('dawTracks').scrollLeft = 0;
        dirtyState(false);
        renderLog();
        render();
    }

    async function discard() {
        if (busy) return false;
        if (dirty && !await confirm(t('丢弃当前中间件会话中的编辑？'))) return false;
        pendingClips.length = 0;
        const previous = source;
        emptySession();
        if (previous && connection) await choose(previous, true);
        return true;
    }

    const objectAliases = { PhysicalFolder: 'Folder', Container: 'ActorMixer' };
    const objectIcons = {
        WorkUnit: 'M4 3h11l5 5v13H4z M15 3v5h5 M8 13h8m-8 4h8',
        Folder: 'M3 6h7l2 3h9v10H3z',
        ActorMixer: 'M5 3v18M12 3v18M19 3v18M3 8h4m3 8h4m3-6h4',
        RandomSequenceContainer: 'M3 6h3c6 0 6 12 12 12h3m-4-4 4 4-4 4M3 18h3m5-6c2-3 4-6 7-6h3m-4-4 4 4-4 4',
        SwitchContainer: 'M3 12h6m0 0 6-6h6m-12 6 6 6h6M18 3l3 3-3 3m0 6 3 3-3 3',
        BlendContainer: 'M3 17c5 0 5-10 9-10s4 10 9 10M3 10c5 0 5 7 9 7s4-7 9-7',
        Sound: 'M3 9h4l5-4v14l-5-4H3z M16 9c2 1 2 5 0 6m3-9c4 3 4 9 0 12',
        AudioFileSource: 'M4 3h10l6 6v12H4z M14 3v6h6 M7 14h2l1-3 3 6 1-3h3'
    };

    function svg(tag, attributes = {}) {
        const node = document.createElementNS('http://www.w3.org/2000/svg', tag);
        for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
        return node;
    }

    function treeLabel(node, label, type, color) {
        type = Object.hasOwn(objectAliases, type) ? objectAliases[type] : type;
        const icon = svg('svg', { viewBox: '0 0 24 24', class: 'wwise-icon', 'aria-hidden': 'true' });
        icon.append(svg('path', { d: Object.hasOwn(objectIcons, type) ? objectIcons[type] : objectIcons.Folder }));
        if (/^#[\da-f]{6}$/i.test(color || '')) icon.style.color = color;
        node.append(icon, el('span', label, 'tree-name'));
    }

    function treeBranch(tree, parts) {
        let level = tree;
        for (const part of parts) {
            if (!level.has(part)) level.set(part, { items: new Map() });
            level = level.get(part).items;
        }
        return level;
    }

    const treeRowHeight = 29;
    let treeRows = [];
    let treeFrame;
    let treeFocus;
    let treeWindow;
    let treeExpansion = expanded;

    function drawTree() {
        const root = $('wwiseTree');
        if (!treeRows.length || !root.clientHeight) return;
        const first = Math.max(0, Math.floor(root.scrollTop / treeRowHeight) - 8);
        const last = Math.min(treeRows.length, first + Math.ceil(root.clientHeight / treeRowHeight) + 16);
        if (treeWindow?.rows === treeRows && treeWindow.first === first && treeWindow.last === last && treeWindow.focus === treeFocus) return;
        treeWindow = { rows: treeRows, first, last, focus: treeFocus };
        const fragment = document.createDocumentFragment();
        const spacer = count => {
            const node = el('div');
            node.style.height = `${count * treeRowHeight}px`;
            node.setAttribute('aria-hidden', 'true');
            fragment.append(node);
        };
        spacer(first);
        for (let index = first; index < last; index++) {
            const row = treeRows[index];
            const { depth, item, path, label, metadata, key, open, hasChildren } = row;
            const node = el('button', null, 'wwise-node');
            node.type = 'button';
            node.dataset.treeIndex = index;
            node.tabIndex = -1;
            node.setAttribute('role', 'treeitem');
            node.setAttribute('aria-level', depth + 1);
            node.style.setProperty('--tree-depth', depth);
            if (depth) {
                const guides = el('span', null, 'wwise-guides');
                guides.setAttribute('aria-hidden', 'true');
                node.append(guides);
            }
            const arrow = el('span', null, 'wwise-disclosure');
            if (hasChildren) {
                arrow.classList.add(open ? 'open' : 'closed');
                node.setAttribute('aria-expanded', String(open));
            }
            node.append(arrow);
            const title = metadata?.unassigned ? t('未归类对象') : metadata?.name || label;
            treeLabel(node, item?.name || title, item ? item.type || 'AudioFileSource' : metadata?.type,
                item?.color || metadata?.color);
            const unitDestination = !item && (host === 'audiomesh' || host === 'wwise') && metadata?.id
                ? newAssetDestinations().find(dest => dest.id === `new:${metadata.id}`) : null;
            if (item) {
                node.setAttribute('aria-selected', String(source?.id === item.id));
                node.classList.toggle('sel', source?.id === item.id);
            } else if (unitDestination) {
                const isDraftTarget = newAssetDraft() && source?.id === unitDestination.id;
                node.classList.toggle('draft-target', isDraftTarget);
                node.setAttribute('aria-selected', String(isDraftTarget));
            }
            node.title = path;
            node.onfocus = () => { treeFocus = index; };
            node.onclick = () => {
                treeFocus = index;
                if (item) attempt(() => choose(item));
                else {
                    if (unitDestination) {
                        activeWorkUnitId = unitDestination.id;
                        if (!hasChildren) {
                            attempt(() => choose(unitDestination));
                            return;
                        }
                        syncDockControls();
                    }
                    if (hasChildren) {
                        treeExpansion.set(key, !open);
                        renderTree();
                    }
                }
            };
            if (unitDestination) {
                const rowWrap = el('div', null, 'wwise-row');
                const addLabel = t(host === 'wwise' ? '在此节点新增音频' : '在此工作单元新建素材');
                const quickNew = button('＋', () => {
                    activeWorkUnitId = unitDestination.id;
                    return choose(unitDestination);
                }, 'wwise-node-add');
                quickNew.title = addLabel;
                quickNew.setAttribute('aria-label', `${addLabel} · ${title}`);
                rowWrap.append(node, quickNew);
                fragment.append(rowWrap);
            } else {
                fragment.append(node);
            }
        }
        spacer(treeRows.length - last);
        if (connection?.truncated && last === treeRows.length) fragment.append(
            el('p', t('素材目录超出扫描上限，请选择更具体的素材目录。'), 'wwise-tree-note'));
        const focused = root.contains(document.activeElement)
            && document.activeElement !== root
            && document.activeElement?.matches?.(':focus-visible');
        const offset = root.scrollTop;
        root.replaceChildren(fragment);
        root.scrollTop = offset;
        if (focused) {
            const next = root.querySelector(`[data-tree-index="${treeFocus}"]`);
            (next || root).focus({ preventScroll: true });
        }
    }

    function renderTree() {
        const root = $('wwiseTree');
        const query = $('wwiseFilter').value.trim().toLowerCase();
        const objects = connection?.objects || {};
        const tree = new Map();
        const separator = host === 'wwise' ? '\\' : '/';
        const prefix = host === 'wwise' ? separator : '';
        const focusKey = treeRows[treeFocus]?.key;
        treeExpansion = query ? filteredExpansion : expanded;
        for (const [path, node] of Object.entries(objects)) {
            if (node.type !== 'Sound' && (path.toLowerCase().includes(query)
                || String(node.name || '').toLowerCase().includes(query)
                || (node.unassigned && t('未归类对象').toLowerCase().includes(query)))) {
                treeBranch(tree, path.split(separator).filter(Boolean));
            }
        }
        for (const item of projectSources()) {
            const parts = (item.path || '').split(separator).filter(Boolean);
            const branch = objects[prefix + parts.slice(0, -1).join(separator)];
            if (!(item.path || item.name).toLowerCase().includes(query)
                && !(branch?.unassigned && t('未归类对象').toLowerCase().includes(query))) continue;
            treeBranch(tree, parts.slice(0, -1)).set(item.id, { item });
        }
        treeRows = [];
        function flatten(entries, parents = []) {
            for (const [label, node] of entries) {
                const depth = parents.length;
                if (node.item) {
                    treeRows.push({ depth, item: node.item, key: node.item.id, path: node.item.path });
                    continue;
                }
                const parts = [...parents, label];
                const path = prefix + parts.join(separator);
                const metadata = objects[path];
                const key = metadata?.id || path;
                const hasChildren = node.items.size > 0;
                const open = hasChildren && (treeExpansion.get(key) ?? (Boolean(query) || depth < 2));
                treeRows.push({ depth, path, label, metadata, key, hasChildren, open });
                if (open) flatten(node.items, parts);
            }
        }
        flatten(tree);
        treeFocus = Math.max(0, treeRows.findIndex(row => row.key === focusKey));
        if (treeRows.length) {
            root.scrollTop = Math.min(root.scrollTop, Math.max(0, treeRows.length * treeRowHeight - root.clientHeight));
            drawTree();
        } else if (connection && (host === 'audiomesh' || host === 'wwise') && newAssetDestinations().length) {
            const dest = newAssetDestinations()[0];
            const wrap = el('div', null, 'wwise-tree-note');
            const action = button(`＋ ${t(host === 'wwise' ? '新增音频' : '新建素材')}`, () => choose(dest), 'ghost-btn');
            action.disabled = busy;
            wrap.append(action);
            root.replaceChildren(wrap);
        } else {
            root.replaceChildren(el('div', connection
                ? t(host === 'wwise' ? '没有匹配的 Sound SFX 源' : '没有匹配的工程音频源')
                : t(host === 'wwise' ? '连接后显示当前工程的 Sound SFX 源' : '打开工程后显示素材目录中的音频'), 'wwise-tree-note'));
        }
    }

    function bindTree() {
        const root = $('wwiseTree');
        root.onscroll = () => {
            if (treeFrame != null) return;
            treeFrame = requestAnimationFrame(() => {
                treeFrame = null;
                drawTree();
            });
        };
        new ResizeObserver(drawTree).observe(root);
        root.onfocus = () => {
            const index = Math.min(treeRows.length - 1, Math.max(0, Math.floor(root.scrollTop / treeRowHeight)));
            if (index >= 0) {
                const row = root.querySelector(`[data-tree-index="${index}"]`);
                if (row) { treeFocus = index; row.focus({ preventScroll: true }); }
            }
        };
        root.onkeydown = event => {
            const row = treeRows[treeFocus];
            if (!row) return;
            let next = treeFocus;
            if (event.key === 'ArrowDown') next++;
            else if (event.key === 'ArrowUp') next--;
            else if (event.key === 'Home') next = 0;
            else if (event.key === 'End') next = treeRows.length - 1;
            else if (event.key === 'ArrowRight' && row.hasChildren) {
                if (row.open) next++;
                else { treeExpansion.set(row.key, true); renderTree(); }
            } else if (event.key === 'ArrowLeft') {
                if (row.open) { treeExpansion.set(row.key, false); renderTree(); }
                else while (next > 0 && treeRows[next].depth >= row.depth) next--;
            } else return;
            event.preventDefault();
            treeFocus = limit(next, 0, treeRows.length - 1);
            const y = treeFocus * treeRowHeight;
            if (y < root.scrollTop) root.scrollTop = y;
            else if (y + treeRowHeight > root.scrollTop + root.clientHeight) {
                root.scrollTop = y + treeRowHeight - root.clientHeight;
            }
            drawTree();
            root.querySelector(`[data-tree-index="${treeFocus}"]`)?.focus({ preventScroll: true });
        };
    }

    function syncDockQuickAdd() {
        if (typeof document === 'undefined') return;
        const canQuickAdd = Boolean((target || readyWorkUnit()) && !busy);
        document.querySelectorAll('#miniRows .mini-quick-add').forEach((btn, index) => {
            const item = dockItems[index];
            btn.disabled = !item?.duration || item.missing || !canQuickAdd;
        });
    }

    function syncDockControls() {
        const track = active();
        const autoDraftUnit = !target ? readyWorkUnit() : null;
        const canInsertNow = Boolean((target && track) || autoDraftUnit);
        const usableDock = Boolean(dockSelection?.duration && !dockSelection.missing);
        $('miniTarget').textContent = track ? `${t('当前轨道')} · ${trackName(track)}`
            : autoDraftUnit ? `${t('目标工作单元')} · ${autoDraftUnit.workUnitPath || autoDraftUnit.name}`
                : t('选择音频源后添加轨道');
        $('btnMiniInsert').disabled = !usableDock || !canInsertNow || busy;
        if ($('btnEditorInsert')) $('btnEditorInsert').disabled = !canInsertNow || busy;
        syncDockQuickAdd();
    }

    function renderHostLabels() {
        const local = host !== 'wwise';
        const name = hosts[host];
        for (const id of ['middlewareHost', 'middlewareSettingsHost']) {
            $(id).value = host;
            $(id).disabled = busy;
        }
        $('waapiSettings').classList.toggle('hidden', local);
        const aapi = host === 'audiomesh';
        $('aapiConnection').classList.toggle('hidden', !aapi || !!connection);
        $('aapiDelivery').classList.toggle('hidden', !newAssetDraft());
        $('btnChooseHostProject').classList.toggle('hidden', !local || aapi);
        $('btnChooseHostProject').disabled = busy;
        $('btnConnectInline').disabled = $('btnWwiseConnect').disabled = busy;
        $('middlewareTreeTitle').textContent = t('{host} · 工程浏览器', { host: name });
        const open = aapi ? t('连接 AudioMesh') : local ? t('打开工程…') : t('连接 Wwise');
        $('btnConnectInline').textContent = connection ? t('刷新') : (aapi || !local ? t('连接') : open);
        $('btnConnectInline').title = connection ? t('刷新工程') : open;
        $('btnWwiseConnect').textContent = connection ? t(local && !aapi ? '关闭工程' : '断开连接') : open;
        $('wwiseConnText').textContent = connection ? `${t(local ? '工程已打开' : '已连接')} · ${connection.project.name}`
            : t(aapi && aapiAutoConnect ? '等待 AudioMesh Studio…' : local ? '未打开工程' : 'WAAPI 未连接');
        $('wwiseConnDot').classList.toggle('off', !connection);
        $('inspWaapiState').textContent = connection ? name : t('未连接');
        $('middlewareSetupHint').textContent = t(aapi ? 'SoundBot 会自动连接同一账户下运行的 Studio。可在 Studio 的「自动化与 AAPI」中查看接入请求。' : local
            ? '选择工程文件及宿主设置中实际使用的素材目录。'
            : '在 Wwise 中开启本机 WAAPI，并打开要编辑的工程。');
        $('middlewareDeliveryMode').textContent = t(aapi ? '导入新素材或替换现有源' : local ? '渲染为新 WAV，交由宿主导入' : '新增 Sound SFX 或替换源 WAV · 保留对象与引用');
        $('middlewareRecoveryPolicy').textContent = t(aapi ? '在 Studio 撤销或保存交付' : local ? '原始素材和工程文件保持不变' : '替换前备份原文件 · 新增直接导入 Originals');
        syncDeliveryUI();
    }

    function renderLog(render) {
        setText($('middlewareLogText'), render || (() => t(host === 'audiomesh'
            ? '点击左侧工作单元「＋」新建素材，或选择已有素材替换音源。' : host === 'wwise'
                ? '点击左侧容器「＋」新增 Sound SFX 音频，或选择已有音频源替换源 WAV。'
                : '多轨修改只保存在会话中。渲染后请在宿主中导入新素材。')));
        $('btnRevealMiddlewareFile').classList.toggle('hidden', !deliveredFile);
    }

    function handleAapiError(error) {
        if (host !== 'audiomesh') return;
        const code = error?.code || error?.message;
        if (code === 'SESSION_REVOKED' || code === 'AAPI_ACCESS_REVOKED') {
            if (code === 'AAPI_ACCESS_REVOKED') aapiAutoConnect = false;
            connection = null;
            emptySession();
            renderTree();
        }
    }

    function connectAapiWhenAvailable() {
        if (document.hidden) return;
        if (host === 'audiomesh' && state.workspace === 'wwise' && aapiAutoConnect
            && !connection && !busy && !autoConnecting && !dirty && !$('aapiManualConnection').open) {
            attempt(() => connect(false, true));
        }
    }

    async function connect(pick = false, automatic = false) {
        if (!pick && !automatic && (host === 'audiomesh' || host === 'wwise') && newAssetDraft()) return refreshAudioMeshDraft();
        if (automatic) {
            if (busy || autoConnecting || connection || dirty || host !== 'audiomesh') return;
            autoConnecting = true;
            try {
                let result;
                try {
                    result = await desktop.desktopMedia('connect', { host, pick: false, url: '', accessToken: '' });
                } catch (error) {
                    const code = error?.code || error?.message;
                    if (code === 'AAPI_STUDIO_UNAVAILABLE' || code === 'AAPI_CONNECTION_FAILED') return;
                    aapiAutoConnect = false;
                    renderHostLabels();
                    if (code === 'AAPI_ACCESS_REVOKED') throw new Error('Studio 已撤销 SoundBot 的接入权限。');
                    throw error;
                }
                if (!result || host !== 'audiomesh' || connection) return;
                expanded.clear();
                connection = result;
                $('aapiUrl').value = result.endpoint;
                $('aapiToken').value = '';
                deliveredFile = null;
                emptySession();
                renderTree();
                renderHostLabels();
                dirtyState(dirty);
            } finally {
                autoConnecting = false;
            }
            return;
        }
        if (busy || (dirty && !await confirm(t('重新打开工程会丢弃当前中间件会话。继续？')))) return;
        busy = true;
        dirtyState(dirty);
        renderHostLabels();
        $('wwiseConnText').textContent = t(host === 'wwise' ? '正在连接 WAAPI…' : '正在打开工程…');
        try {
            const settings = host === 'audiomesh'
                ? { url: $('aapiUrl').value.trim(), accessToken: $('aapiToken').value.trim() }
                : { url: $('waapiUrl').value.trim() };
            let result;
            try {
                result = await desktop.desktopMedia('connect', { host, pick, ...settings });
            } catch (error) {
                const messages = {
                    AAPI_STUDIO_UNAVAILABLE: '无法连接 Studio，请确认它已打开且 AAPI 已开启。',
                    AAPI_ACCESS_REVOKED: 'Studio 已撤销 SoundBot 的接入权限。',
                    AAPI_CONNECTION_FAILED: '无法连接 Studio，请确认它已打开且 AAPI 已开启。',
                    SESSION_REVOKED: 'Studio 工程会话已结束，请重新连接。',
                };
                const code = Object.hasOwn(messages, error?.code) ? error.code : error?.message;
                if (host !== 'audiomesh') throw error;
                if (code === 'AAPI_ACCESS_REVOKED') aapiAutoConnect = false;
                if (!Object.hasOwn(messages, code)) throw error;
                if (code === 'SESSION_REVOKED' || code === 'AAPI_ACCESS_REVOKED') {
                    connection = null;
                    emptySession();
                    renderTree();
                }
                throw new Error(messages[code]);
            }
            if (!result) return;
            if (connection?.project?.path !== result.project?.path || connection?.project?.id !== result.project?.id) expanded.clear();
            connection = result;
            if (host === 'audiomesh') {
                $('aapiUrl').value = result.endpoint;
                $('aapiToken').value = '';
            }
            if (host === 'wwise') localStorage.setItem('soundbot-waapi', $('waapiUrl').value.trim());
            deliveredFile = null;
            emptySession();
            renderTree();
        } finally {
            busy = false;
            renderHostLabels();
            dirtyState(dirty);
        }
        const sources = projectSources();
        if (host !== 'audiomesh' && pendingClips.length && sources.length === 1) await choose(sources[0], true);
    }

    async function refreshAudioMeshDraft() {
        if (busy) return;
        busy = true;
        renderHostLabels();
        dirtyState(dirty);
        try {
            connection = await desktop.desktopMedia('refresh-middleware');
            const updated = connection.sources.find(item => item.id === source?.id);
            if (updated) {
                source = updated;
                target = { ...target, project: connection.project };
            } else {
                source = null;
                target = null;
            }
            if (activeWorkUnitId && !newAssetDestinations().some(item => item.id === activeWorkUnitId)) {
                activeWorkUnitId = null;
            }
            renderTree();
            render();
            renderLog(!updated ? () => t(host === 'wwise' ? '请在左侧选择一个目标容器或工作单元' : '请在左侧选择一个目标工作单元')
                : host === 'wwise' || connection.write ? undefined : () => t('AudioMesh 授予了只读权限，无法交付素材。'));
        } catch (error) {
            handleAapiError(error);
            renderLog(() => describeError(error));
            throw error;
        } finally {
            busy = false;
            renderHostLabels();
            dirtyState(dirty);
        }
    }

    async function disconnect(nextHost = host) {
        if (busy || (dirty && !await confirm(t('关闭工程会丢弃当前中间件会话。继续？')))) {
            renderHostLabels();
            return;
        }
        busy = true;
        dirtyState(dirty);
        renderHostLabels();
        try {
            if (connection) await desktop.desktopMedia('disconnect');
            if (host === 'audiomesh') {
                $('aapiToken').value = '';
                $('aapiUrl').value = '';
            }
            connection = null;
            activeWorkUnitId = null;
            expanded.clear();
            filteredExpansion.clear();
            dockFilters = null;
            if (nextHost === host) pendingClips.length = 0;
            deliveredFile = null;
            aapiAutoConnect = nextHost !== host;
            host = nextHost;
            $('wwiseFilter').value = '';
            if (state.workspace === 'wwise') $('searchInput').value = '';
            localStorage.setItem('soundbot-workbench-host', host);
            emptySession();
            renderTree();
        } finally {
            busy = false;
            renderHostLabels();
            dirtyState(dirty);
        }
        connectAapiWhenAvailable();
    }

    async function choose(item, force = false) {
        if (busy || (!force && source?.id === item.id)) return;
        const moveDraft = newAssetDraft() && item.new;
        if (!force && !moveDraft && dirty && !await confirm(t('切换音频源会丢弃当前编辑。继续？'))) return;
        ui.closeDockEditor();
        pause(true);
        busy = true;
        renderHostLabels();
        try {
            const selected = await desktop.desktopMedia('select', { id: item.id });
            if (selected.connection) connection = selected.connection;
            target = selected;
            source = connection?.sources?.find(entry => entry.id === item.id) || item;
            if (newAssetDraft()) {
                activeWorkUnitId = item.id;
                if (!moveDraft) {
                    $('aapiAssetName').value = '';
                    customAssetName = false;
                    tracks = [makeTrack({ label: '轨道 {count}', number: 1 })];
                    selectedTrack = tracks[0].id;
                    selectedClip = panClip = null;
                    zoom = 1;
                    zoomReference = 8;
                    autoCrossfade = true;
                    crossfadeCurve = 'equal_power';
                    crossfadeShape = 0;
                    $('dawTracks').scrollLeft = 0;
                    dirtyState(false);
                }
                addPendingToDraft();
                renderTree();
                render();
                if (!countClips() && $('bottomStage')?.classList?.contains?.('dock-collapsed')) {
                    $('btnMiniClose')?.click?.();
                }
                renderLog(host === 'wwise' || connection.write ? undefined : () => t('AudioMesh 授予了只读权限，无法交付素材。'));
                return;
            }
            const mainClip = { id: crypto.randomUUID(), name: selected.name, middleware_token: selected.token,
                duration: selected.duration, maxDuration: selected.duration, offset: 0, start: 0,
                gain: 0, fade_in: 0, fade_out: 0, fade_in_shape: 0, fade_out_shape: 0 };
            tracks = [makeTrack({ label: '主源', clips: [mainClip] })];
            zoom = 1;
            zoomReference = timelineLength();
            autoCrossfade = true;
            crossfadeCurve = 'equal_power';
            crossfadeShape = 0;
            $('dawTracks').scrollLeft = 0;
            selectedTrack = tracks[0].id;
            selectedClip = mainClip.id;
            dirtyState(false);
            renderTree();
            render();
            if (host !== 'audiomesh' && pendingClips.length) {
                const { clip, item: libraryItem } = pendingClips.shift();
                addClip(clip, libraryItem, true, 0);
            }
            const token = target.token;
            api.get(`/api/v1/middleware/selection/${encodeURIComponent(token)}/waveform`).then(data => {
                if (target?.token !== token) return;
                mainClip.peaks = data.peaks;
                mainClip.channelPeaks = data.channel_peaks || null;
                render();
            }).catch(error => {
                if (target?.token === token && selected.delivery === 'audiomesh_replace') renderLog(() => describeError(error));
            });
        } catch (error) {
            handleAapiError(error);
            if (host === 'audiomesh') renderLog(() => describeError(error));
            throw error;
        } finally {
            busy = false;
            renderHostLabels();
            dirtyState(dirty);
        }
    }

    const curves = {
        linear: ['线性', x => x],
        equal_power: ['等功率', x => Math.sin(x * Math.PI / 2)],
        ease_in: ['缓起', x => x * x],
        ease_out: ['缓收', x => x * (2 - x)],
        smooth: ['S 曲线', x => x * x * (3 - 2 * x)]
    };

    function evalCurve(name, x, shape = 0) {
        const fn = curves[name]?.[1] || curves.linear[1];
        const base = limit(fn(limit(x, 0, 1)), 0, 1);
        if (!Number.isFinite(shape) || Math.abs(shape) < 1e-6) return base;
        return Math.pow(base, Math.pow(4, -limit(shape, -1, 1)));
    }

    function evalCrossfadeOut(name, x, shape = 0) {
        const activeShape = Number.isFinite(shape) && Math.abs(shape) >= 1e-6 ? limit(shape, -1, 1) : 0;
        if (name === 'equal_power' || activeShape !== 0) {
            return evalCurve(name, 1 - x, activeShape);
        }
        return 1 - evalCurve(name, x, 0);
    }

    function shapeFromMidY(name, midY) {
        const base = limit((curves[name]?.[1] || curves.linear[1])(0.5), 0.02, 0.98);
        const y = limit(midY, 0.03, 0.97);
        const exponent = Math.log(y) / Math.log(base);
        if (!Number.isFinite(exponent) || exponent <= 0) return 0;
        const raw = -Math.log(exponent) / Math.log(4);
        return Math.abs(raw) < 0.03 ? 0 : limit(Math.round(raw * 100) / 100, -1, 1);
    }

    const formatShape = shape => {
        const pct = Math.round((Number(shape) || 0) * 100);
        return pct > 0 ? `+${pct}%` : `${pct}%`;
    };

    function curveLine(fn) {
        return Array.from({ length: 49 }, (_, i) => {
            const x = i / 48;
            return `${i ? 'L' : 'M'}${(x * 100).toFixed(2)} ${((1 - fn(x)) * 40).toFixed(2)}`;
        }).join(' ');
    }

    function curveGraphic(className, paths) {
        const graph = svg('svg', { viewBox: '0 0 100 40', preserveAspectRatio: 'none',
            class: className, 'aria-hidden': 'true' });
        graph.append(...paths.map(d => svg('path', { d, 'vector-effect': 'non-scaling-stroke' })));
        return graph;
    }

    function curveMiniPreview(curveKey, mode = 'fade_in', shape = 0) {
        const graphic = svg('svg', { viewBox: '0 0 32 20', 'aria-hidden': 'true' });
        const build = fn => Array.from({ length: 17 }, (_, i) => {
            const x = i / 16;
            return `${i ? 'L' : 'M'}${(2 + x * 28).toFixed(2)} ${(18 - fn(x) * 16).toFixed(2)}`;
        }).join(' ');
        if (mode === 'crossfade') {
            graphic.append(
                svg('path', { d: build(x => evalCurve(curveKey, x, shape)) }),
                svg('path', { d: build(x => evalCrossfadeOut(curveKey, x, shape)), class: 'curve-alt' })
            );
        } else if (mode === 'fade_out') {
            graphic.append(svg('path', { d: build(x => evalCurve(curveKey, 1 - x, shape)) }));
        } else {
            graphic.append(svg('path', { d: build(x => evalCurve(curveKey, x, shape)) }));
        }
        return graphic;
    }

    function crossfadeBadgeIcon() {
        const graphic = svg('svg', { viewBox: '0 0 16 12', 'aria-hidden': 'true' });
        graphic.append(
            svg('path', { d: 'M1.5 10 C6 10 10 2 14.5 2', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.6', 'stroke-linecap': 'round' }),
            svg('path', { d: 'M1.5 2 C6 2 10 10 14.5 10', fill: 'none', stroke: 'currentColor', 'stroke-width': '1.4', 'stroke-linecap': 'round', opacity: '0.6' })
        );
        return graphic;
    }

    function panLine(points) {
        if (!points.length) return 'M0 20 L100 20';
        const y = pan => (1 + pan) * 20;
        return `M0 ${y(points[0][1])} ${points.map(([x, value]) => `L${x * 100} ${y(value)}`).join(' ')} L100 ${y(points.at(-1)[1])}`;
    }

    function closeClipMenu() {
        const menu = $('clipMenu');
        if (!menu.hidden) menu.hidden = true;
    }

    function showClipMenu(event, anchor, label, options) {
        event.preventDefault();
        event.stopPropagation();
        const menu = $('clipMenu');
        menu.setAttribute('aria-label', t(label));
        const controls = [];
        for (const section of options) {
            if (section.label) controls.push(el('div', t(section.label), 'clip-menu-label'));
            for (const item of section.items) {
                const action = button(t(item.label), () => {
                    closeClipMenu();
                    item.run();
                }, 'eq-menu-item');
                action.setAttribute('role', item.checked == null ? 'menuitem' : 'menuitemradio');
                if (item.checked != null) action.setAttribute('aria-checked', String(item.checked));
                if (item.danger) action.classList.add('clip-menu-danger');
                action.disabled = Boolean(item.disabled);
                controls.push(action);
            }
        }
        menu.replaceChildren(...controls);
        menu.hidden = false;
        const bounds = anchor.getBoundingClientRect();
        menu.style.left = `${Math.max(8, Math.min(event.clientX || bounds.left, innerWidth - menu.offsetWidth - 8))}px`;
        menu.style.top = `${Math.max(8, Math.min(event.clientY || bounds.bottom, innerHeight - menu.offsetHeight - 8))}px`;
        const items = controls.filter(node => node.tagName === 'BUTTON' && !node.disabled);
        items[0]?.focus({ preventScroll: true });
        menu.onkeydown = key => {
            if (key.key === 'Escape' || key.key === 'Tab') {
                closeClipMenu();
                anchor.focus({ preventScroll: true });
                if (key.key === 'Escape') key.preventDefault();
            } else if (['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(key.key) && items.length) {
                key.preventDefault();
                const index = items.indexOf(document.activeElement);
                const next = key.key === 'Home' ? 0 : key.key === 'End' ? items.length - 1 :
                    (index + (key.key === 'ArrowDown' ? 1 : items.length - 1)) % items.length;
                items[next].focus({ preventScroll: true });
            }
        };
    }

    function editClip(action) {
        pause();
        action();
        dirtyState(true);
        render();
    }

    function curveOptions(selected, apply) {
        return Object.entries(curves).map(([value, [label]]) => ({
            label, checked: value === selected, run: () => editClip(() => apply(value))
        }));
    }

    function positionClipMenu(menu, event, anchor) {
        const bounds = anchor.getBoundingClientRect();
        const x = event?.clientX || bounds.left;
        const y = event?.clientY || bounds.bottom + 4;
        menu.style.left = `${Math.max(8, Math.min(x, innerWidth - menu.offsetWidth - 8))}px`;
        menu.style.top = `${Math.max(8, Math.min(y, innerHeight - menu.offsetHeight - 8))}px`;
    }

    function showCurvePopover(event, anchor, config) {
        if (event) {
            event.preventDefault();
            event.stopPropagation();
        }
        const menu = $('clipMenu');
        menu.setAttribute('aria-label', t(config.title));
        const root = el('div', null, 'curve-popover');
        const head = el('div', null, 'curve-popover-head');
        const sub = el('span', '', 'curve-popover-sub');
        head.append(el('span', t(config.title)), sub);
        const grid = el('div', null, 'curve-grid');
        grid.setAttribute('role', 'radiogroup');
        const cards = new Map();
        for (const [key, [label]] of Object.entries(curves)) {
            const card = button(null, () => {
                config.onSelectCurve(key);
                syncPopover();
            }, 'curve-card');
            card.setAttribute('role', 'menuitemradio');
            card.title = t(label);
            card.append(curveMiniPreview(key, config.mode, 0), el('span', t(label)));
            cards.set(key, card);
            grid.append(card);
        }
        const sliderRow = el('div', null, 'curve-slider-row');
        const sliderHead = el('div', null, 'curve-slider-head');
        const valText = el('span', '0%', 'curve-slider-val');
        const resetBtn = button(t('重置'), () => {
            config.onChangeShape(0);
            syncPopover();
        }, 'curve-slider-reset');
        sliderHead.append(el('span', t('曲线弧度')), valText, resetBtn);
        const slider = el('input');
        Object.assign(slider, { type: 'range', min: '-100', max: '100', step: '2' });
        slider.setAttribute('aria-label', t('曲线弧度'));
        slider.oninput = () => {
            const raw = Number(slider.value) / 100;
            const snapped = Math.abs(raw) < 0.04 ? 0 : limit(raw, -1, 1);
            config.onChangeShape(snapped);
            syncPopover();
        };
        sliderRow.append(sliderHead, slider);
        const actionsRow = el('div', null, 'curve-popover-actions');
        const actionButtons = (config.actions || []).map(item => {
            const btn = button(t(item.label), () => {
                item.run();
                if (item.close !== false) closeClipMenu();
                else syncPopover();
            }, `ghost-btn${item.danger ? ' clip-menu-danger' : ''}`);
            return { item, btn };
        });
        for (const { btn } of actionButtons) actionsRow.append(btn);
        const syncPopover = () => {
            const stateInfo = config.getState();
            sub.textContent = stateInfo.subtitle || '';
            const shape = Number(stateInfo.shape) || 0;
            const disabled = Boolean(stateInfo.disabled);
            slider.disabled = disabled;
            slider.value = String(Math.round(shape * 100));
            valText.textContent = formatShape(shape);
            resetBtn.disabled = disabled || Math.abs(shape) < 0.01;
            for (const [key, card] of cards) {
                const active = !disabled && stateInfo.curve === key;
                card.setAttribute('aria-checked', String(active));
                const oldSvg = card.querySelector('svg');
                if (oldSvg) oldSvg.replaceWith(curveMiniPreview(key, config.mode, active ? shape : 0));
            }
            for (const { item, btn } of actionButtons) {
                btn.disabled = Boolean(item.isDisabled?.(stateInfo));
                if (item.isActive) btn.classList.toggle('on', Boolean(item.isActive(stateInfo)));
                if (item.getLabel) btn.textContent = t(item.getLabel(stateInfo));
            }
        };
        root.append(head, grid, sliderRow);
        if (actionButtons.length) root.append(actionsRow);
        menu.replaceChildren(root);
        menu.hidden = false;
        syncPopover();
        positionClipMenu(menu, event, anchor);
        const selectedCard = cards.get(config.getState().curve) || cards.get('linear');
        selectedCard?.focus({ preventScroll: true });
        menu.onkeydown = key => {
            if (key.key === 'Escape') {
                key.preventDefault();
                closeClipMenu();
                anchor.focus({ preventScroll: true });
            }
        };
    }

    function fadeMenu(event, anchor, clip, field, refreshLive) {
        if (busy) return;
        const curveKey = `${field}_curve`;
        const shapeKey = `${field}_shape`;
        const updateLive = () => {
            pause();
            dirtyState(true);
            if (refreshLive) refreshLive();
            else render();
        };
        showCurvePopover(event, anchor, {
            title: field === 'fade_in' ? '淡入曲线' : '淡出曲线',
            mode: field,
            getState: () => ({
                curve: clip[curveKey] || 'linear',
                shape: clip[shapeKey] || 0,
                disabled: false,
                subtitle: `${number(clip[field] || 0, { maximumFractionDigits: 2 })}s`
            }),
            onSelectCurve: value => {
                clip[curveKey] = value;
                if (!(clip[field] > 0)) clip[field] = Math.min(0.2, clip.duration / 3);
                updateLive();
            },
            onChangeShape: shape => {
                clip[shapeKey] = shape;
                if (!(clip[field] > 0)) clip[field] = Math.min(0.2, clip.duration / 3);
                updateLive();
            },
            actions: [{
                label: '清除淡化',
                isDisabled: () => !(clip[field] > 0),
                run: () => {
                    clip[field] = 0;
                    clip[shapeKey] = 0;
                    updateLive();
                }
            }]
        });
    }

    function clipMenu(event, node, clip, track) {
        if (busy) return;
        selectedTrack = track.id;
        selectedClip = clip.id;
        renderControls();
        showClipMenu(event, node, '剪辑操作', [
            { items: [
                { label: '声像曲线', checked: panClip === clip.id, disabled: target?.channels !== 2, run: () => {
                    panClip = panClip === clip.id ? null : clip.id;
                    render();
                } },
                { label: '清除声像曲线', disabled: !clip.pan?.length, run: () => editClip(() => { clip.pan = []; }) }
            ] },
            { label: '淡入曲线', items: curveOptions(clip.fade_in_curve || 'linear', value => {
                clip.fade_in_curve = value;
                clip.fade_in ||= Math.min(0.15, clip.duration / 3);
            }) },
            { label: '淡出曲线', items: curveOptions(clip.fade_out_curve || 'linear', value => {
                clip.fade_out_curve = value;
                clip.fade_out ||= Math.min(0.15, clip.duration / 3);
            }) },
            { items: [
                { label: '清除淡化', disabled: !(clip.fade_in || clip.fade_out),
                    run: () => editClip(() => { clip.fade_in = clip.fade_out = clip.fade_in_shape = clip.fade_out_shape = 0; }) },
                { label: '移除剪辑', danger: true, run: removeClip }
            ] }
        ]);
    }

    function clipPanEditor(clip, node) {
        const editable = panClip === clip.id && target?.channels === 2;
        const graph = el('div', null, `clip-pan-layer${editable ? ' editing' : ''}`);
        const curves = curveGraphic('clip-pan', ['M0 20H100', panLine(clip.pan || [])]);
        curves.firstChild.classList.add('clip-pan-center');
        graph.append(curves);
        if (!editable) return graph;
        const markers = el('div', null, 'clip-pan-markers');
        graph.append(markers, el('span', 'L', 'clip-pan-left'), el('span', 'R', 'clip-pan-right'));
        graph.title = t('在波形上添加或拖动声像点');
        graph.setAttribute('role', 'group');
        graph.setAttribute('aria-label', t('声像曲线'));
        let gesture;
        const paint = () => {
            const points = clip.pan || [];
            curves.lastChild.setAttribute('d', panLine(points));
            while (markers.children.length > points.length) markers.lastChild.remove();
            for (let index = markers.children.length; index < points.length; index++) {
                const marker = button('', () => {}, 'clip-pan-node');
                marker.dataset.panIndex = index;
                marker.setAttribute('aria-label', t('声像点 {count}', { count: index + 1 }));
                markers.append(marker);
            }
            points.forEach(([x, y], index) => {
                const marker = markers.children[index];
                marker.style.left = `${x * 100}%`;
                marker.style.top = `${(y + 1) * 50}%`;
                marker.title = y === 0 ? 'C' : `${y < 0 ? 'L' : 'R'} ${Math.round(Math.abs(y) * 100)}%`;
            });
        };
        const pointer = event => {
            const box = markers.getBoundingClientRect();
            return [limit((event.clientX - box.left) / Math.max(box.width, 1), 0, 1),
                limit((event.clientY - box.top) / Math.max(box.height, 1) * 2 - 1, -1, 1)];
        };
        const move = (index, x, y) => {
            const points = clip.pan;
            const low = index ? points[index - 1][0] + 0.001 : 0;
            const high = index + 1 < points.length ? points[index + 1][0] - 0.001 : 1;
            points[index] = [limit(x, low, high), Math.abs(y) < 0.035 ? 0 : limit(y, -1, 1)];
            paint();
        };
        graph.onpointerdown = event => {
            event.stopPropagation();
            if (event.button !== 0 || busy || gesture) return;
            event.preventDefault();
            const before = (clip.pan || []).map(point => [...point]);
            const [x, y] = pointer(event);
            const marker = event.target.closest('.clip-pan-node');
            marker?.focus({ preventScroll: true });
            let index = marker ? Number(marker.dataset.panIndex) : before.findIndex(point => Math.abs(point[0] - x) < 0.002);
            if (index < 0) {
                if (before.length >= 32) return;
                clip.pan = [...before, [x, y]].sort((a, b) => a[0] - b[0]);
                index = clip.pan.findIndex(point => point[0] === x);
            }
            gesture = { index, before, id: event.pointerId, changed: !marker && clip.pan.length !== before.length };
            pause();
            editingClip = true;
            node.classList.add('editing-envelope');
            graph.setPointerCapture(event.pointerId);
            paint();
        };
        graph.onpointermove = event => {
            if (event.pointerId !== gesture?.id) return;
            gesture.changed = true;
            move(gesture.index, ...pointer(event));
        };
        const finish = cancelled => {
            if (!gesture) return;
            if (cancelled) clip.pan = gesture.before;
            else if (gesture.changed) dirtyState(true);
            gesture = null;
            editingClip = false;
            node.classList.remove('editing-envelope');
            paint();
        };
        graph.onpointerup = () => finish(false);
        graph.onpointercancel = graph.onlostpointercapture = () => finish(true);
        graph.oncontextmenu = event => {
            const marker = event.target.closest('.clip-pan-node');
            if (!marker) return;
            showClipMenu(event, marker, '声像曲线', [
                { items: [{ label: '移除点', run: () => editClip(() => clip.pan.splice(Number(marker.dataset.panIndex), 1)) }] }
            ]);
        };
        graph.onkeydown = event => {
            const marker = event.target.closest('.clip-pan-node');
            if (!marker) return;
            const index = Number(marker.dataset.panIndex);
            const [x, y] = clip.pan[index];
            const deltas = { ArrowLeft: [-0.01, 0], ArrowRight: [0.01, 0], ArrowUp: [0, -0.05], ArrowDown: [0, 0.05] };
            const delta = deltas[event.key];
            if (!delta && !['Delete', 'Backspace'].includes(event.key)) return;
            event.stopPropagation();
            event.preventDefault();
            pause();
            if (delta) move(index, x + delta[0], y + delta[1]);
            else {
                clip.pan.splice(index, 1);
                paint();
                (markers.children[Math.min(index, markers.children.length - 1)] || node).focus();
            }
            dirtyState(true);
        };
        paint();
        return graph;
    }

    function clipEditor(clip, track, lane, length) {
        const node = el('div', null, `daw-clip ${selectedClip === clip.id ? 'sel' : ''}`);
        node.tabIndex = 0;
        node.dataset.clipId = clip.id;
        node.setAttribute('aria-label', clip.name);
        node.setAttribute('aria-haspopup', 'menu');
        node.onfocus = () => {
            if (busy || selectedClip === clip.id) return;
            selectedTrack = track.id;
            selectedClip = clip.id;
            renderControls();
        };
        node.setAttribute('aria-selected', String(selectedClip === clip.id));
        node.style.left = `${clip.start / length * 100}%`;
        node.style.width = `${Math.max(0.25, clip.duration / length * 100)}%`;
        const caption = el('div', null, 'clip-caption');
        const title = el('span', clip.name, 'clip-name');
        const gain = el('input', null, 'clip-gain');
        Object.assign(gain, { type: 'number', min: -96, max: 24, step: 1, value: clip.gain });
        gain.title = t('剪辑增益 (dB)');
        gain.setAttribute('aria-label', gain.title);
        gain.onchange = () => {
            const value = limit(Number(gain.value) || 0, -96, 24);
            gain.value = value;
            pause();
            clip.gain = value;
            dirtyState(true);
        };
        const removeBtn = button('×', () => {
            if (busy) return;
            pause();
            track.clips = track.clips.filter(item => item !== clip);
            if (panClip === clip.id) panClip = null;
            if (selectedClip === clip.id) selectedClip = null;
            dirtyState(true);
            render();
        }, 'clip-remove');
        removeBtn.title = t('移除剪辑');
        removeBtn.setAttribute('aria-label', removeBtn.title);
        caption.append(title, gain, removeBtn);
        node.append(caption);
        node.oncontextmenu = event => {
            if (!event.target.closest('input')) clipMenu(event, node, clip, track);
        };
        node.onkeydown = event => {
            if (event.target !== node || !(event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10'))) return;
            clipMenu(event, node, clip, track);
        };
        let paint = () => {};
        if (clip.peaks) {
            const canvas = el('canvas');
            canvas.style.pointerEvents = 'none';
            node.append(canvas);
            paint = () => {
                if (!canvas.isConnected) return;
                const from = Math.floor(clip.offset / clip.maxDuration * clip.peaks.length);
                const to = Math.ceil((clip.offset + clip.duration) / clip.maxDuration * clip.peaks.length);
                const channelPeaks = Array.isArray(clip.channelPeaks) && clip.channelPeaks.length >= 2
                    ? clip.channelPeaks.map(ch => ch.slice(from, to))
                    : null;
                waveform.drawMini(canvas, { waveformData: clip.peaks.slice(from, to), channelPeaks, inactiveColor: getComputedStyle(node).getPropertyValue('--tx2').trim() });
            };
            clipRepainters.push(paint);
            requestAnimationFrame(paint);
        }
        const startHandle = el('span', null, 'clip-trim left');
        const endHandle = el('span', null, 'clip-trim right');
        const fadeIn = curveGraphic('clip-fade in', ['M0 40 L100 0 L100 0 L0 0 Z', 'M0 40 L100 0']);
        const fadeOut = curveGraphic('clip-fade out', ['M0 0 L100 40 L100 0 L0 0 Z', 'M0 0 L100 40']);
        const fadeInHandle = button('', () => {}, 'clip-fade-handle in');
        const fadeOutHandle = button('', () => {}, 'clip-fade-handle out');
        const fadeInBend = button('', () => {}, 'clip-fade-bend in');
        const fadeOutBend = button('', () => {}, 'clip-fade-bend out');
        const readout = el('span', '', 'clip-drag-readout hidden');
        if (clip.pan?.length || panClip === clip.id) node.append(clipPanEditor(clip, node));
        node.append(startHandle, endHandle, fadeIn, fadeOut, fadeInHandle, fadeOutHandle, fadeInBend, fadeOutBend, readout);
        const setFades = () => {
            const inCurve = clip.fade_in_curve || 'linear';
            const outCurve = clip.fade_out_curve || 'linear';
            const inShape = Number(clip.fade_in_shape) || 0;
            const outShape = Number(clip.fade_out_shape) || 0;
            const incomingPath = curveLine(x => evalCurve(inCurve, x, inShape));
            const outgoingPath = curveLine(x => evalCurve(outCurve, 1 - x, outShape));
            fadeIn.firstChild.setAttribute('d', `${incomingPath} L100 0 L0 0 Z`);
            fadeIn.lastChild.setAttribute('d', incomingPath);
            fadeOut.firstChild.setAttribute('d', `${outgoingPath} L100 0 L0 0 Z`);
            fadeOut.lastChild.setAttribute('d', outgoingPath);

            const incoming = clip.fade_in / clip.duration * 100;
            const outgoing = clip.fade_out / clip.duration * 100;
            fadeIn.style.width = `${incoming}%`;
            fadeOut.style.width = `${outgoing}%`;
            fadeInHandle.style.setProperty('--fade-edge', `${incoming}%`);
            node.classList.toggle('overlap-handles', incoming + outgoing >= 93);
            fadeOutHandle.style.setProperty('--fade-edge', `${outgoing}%`);
            const inLabel = t(curves[inCurve]?.[0] || '线性');
            const outLabel = t(curves[outCurve]?.[0] || '线性');
            fadeInHandle.title = `${t('淡入')} ${number(clip.fade_in, { maximumFractionDigits: 2 })}s · ${inLabel} (${formatShape(inShape)})`;
            fadeOutHandle.title = `${t('淡出')} ${number(clip.fade_out, { maximumFractionDigits: 2 })}s · ${outLabel} (${formatShape(outShape)})`;

            const inMidY = evalCurve(inCurve, 0.5, inShape);
            const outMidY = evalCurve(outCurve, 0.5, outShape);
            fadeInBend.classList.toggle('visible', clip.fade_in > 0.005);
            fadeInBend.style.left = `${incoming * 0.5}%`;
            fadeInBend.style.top = `calc(21px + (100% - 21px) * ${limit(1 - inMidY, 0.14, 0.86).toFixed(4)})`;
            fadeInBend.title = `${t('拖动调整淡入弧度')} · ${inLabel} (${formatShape(inShape)})`;

            fadeOutBend.classList.toggle('visible', clip.fade_out > 0.005);
            fadeOutBend.style.left = `${100 - outgoing * 0.5}%`;
            fadeOutBend.style.top = `calc(21px + (100% - 21px) * ${limit(1 - outMidY, 0.14, 0.86).toFixed(4)})`;
            fadeOutBend.title = `${t('拖动调整淡出弧度')} · ${outLabel} (${formatShape(outShape)})`;
        };
        for (const [handle, bend, field, label] of [
            [fadeInHandle, fadeInBend, 'fade_in', '淡入曲线'],
            [fadeOutHandle, fadeOutBend, 'fade_out', '淡出曲线']
        ]) {
            const shapeKey = `${field}_shape`;
            handle.setAttribute('aria-label', t(label));
            handle.oncontextmenu = event => fadeMenu(event, handle, clip, field, setFades);
            handle.ondblclick = event => {
                event.stopPropagation();
                if (busy) return;
                closeClipMenu();
                pause();
                clip[field] = clip[field] > 0.005 ? 0 : Math.min(0.25, clip.duration / 4);
                if (!clip[field]) clip[shapeKey] = 0;
                setFades();
                dirtyState(true);
            };
            handle.onkeydown = event => {
                if (event.key === 'Enter' || event.key === ' ' || event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
                    fadeMenu(event, handle, clip, field, setFades);
                    return;
                }
                if (!['ArrowLeft', 'ArrowRight'].includes(event.key)) return;
                event.preventDefault();
                const step = (event.key === 'ArrowRight' ? 1 : -1) * (field === 'fade_in' ? 1 : -1);
                pause();
                clip[field] = limit(clip[field] + step * (event.shiftKey ? 0.1 : 0.01), 0, clip.duration);
                setFades();
                dirtyState(true);
            };
            bend.setAttribute('aria-label', t(field === 'fade_in' ? '调整淡入弧度' : '调整淡出弧度'));
            bend.oncontextmenu = event => fadeMenu(event, bend, clip, field, setFades);
            bend.ondblclick = event => {
                event.stopPropagation();
                if (busy) return;
                closeClipMenu();
                pause();
                clip[shapeKey] = 0;
                setFades();
                dirtyState(true);
            };
            bend.onkeydown = event => {
                if (event.key === 'Enter' || event.key === ' ' || event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
                    fadeMenu(event, bend, clip, field, setFades);
                    return;
                }
                if (event.key === '0' || event.key === 'Backspace' || event.key === 'Delete') {
                    event.preventDefault();
                    pause();
                    clip[shapeKey] = 0;
                    setFades();
                    dirtyState(true);
                    return;
                }
                if (!['ArrowUp', 'ArrowDown'].includes(event.key)) return;
                event.preventDefault();
                const step = (event.key === 'ArrowUp' ? 1 : -1) * (event.shiftKey ? 0.05 : 0.1);
                pause();
                clip[shapeKey] = limit(Math.round(((Number(clip[shapeKey]) || 0) + step) * 100) / 100, -1, 1);
                setFades();
                dirtyState(true);
            };
        }
        startHandle.title = t('裁剪起点');
        endHandle.title = t('裁剪终点');
        setFades();
        let gesture;
        let hoveredLane;
        node.onpointerdown = event => {
            if (event.button !== 0 || busy || event.target.closest('input,.clip-remove,.clip-pan-layer.editing')) return;
            event.preventDefault();
            event.stopPropagation();
            const kind = event.target.closest('.clip-fade-bend.in') ? 'bend_in'
                : event.target.closest('.clip-fade-bend.out') ? 'bend_out'
                : event.target.closest('.clip-fade-handle.in') ? 'fade_in'
                : event.target.closest('.clip-fade-handle.out') ? 'fade_out'
                : event.target.closest('.clip-trim.left') ? 'trim_start'
                : event.target.closest('.clip-trim.right') ? 'trim_end'
                : 'move';
            selectedTrack = track.id;
            selectedClip = clip.id;
            renderControls();
            const fadeRect = (kind === 'bend_out' ? fadeOut : fadeIn).getBoundingClientRect();
            gesture = { id: event.pointerId, x: event.clientX, y: event.clientY, kind, start: clip.start,
                offset: clip.offset, duration: clip.duration, fade_in: clip.fade_in, fade_out: clip.fade_out,
                fade_in_shape: Number(clip.fade_in_shape) || 0, fade_out_shape: Number(clip.fade_out_shape) || 0,
                left: lane.getBoundingClientRect().left, fadeTop: fadeRect.top, fadeHeight: Math.max(fadeRect.height, 20) };
            editingClip = true;
            if (kind === 'fade_in') { fadeInHandle.classList.add('dragging'); fadeIn.classList.add('active'); }
            if (kind === 'fade_out') { fadeOutHandle.classList.add('dragging'); fadeOut.classList.add('active'); }
            if (kind === 'bend_in') { fadeInBend.classList.add('dragging'); fadeIn.classList.add('active'); }
            if (kind === 'bend_out') { fadeOutBend.classList.add('dragging'); fadeOut.classList.add('active'); }
            node.setPointerCapture(event.pointerId);
        };
        node.onpointermove = event => {
            if (!gesture || event.pointerId !== gesture.id) return;
            const pixels = event.clientX - gesture.x;
            const pixelsY = event.clientY - gesture.y;
            const isBend = gesture.kind === 'bend_in' || gesture.kind === 'bend_out';
            if ((isBend ? Math.abs(pixelsY) : Math.abs(pixels)) < 3 && !gesture.moved) return;
            if (!gesture.moved) { gesture.moved = true; pause(); closeClipMenu(); }
            if (isBend) {
                const isIn = gesture.kind === 'bend_in';
                const curveKey = isIn ? (clip.fade_in_curve || 'linear') : (clip.fade_out_curve || 'linear');
                const shapeKey = isIn ? 'fade_in_shape' : 'fade_out_shape';
                const midY = 1 - limit((event.clientY - gesture.fadeTop) / gesture.fadeHeight, 0.03, 0.97);
                clip[shapeKey] = shapeFromMidY(curveKey, midY);
                readout.textContent = `${t(isIn ? '淡入弧度' : '淡出弧度')} ${formatShape(clip[shapeKey])}`;
                readout.classList.remove('hidden');
                setFades();
                return;
            }
            const delta = (pixels + gesture.left - lane.getBoundingClientRect().left) / Math.max(lane.clientWidth, 1) * length;
            if (gesture.kind === 'trim_start') {
                const adjusted = limit(startAt(gesture.start + delta) - gesture.start,
                    -Math.min(gesture.start, gesture.offset), gesture.duration - minClip);
                clip.start = gesture.start + adjusted;
                clip.offset = gesture.offset + adjusted;
                clip.duration = gesture.duration - adjusted;
                readout.textContent = fmt(clip.duration);
                readout.classList.remove('hidden');
            } else if (gesture.kind === 'trim_end') {
                clip.duration = limit(startAt(gesture.start + gesture.duration + delta) - gesture.start,
                    minClip, clip.maxDuration - clip.offset);
                readout.textContent = fmt(clip.duration);
                readout.classList.remove('hidden');
            } else if (gesture.kind === 'fade_in') {
                clip.fade_in = limit(gesture.fade_in + delta, 0, clip.duration);
                readout.textContent = `${t('淡入')} ${number(clip.fade_in, { maximumFractionDigits: 2 })}s`;
                readout.classList.remove('hidden');
            } else if (gesture.kind === 'fade_out') {
                clip.fade_out = limit(gesture.fade_out - delta, 0, clip.duration);
                readout.textContent = `${t('淡出')} ${number(clip.fade_out, { maximumFractionDigits: 2 })}s`;
                readout.classList.remove('hidden');
            } else {
                clip.start = Math.min(86400 - clip.duration, startAt(gesture.start + delta));
                const next = document.elementFromPoint(event.clientX, event.clientY)?.closest('.track-lane');
                if (hoveredLane !== next) {
                    hoveredLane?.classList.remove('drop-target');
                    hoveredLane = next;
                    if (hoveredLane !== lane) hoveredLane?.classList.add('drop-target');
                }
            }
            clip.fade_in = Math.min(clip.duration, clip.fade_in);
            clip.fade_out = Math.min(clip.duration, clip.fade_out);
            node.style.left = `${clip.start / length * 100}%`;
            node.style.width = `${clip.duration / length * 100}%`;
            setFades();
            if (gesture.kind === 'trim_start' || gesture.kind === 'trim_end') paint();
            drawCrossfades(lane, track, length);
        };
        const finish = (cancelled, event) => {
            if (!gesture) return;
            const kind = gesture.kind;
            const moved = gesture.moved;
            fadeInHandle.classList.remove('dragging');
            fadeOutHandle.classList.remove('dragging');
            fadeInBend.classList.remove('dragging');
            fadeOutBend.classList.remove('dragging');
            fadeIn.classList.remove('active');
            fadeOut.classList.remove('active');
            if (cancelled) {
                for (const key of ['start', 'offset', 'duration', 'fade_in', 'fade_out', 'fade_in_shape', 'fade_out_shape']) {
                    clip[key] = gesture[key];
                }
                setFades();
            } else if (moved) {
                const destination = tracks.find(item => item.id === hoveredLane?.dataset.trackId);
                if (destination && destination !== track) {
                    track.clips = track.clips.filter(item => item !== clip);
                    destination.clips.push(clip);
                    selectedTrack = destination.id;
                }
                dirtyState(true);
            }
            readout.classList.add('hidden');
            hoveredLane?.classList.remove('drop-target');
            gesture = null;
            editingClip = false;
            if (!cancelled && !moved) {
                if (kind === 'fade_in') fadeMenu(event, fadeInHandle, clip, 'fade_in', setFades);
                else if (kind === 'fade_out') fadeMenu(event, fadeOutHandle, clip, 'fade_out', setFades);
                else if (kind === 'bend_in') fadeMenu(event, fadeInBend, clip, 'fade_in', setFades);
                else if (kind === 'bend_out') fadeMenu(event, fadeOutBend, clip, 'fade_out', setFades);
                return;
            }
            if (kind === 'bend_in' || kind === 'bend_out') return;
            render();
        };
        node.onpointerup = event => { if (gesture?.id === event.pointerId) finish(false, event); };
        node.onpointercancel = event => { if (gesture?.id === event.pointerId) finish(true, event); };
        node.onlostpointercapture = event => { if (gesture?.id === event.pointerId) finish(false, event); };
        return node;
    }

    const overlapKey = (left, right) => `${left.id}/${right.id}`;

    function trackOverlaps(track) {
        const rate = target?.sample_rate || 48000;
        const ordered = [...track.clips].sort((a, b) => Math.round(a.start * rate) - Math.round(b.start * rate));
        const overlaps = [];
        for (let index = 1; index < ordered.length; index++) {
            const left = ordered[index - 1], right = ordered[index];
            const end = left.start + left.duration;
            const a = Math.round(left.start * rate), b = Math.round(right.start * rate);
            const aEnd = a + Math.round(left.duration * rate), bEnd = b + Math.round(right.duration * rate);
            if (a < b && b < aEnd && aEnd < bEnd) overlaps.push({ left, right, end });
        }
        return overlaps;
    }

    function drawCrossfades(lane, track, length) {
        lane.querySelectorAll('.clip-crossfade').forEach(marker => marker.remove());
        if (!autoCrossfade) return;
        track.crossfadeShapes ||= new Map();
        for (const { left, right, end } of trackOverlaps(track)) {
            const key = overlapKey(left, right);
            const region = el('div', null, 'clip-crossfade');
            region.style.left = `${right.start / length * 100}%`;
            region.style.width = `${(end - right.start) / length * 100}%`;
            const paths = curveGraphic('crossfade-paths', ['M0 40 L100 0', 'M0 0 L100 40']);
            const bend = button('', () => {}, 'crossfade-bend');
            const readout = el('span', '', 'crossfade-readout hidden');
            const handle = button('', () => {}, 'crossfade-menu-handle');
            handle.append(crossfadeBadgeIcon());
            const getCurve = () => track.crossfades.get(key) || crossfadeCurve;
            const getShape = () => track.crossfadeShapes.has(key) ? track.crossfadeShapes.get(key) : crossfadeShape;
            const syncRegion = () => {
                const curve = getCurve();
                const shape = getShape();
                const isOff = curve === 'off';
                region.classList.toggle('off', isOff);
                paths.style.display = isOff ? 'none' : '';
                bend.style.display = isOff ? 'none' : '';
                const durLabel = `${number(end - right.start, { maximumFractionDigits: 2 })}s`;
                if (!isOff) {
                    paths.firstChild.setAttribute('d', curveLine(x => evalCurve(curve, x, shape)));
                    paths.lastChild.setAttribute('d', curveLine(x => evalCrossfadeOut(curve, x, shape)));
                    const midY = evalCurve(curve, 0.5, shape);
                    bend.style.top = `${limit((1 - midY) * 100, 14, 86).toFixed(2)}%`;
                    const curveName = t(curves[curve]?.[0] || '等功率');
                    bend.title = `${t('拖动调整交叉淡化弧度')} · ${curveName} (${formatShape(shape)})`;
                    handle.title = `${t('交叉淡化曲线')} · ${curveName} · ${durLabel}`;
                } else {
                    handle.title = `${t('交叉淡化已关闭')} · ${durLabel}`;
                }
            };
            const open = (event, anchorEl = handle) => {
                if (busy) return;
                const commit = () => {
                    pause();
                    dirtyState(true);
                    syncRegion();
                };
                showCurvePopover(event, anchorEl, {
                    title: '交叉淡化曲线',
                    mode: 'crossfade',
                    getState: () => {
                        const curve = getCurve();
                        const shape = getShape();
                        return {
                            curve: curve === 'off' ? crossfadeCurve : curve,
                            shape,
                            disabled: curve === 'off',
                            isOff: curve === 'off',
                            isDefault: !track.crossfades.has(key) && !track.crossfadeShapes.has(key),
                            subtitle: `${number(end - right.start, { maximumFractionDigits: 2 })}s`
                        };
                    },
                    onSelectCurve: value => {
                        track.crossfades.set(key, value);
                        commit();
                    },
                    onChangeShape: shape => {
                        if (getCurve() === 'off') track.crossfades.set(key, crossfadeCurve);
                        track.crossfadeShapes.set(key, shape);
                        commit();
                    },
                    actions: [
                        {
                            label: '跟随默认',
                            close: false,
                            isActive: st => st.isDefault,
                            isDisabled: st => st.isDefault,
                            run: () => {
                                track.crossfades.delete(key);
                                track.crossfadeShapes.delete(key);
                                commit();
                            }
                        },
                        {
                            label: '关闭交叉淡化',
                            getLabel: st => st.isOff ? '开启交叉淡化' : '关闭交叉淡化',
                            close: false,
                            isActive: st => st.isOff,
                            run: () => {
                                if (getCurve() === 'off') track.crossfades.delete(key);
                                else track.crossfades.set(key, 'off');
                                commit();
                            }
                        }
                    ]
                });
            };
            handle.setAttribute('aria-label', t('交叉淡化曲线'));
            handle.setAttribute('aria-haspopup', 'menu');
            handle.onclick = event => open(event, handle);
            region.oncontextmenu = event => open(event, handle);

            bend.setAttribute('aria-label', t('调整交叉淡化弧度'));
            bend.oncontextmenu = event => open(event, bend);
            bend.ondblclick = event => {
                event.stopPropagation();
                if (busy) return;
                closeClipMenu();
                pause();
                track.crossfadeShapes.set(key, 0);
                syncRegion();
                dirtyState(true);
            };
            bend.onkeydown = event => {
                if (event.key === 'Enter' || event.key === ' ' || event.key === 'ContextMenu' || (event.shiftKey && event.key === 'F10')) {
                    open(event, bend);
                    return;
                }
                if (event.key === '0' || event.key === 'Backspace' || event.key === 'Delete') {
                    event.preventDefault();
                    pause();
                    track.crossfadeShapes.set(key, 0);
                    syncRegion();
                    dirtyState(true);
                    return;
                }
                if (!['ArrowUp', 'ArrowDown'].includes(event.key)) return;
                event.preventDefault();
                const step = (event.key === 'ArrowUp' ? 1 : -1) * (event.shiftKey ? 0.05 : 0.1);
                pause();
                track.crossfadeShapes.set(key, limit(Math.round((getShape() + step) * 100) / 100, -1, 1));
                syncRegion();
                dirtyState(true);
            };
            let bendGesture = null;
            bend.onpointerdown = event => {
                if (event.button !== 0 || busy) return;
                event.preventDefault();
                event.stopPropagation();
                const box = region.getBoundingClientRect();
                bendGesture = {
                    id: event.pointerId,
                    y: event.clientY,
                    prevShape: track.crossfadeShapes.has(key) ? track.crossfadeShapes.get(key) : null,
                    top: box.top,
                    height: Math.max(box.height, 20),
                    moved: false
                };
                bend.classList.add('dragging');
                region.classList.add('active');
                bend.setPointerCapture(event.pointerId);
            };
            bend.onpointermove = event => {
                if (!bendGesture || event.pointerId !== bendGesture.id) return;
                if (Math.abs(event.clientY - bendGesture.y) < 3 && !bendGesture.moved) return;
                if (!bendGesture.moved) { bendGesture.moved = true; pause(); closeClipMenu(); }
                const curve = getCurve();
                const midY = 1 - limit((event.clientY - bendGesture.top) / bendGesture.height, 0.03, 0.97);
                const nextShape = shapeFromMidY(curve, midY);
                track.crossfadeShapes.set(key, nextShape);
                syncRegion();
                readout.textContent = `${t(curves[curve]?.[0] || '等功率')} · ${formatShape(nextShape)}`;
                readout.classList.remove('hidden');
            };
            const finishBend = (cancelled, event) => {
                if (!bendGesture) return;
                const moved = bendGesture.moved;
                bend.classList.remove('dragging');
                region.classList.remove('active');
                readout.classList.add('hidden');
                if (cancelled) {
                    if (bendGesture.prevShape === null) track.crossfadeShapes.delete(key);
                    else track.crossfadeShapes.set(key, bendGesture.prevShape);
                    syncRegion();
                } else if (moved) {
                    dirtyState(true);
                }
                bendGesture = null;
                if (!cancelled && !moved) open(event, bend);
            };
            bend.onpointerup = event => { if (bendGesture?.id === event.pointerId) finishBend(false, event); };
            bend.onpointercancel = event => { if (bendGesture?.id === event.pointerId) finishBend(true, event); };
            bend.onlostpointercapture = event => { if (bendGesture?.id === event.pointerId) finishBend(false, event); };

            region.append(paths, handle, bend, readout);
            syncRegion();
            lane.append(region);
        }
    }

    function syncRulerScroll() {
        $('dawRuler').style.transform = `translateX(${-$('dawTracks').scrollLeft}px)`;
    }

    function layoutTimeline() {
        const tracksBox = $('dawTracks');
        const viewport = $('dawRulerViewport');
        if (!target) {
            tracksBox.style.removeProperty('--lane-width');
            $('dawRuler').style.removeProperty('--lane-width');
            tracksBox.scrollLeft = 0;
            syncRulerScroll();
            return;
        }
        const laneViewport = tracksBox.clientWidth > 168 ? tracksBox.clientWidth - 168 : viewport.clientWidth;
        const visibleWidth = Math.min(viewport.clientWidth, laneViewport);
        if (visibleWidth < 1) return;
        const scale = Math.max(1, zoom * timelineLength() / zoomReference);
        const px = scale <= 1.0001 ? Math.floor(visibleWidth) : Math.ceil(visibleWidth * scale);
        const width = `${Math.max(1, px)}px`;
        tracksBox.style.setProperty('--lane-width', width);
        $('dawRuler').style.setProperty('--lane-width', width);
        syncRulerScroll();
        scheduleClipRepaint();
    }

    function changeZoom(factor) {
        const ruler = $('dawRuler');
        const box = $('dawTracks');
        const visible = $('dawRulerViewport').clientWidth;
        const position = playback.active && !state.dockEditing ? playback.currentTime() : state.position;
        const playheadPixel = position / timelineLength() * ruler.clientWidth - box.scrollLeft;
        const anchor = playheadPixel >= 0 && playheadPixel <= visible ? playheadPixel : visible / 2;
        const fraction = (box.scrollLeft + anchor) / (ruler.clientWidth || 1);
        if (factor === 1) zoomReference = timelineLength();
        zoom = factor === 1 ? 1 : limit(zoom * factor, 1, 16);
        layoutTimeline();
        box.scrollLeft = Math.max(0, fraction * ruler.clientWidth - anchor);
        syncRulerScroll();
        $('timelineZoomReset').textContent = `${Math.round(zoom * 100)}%`;
    }

    function releaseContainerCanvases(container) {
        if (!container?.querySelectorAll) return;
        for (const canvas of container.querySelectorAll('canvas')) {
            waveform?.invalidate?.(canvas);
            canvas.width = 0;
            canvas.height = 0;
        }
    }

    function render() {
        if (editingClip) return;
        closeClipMenu();
        clipRepainters.length = 0;
        releaseContainerCanvases($('dawTracks'));
        $('wwiseObjName').textContent = newAssetDraft()
            ? t('新增素材到「{name}」', { name: source.name }) : source?.name || t('选择工程音频源');
        $('wwiseObjPath').textContent = target
            ? [newAssetDraft() ? source.workUnitPath || source.name : source?.path,
                `${number(target.sample_rate)} Hz · ${t('声道数：{count}', { count: target.channels })} · ${target.bits} bit`
            ].filter(Boolean).join(' · ')
            : '';
        $('dawTrackCount').textContent = t('轨道：{count}', { count: tracks.length });
        $('dawDuration').textContent = fmt(duration());
        $('btnAddTrack').disabled = !target || busy;
        $('timelineCrossfade').setAttribute('aria-pressed', String(autoCrossfade));
        $('crossfadeCurve').value = crossfadeCurve;
        $('crossfadeCurve').disabled = !autoCrossfade || busy;
        $('timelineZoomReset').textContent = `${Math.round(zoom * 100)}%`;
        const ruler = $('dawRuler');
        ruler.replaceChildren();
        const length = timelineLength();
        const markEvery = Math.max(0.125, 2 ** Math.ceil(Math.log2(zoomReference / zoom / 12)), length / 240);
        for (let time = 0; time < length; time += markEvery) {
            const marker = el('span', fmt(time).slice(0, markEvery < 1 ? 8 : 5), 'grid-line major');
            marker.style.left = `${time / length * 100}%`;
            ruler.append(marker);
        }
        ruler.append(el('span', null, 'ruler-playhead'));
        if (!target) {
            const empty = el('div', null, 'daw-empty-canvas');
            const actions = el('div', null, 'daw-empty-actions');
            if (!connection) {
                const aapi = host === 'audiomesh';
                const local = host !== 'wwise';
                empty.append(el('p', t(aapi
                    ? 'SoundBot 会自动连接同一账户下运行的 Studio。可在 Studio 的「自动化与 AAPI」中查看接入请求。'
                    : local ? '选择工程文件及宿主设置中实际使用的素材目录。'
                        : '在 Wwise 中开启本机 WAAPI，并打开要编辑的工程。')));
                const openBtn = button(t(aapi ? '连接 AudioMesh' : local ? '打开工程…' : '连接 Wwise'),
                    () => connect(), 'pill-btn solid');
                openBtn.disabled = busy;
                actions.append(openBtn);
            } else if (host === 'audiomesh' || host === 'wwise') {
                empty.append(el('p', t(host === 'wwise'
                    ? '选择左侧已有音频源替换源 WAV，或选择下方节点直接新增音频到 Wwise'
                    : '选择左侧已有素材替换音源，或直接选择下方工作单元新建素材')));
                for (const dest of newAssetDestinations().slice(0, 8)) {
                    const quick = button(t('新建到「{name}」', { name: dest.name || dest.workUnitPath }), () => {
                        activeWorkUnitId = dest.id;
                        return choose(dest);
                    }, 'pill-btn');
                    quick.disabled = busy;
                    actions.append(quick);
                }
            } else {
                empty.append(el('p', t('从左侧工程树选择音频源开始多轨编辑')));
            }
            if (actions.childElementCount) empty.append(actions);
            $('dawTracks').replaceChildren(empty);
            layoutTimeline();
            renderControls();
            syncTransport();
            syncDeliveryUI();
            return;
        }
        $('dawTracks').replaceChildren(...tracks.map(track => {
            const row = el('div', null, 'daw-track');
            row.classList.toggle('sel', track.id === selectedTrack);
            const head = el('div', null, 'track-head');
            const title = el('input', null, 'track-name');
            title.value = trackName(track);
            title.setAttribute('aria-label', t('轨道名称'));
            title.onchange = () => {
                const next = title.value.trim();
                if (next && next !== trackName(track)) {
                    track.name = next;
                    dirtyState(true);
                    renderControls();
                }
                title.value = trackName(track);
            };
            const controls = el('div', null, 'track-controls');
            for (const [key, label] of [['mute', 'M'], ['solo', 'S']]) {
                const action = button(label, () => { pause(); track[key] = !track[key]; dirtyState(true); render(); }, 'track-btn');
                action.title = t(key === 'mute' ? '静音' : '独奏');
                action.setAttribute('aria-label', action.title);
                action.setAttribute('aria-pressed', String(track[key]));
                action.classList.toggle('on', track[key]);
                controls.append(action);
            }
            const gain = el('input', null, 'track-vol');
            gain.type = 'range'; gain.min = '-48'; gain.max = '12'; gain.value = track.gain;
            gain.title = `${track.gain} dB`;
            gain.setAttribute('aria-label', t('轨道增益'));
            gain.oninput = () => { pause(); track.gain = Number(gain.value); gain.title = `${track.gain} dB`; dirtyState(true); };
            const channels = el('select', null, 'track-channel');
            for (const [value, label] of [['', t('跟随目标声道')], ['1', t('单声道')], ['2', t('立体声')]]) {
                const option = el('option', label); option.value = value; channels.append(option);
            }
            channels.value = track.channels || '';
            channels.setAttribute('aria-label', t('轨道声道'));
            channels.onchange = () => { pause(); track.channels = Number(channels.value) || null; dirtyState(true); };
            const editEffects = button('FX', () => {
                selectedTrack = track.id;
                selectedClip = null;
                renderControls();
                $('tabVst').click();
            }, 'track-btn');
            editEffects.title = t('编辑轨道效果器');
            editEffects.setAttribute('aria-label', editEffects.title);
            editEffects.classList.toggle('on', fx.enabled(track.effects).length > 0);
            const removeTrack = button('×', () => {
                pause();
                if (tracks.length <= 1) {
                    track.clips = [];
                    track.crossfades.clear();
                    track.crossfadeShapes?.clear();
                    selectedClip = panClip = null;
                    dirtyState(!newAssetDraft());
                } else {
                    tracks = tracks.filter(item => item !== track);
                    selectedTrack = tracks[0]?.id;
                    selectedClip = null;
                    dirtyState(true);
                }
                render();
            }, 'track-btn track-remove');
            removeTrack.title = t('移除轨道');
            removeTrack.setAttribute('aria-label', removeTrack.title);
            controls.append(gain, editEffects, removeTrack);
            head.append(title, controls, channels);
            head.onclick = event => {
                if (event.target.closest('button,input,select')) return;
                selectedTrack = track.id;
                selectedClip = null;
                renderControls();
            };
            const lane = el('div', null, 'track-lane');
            lane.dataset.trackId = track.id;
            if (snap) lane.style.backgroundSize = `${grid / length * 100}% 100%`;
            lane.onclick = event => {
                if (event.target !== lane) return;
                ui.closeDockEditor();
                pause();
                state.position = startAt(laneTime(lane, event.clientX));
                selectedTrack = track.id;
                selectedClip = null;
                renderControls();
                syncTransport();
            };
            if (track.clips.length) {
                lane.append(...track.clips.map(clip => clipEditor(clip, track, lane, length)));
                drawCrossfades(lane, track, length);
            } else {
                lane.append(el('div', t('从下方音效库拖入音频，或点击素材卡片「＋」添加片段'), 'empty-track'));
            }
            const handle = el('span', null, 'lane-playhead');
            handle.setAttribute('aria-hidden', 'true');
            handle.title = t('拖动播放头');
            lane.append(handle);
            row.append(head, lane);
            return row;
        }));
        layoutTimeline();
        renderControls();
        syncTransport();
        syncDeliveryUI();
    }

    function renderControls() {
        const track = active();
        syncDockControls();
        $('inspTrackName').textContent = track ? trackName(track) : '—';
        if (typeof document !== 'undefined') {
            document.querySelectorAll('.daw-track').forEach((row, index) => row.classList.toggle('sel', tracks[index]?.id === selectedTrack));
            document.querySelectorAll('.daw-clip').forEach(node => {
                const active = node.dataset.clipId === selectedClip;
                node.classList.toggle('sel', active);
                node.setAttribute('aria-selected', String(active));
            });
        }
        if (state.workspace === 'wwise') {
            $('inspName').textContent = source?.name || t('选择工程音频源');
            $('inspMeta').textContent = target ? `${number(target.sample_rate)} Hz · ${t('声道数：{count}', { count: target.channels })} · ${target.bits} bit` : '';
            $('inspWwisePath').textContent = source?.path || '—';
            $('wwiseCurrentSource').textContent = source?.name || '—';
            const label = t('轨道效果器');
            fx.useRack?.(track?.effects, track ? `${label} · ${trackName(track)}` : label, ({ live } = {}) => {
                if (!tracks.includes(track)) return;
                if (!live && !state.dockEditing) {
                    renderedMix = null;
                    $('dawRendered').classList.add('hidden');
                    $('dawDuration').textContent = fmt(duration());
                    ui.refreshAudition();
                }
                dirtyState(true);
            }, target?.sample_rate || 48000);
        }
        const clip = track?.clips.find(item => item.id === selectedClip);
        $('btnShowLibrary').disabled = !clip?.file_id;
        const panButton = $('timelinePan');
        panButton.disabled = !clip || target?.channels !== 2 || busy;
        panButton.setAttribute('aria-pressed', String(Boolean(clip && panClip === clip.id)));
        panButton.title = t(target?.channels === 2 ? '在波形上添加或拖动声像点' : '声像曲线需要立体声目标');
    }

    function removeClip() {
        const track = active();
        if (!track || !selectedClip || busy) return;
        pause();
        track.clips = track.clips.filter(clip => clip.id !== selectedClip);
        if (panClip === selectedClip) panClip = null;
        selectedClip = null;
        dirtyState(true);
        render();
    }

    function addClip(clip, item, newTrack, position = 0, snapPosition = true) {
        if (!target) throw new Error('请先选择工程音频源');
        if (countClips() >= 128) throw new Error('会话最多支持 128 个剪辑');
        let track = active();
        if (newTrack || !track) {
            if (tracks.length >= 32) throw new Error('会话最多支持 32 条轨道');
            track = makeTrack({ name: item.filename });
            tracks.push(track);
            selectedTrack = track.id;
        }
        pause();
        const rawPeaks = item.peaks;
        const peaks = rawPeaks && typeof rawPeaks === 'object' && !Array.isArray(rawPeaks) && !ArrayBuffer.isView(rawPeaks)
            ? rawPeaks.peaks || null : rawPeaks;
        const channelPeaks = item.channelPeaks
            || (rawPeaks && typeof rawPeaks === 'object' ? rawPeaks.channelPeaks : null)
            || null;
        const next = { ...clip, id: crypto.randomUUID(), name: item.filename,
            maxDuration: item.duration, start: snapPosition ? startAt(position) : position,
            peaks, channelPeaks };
        track.clips.push(next);
        if (newAssetDraft() && !customAssetName && countClips() === 1) {
            const filename = (item.filename || '').replace(/\.[^./\\]+$/, '');
            const name = (item.user_title || item.title || filename)
                .replace(/[\x00-\x1f\x7f]/g, '').trim().slice(0, 128);
            $('aapiAssetName').value = name.replace(/[\uD800-\uDBFF]$/, '');
        }
        selectedClip = next.id;
        dirtyState(true);
        render();
        if (next.file_id && (!next.peaks || item.peaksLowRes) && api?.get) {
            const query = `project_id=${encodeURIComponent(state.library.id)}`;
            api.get(`/api/v1/files/${encodeURIComponent(next.file_id)}/waveform?${query}`).then(data => {
                if (!tracks.some(current => current.clips.includes(next))) return;
                next.peaks = data.peaks;
                next.channelPeaks = data.channel_peaks || null;
                render();
            }).catch(() => {});
        }
    }

    function addPendingToDraft() {
        let end = duration();
        while (pendingClips.length && countClips() < 128) {
            const { clip, item } = pendingClips[0];
            addClip(clip, item, false, end, false);
            pendingClips.shift();
            end += clip.duration;
        }
    }

    function stageClip(clip, item) {
        if (busy) return;
        if (target) return addClip(clip, item, !newAssetDraft() || countClips() > 0);
        if (host === 'audiomesh' || host === 'wwise') {
            if (pendingClips.length >= 128) throw new Error('会话最多支持 128 个剪辑');
            pendingClips.push({ clip, item });
            say(t(host === 'wwise' ? '请在左侧选择一个目标容器或工作单元' : '请在左侧选择一个目标工作单元'));
        } else {
            pendingClips.splice(0, pendingClips.length, { clip, item });
            say(t('请选择工程音频源以添加选区'));
        }
    }

    async function ensureTargetForInsert() {
        if (target) return true;
        const destination = readyWorkUnit();
        if (!destination) {
            say(t(host === 'audiomesh' ? '请在左侧选择一个目标工作单元'
                : host === 'wwise' ? '请在左侧选择一个目标容器或工作单元' : '请选择工程音频源以添加选区'));
            return false;
        }
        activeWorkUnitId = destination.id;
        await choose(destination);
        return Boolean(target);
    }

    function audioDropLane(node) {
        if (state.workspace !== 'wwise' || busy) return null;
        if (target) return node?.closest('.track-lane') || node?.closest('#dawTracks');
        return readyWorkUnit() ? node?.closest('#dawTracks') : null;
    }

    function laneTime(lane, x) {
        const box = lane.getBoundingClientRect();
        const length = timelineLength();
        return box.width ? limit((x - box.left) / box.width * length, 0, length) : 0;
    }

    async function dropAudio(edit, node, x) {
        const dropZone = audioDropLane(node);
        if (!dropZone) return;
        ui.closeDockEditor();
        if (!target) {
            if (!await ensureTargetForInsert()) return;
            addClip(edit.clip, edit.item, false, 0, false);
            return;
        }
        if (dropZone.classList.contains('track-lane')) {
            const position = laneTime(dropZone, x);
            selectedTrack = dropZone.dataset.trackId;
            addClip(edit.clip, edit.item, false, position);
        } else {
            addClip(edit.clip, edit.item, true, 0, false);
        }
    }

    async function insertDockItem(item, newTrack, position = state.position) {
        const edit = ui.wholeDrag(item);
        if (!edit || !await ensureTargetForInsert()) return;
        const at = newAssetDraft() && countClips() === 0 ? 0 : position;
        addClip(edit.clip, edit.item, newTrack, at);
    }

    async function insertDock(newTrack, position = state.position) {
        if (dockSelection) return insertDockItem(dockSelection, newTrack, position);
    }

    async function insertFromEditor(newTrack) {
        const edit = ui.editorClip();
        if (!edit || !await ensureTargetForInsert()) return;
        const at = newAssetDraft() && countClips() === 0 ? 0 : state.position;
        ui.closeDockEditor();
        addClip(edit.clip, edit.item, newTrack, at);
    }

    function renderDock() {
        if (ui.draggingAudio) { dockRowsDirty = true; return; }
        dockRowsDirty = false;
        const scroll = $('miniRows').scrollLeft;
        releaseContainerCanvases($('miniRows'));
        const canQuickAdd = Boolean((target || readyWorkUnit()) && !busy);
        const nodes = dockItems.map(item => {
            const node = el('div', null, 'mini-row');
            node.classList.toggle('sel', dockSelection?.id === item.id);
            node.title = item.path;
            const info = button(null, () => editDockItem(item), 'mini-name');
            const title = el('div', null, 'mini-card-title');
            title.append(ui.assetCover(item), el('span', item.title || item.filename));
            info.append(title, el('span', item.missing ? t('离线') : fmt(item.duration), 'mini-dur'));
            const canvas = ui.miniCanvas(item);
            const wave = button(null, () => editDockItem(item), 'mini-wave');
            wave.append(canvas);
            if (ui.wholeDrag(item)) ui.bindAudioDrag(wave, () => ui.wholeDrag(item), () => editDockItem(item));
            else wave.setAttribute('aria-label', item.title || item.filename);
            const quickAdd = button('＋', () => insertDockItem(item, false), 'mini-quick-add');
            quickAdd.title = t('快速添加到当前轨道');
            quickAdd.setAttribute('aria-label', `${t('快速添加到当前轨道')} · ${item.title || item.filename}`);
            quickAdd.disabled = !item.duration || item.missing || !canQuickAdd;
            node.append(info, wave, quickAdd);
            return node;
        });
        $('miniRows').replaceChildren(...(nodes.length ? nodes : [el('div', t('没有可用素材'), 'mini-empty')]));
        $('miniRows').scrollLeft = scroll;
        $('btnMiniPrev').disabled = !dockPrevious.length;
        $('btnMiniNext').disabled = !dockNextCursor;
        ui.scheduleMiniPeaks();
        renderControls();
    }

    function selectDockItem(item) {
        dockSelection = item;
        $('miniRows').querySelectorAll('.mini-row').forEach((row, index) => {
            row.classList.toggle('sel', dockItems[index]?.id === item.id);
        });
        renderControls();
    }

    async function editDockItem(item) {
        selectDockItem(item);
        await ui.openDockEditor(item);
    }

    function hideDock() {
        dockRequest?.abort();
        dockFilterRequest?.abort();
    }

    async function loadDock(force = false, navigation) {
        if (force) { dockQueryKey = dockControlsKey = null; dockFilters = null; }
        dockRequest?.abort();
        if (!state.library) {
            dockItems = [];
            dockSelection = null;
            dockNextCursor = dockCursor = null;
            dockPrevious.length = 0;
            $('miniSearch').value = '';
            $('miniLibraryName').textContent = t('暂无音效库');
            $('miniFolder').replaceChildren();
            $('miniCategory').replaceChildren();
            renderDock();
            return;
        }
        if (state.workspace !== 'wwise' || $('bottomStage').classList.contains('dock-collapsed')) return;
        const key = ui.catalogKey();
        const library = state.library.id;
        const reset = key !== dockQueryKey;
        $('miniLibraryName').textContent = ui.libraryName(state.library);
        $('miniLibraryName').title = $('miniLibraryName').textContent;
        if (document.activeElement !== $('miniSearch')) $('miniSearch').value = state.search;
        if (!navigation) attempt(loadDockFilters);
        if (!reset && !navigation) return;
        const request = dockRequest = new AbortController();
        const cursor = reset ? null : navigation === 'next' ? dockNextCursor : dockPrevious.at(-1);
        try {
            const result = await ui.browseCatalog(48, cursor, request.signal);
            if (request.signal.aborted || library !== state.library?.id || key !== ui.catalogKey()) return;
            if (reset) dockPrevious.length = 0;
            else if (navigation === 'next') dockPrevious.push(dockCursor);
            else dockPrevious.pop();
            dockCursor = cursor;
            dockNextCursor = result.next_cursor;
            dockQueryKey = key;
            dockItems = result.files;
            dockSelection = dockItems.find(item => item.id === dockSelection?.id);
            $('miniRows').scrollLeft = 0;
            renderDock();
        } finally {
            if (dockRequest === request) dockRequest = null;
        }
    }

    const slashPath = path => path?.replaceAll('\\', '/').replace(/\/$/, '') || '';
    const folderLabel = path => slashPath(path).split('/').at(-1) || path;

    async function loadDockFilters() {
        const library = state.library?.id;
        if (!library) return;
        const key = JSON.stringify([library, state.filter, state.view, window.SoundBotI18n.language]);
        if (key === dockControlsKey) return;
        dockFilterRequest?.abort();
        const request = dockFilterRequest = new AbortController();
        const options = { signal: request.signal };
        const folder = state.filter.folder;
        const folderSelect = $('miniFolder');
        const categorySelect = $('miniCategory');
        const option = (value, label) => {
            const node = el('option', label); node.value = value; return node;
        };
        const cached = dockFilters?.library === library ? dockFilters : {};
        const [roots, facets, children] = await Promise.all([
            cached.roots || api.get(route('/catalog/folders', library), options),
            cached.facets || api.get(route('/catalog/facets', library), options),
            !folder ? [] : cached.folder === folder ? cached.children : api.get(
                route(`/catalog/folders?${new URLSearchParams({ folder })}`, library), options)
        ]);
        if (request.signal.aborted || library !== state.library?.id || folder !== state.filter.folder) return;
        dockFilters = { library, roots, facets, children, folder };
        const folderChoices = [option('', t('所有文件夹'))];
        if (folder) {
            folderChoices.push(option(folder, folderLabel(folder)));
            const path = slashPath(folder);
            const parent = path.slice(0, path.lastIndexOf('/')) || '/';
            const boundary = `${ui.folderKey(parent)}/`;
            if (roots.some(root => boundary.startsWith(`${ui.folderKey(root.path)}/`))) {
                const parentPath = roots.find(root => ui.folderKey(root.path) === ui.folderKey(parent))?.path || parent;
                folderChoices.push(option(parentPath, `‹ ${folderLabel(parentPath)}`));
            }
            folderChoices.push(...children.map(child => option(child.path, `↳ ${folderLabel(child.path)}`)));
        }
        folderChoices.push(...roots.filter(root => !folderChoices.some(choice => choice.value === root.path))
            .map(root => option(root.path, folderLabel(root.path))));
        folderSelect.replaceChildren(...folderChoices);
        folderSelect.value = folder || '';
        folderSelect.title = folder || t('所有文件夹');
        const categoryChoices = [option('', t('所有分类')), option('favorite', t('收藏'))];
        let current = state.view === 'fav' ? 'favorite' : '';
        const categoryGroups = [
            ['tag', facets.tags, '标签'], ['ucs', facets.ucs, 'UCS'],
            ['filename_category', facets.filename_categories, '文件名分类'], ['group', facets.groups, '分组']
        ];
        for (const [type, items, label] of categoryGroups) {
            if (!items.length) continue;
            const group = el('optgroup');
            group.label = label === 'UCS' ? label : t(label);
            for (const item of items) {
                const value = type === 'group' ? item.id : item.name;
                const key = JSON.stringify([type, value]);
                group.append(option(key, type === 'filename_category' ? ui.filenameCategoryLabel(item.name) : item.name));
                if (state.filter[type] === value) current = key;
            }
            categoryChoices.push(group);
        }
        categorySelect.replaceChildren(...categoryChoices);
        categorySelect.value = current;
        dockControlsKey = key;
    }

    function mixRequest(live = false) {
        return {
            project_id: state.library?.id || 'default',
            rate: target.sample_rate,
            channels: target.channels,
            tracks: tracks.map(track => ({
                gain: track.gain, mute: track.mute, solo: track.solo, channels: track.channels,
                auto_crossfade: autoCrossfade,
                crossfade_curve: crossfadeCurve,
                crossfade_shape: crossfadeShape,
                crossfade_overrides: trackOverlaps(track).flatMap(({ left, right }) => {
                    const curve = track.crossfades.get(overlapKey(left, right));
                    return curve ? [[track.clips.indexOf(left), track.clips.indexOf(right), curve]] : [];
                }),
                crossfade_override_shapes: trackOverlaps(track).flatMap(({ left, right }) => {
                    const shape = track.crossfadeShapes?.get(overlapKey(left, right));
                    return Number.isFinite(shape) && Math.abs(shape) >= 1e-6
                        ? [[track.clips.indexOf(left), track.clips.indexOf(right), shape]] : [];
                }),
                effects: fx.enabled(track.effects, live),
                clips: track.clips.map(({ id, name, maxDuration, peaks, channelPeaks, ...clip }) => clip)
            }))
        };
    }

    async function play() {
        if (!target || !duration() || busy) return say(t('请先选择音频源并添加剪辑'));
        const nominalEnd = duration();
        const start = state.position < Math.max(nominalEnd, renderedMix?.duration || 0) ? state.position : 0;
        const token = ++previewGeneration;
        const rendered = (start > 0 && renderedMix) || playback.renderedPeaks(nominalEnd);
        rendered.truncate(start);
        return fx.preview({ ...mixRequest(true), start }, start, () => {
            state.position = 0;
            if (state.loop && token === previewGeneration && state.workspace === 'wwise') attempt(play);
            syncTransport();
        }, (buffer, time) => {
            if (token !== previewGeneration) return;
            rendered.append(buffer, time);
            renderedMix = rendered;
            $('dawRendered').classList.remove('hidden');
        });
    }

    async function writeback() {
        if (!canDeliver()) return;
        const project = target.project.name;
        const expectedTarget = target;
        const aapi = host === 'audiomesh';
        const adding = newAssetDraft();
        const deliveryName = adding ? assetName() : '';
        const replace = target.delivery === 'replace';
        if (!adding) {
            const parameters = { project, name: source.name, asset: deliveryName, rate: target.sample_rate, channels: target.channels, bits: target.bits };
            const message = t(aapi
                ? '将混音替换为 {project} 中「{name}」的新音源？'
                : replace
                    ? '将当前混音写回 {project} 中的「{name}」？规格 {rate} Hz、{channels} 声道、{bits} bit。原 WAV 会保留恢复备份。'
                    : '将混音交付到 {project} 的素材目录？新 WAV 为 {rate} Hz、{channels} 声道、{bits} bit，原始素材将保留。', parameters);
            const warning = replace && target.library_reference ? `\n\n${t('此 WAV 也被音效库引用，写回后试听会读到更新后的音频。')}` : '';
            if (!await confirm(message + warning)) return;
            if (!canDeliver() || expectedTarget !== target) return;
        }
        pause(true);
        let previous = source;
        busy = true;
        dirtyState(true);
        renderHostLabels();
        renderLog(() => t('正在渲染并验证…'));
        try {
            await fx.finishEditing(tracks.map(track => track.effects));
            const session = { ...mixRequest(), token: target.token,
                ...(adding ? { delivery_name: deliveryName } : {}) };
            const result = await desktop.desktopMedia('writeback', session);
            dirtyState(false);
            if (aapi) {
                if (result.connection) {
                    connection = result.connection;
                    const delivered = connection.sources.find(item => item.id === result.asset_id);
                    if (delivered?.workUnitId) expanded.set(delivered.workUnitId, true);
                    if (!adding) previous = delivered || previous;
                }
                emptySession();
                renderTree();
                renderLog(() => t(result.refresh_required ? '素材已交付。刷新工程后可在列表中查看。'
                    : adding ? '已导入「{name}」到 AudioMesh。可在 Studio 试听、撤销或保存。'
                        : '已交付到 Studio。可在 Studio 试听、撤销或保存。', { name: result.name }));
                say(t('已交付 {name}', { name: result.name }));
            } else if (host === 'wwise' && adding) {
                if (result.connection) connection = result.connection;
                emptySession();
                renderTree();
                renderLog(() => t('已导入「{name}」到 Wwise。可在 Wwise 工程中查看与保存。', { name: result.name }));
                say(t('已导入 {name}', { name: result.name }));
            } else if (replace) {
                emptySession();
                renderLog(() => t('源 WAV 已更新 · Wwise 转换状态待确认'));
                say(t('已更新 Wwise 源 WAV'));
            } else {
                for (const track of tracks) track.effects = fx.create();
                renderControls();
                deliveredFile = result.path;
                renderLog(() => `${t('已交付 {name}', { name: result.name })} · ${t(host === 'fmod'
                    ? '在 FMOD Assets 中右键选择 Import。'
                    : '在 Atom Craft 的素材目录中注册未注册文件。')}`);
                say(t('已交付 {name}', { name: result.name }));
            }
        } catch (error) {
            handleAapiError(error);
            renderLog(() => describeError(error));
            throw error;
        } finally {
            busy = false;
            renderHostLabels();
            dirtyState(dirty);
        }
        if (replace || expectedTarget.delivery === 'audiomesh_replace') await choose(previous, true);
    }

    function playhead(time) {
        if (renderedMix) {
            const total = Math.max(duration(), renderedMix.duration);
            if (renderedMix.painted !== renderedMix.revision) {
                renderedMix.data = Float32Array.from({ length: 1200 }, (_, i) =>
                    Math.max(0, renderedMix.peakBetween(i * total / 1200, (i + 1) * total / 1200)));
                renderedMix.channelData = renderedMix.channels >= 2 ? [0, 1].map(ch =>
                    Float32Array.from({ length: 1200 }, (_, i) =>
                        Math.max(0, renderedMix.channelPeakBetween(ch, i * total / 1200, (i + 1) * total / 1200)))
                ) : null;
                renderedMix.painted = renderedMix.revision;
            }
            const css = getComputedStyle(document.documentElement);
            waveform.renderMain($('dawRenderedWave'), { waveformData: renderedMix.data,
                channelPeaks: renderedMix.channelData, duration: total,
                progress: time / total, backgroundColor: css.getPropertyValue('--bg0'),
                activeColor: css.getPropertyValue('--tx1'), inactiveColor: css.getPropertyValue('--tx2') });
            $('dawDuration').textContent = fmt(total);
        }
        const progress = limit(time / timelineLength(), 0, 1);
        document.querySelectorAll('.track-lane').forEach(lane => lane.style.setProperty('--play', String(progress)));
        const marker = $('dawRuler').querySelector('.ruler-playhead');
        if (marker) marker.style.left = `${progress * 100}%`;
    }

    function bind() {
        bindTree();
        $('dawRenderedWave').onclick = event => {
            if (!renderedMix) return;
            const bounds = event.currentTarget.getBoundingClientRect();
            const resume = playback.active;
            previewGeneration++;
            stop();
            state.position = limit((event.clientX - bounds.left) / bounds.width, 0, 1) *
                Math.max(duration(), renderedMix.duration);
            syncTransport();
            if (resume) attempt(play);
        };
        const on = (id, fn) => { $(id).onclick = () => attempt(fn); };
        const viewport = $('dawRulerViewport');
        const box = $('dawTracks');
        box.addEventListener('scroll', syncRulerScroll, { passive: true });
        new ResizeObserver(layoutTimeline).observe(box);
        const resizeTimeline = factor => { changeZoom(factor); render(); };
        on('timelineZoomIn', () => resizeTimeline(1.5));
        on('timelineZoomOut', () => resizeTimeline(1 / 1.5));
        on('timelineZoomReset', () => resizeTimeline(1));
        for (const [key, [label]] of Object.entries(curves)) {
            const option = el('option');
            setText(option, () => t(label));
            option.value = key;
            $('crossfadeCurve').append(option);
        }
        $('crossfadeCurve').onchange = event => {
            if (busy) return;
            pause();
            crossfadeCurve = event.target.value;
            if (target) dirtyState(true);
            render();
        };
        on('timelinePan', () => {
            if (!selectedClip || target?.channels !== 2 || busy) return;
            panClip = panClip === selectedClip ? null : selectedClip;
            render();
        });
        document.addEventListener('pointerdown', event => {
            if (!event.target.closest('#clipMenu')) closeClipMenu();
        });
        box.addEventListener('scroll', closeClipMenu, { passive: true });
        window.addEventListener('resize', closeClipMenu);
        on('timelineCrossfade', () => {
            if (busy) return;
            pause();
            autoCrossfade = !autoCrossfade;
            if (target) dirtyState(true);
            render();
        });
        for (const area of [viewport, box]) area.addEventListener('wheel', event => {
            if (!event.ctrlKey && !event.metaKey) return;
            event.preventDefault();
            resizeTimeline(event.deltaY < 0 ? 1.25 : 0.8);
        }, { passive: false });
        let scrub;
        const seek = event => {
            const ruler = $('dawRuler').getBoundingClientRect();
            if (!ruler.width) return;
            state.position = limit((event.clientX - ruler.left) / ruler.width * timelineLength(), 0, duration());
            syncTransport();
        };
        for (const area of [viewport, box]) {
            area.onpointerdown = event => {
                if (event.button !== 0 || !target || busy || scrub ||
                    (area === box && !event.target.closest('.lane-playhead'))) return;
                event.preventDefault();
                ui.closeDockEditor();
                scrub = { id: event.pointerId, resume: playback.active };
                pause();
                area.setPointerCapture(event.pointerId);
                seek(event);
            };
            area.onpointermove = event => { if (scrub?.id === event.pointerId) seek(event); };
            area.onpointerup = event => {
                if (scrub?.id !== event.pointerId) return;
                seek(event);
                const resume = scrub.resume;
                scrub = null;
                if (resume && state.position < duration()) attempt(play);
            };
            area.onlostpointercapture = () => { scrub = null; };
        }
        viewport.onkeydown = event => {
            if (!target || busy || !['ArrowLeft', 'ArrowRight', 'Home', 'End'].includes(event.key)) return;
            event.preventDefault();
            ui.closeDockEditor();
            const position = playback.active ? playback.currentTime() : state.position;
            pause();
            state.position = event.key === 'Home' ? 0 : event.key === 'End' ? duration()
                : limit(position + (event.key === 'ArrowLeft' ? -grid : grid), 0, duration());
            syncTransport();
        };
        $('waapiUrl').value = localStorage.getItem('soundbot-waapi') || $('waapiUrl').value;
        for (const id of ['middlewareHost', 'middlewareSettingsHost']) {
            $(id).onchange = event => {
                const next = event.target.value;
                if (next !== host && Object.hasOwn(hosts, next)) attempt(() => disconnect(next));
            };
        }
        renderHostLabels();
        renderLog();
        window.addEventListener('soundbot-language', renderHostLabels);
        const aapiTimer = setInterval(connectAapiWhenAvailable, 1800);
        window.addEventListener('beforeunload', () => {
            clearInterval(aapiTimer);
            releaseContainerCanvases($('dawTracks'));
            releaseContainerCanvases($('miniRows'));
            waveform?.invalidate?.($('dawRenderedWave'));
        });
        on('btnConnectInline', () => connect());
        on('btnWwiseConnect', () => connection ? disconnect() : connect());
        on('btnChooseHostProject', () => connect(true));
        on('btnRevealMiddlewareFile', () => deliveredFile && desktop.revealFile(deliveredFile));
        on('btnExportWwise', writeback);
        on('btnDiscardDraft', async () => {
            if (busy || !target) return;
            if (dirty && !await confirm(t('丢弃当前中间件会话中的编辑？'))) return;
            pendingClips.length = 0;
            emptySession();
            renderTree();
        });
        $('aapiAssetName').oninput = () => { customAssetName = true; };
        on('btnShowLibrary', () => {
            const clip = active()?.clips.find(item => item.id === selectedClip);
            if (clip?.file_id) return ui.locateLibraryItem(clip.file_id);
        });
        on('btnAddTrack', () => {
            if (!target || busy) return;
            if (tracks.length >= 32) throw new Error('会话最多支持 32 条轨道');
            const track = makeTrack({ label: '轨道 {count}', number: tracks.length + 1 });
            tracks.push(track);
            selectedTrack = track.id;
            selectedClip = null;
            dirtyState(true);
            render();
        });
        on('btnMiniInsert', () => insertDock(false));
        on('btnMiniExpand', async () => {
            await ui.switchWorkspace('library');
            if (dockSelection) await ui.select(dockSelection);
        });
        const toggleDock = () => {
            const collapsed = $('bottomStage').classList.toggle('dock-collapsed');
            $('btnMiniClose').setAttribute('aria-expanded', String(!collapsed));
            $('btnMiniClose').textContent = collapsed ? '⌃' : '⌄';
            if (collapsed) hideDock();
            else attempt(loadDock);
            ui.scheduleMiniPeaks();
        };
        on('btnMiniClose', toggleDock);
        const dockRows = $('miniRows');
        dockRows.addEventListener('wheel', event => {
            const { deltaMode, deltaX, deltaY } = event;
            if (event.ctrlKey || event.metaKey || Math.abs(deltaX) >= Math.abs(deltaY) ||
                dockRows.scrollWidth <= dockRows.clientWidth) return;
            const scale = deltaMode === WheelEvent.DOM_DELTA_LINE ? 16
                : deltaMode === WheelEvent.DOM_DELTA_PAGE ? dockRows.clientWidth : 1;
            event.preventDefault();
            dockRows.scrollLeft += deltaY * scale;
        }, { passive: false });
        on('btnMiniPrev', () => dockPrevious.length && loadDock(false, 'previous'));
        on('btnMiniNext', () => dockNextCursor && loadDock(false, 'next'));
        $('miniFolder').onchange = event => {
            const { folder, ...category } = state.filter;
            const path = event.currentTarget.value;
            attempt(() => ui.setFilter(path ? { ...category, folder: path } : category));
        };
        $('miniCategory').onchange = event => {
            const value = event.currentTarget.value;
            const folder = state.filter.folder ? { folder: state.filter.folder } : {};
            if (value === 'favorite') {
                state.view = 'fav';
                attempt(() => ui.setFilter(folder));
            } else if (value) {
                const [type, tag] = JSON.parse(value);
                state.view = type === 'group' ? 'group' : 'tag';
                attempt(() => ui.setFilter({ ...folder, [type]: tag }));
            } else {
                state.view = 'folder';
                attempt(() => ui.setFilter(folder));
            }
        };
        const applyTreeFilter = () => {
            if (state.workspace === 'wwise') $('searchInput').value = $('wwiseFilter').value;
            $('wwiseTree').scrollTop = 0;
            filteredExpansion.clear();
            renderTree();
        };
        $('wwiseFilter').oninput = event => { if (!event.isComposing) applyTreeFilter(); };
        $('wwiseFilter').addEventListener('compositionend', applyTreeFilter);
        let searchTimer;
        const miniSearch = $('miniSearch');
        const updateSearch = (delay = 160) => {
            clearTimeout(searchTimer);
            state.search = miniSearch.value;
            dockRequest?.abort();
            searchTimer = setTimeout(() => attempt(loadDock), delay);
        };
        miniSearch.oninput = event => { if (!event.isComposing) updateSearch(); };
        miniSearch.addEventListener('compositionend', () => updateSearch());
        miniSearch.onkeydown = event => {
            if (event.key === 'Enter' && !event.isComposing) updateSearch(0);
        };
        $('gridPrecision').onchange = () => { grid = Number($('gridPrecision').value); render(); };
        document.querySelectorAll('#snapMode button').forEach(node => {
            node.onclick = () => {
                snap = node.dataset.snap === 'snap';
                document.querySelectorAll('#snapMode button').forEach(item => {
                    item.classList.toggle('on', item === node);
                    item.setAttribute('aria-pressed', String(item === node));
                });
                render();
            };
        });
        document.addEventListener('keydown', event => {
            if (state.workspace === 'wwise' && !state.dockEditing && ['Delete', 'Backspace'].includes(event.key) &&
                event.target.closest('.daw-clip') && !event.target.closest('input,.clip-pan-node')) {
                event.preventDefault();
                removeClip();
            }
        });
    }

    let shownOnce = false;
    window.SoundBotTimeline = {
        show: async () => {
            if (!shownOnce) {
                shownOnce = true;
                renderTree();
                render();
            } else {
                layoutTimeline();
                renderControls();
                syncTransport();
            }
            void loadDock();
        }, duration, auditionEnd, renderTree, loadDock, hideDock,
        hasLibraryClips, discard, stageClip, play, playhead, audioDropLane, dropAudio, insertFromEditor,
        refreshDockRows: () => { if (dockRowsDirty) renderDock(); },
        refreshDockResults: () => { dockQueryKey = null; return loadDock(); },
        isBusy: () => busy,
        refreshLabels: () => {
            renderHostLabels();
            renderTree();
            render();
            renderDock();
            if (!$('bottomStage').classList.contains('dock-collapsed')) attempt(loadDockFilters);
            dirtyState(dirty);
        },
        stepDock: direction => {
            const at = dockItems.findIndex(item => item.id === dockSelection?.id);
            const next = dockItems[at + direction];
            if (next) return editDockItem(next);
        },
        step: direction => {
            const items = projectSources();
            const at = items.findIndex(item => item.id === source?.id);
            const next = items[Math.max(0, Math.min(items.length - 1, at + direction))];
            if (next) return choose(next);
        },
        resetSelection: async () => {
            if (host !== 'wwise') return;
            const previous = source;
            emptySession();
            if (previous && connection) await choose(previous, true);
        }
    };
    document.addEventListener('DOMContentLoaded', () => { if (desktop) bind(); });
})();
