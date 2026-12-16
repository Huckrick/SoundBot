(function (global) {
    'use strict';

    const namespace = global.SoundBotRenderer = global.SoundBotRenderer || {};
    const layerCache = new WeakMap();
    const miniCache = new WeakMap();

    function isValidData(value) {
        return (Array.isArray(value) || value instanceof Float32Array) && value.length > 0 && value.every(Number.isFinite);
    }

    function isValidChannels(value) {
        return Array.isArray(value) && value.length >= 2 && isValidData(value[0]) && isValidData(value[1]);
    }

    function isValidBipolar(value) {
        return (Array.isArray(value) || value instanceof Float32Array)
            && value.length >= 2
            && (value.length % 2) === 0;
    }

    function isValidBipolarChannels(value) {
        return Array.isArray(value) && value.length >= 2 && isValidBipolar(value[0]) && isValidBipolar(value[1]);
    }

    function resolveWaveform(input, explicitChannels) {
        if (isValidData(input)) {
            return {
                peaks: input,
                channelPeaks: isValidChannels(explicitChannels) ? explicitChannels : null
            };
        }
        if (input && typeof input === 'object' && isValidData(input.peaks)) {
            const ch = explicitChannels || input.channelPeaks || input.channel_peaks;
            return {
                peaks: input.peaks,
                channelPeaks: isValidChannels(ch) ? ch : null
            };
        }
        return { peaks: null, channelPeaks: null };
    }

    function syncFromPeaks(sound) {
        if (sound && !isValidData(sound.waveform) && isValidData(sound.peaks)) sound.waveform = sound.peaks;
        return sound;
    }

    function getForSound(sound) {
        syncFromPeaks(sound);
        if (isValidData(sound?.waveform)) return sound.waveform;
        if (isValidData(sound?.peaks)) return sound.peaks;
        return null;
    }

    function fileIdForSound(sound) {
        const fileId = sound?.fileId;
        return typeof fileId === 'string' && fileId.trim() ? fileId : null;
    }

    function applyPayload(sound, payload, invalidMessage = 'Invalid waveform data') {
        if (!payload || !isValidData(payload.peaks)) throw new Error(invalidMessage);
        sound.waveform = payload.peaks;
        sound.peaks = payload.peaks;
        sound.channelPeaks = isValidChannels(payload.channel_peaks) ? payload.channel_peaks : null;
        sound.waveformDuration = payload.duration;
        sound.waveformSampleRate = payload.sample_rate;
        sound.waveformChannels = payload.channels;
        sound.waveformError = null;
        if (payload.file_id && !sound.fileId) sound.fileId = payload.file_id;
        invalidate();
        return payload;
    }

    async function requestForSound(sound, options = {}) {
        const backendAPI = options.backendAPI;
        if (!backendAPI) throw new Error(options.unavailableMessage || 'Waveform API is unavailable');
        const fileId = fileIdForSound(sound);
        if (fileId && backendAPI.getWaveformById) {
            return backendAPI.getWaveformById(
                fileId,
                options.projectId || 'default',
                options.requestId || null
            );
        }
        if (sound?.filePath && backendAPI.getWaveform) {
            return backendAPI.getWaveform(sound.filePath, options.requestId || null);
        }
        throw new Error(options.unavailableMessage || 'Waveform API is unavailable');
    }

    function releaseCanvas(canvas) {
        if (!canvas) return;
        canvas.width = 0;
        canvas.height = 0;
    }

    function releaseLayerEntry(entry) {
        if (!entry) return;
        releaseCanvas(entry.inactiveLayer);
        releaseCanvas(entry.activeLayer);
    }

    function surface(canvas, fallbackWidth, fallbackHeight, maxDpr = 3) {
        const rect = canvas.getBoundingClientRect();
        const width = Math.max(1, Math.round(rect.width || fallbackWidth));
        const height = Math.max(1, Math.round(rect.height || fallbackHeight));
        const rawDpr = Math.max(2, Math.min(maxDpr, global.devicePixelRatio || 1));
        const dpr = Math.max(1, Math.min(rawDpr, 8192 / width));
        const pixelWidth = Math.max(1, Math.round(width * dpr));
        const pixelHeight = Math.max(1, Math.round(height * dpr));
        const resized = canvas.width !== pixelWidth || canvas.height !== pixelHeight;
        if (resized) {
            canvas.width = pixelWidth;
            canvas.height = pixelHeight;
            releaseLayerEntry(layerCache.get(canvas));
            layerCache.delete(canvas);
        }
        const ctx = canvas.getContext('2d');
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        return { ctx, width, height, dpr, pixelWidth, pixelHeight, resized };
    }

    function setStatus(state, message = '', options = {}) {
        const doc = options.document || global.document;
        const translate = options.translate || (key => key);
        const canvas = doc?.getElementById('mainWaveform');
        const emptyState = doc?.getElementById('waveformEmptyState');
        const status = doc?.getElementById('waveformStatus');
        const statusText = doc?.getElementById('waveformStatusText');
        const statusIcon = doc?.getElementById('waveformStatusIcon');
        const retryButton = doc?.getElementById('waveformRetryBtn');
        if (!status || !statusText || !statusIcon || !retryButton) return;

        const resolvedMessage = message || (state === 'loading'
            ? translate('waveform.loading')
            : (state === 'error' ? translate('waveform.error') : ''));
        if (status.dataset.state === state && status.dataset.message === resolvedMessage) return;
        status.dataset.state = state;
        status.dataset.message = resolvedMessage;
        status.classList.add('hidden');
        status.classList.remove('flex');
        retryButton.classList.add('hidden');
        statusIcon.classList.remove('hidden', 'animate-spin');
        statusIcon.setAttribute('data-lucide', 'loader-circle');

        if (state === 'empty') {
            canvas?.classList.add('hidden');
            emptyState?.classList.remove('hidden');
        } else if (state === 'ready') {
            canvas?.classList.remove('hidden');
            emptyState?.classList.add('hidden');
        } else {
            canvas?.classList.add('hidden');
            emptyState?.classList.add('hidden');
            status.classList.remove('hidden');
            status.classList.add('flex');
            statusText.textContent = resolvedMessage;
            if (state === 'error') {
                statusIcon.setAttribute('data-lucide', 'circle-alert');
                statusIcon.classList.remove('animate-spin');
                retryButton.classList.remove('hidden');
            }
        }
        if (global.lucide) global.lucide.createIcons();
    }

    function observeResize(target, callback) {
        if (!target || typeof global.ResizeObserver === 'undefined') return null;
        let frame = null;
        const observer = new global.ResizeObserver(() => {
            if (frame !== null) global.cancelAnimationFrame(frame);
            frame = global.requestAnimationFrame(() => {
                frame = null;
                invalidate();
                callback();
            });
        });
        observer.observe(target);
        return observer;
    }

    function createLayer(doc, pixelWidth, pixelHeight, dpr) {
        const canvas = doc.createElement('canvas');
        canvas.width = pixelWidth;
        canvas.height = pixelHeight;
        const ctx = canvas.getContext('2d');
        ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
        return { canvas, ctx };
    }

    function drawCenterHairline(ctx, width, centerY, color, alpha, pixelStep, dpr) {
        ctx.globalAlpha = Math.min(0.16, alpha * 0.22);
        ctx.fillStyle = color;
        ctx.fillRect(0, Math.round(centerY * dpr) / dpr, width, pixelStep);
    }

    function strokeAndFillEnvelope(ctx, pointsX, pointsTop, pointsBot, color, alpha, pixelStep) {
        const n = pointsX.length;
        if (!n) return;
        if (n === 1) {
            ctx.globalAlpha = alpha;
            ctx.fillStyle = color;
            ctx.fillRect(pointsX[0] - pixelStep * 0.5, pointsTop[0], Math.max(1, pixelStep), Math.max(pixelStep, pointsBot[0] - pointsTop[0]));
            return;
        }
        ctx.beginPath();
        ctx.moveTo(pointsX[0], pointsTop[0]);
        for (let i = 1; i < n; i += 1) ctx.lineTo(pointsX[i], pointsTop[i]);
        for (let i = n - 1; i >= 0; i -= 1) ctx.lineTo(pointsX[i], pointsBot[i]);
        ctx.closePath();
        ctx.globalAlpha = alpha * 0.88;
        ctx.fillStyle = color;
        ctx.fill();

        ctx.globalAlpha = Math.min(1, alpha);
        ctx.strokeStyle = color;
        ctx.lineWidth = Math.max(0.85, pixelStep);
        ctx.lineJoin = 'round';
        ctx.stroke();
    }

    function drawLaneBipolar(ctx, width, top, laneHeight, envelope, bins, sliceStart, sliceEnd, duration, color, alpha, zoomLevel, scrollOffset, dpr) {
        if (!bins || !isValidBipolar(envelope) || laneHeight <= 0 || width <= 0 || !(duration > 0) || !(sliceEnd > sliceStart)) {
            return false;
        }
        const actualWidth = width * zoomLevel;
        const sliceStartX = (sliceStart / duration) * actualWidth - scrollOffset;
        const sliceWidth = ((sliceEnd - sliceStart) / duration) * actualWidth;
        if (!(sliceWidth > 0)) return false;

        const centerY = top + laneHeight * 0.5;
        const halfAmp = laneHeight * 0.44;
        const pixelStep = 1 / dpr;
        const minThickness = Math.max(0.9, pixelStep * 1.2);

        ctx.save();
        ctx.beginPath();
        ctx.rect(0, top, width, laneHeight);
        ctx.clip();
        drawCenterHairline(ctx, width, centerY, color, alpha, pixelStep, dpr);

        const binsPerStep = (bins / sliceWidth) * pixelStep;
        const pointsX = [];
        const pointsTop = [];
        const pointsBot = [];

        if (binsPerStep >= 1) {
            const cols = Math.max(1, Math.round(width * dpr));
            for (let col = 0; col < cols; col += 1) {
                const x = col * pixelStep;
                const localStart = x - sliceStartX;
                const localEnd = localStart + pixelStep;
                if (localEnd <= 0 || localStart >= sliceWidth) continue;
                const i0 = Math.max(0, Math.min(bins - 1, Math.floor((localStart / sliceWidth) * bins)));
                const i1 = Math.max(i0, Math.min(bins - 1, Math.ceil((localEnd / sliceWidth) * bins) - 1));
                let lo = 1;
                let hi = -1;
                for (let i = i0; i <= i1; i += 1) {
                    const sLo = envelope[i * 2];
                    const sHi = envelope[i * 2 + 1];
                    if (sLo < lo) lo = sLo;
                    if (sHi > hi) hi = sHi;
                }
                if (lo > hi) { lo = 0; hi = 0; }
                let yTop = centerY - hi * halfAmp;
                let yBot = centerY - lo * halfAmp;
                if (yBot - yTop < minThickness) {
                    const mid = (yTop + yBot) * 0.5;
                    yTop = mid - minThickness * 0.5;
                    yBot = mid + minThickness * 0.5;
                }
                pointsX.push(x + pixelStep * 0.5);
                pointsTop.push(yTop);
                pointsBot.push(yBot);
            }
            strokeAndFillEnvelope(ctx, pointsX, pointsTop, pointsBot, color, alpha, pixelStep);
        } else {
            const firstIdx = Math.max(0, Math.floor(((0 - sliceStartX) / sliceWidth) * bins) - 1);
            const lastIdx = Math.min(bins - 1, Math.ceil(((width - sliceStartX) / sliceWidth) * bins) + 1);
            let spreadSum = 0;
            let visibleCount = 0;
            for (let i = firstIdx; i <= lastIdx; i += 1) {
                const x = sliceStartX + ((i + 0.5) / bins) * sliceWidth;
                const lo = envelope[i * 2];
                const hi = envelope[i * 2 + 1];
                spreadSum += Math.abs(hi - lo);
                visibleCount += 1;
                let yTop = centerY - hi * halfAmp;
                let yBot = centerY - lo * halfAmp;
                if (yBot - yTop < minThickness) {
                    const mid = (yTop + yBot) * 0.5;
                    yTop = mid - minThickness * 0.5;
                    yBot = mid + minThickness * 0.5;
                }
                pointsX.push(x);
                pointsTop.push(yTop);
                pointsBot.push(yBot);
            }
            const sampleLevel = visibleCount >= 2 && (spreadSum / visibleCount) < 0.002 && (sliceWidth / bins) >= 1.5;
            if (sampleLevel) {
                const pointsMid = pointsTop.map((t, idx) => (t + pointsBot[idx]) * 0.5);
                ctx.beginPath();
                ctx.moveTo(pointsX[0], centerY);
                for (let i = 0; i < pointsX.length; i += 1) ctx.lineTo(pointsX[i], pointsMid[i]);
                ctx.lineTo(pointsX[pointsX.length - 1], centerY);
                ctx.closePath();
                ctx.globalAlpha = alpha * 0.24;
                ctx.fillStyle = color;
                ctx.fill();

                ctx.beginPath();
                ctx.moveTo(pointsX[0], pointsMid[0]);
                for (let i = 1; i < pointsX.length; i += 1) ctx.lineTo(pointsX[i], pointsMid[i]);
                ctx.globalAlpha = Math.min(1, alpha);
                ctx.strokeStyle = color;
                ctx.lineWidth = Math.max(1.25, pixelStep * 1.6);
                ctx.lineJoin = 'round';
                ctx.lineCap = 'round';
                ctx.stroke();
            } else {
                strokeAndFillEnvelope(ctx, pointsX, pointsTop, pointsBot, color, alpha, pixelStep);
            }
        }
        ctx.restore();
        return true;
    }

    function drawLaneEnvelope(ctx, width, top, laneHeight, samples, color, alpha, zoomLevel, scrollOffset, dpr) {
        const count = samples.length;
        if (!count || laneHeight <= 0 || width <= 0) return;
        const actualWidth = width * zoomLevel;
        const centerY = top + laneHeight * 0.5;
        const halfAmp = laneHeight * 0.44;
        const pixelStep = 1 / dpr;
        const minHalf = Math.max(0.45, pixelStep * 0.6);

        ctx.save();
        ctx.beginPath();
        ctx.rect(0, top, width, laneHeight);
        ctx.clip();
        drawCenterHairline(ctx, width, centerY, color, alpha, pixelStep, dpr);

        const samplesPerStep = (count / actualWidth) * pixelStep;
        const pointsX = [];
        const pointsTop = [];
        const pointsBot = [];

        if (samplesPerStep >= 1) {
            // Zoomed out / 1:1 view: preserve every transient peak per physical pixel column.
            const cols = Math.max(1, Math.round(width * dpr));
            for (let col = 0; col < cols; col += 1) {
                const x = col * pixelStep;
                const globalStart = x + scrollOffset;
                const globalEnd = globalStart + pixelStep;
                if (globalEnd <= 0 || globalStart >= actualWidth) continue;
                const i0 = Math.max(0, Math.min(count - 1, Math.floor((globalStart / actualWidth) * count)));
                const i1 = Math.max(i0, Math.min(count - 1, Math.ceil((globalEnd / actualWidth) * count) - 1));
                let peak = 0;
                for (let i = i0; i <= i1; i += 1) {
                    const amp = Math.abs(samples[i]);
                    if (amp > peak) peak = amp;
                }
                const h = Math.max(minHalf, peak * halfAmp);
                pointsX.push(x + pixelStep * 0.5);
                pointsTop.push(centerY - h);
                pointsBot.push(centerY + h);
            }
        } else {
            // Zoomed in without high-res slice: plot exact vector coordinates (zero mosaic blocks, zero peak loss).
            const firstIdx = Math.max(0, Math.floor((scrollOffset / actualWidth) * count) - 1);
            const lastIdx = Math.min(count - 1, Math.ceil(((scrollOffset + width) / actualWidth) * count) + 1);
            for (let i = firstIdx; i <= lastIdx; i += 1) {
                const x = ((i + 0.5) / count) * actualWidth - scrollOffset;
                const h = Math.max(minHalf, Math.abs(samples[i]) * halfAmp);
                pointsX.push(x);
                pointsTop.push(centerY - h);
                pointsBot.push(centerY + h);
            }
        }

        strokeAndFillEnvelope(ctx, pointsX, pointsTop, pointsBot, color, alpha, pixelStep);
        ctx.restore();
    }

    function detailCoversView(detail, duration, width, zoomLevel, scrollOffset) {
        if (!detail || !(duration > 0) || !(detail.end > detail.start) || !(detail.bins > 0)) return false;
        if (!isValidBipolar(detail.envelope)) return false;
        const actualWidth = width * zoomLevel;
        if (!(actualWidth > 0)) return false;
        const viewStart = Math.max(0, (scrollOffset / actualWidth) * duration);
        const viewEnd = Math.min(duration, ((scrollOffset + width) / actualWidth) * duration);
        const eps = Math.max(duration * 0.0005, 1e-4);
        return detail.start <= viewStart + eps && detail.end >= viewEnd - eps;
    }

    function drawWaveShape(ctx, width, height, waveformData, color, alpha, zoomLevel, scrollOffset, dpr = 2, channelPeaks = null, showLabels = false, detailSlice = null, duration = 0) {
        const useDetail = detailCoversView(detailSlice, duration, width, zoomLevel, scrollOffset);
        const detailChannels = useDetail && isValidBipolarChannels(detailSlice.channelEnvelopes)
            ? detailSlice.channelEnvelopes
            : null;
        if (detailChannels || isValidChannels(channelPeaks)) {
            const gap = height >= 48 ? 2 : 1;
            const half = (height - gap) * 0.5;
            const splitY = Math.round(half * dpr) / dpr;
            if (detailChannels) {
                drawLaneBipolar(ctx, width, 0, half, detailChannels[0], detailSlice.bins, detailSlice.start, detailSlice.end, duration, color, alpha, zoomLevel, scrollOffset, dpr);
                drawLaneBipolar(ctx, width, half + gap, half, detailChannels[1], detailSlice.bins, detailSlice.start, detailSlice.end, duration, color, alpha, zoomLevel, scrollOffset, dpr);
            } else {
                drawLaneEnvelope(ctx, width, 0, half, channelPeaks[0], color, alpha, zoomLevel, scrollOffset, dpr);
                drawLaneEnvelope(ctx, width, half + gap, half, channelPeaks[1], color, alpha, zoomLevel, scrollOffset, dpr);
            }
            ctx.save();
            ctx.globalAlpha = Math.min(0.22, alpha * 0.28);
            ctx.fillStyle = color;
            ctx.fillRect(0, splitY, width, 1 / dpr);
            if (showLabels && height >= 56 && typeof ctx.fillText === 'function') {
                ctx.globalAlpha = 0.45;
                ctx.font = '600 9px ui-monospace, SFMono-Regular, Menlo, monospace';
                ctx.textBaseline = 'top';
                ctx.fillText('L', 6, 4);
                ctx.fillText('R', 6, half + gap + 4);
            }
            ctx.restore();
            return;
        }
        if (useDetail) {
            drawLaneBipolar(ctx, width, 0, height, detailSlice.envelope, detailSlice.bins, detailSlice.start, detailSlice.end, duration, color, alpha, zoomLevel, scrollOffset, dpr);
        } else {
            drawLaneEnvelope(ctx, width, 0, height, waveformData, color, alpha, zoomLevel, scrollOffset, dpr);
        }
        if (showLabels && height >= 56 && typeof ctx.fillText === 'function') {
            ctx.save();
            ctx.globalAlpha = 0.45;
            ctx.fillStyle = color;
            ctx.font = '600 9px ui-monospace, SFMono-Regular, Menlo, monospace';
            ctx.textBaseline = 'top';
            ctx.fillText('M', 6, 4);
            ctx.restore();
        }
    }

    function cacheMatches(entry, options, size, resolved) {
        return entry
            && entry.waveformData === resolved.peaks
            && entry.channelPeaks === resolved.channelPeaks
            && entry.detailSlice === (options.detailSlice || null)
            && entry.duration === options.duration
            && entry.width === size.width
            && entry.height === size.height
            && entry.dpr === size.dpr
            && entry.zoomLevel === options.zoomLevel
            && entry.scrollOffset === options.scrollOffset
            && entry.backgroundColor === options.backgroundColor
            && entry.activeColor === options.activeColor
            && entry.inactiveOpacity === options.inactiveOpacity
            && entry.inactiveColor === options.inactiveColor;
    }

    function ensureLayers(canvas, size, options, resolved) {
        let entry = layerCache.get(canvas);
        if (cacheMatches(entry, options, size, resolved)) return entry;

        const doc = canvas.ownerDocument || global.document;
        let inactive;
        let active;
        if (entry?.inactiveLayer && entry?.activeLayer
            && entry.inactiveLayer.width === size.pixelWidth
            && entry.inactiveLayer.height === size.pixelHeight) {
            // Reuse existing GPU-backed offscreen canvases instead of allocating new textures on every zoom/selection.
            inactive = { canvas: entry.inactiveLayer, ctx: entry.inactiveLayer.getContext('2d') };
            active = { canvas: entry.activeLayer, ctx: entry.activeLayer.getContext('2d') };
            inactive.ctx.setTransform(size.dpr, 0, 0, size.dpr, 0, 0);
            active.ctx.setTransform(size.dpr, 0, 0, size.dpr, 0, 0);
            inactive.ctx.clearRect(0, 0, size.width, size.height);
            active.ctx.clearRect(0, 0, size.width, size.height);
        } else {
            releaseLayerEntry(entry);
            inactive = createLayer(doc, size.pixelWidth, size.pixelHeight, size.dpr);
            active = createLayer(doc, size.pixelWidth, size.pixelHeight, size.dpr);
        }
        inactive.ctx.fillStyle = options.backgroundColor;
        inactive.ctx.fillRect(0, 0, size.width, size.height);
        drawWaveShape(
            inactive.ctx, size.width, size.height, resolved.peaks,
            options.inactiveColor, options.inactiveOpacity ?? 0.25, options.zoomLevel, options.scrollOffset,
            size.dpr, resolved.channelPeaks, Boolean(options.showChannelLabels ?? true),
            options.detailSlice || null, options.duration || 0
        );
        drawWaveShape(
            active.ctx, size.width, size.height, resolved.peaks,
            options.activeColor, 0.92, options.zoomLevel, options.scrollOffset,
            size.dpr, resolved.channelPeaks, Boolean(options.showChannelLabels ?? true),
            options.detailSlice || null, options.duration || 0
        );
        entry = Object.assign({}, options, size, {
            waveformData: resolved.peaks,
            channelPeaks: resolved.channelPeaks,
            detailSlice: options.detailSlice || null,
            inactiveLayer: inactive.canvas,
            activeLayer: active.canvas
        });
        layerCache.set(canvas, entry);
        return entry;
    }

    function drawSelection(ctx, width, height, options) {
        const start = options.selectionStart;
        const end = options.selectionEnd;
        const duration = options.duration;
        if (start === null || end === null || !(duration > 0) || start >= end) return;

        const actualWidth = width * options.zoomLevel;
        const globalStart = (start / duration) * actualWidth;
        const globalEnd = (end / duration) * actualWidth;
        const visibleStart = options.scrollOffset;
        const visibleEnd = visibleStart + width;
        const clippedStart = Math.max(globalStart, visibleStart);
        const clippedEnd = Math.min(globalEnd, visibleEnd);
        if (clippedEnd <= clippedStart) return;

        const left = clippedStart - visibleStart;
        const right = clippedEnd - visibleStart;
        ctx.save();
        ctx.globalAlpha = 0.2;
        ctx.fillStyle = options.selectionColor || '#3b82f6';
        ctx.fillRect(left, 0, right - left, height);
        if (options.highlightSelection) {
            ctx.save();
            ctx.beginPath();
            ctx.rect(left, 0, right - left, height);
            ctx.clip();
            ctx.globalAlpha = 1;
            const layer = options.highlightSelection;
            ctx.drawImage(layer, 0, 0, layer.width, layer.height, 0, 0, width, height);
            ctx.restore();
        }
        ctx.globalAlpha = 0.8;
        ctx.strokeStyle = options.selectionColor || '#3b82f6';
        ctx.lineWidth = 2;
        for (const boundary of [globalStart, globalEnd]) {
            if (boundary < visibleStart || boundary > visibleEnd) continue;
            const x = boundary - visibleStart;
            ctx.beginPath();
            ctx.moveTo(x, 0);
            ctx.lineTo(x, height);
            ctx.stroke();
            ctx.globalAlpha = 1;
            ctx.fillStyle = options.selectionColor || '#3b82f6';
            const direction = boundary === globalStart ? 1 : -1;
            ctx.beginPath();
            ctx.moveTo(x, 0);
            ctx.lineTo(x + direction * 6, 0);
            ctx.lineTo(x, 8);
            ctx.closePath();
            ctx.fill();
            ctx.beginPath();
            ctx.moveTo(x, height);
            ctx.lineTo(x + direction * 6, height);
            ctx.lineTo(x, height - 8);
            ctx.closePath();
            ctx.fill();
        }
        ctx.restore();
    }

    function compositeProgress(ctx, entry, width, height, options) {
        const progress = Math.max(0, Math.min(1, Number.isFinite(options.progress) ? options.progress : 0));
        const actualWidth = width * options.zoomLevel;
        const progressX = progress * actualWidth - options.scrollOffset;
        const clippedProgressX = Math.max(0, Math.min(width, progressX));
        if (clippedProgressX > 0 && !(options.highlightSelection && options.selectionStart < options.selectionEnd)) {
            ctx.save();
            ctx.beginPath();
            ctx.rect(0, 0, clippedProgressX, height);
            ctx.clip();
            ctx.drawImage(
                entry.activeLayer, 0, 0, entry.activeLayer.width, entry.activeLayer.height,
                0, 0, width, height
            );
            ctx.restore();
        }
        if (progressX < 0 || progressX > width || progress <= 0) return;

        const centerY = height / 2;
        ctx.save();
        ctx.globalAlpha = 1;
        ctx.shadowColor = options.activeColor;
        ctx.shadowBlur = 6;
        ctx.strokeStyle = options.activeColor;
        ctx.lineWidth = 2;
        ctx.beginPath();
        ctx.moveTo(progressX, 0);
        ctx.lineTo(progressX, height);
        ctx.stroke();
        ctx.shadowBlur = 0;
        ctx.fillStyle = options.activeColor;
        ctx.beginPath();
        ctx.arc(progressX, centerY, 4, 0, Math.PI * 2);
        ctx.fill();
        ctx.fillStyle = '#ffffff';
        ctx.beginPath();
        ctx.arc(progressX, centerY, 1.5, 0, Math.PI * 2);
        ctx.fill();
        ctx.restore();
    }

    function renderMain(canvas, options = {}) {
        const resolved = resolveWaveform(options.waveformData, options.channelPeaks);
        if (!canvas || !resolved.peaks) return false;
        const size = surface(canvas, options.fallbackWidth || 1200, options.fallbackHeight || 120);
        const normalized = Object.assign({
            backgroundColor: '#141414',
            activeColor: '#e5e5e5',
            inactiveColor: '#a3a3a3',
            progress: 0,
            zoomLevel: 1,
            scrollOffset: 0,
            selectionStart: null,
            selectionEnd: null,
            duration: 0
        }, options);
        const entry = ensureLayers(canvas, size, normalized, resolved);
        const ctx = size.ctx;
        ctx.clearRect(0, 0, size.width, size.height);
        ctx.drawImage(
            entry.inactiveLayer, 0, 0, entry.inactiveLayer.width, entry.inactiveLayer.height,
            0, 0, size.width, size.height
        );
        drawSelection(ctx, size.width, size.height, {
            ...normalized, highlightSelection: normalized.highlightSelection ? entry.activeLayer : null
        });
        compositeProgress(ctx, entry, size.width, size.height, normalized);
        return true;
    }

    function drawMini(canvas, options = {}) {
        // 2x DPR keeps 112x32 list thumbnails razor sharp while cutting pooled GPU texture RAM by 75% vs 4x.
        const size = surface(canvas, 112, 32, 2);
        const { ctx, width, height, dpr } = size;
        const resolved = resolveWaveform(options.waveformData, options.channelPeaks);
        const paint = options.isCurrent ? (options.activeColor || '#e5e5e5') : (options.inactiveColor || '#a3a3a3');
        const previous = miniCache.get(canvas);
        if (!size.resized && previous && previous.waveformData === resolved.peaks &&
            previous.channelPeaks === resolved.channelPeaks && previous.paint === paint &&
            previous.current === Boolean(options.isCurrent) && previous.loading === options.loading &&
            previous.error === options.error) return previous.valid;
        const valid = Boolean(resolved.peaks);
        miniCache.set(canvas, { waveformData: resolved.peaks, channelPeaks: resolved.channelPeaks, paint,
            current: Boolean(options.isCurrent), loading: options.loading, error: options.error, valid });
        ctx.clearRect(0, 0, width, height);
        if (!valid) {
            if (options.loading || options.error) {
                ctx.globalAlpha = 0.5;
                ctx.fillStyle = options.error ? '#ef4444' : (options.inactiveColor || '#a3a3a3');
                ctx.font = '12px sans-serif';
                ctx.textAlign = 'center';
                ctx.textBaseline = 'middle';
                ctx.fillText(options.error ? '!' : '…', width / 2, height / 2);
                ctx.globalAlpha = 1;
            }
            return false;
        }
        drawWaveShape(
            ctx, width, height, resolved.peaks,
            paint,
            options.isCurrent ? 1 : 0.88,
            1,
            0,
            dpr,
            resolved.channelPeaks,
            false
        );
        return true;
    }

    function invalidate(canvas) {
        if (!canvas) return;
        releaseLayerEntry(layerCache.get(canvas));
        layerCache.delete(canvas);
        miniCache.delete(canvas);
    }

    namespace.waveform = Object.freeze({
        isValidData,
        isValidChannels,
        resolveWaveform,
        syncFromPeaks,
        getForSound,
        fileIdForSound,
        applyPayload,
        requestForSound,
        surface,
        setStatus,
        observeResize,
        renderMain,
        drawMini,
        invalidate
    });
})(typeof window !== 'undefined' ? window : globalThis);
