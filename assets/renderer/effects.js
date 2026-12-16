/* Inspector controls for the same effects used by preview and delivery. */
(() => {
    const ui = window.SoundBotWorkspace;
    const { $, state, api, desktop, el, button, say, attempt } = ui;
    const { t, setText, describeError } = window.SoundBotI18n;
    const equalizer = window.SoundBotEqualizer;
    const playback = window.SoundBotPlayback;
    const builtins = {
        normalize: { name: '响度标准化', type: '响度', controls: [
            ['target', '目标 LUFS', -24, -12, -16, 0.5], ['peak', '真峰值 dBTP', -6, 0, -1, 0.1]
        ] },
        eq: { name: '参数均衡器', type: '均衡' },
        compressor: { name: '压缩器', type: '动态', controls: [
            ['threshold', '阈值 dB', -48, 0, -24, 0.5], ['ratio', '压缩比', 1, 12, 4, 0.1]
        ] },
        reverb: { name: '混响', type: '混响', controls: [
            ['mix', '干湿比 %', 0, 100, 30, 1], ['size', '空间大小 %', 0, 100, 55, 1],
            ['damping', '高频阻尼 %', 0, 100, 45, 1], ['width', '立体声宽度 %', 0, 100, 100, 1]
        ] }
    };
    const defaults = kind => ({
        kind, on: false,
        values: Object.fromEntries((builtins[kind].controls || []).map(([key, , , , value]) => [key, value])),
        ...(kind === 'eq' && { bands: equalizer.defaults() })
    });
    const create = () => Object.keys(builtins).map(defaults);
    function resetEffect(effect) {
        if (builtins[effect.kind]) Object.assign(effect, defaults(effect.kind));
        else if (!editingPlugins.has(effect)) {
            delete effect.plugin_state;
            effect.instance = crypto.randomUUID().replaceAll('-', '');
            effect.on = true;
        }
    }
    const activeBand = band => band.enabled && (band.gain !== 0 || band.shape.endsWith('_cut'));
    const enabled = (chain, live = false) => (chain || []).filter(item => item.on && (!item.bands || item.bands.some(activeBand)))
        .map(({ kind, values, plugin_id, plugin_state, instance, bands }) => ({
            kind, values: { ...values }, ...(plugin_id && { plugin_id }),
            ...(plugin_state && { plugin_state }),
            ...(live && instance && { plugin_instance: instance }),
            ...(bands && { bands: bands.filter(activeBand).map(band => ({ ...band })) })
        }));
    const editingPlugins = new WeakMap();
    let openingPlugin;
    const pluginNames = new Map();
    let draggedPlugin;
    let current;
    let analyzingSource = false;
    let peak = [0, 0];
    let paintSpectrum;
    let spectrumWasActive;
    let disposeEditor;
    let meterSettled = false;
    const loudnessCache = new Map();
    const redraw = [];

    function draw(canvas, effect) {
        const width = canvas.clientWidth;
        const height = canvas.clientHeight;
        if (!width || !height) return;
        const scale = Math.max(2, Math.min(3, devicePixelRatio || 1));
        canvas.width = Math.round(width * scale);
        canvas.height = Math.round(height * scale);
        const context = canvas.getContext('2d');
        const css = getComputedStyle(document.documentElement);
        context.setTransform(scale, 0, 0, scale, 0, 0);
        context.strokeStyle = css.getPropertyValue('--line2');
        context.beginPath();
        context.moveTo(0, height / 2);
        context.lineTo(width, height / 2);
        context.stroke();
        context.strokeStyle = css.getPropertyValue('--tx1');
        context.lineWidth = 1.5;
        context.beginPath();
        const v = effect.values;
        for (let x = 0; x <= width; x++) {
            const f = x / width;
            const y = effect.kind === 'compressor'
                    ? 1 - f + Math.max(0, f - (v.threshold + 48) / 48) * (1 - 1 / v.ratio)
                    : 0.5 - Math.sin(Math.PI * f) * (v.target + 24) / 40;
            if (x) context.lineTo(x, height * y);
            else context.moveTo(x, height * y);
        }
        context.stroke();
    }

    function knob({ label, min, max, step, read, write, scale = 'linear', digits = 1, editable = false }) {
        const wrapper = el('div', null, 'knob-wrap');
        const slider = el('div', null, 'knob');
        slider.setAttribute('role', 'slider');
        slider.setAttribute('aria-label', label);
        slider.setAttribute('aria-valuemin', min);
        slider.setAttribute('aria-valuemax', max);
        slider.innerHTML = '<svg width="46" height="46" viewBox="0 0 46 46" aria-hidden="true">' +
            '<circle cx="23" cy="23" r="19" transform="rotate(135 23 23)" fill="none" stroke="var(--line2)" stroke-width="3" stroke-dasharray="89.5 119.4" stroke-linecap="round"/>' +
            '<circle class="arc" cx="23" cy="23" r="19" transform="rotate(135 23 23)" fill="none" stroke="currentColor" stroke-width="3" stroke-linecap="round"/>' +
            '<circle cx="23" cy="23" r="12" fill="var(--bg3)"/></svg>';
        const arc = slider.querySelector('.arc');
        const value = el(editable ? 'input' : 'span', '', 'k-val');
        const toPosition = scale === 'log'
            ? now => Math.log(now / min) / Math.log(max / min)
            : now => (now - min) / (max - min);
        const fromPosition = scale === 'log'
            ? position => min * (max / min) ** position
            : position => min + (max - min) * position;
        let disabled;
        const update = (inactive = false) => {
            disabled = inactive;
            const now = disabled ? null : read();
            const display = now == null ? '—' : now.toFixed(digits);
            slider.tabIndex = disabled ? -1 : 0;
            slider.setAttribute('aria-disabled', String(disabled));
            if (now == null) slider.removeAttribute('aria-valuenow');
            else slider.setAttribute('aria-valuenow', now);
            arc.style.strokeDasharray = `${now == null ? 0 : toPosition(now) * 89.5} 119.4`;
            wrapper.classList.toggle('disabled', disabled);
            if (editable) {
                value.disabled = disabled;
                value.value = display;
            } else value.textContent = display;
        };
        const set = raw => {
            const rounded = Math.round(raw / step) * step;
            const next = Number(Math.min(max, Math.max(min, rounded)).toFixed(Math.max(digits, 2)));
            if (!disabled && Number.isFinite(next) && next !== read()) write(next);
        };
        slider.onpointerdown = event => {
            if (event.button !== 0 || disabled) return;
            event.preventDefault();
            slider.focus({ preventScroll: true });
            const { pointerId, clientY, shiftKey } = event;
            const initial = toPosition(read());
            const travel = (editable ? 220 : 120) * (shiftKey ? 5 : 1);
            const drag = new AbortController();
            const options = { signal: drag.signal };
            const finish = pointer => {
                if (pointer.pointerId === pointerId) drag.abort();
            };
            slider.setPointerCapture(pointerId);
            window.addEventListener('pointermove', pointer => {
                if (pointer.pointerId !== pointerId) return;
                if (!slider.isConnected || !(pointer.buttons & 1)) return drag.abort();
                const position = Math.min(1, Math.max(0, initial + (clientY - pointer.clientY) / travel));
                set(fromPosition(position));
            }, options);
            window.addEventListener('pointerup', finish, options);
            window.addEventListener('pointercancel', finish, options);
            window.addEventListener('blur', () => drag.abort(), options);
        };
        slider.onkeydown = event => {
            const direction = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1 }[event.key];
            if (!direction || disabled) return;
            event.preventDefault();
            const now = read();
            set(scale === 'log' ? now * (max / min) ** (direction * 0.01) : now + step * direction);
        };
        if (editable) {
            value.type = 'text';
            value.inputMode = 'decimal';
            value.setAttribute('aria-label', label);
            value.onfocus = () => value.select();
            value.onchange = () => {
                if (value.value.trim()) set(Number(value.value.replace(',', '.')));
                update(disabled);
            };
            value.onkeydown = event => {
                if (event.key === 'Escape') {
                    event.stopPropagation();
                    update(disabled);
                    value.blur();
                }
                if (event.key === 'Enter') value.blur();
            };
        }
        wrapper.append(slider, value, el('span', label, 'k-name'));
        return { root: wrapper, update };
    }

    async function editPlugin(effect, context) {
        if (editingPlugins.has(effect)) return desktop.desktopMedia('focus-plugin-editor', { instance: effect.instance });
        const instance = effect.instance;
        return openPlugin(effect, context, { id: effect.plugin_id, instance, state: effect.plugin_state, values: effect.values });
    }

    async function openPlugin(effect, context, payload, candidate = false) {
        if (openingPlugin) return;
        const notice = el('dialog', null, 'plugin-loading');
        const label = el('div', t('正在加载插件：{name}', { name: effect.name }));
        notice.setAttribute('aria-label', label.textContent);
        notice.append(label, el('progress'));
        document.body.append(notice);
        notice.show();
        openingPlugin = effect;
        const add = plugin => {
            if (!candidate || effect.plugin_id || !plugin) return;
            effect.plugin_id = plugin.id;
            effect.name = plugin.name;
            pluginNames.set(plugin.id, plugin.name);
            context.chain.push(effect);
            context.changed();
        };
        const edit = desktop.desktopMedia(candidate ? 'load-plugin-editor' : 'edit-plugin', {
            ...payload, dark: document.documentElement.dataset.theme !== 'light'
        });
        const complete = edit.then(result => {
            add(result?.plugin);
            if (result?.editor_unavailable) say(t('无法打开 VST3 编辑窗口'));
            if (!result?.changed || !context.chain.includes(effect)) return;
            effect.plugin_state = result.state;
            effect.values = {};
            context.changed({ live: true });
        });
        editingPlugins.set(effect, complete);
        let ready = false;
        const clear = () => { notice.remove(); if (openingPlugin === effect) openingPlugin = null; };
        const poll = async () => {
            while (!ready) {
                await new Promise(resolve => setTimeout(resolve, 220));
                if (ready) return;
                const status = await api.get(`/api/v1/effects/editors/${effect.instance}`).catch(() => null);
                if (!ready && status?.ready) {
                    add(status.plugin);
                    clear();
                    if (!candidate && effect.on && context.chain.includes(effect)) context.changed();
                    if (current?.chain === context.chain) render();
                    return;
                }
            }
        };
        try {
            void poll();
            await complete;
        } finally {
            ready = true;
            clear();
            editingPlugins.delete(effect);
            if (candidate) pluginCatalog = undefined;
            if (current?.chain === context.chain) render();
        }
    }

    async function finishEditing(chains) {
        const edits = chains.flat().filter(effect => effect?.on && editingPlugins.has(effect));
        await Promise.all(edits.map(async effect => {
            const edit = editingPlugins.get(effect);
            await desktop.desktopMedia('close-plugin-editor', { instance: effect.instance });
            await edit;
        }));
    }

    async function preview(request, offset, onEnd, onRendered) {
        const plugins = [request.master_effects || [], ...request.tracks.flatMap(track =>
            [track.effects || [], ...track.clips.map(clip => clip.effects || [])])].flat()
            .filter(effect => effect.plugin_id);
        const requestId = plugins.length ? crypto.randomUUID() : undefined;
        const warningsPath = `/api/v1/preview/${requestId}/warnings`;
        let interval;
        const report = async () => {
            try {
                const { plugins: warnings } = await api.get(warningsPath);
                const messages = Object.entries(warnings).map(([id, reason]) =>
                    t('试听已旁通 {name}：{reason}', { name: pluginNames.get(id) || 'VST3', reason: describeError(reason) }));
                if (messages.length) say(messages.join('\n'));
            } catch {
                // The warning request is independent of the audio stream.
            }
        };
        try {
            await playback.playPCM(api.url('/api/v1/preview'), {
                method: 'POST', headers: { 'Content-Type': 'application/json' },
                body: JSON.stringify({ ...request, include_tail: true, request_id: requestId })
            }, offset, onEnd, requestId ? () => {
                void report();
                interval = setInterval(report, 1500);
            } : undefined, onRendered);
        } finally {
            clearInterval(interval);
            if (requestId) void report();
        }
    }

    function movePlugin(context, effect, index) {
        const chain = context.chain;
        const previous = chain.indexOf(effect);
        if (previous < 0 || previous === index || index < 0 || index >= chain.length ||
            chain[index].kind === 'normalize') return;
        chain.splice(previous, 1);
        chain.splice(index, 0, effect);
        context.changed();
        render();
        $('rack').children[index]?.querySelector('.vst-editor')?.focus({ preventScroll: true });
    }

    function pluginRow(effect, context) {
        const { chain, changed } = context;
        const index = chain.indexOf(effect);
        const row = el('div', null, 'vst-row');
        const iconButton = (text, label, callback, className = '') => {
            const control = button(text, callback, `vst-action ${className}`);
            control.title = label;
            control.setAttribute('aria-label', label);
            return control;
        };
        const handle = el('span', '⠿', 'vst-grab');
        handle.draggable = true;
        handle.title = t('拖动调整效果顺序');
        handle.ondragstart = event => {
            draggedPlugin = { chain, effect };
            event.dataTransfer.effectAllowed = 'move';
            event.dataTransfer.setData('application/x-soundbot-vst', 'reorder');
            row.classList.add('dragging');
        };
        handle.ondragend = () => {
            draggedPlugin = null;
            row.classList.remove('dragging');
            $('rack').querySelectorAll('.vst-drop-top,.vst-drop-bottom').forEach(node =>
                node.classList.remove('vst-drop-top', 'vst-drop-bottom'));
        };
        const name = button(effect.name, () => attempt(() => editPlugin(effect, context)), 'vst-editor');
        name.title = t(editingPlugins.has(effect) ? 'VST3 编辑窗口已打开' : '打开插件界面');
        name.setAttribute('aria-label', `${effect.name} · ${name.title}`);
        const toggle = iconButton('⏻', t('旁通插件'), () => {
            effect.on = !effect.on;
            toggle.setAttribute('aria-pressed', String(!effect.on));
            row.classList.toggle('bypassed', !effect.on);
            changed();
        }, 'vst-power');
        toggle.setAttribute('aria-pressed', String(!effect.on));
        row.classList.toggle('bypassed', !effect.on);
        const up = iconButton('↑', t('上移'), () => movePlugin(context, effect, index - 1));
        up.disabled = index < 1 || chain[index - 1]?.kind === 'normalize';
        const down = iconButton('↓', t('下移'), () => movePlugin(context, effect, index + 1));
        down.disabled = index >= chain.length - 1;
        const remove = iconButton('×', t('移除插件'), async () => {
            chain.splice(chain.indexOf(effect), 1);
            changed();
            render();
            if (editingPlugins.has(effect)) {
                await desktop.desktopMedia('close-plugin-editor', { instance: effect.instance });
            }
        }, 'vst-remove');
        row.append(handle, name, toggle, up, down, remove);
        return row;
    }

    function acceptPluginDrop(row, effect, context) {
        const accepts = event => draggedPlugin?.chain === context.chain && draggedPlugin.effect !== effect &&
            effect.kind !== 'normalize' && event.dataTransfer.types.includes('application/x-soundbot-vst');
        const below = event => event.clientY >= row.getBoundingClientRect().top + row.offsetHeight / 2;
        const clear = () => row.classList.remove('vst-drop-top', 'vst-drop-bottom');
        row.ondragover = event => {
            if (!accepts(event)) return;
            event.preventDefault();
            event.dataTransfer.dropEffect = 'move';
            const after = below(event);
            row.classList.toggle('vst-drop-top', !after);
            row.classList.toggle('vst-drop-bottom', after);
        };
        row.ondragleave = event => { if (!row.contains(event.relatedTarget)) clear(); };
        row.ondrop = event => {
            clear();
            if (!accepts(event)) return;
            event.preventDefault();
            const chain = context.chain;
            const source = draggedPlugin.effect;
            const targetIndex = chain.indexOf(effect) + Number(below(event));
            movePlugin(context, source, targetIndex - Number(chain.indexOf(source) < targetIndex));
        };
    }

    function render() {
        const rack = $('rack');
        disposeEditor?.();
        disposeEditor = null;
        for (const canvas of rack.querySelectorAll('canvas')) {
            canvas.width = 0;
            canvas.height = 0;
        }
        redraw.length = 0;
        paintSpectrum = null;
        const { chain, label, changed, rate } = current || {};
        $('fxChainLabel').textContent = label || t('效果器');
        $('btnAddEffect').disabled = !chain;
        $('btnResetEffects').disabled = !chain?.length;
        rack.replaceChildren();
        if (!chain) return;
        for (const effect of chain) {
            if (effect.kind === 'vst3') {
                const row = pluginRow(effect, current);
                acceptPluginDrop(row, effect, current);
                rack.append(row);
                continue;
            }
            const definition = builtins[effect.kind];
            const card = el('div', null, `fx-card ${effect.on ? 'on' : 'off'}`);
            const head = el('div', null, 'fx-head');
            let editor;
            const syncToggle = () => {
                toggle.setAttribute('aria-checked', String(effect.on));
                toggle.classList.toggle('on', effect.on);
                card.classList.toggle('on', effect.on);
                card.classList.toggle('off', !effect.on);
            };
            const toggle = button('', () => {
                effect.on = !effect.on;
                syncToggle();
                changed();
            }, `switch ${effect.on ? 'on' : ''}`);
            const reset = () => {
                resetEffect(effect);
                if (editor) {
                    syncToggle();
                    editor.reset();
                } else {
                    const index = chain.indexOf(effect);
                    render();
                    rack.children[index]?.querySelector('.fx-reset')?.focus({ preventScroll: true });
                }
                changed();
            };
            const resetButton = button(t('复位'), reset, 'ghost-btn fx-reset');
            resetButton.title = t('恢复此效果器默认值');
            toggle.setAttribute('role', 'switch');
            toggle.setAttribute('aria-label', effect.name || t(definition?.name || 'VST3'));
            toggle.setAttribute('aria-checked', String(effect.on));
            head.append(el('span', effect.name || t(definition?.name || 'VST3'), 'fx-name'),
                el('span', t(definition?.type || 'VST3'), 'fx-type'), resetButton, toggle);
            card.append(head);
            if (effect.kind === 'eq') {
                editor = equalizer.editor(effect, changed, rate, knob, reset);
                paintSpectrum = editor.paint;
                disposeEditor = editor.dispose;
                redraw.push(editor.paint);
                card.append(editor.root);
            } else {
                const reverb = effect.kind === 'reverb';
                const body = el('div', null, reverb ? 'fx-body reverb-controls' : 'fx-body');
                const curve = reverb ? null : el('canvas', null, 'fx-curve');
                const repaint = () => { if (curve) draw(curve, effect); };
                if (curve) redraw.push(repaint);
                for (const [key, name, min, max, , step] of definition.controls) {
                    const control = knob({ label: t(name), min, max, step, read: () => effect.values[key], write: next => {
                        effect.values[key] = next;
                        control.update();
                        repaint();
                        changed();
                    } });
                    control.update();
                    body.append(control.root);
                }
                if (curve) body.append(curve);
                card.append(body);
            }
            acceptPluginDrop(card, effect, current);
            rack.append(card);
        }
        requestAnimationFrame(() => redraw.forEach(paint => paint()));
    }

    function useRack(chain, label, changed, rate = 48000) {
        const locale = window.SoundBotI18n.language;
        if (current?.chain === chain && current?.label === label && current?.rate === rate && current?.locale === locale) return;
        current = { chain, label, changed, rate, locale };
        render();
    }

    let pluginCatalog;
    let pluginGrouping = 'type';
    const effectTypes = {
        analyzer: '分析', delay: '延迟', distortion: '失真', dynamics: '动态', eq: '均衡',
        filter: '滤波', modulation: '调制', pitch: '移调', restoration: '音频修复',
        reverb: '混响', spatial: '空间处理', utility: '音频工具', mastering: '母带处理'
    };
    const nonEffectTypes = { instrument: '乐器', sampler: '采样器', synth: '合成器', generator: '信号发生器' };

    function discover(refresh = false) {
        if (refresh || !pluginCatalog) {
            const request = api.get('/api/v1/effects/plugins');
            pluginCatalog = request;
            request.catch(() => {
                if (pluginCatalog === request) pluginCatalog = undefined;
            });
        }
        return pluginCatalog;
    }

    function emptyCatalog(available) {
        return el('p', t(available ? '标准安装目录中未找到可添加的效果器。' : 'VST3 宿主组件不可用。'));
    }

    function renderPluginList(root, { available, plugins, excluded = [] }, query = '', choose) {
        const needle = query.trim().toLocaleLowerCase();
        const typeNames = plugin => plugin.types?.map(type => t(effectTypes[type])).filter(Boolean) || [];
        const matches = plugins.filter(plugin => [plugin.name, plugin.vendor, ...typeNames(plugin)]
            .some(text => text?.toLocaleLowerCase().includes(needle)));
        const groups = new Map();
        const pending = [];
        const row = plugin => {
            const node = choose ? button(null, () => choose(plugin), 'ghost-btn plugin-choice')
                : el('div', null, 'plugin-choice');
            const name = el('span', null, 'plugin-catalog-name');
            const description = [plugin.vendor, ...typeNames(plugin)].filter(Boolean).join(' · ');
            name.append(el('span', plugin.name));
            if (description) name.append(el('span', description, 'plugin-catalog-meta'));
            node.append(name);
            return node;
        };
        for (const plugin of matches) {
            if (plugin.kind === 'unknown') {
                pending.push(plugin);
                continue;
            }
            const title = pluginGrouping === 'vendor' ? plugin.vendor || t('未知厂商')
                : typeNames(plugin)[0] || t('其他效果器');
            if (!groups.has(title)) groups.set(title, []);
            groups.get(title).push(plugin);
        }
        const collator = new Intl.Collator(window.SoundBotI18n.language, { numeric: true });
        const groupNodes = [...groups].sort(([a], [b]) => collator.compare(a, b)).map(([title, entries]) => {
            const section = el('section', null, 'plugin-group');
            section.append(el('h4', title), ...entries.map(row));
            return section;
        });
        if (pending.length) {
            const details = el('details', null, 'plugin-group plugin-pending');
            details.open = Boolean(needle || root.querySelector('.plugin-pending')?.open);
            details.append(el('summary', t('待识别插件（{count}）', { count: pending.length })),
                el('p', t('这些插件未声明类型。选中后会核实是否为效果器。'), 'plugin-catalog-meta'),
                ...pending.map(row));
            groupNodes.push(details);
        }
        if (!matches.length) groupNodes.push(needle ? el('p', t('没有匹配的插件。')) : emptyCatalog(available));
        if (!choose && excluded.length) {
            const details = el('details', null, 'plugin-group');
            details.append(el('summary', t('已跳过的乐器和发生器（{count}）', { count: excluded.length })));
            for (const plugin of excluded) {
                const types = [plugin.vendor, t(nonEffectTypes[plugin.kind])].filter(Boolean).join(' · ');
                details.append(el('div', plugin.name, 'plugin-catalog-name'), el('div', types, 'plugin-catalog-meta'));
            }
            groupNodes.push(details);
        }
        root.replaceChildren(...groupNodes);
    }

    async function settings(refresh = false) {
        const results = $('settingsPlugins');
        const scan = $('btnScanPlugins');
        scan.disabled = true;
        results.replaceChildren(el('p', t('正在扫描插件…')));
        try {
            renderPluginList(results, await discover(refresh));
        } catch (error) {
            results.replaceChildren();
            throw error;
        } finally {
            scan.disabled = false;
        }
    }

    async function pick() {
        const context = current;
        if (openingPlugin) return;
        if (!context?.chain || context.chain.length >= 12) return say(t('单条效果链最多 12 个效果器'));
        const dialog = $('pluginDialog');
        const choices = $('pluginChoices');
        const query = $('pluginFilter');
        const group = $('pluginGrouping');
        if (dialog.open) return;
        query.value = '';
        group.value = pluginGrouping;
        query.disabled = group.disabled = true;
        query.oninput = null;
        group.onchange = null;
        choices.replaceChildren(el('p', t('正在扫描插件…')));
        dialog.showModal();
        let catalog;
        try {
            catalog = await discover();
        } catch (error) {
            if (dialog.open) dialog.close();
            throw error;
        }
        if (!dialog.open || current?.chain !== context.chain) return;
        const choose = plugin => {
            if (current?.chain !== context.chain || !dialog.open) return;
            const effect = { kind: 'vst3', name: plugin.name, values: {}, on: true,
                instance: crypto.randomUUID().replaceAll('-', '') };
            dialog.close();
            return openPlugin(effect, context, { ...plugin, instance: effect.instance }, true);
        };
        const show = () => renderPluginList(choices, catalog, query.value, choose);
        query.disabled = group.disabled = !catalog.plugins.length;
        query.oninput = show;
        group.onchange = () => { pluginGrouping = group.value; show(); };
        show();
    }

    function resetLoudness() {
        meterSettled = false;
        playback.resetMeterReading();
        for (const id of ['lufsI', 'lufsTp', 'lufsLra']) $(id).textContent = '—';
        if ($('fileChannelPeaks')) $('fileChannelPeaks').textContent = '';
        setText($('fileLoudnessStatus'), '');
        syncMeterChannels();
        void measure();
    }

    function currentMeterChannels() {
        if (playback.active) return playback.activeChannels?.() === 1 ? 1 : 2;
        if (state.workspace === 'library' && state.selected?.channels === 1) return 1;
        return 2;
    }

    function syncMeterChannels() {
        const ch = currentMeterChannels();
        const chStr = String(ch);
        const editorMeters = document.querySelector('.channel-meters');
        if (editorMeters && editorMeters.dataset.channels !== chStr) {
            editorMeters.dataset.channels = chStr;
            const labelL = editorMeters.querySelector('.ch:first-child span');
            if (labelL) labelL.textContent = ch === 1 ? 'M' : 'L';
        }
        const vstMeters = document.querySelector('#liveMeterPanel .meters');
        if (vstMeters && vstMeters.dataset.channels !== chStr) {
            vstMeters.dataset.channels = chStr;
            const mLabelL = $('mLabelL');
            if (mLabelL) mLabelL.textContent = ch === 1 ? 'M' : 'L';
        }
        const caption = $('liveMeterChannelBadge');
        if (caption) caption.textContent = ch === 1 ? t('单声道') : t('立体声');
    }

    async function measure() {
        const file = state.selected;
        const library = state.library?.id;
        if ($('vstPanel').classList.contains('hidden') || state.workspace !== 'library' ||
            !library || !file || file.missing) return;
        const key = JSON.stringify([library, file.id, file.source_fingerprint]);
        const stillSelected = () => state.workspace === 'library' && state.library?.id === library && state.selected === file;
        const display = result => {
            for (const [metric, id] of [['integrated', 'lufsI'], ['true_peak', 'lufsTp'], ['range', 'lufsLra']]) {
                const value = metric === 'integrated' && result.true_peak == null ? null : result[metric];
                $(id).textContent = value?.toFixed(1) ?? '−∞';
            }
            const peakEl = $('fileChannelPeaks');
            if (peakEl) {
                const chPeaks = result.channel_peaks;
                if (Array.isArray(chPeaks) && chPeaks.length >= 2) {
                    const fmtDb = v => v == null ? '−∞' : v.toFixed(1);
                    peakEl.textContent = `L ${fmtDb(chPeaks[0])} · R ${fmtDb(chPeaks[1])} dBFS`;
                } else if (Array.isArray(chPeaks) && chPeaks.length === 1) {
                    peakEl.textContent = `M ${chPeaks[0] == null ? '−∞' : chPeaks[0].toFixed(1)} dBFS`;
                } else {
                    peakEl.textContent = '';
                }
            }
            setText($('fileLoudnessStatus'), '');
        };
        if (loudnessCache.has(key)) {
            const hit = loudnessCache.get(key);
            loudnessCache.delete(key);
            loudnessCache.set(key, hit);
            return display(hit);
        }
        setText($('fileLoudnessStatus'), () => t('分析中…'));
        // The server may still be decoding after a client abort. Keep a single
        // in-flight analysis and pick up the latest selection when it finishes.
        if (analyzingSource) return;
        analyzingSource = true;
        const path = `/api/v1/files/${encodeURIComponent(file.id)}/loudness?project_id=${encodeURIComponent(library)}`;
        try {
            const result = await api.get(path);
            if (loudnessCache.size >= 64) loudnessCache.delete(loudnessCache.keys().next().value);
            loudnessCache.set(key, result);
            if (stillSelected()) display(result);
        } catch {
            if (stillSelected()) setText($('fileLoudnessStatus'), () => t('无法分析原文件'));
        } finally {
            analyzingSource = false;
            if (!stillSelected()) void measure();
        }
    }

    function meters(levels = [0, 0]) {
        const visible = !$('vstPanel').classList.contains('hidden');
        const { values, clipping } = playback.meterReading();
        const hasValues = Boolean(values.momentary != null || values.integrated != null || values.truePeak != null);
        if (!playback.active && !clipping && !hasValues && peak[0] === 0 && peak[1] === 0 && !spectrumWasActive) {
            if (meterSettled) return;
            meterSettled = true;
        } else {
            meterSettled = false;
        }
        syncMeterChannels();
        const ch = currentMeterChannels();
        for (const [i, name] of ['L', 'R'].entries()) {
            const amplitude = ch === 1 && i === 1 ? 0 : (levels[i] || 0);
            const percent = Math.min(100, Math.max(0, (20 * Math.log10(amplitude) + 60) / 60 * 100));
            peak[i] = playback.active && !(ch === 1 && i === 1) ? Math.max(percent, peak[i] - 1.1) : 0;
            if (visible) {
                $(`m${name}`).style.height = `${percent}%`;
                $(`m${name}`).parentElement.classList.toggle('overload', Boolean(clipping & (1 << i)));
                $(`p${name}`).style.bottom = `${peak[i]}%`;
            }
            $(`ch${name}`).style.height = `${percent}%`;
            $(`chP${name}`).style.bottom = `${peak[i]}%`;
        }
        if (!visible) return;
        $('lufsM').textContent = values.momentary?.toFixed(1) ?? '−∞';
        $('liveIntegrated').textContent = values.integrated?.toFixed(1) ?? '—';
        $('liveLra').textContent = values.range?.toFixed(1) ?? '—';
        $('liveTruePeak').textContent = Math.abs(values.truePeak) < 0.05 && values.truePeak != null
            ? '0.0' : values.truePeak?.toFixed(1) ?? '−∞';
        const liveChPeaks = $('liveChannelPeaks');
        if (liveChPeaks) {
            const tp = values.channelTruePeaks;
            if (Array.isArray(tp) && tp.length >= 2 && ch >= 2) {
                const fmtDb = v => v == null ? '−∞' : (Math.abs(v) < 0.05 ? '0.0' : v.toFixed(1));
                liveChPeaks.textContent = `L ${fmtDb(tp[0])} · R ${fmtDb(tp[1])}`;
            } else if (Array.isArray(tp) && tp.length >= 1 && ch === 1) {
                const v = tp[0];
                liveChPeaks.textContent = `M ${v == null ? '−∞' : (Math.abs(v) < 0.05 ? '0.0' : v.toFixed(1))}`;
            } else {
                liveChPeaks.textContent = '';
            }
        }
        $('truePeakMetric').classList.toggle('overload', Boolean(clipping));
        $('peakWarning').disabled = !clipping;
        if (paintSpectrum) {
            const spectrum = playback.spectrum();
            if (spectrum || spectrumWasActive) paintSpectrum(spectrum);
            spectrumWasActive = Boolean(spectrum);
        }
    }

    document.addEventListener('DOMContentLoaded', () => {
        $('btnResetEffects').onclick = () => {
            if (!current?.chain) return;
            current.chain.forEach(resetEffect);
            current.changed();
            render();
        };
        $('btnAddEffect').onclick = () => attempt(pick);
        $('btnClosePlugins').onclick = () => $('pluginDialog').close();
        $('peakWarning').onclick = () => playback.clearPeakWarning();
        $('btnScanPlugins').onclick = () => attempt(() => settings(true));
        new MutationObserver(() => redraw.forEach(paint => paint()))
            .observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
    });

    window.SoundBotEffects = { create, enabled, useRack, resetLoudness, settings, discover, meters, preview, finishEditing,
        refreshLayout: () => {
            meterSettled = false;
            redraw.forEach(paint => paint());
            void measure();
        } };
})();
