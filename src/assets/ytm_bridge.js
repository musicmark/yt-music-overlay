(function () {
    'use strict';

    if (window !== window.top) return;
    if (window.__YTM_OVERLAY_BRIDGE__) return;
    window.__YTM_OVERLAY_BRIDGE__ = true;

    const isYtmHost = () => location.hostname === 'music.youtube.com';

    let lastSentJson = '';
    let lastAuthState = null;
    let boundVideo = null;
    let lastNonZeroVolume = 50;
    let pendingVolume = null;
    let pushDebounceTimer = null;

    const DEFAULT_SIGN_IN_URL =
        'https://accounts.google.com/ServiceLogin?service=youtube&continue=https%3A%2F%2Fmusic.youtube.com%2F';

    function detectAuthStatus() {
        if (!isYtmHost()) return null;
        const signInLink = document.querySelector(
            'a.sign-in-link, a[href*="accounts.google.com/ServiceLogin"]'
        );
        const signInUrl =
            signInLink && signInLink.href ? signInLink.href : DEFAULT_SIGN_IN_URL;

        try {
            if (window.ytcfg && typeof window.ytcfg.get === 'function') {
                const loggedIn = window.ytcfg.get('LOGGED_IN');
                if (typeof loggedIn === 'boolean') {
                    return { loggedIn, signInUrl };
                }
            }
        } catch (_) {}

        if (signInLink) {
            return { loggedIn: false, signInUrl };
        }
        const avatar = document.querySelector(
            'ytmusic-settings-button #avatar-btn, ytmusic-settings-button img'
        );
        if (avatar) {
            return { loggedIn: true, signInUrl: '' };
        }
        return null;
    }

    function reportAuthIfReady() {
        if (!isYtmHost()) return;
        const auth = detectAuthStatus();
        if (!auth) return;
        if (lastAuthState !== auth.loggedIn) {
            lastAuthState = auth.loggedIn;
            sendToHost({ type: 'auth_status', payload: auth });
        }
    }

    function reportPageUrl() {
        sendToHost({
            type: 'page_url',
            payload: { url: location.href, host: location.hostname },
        });
    }

    function formatTime(sec) {
        if (!Number.isFinite(sec) || sec < 0) return '0:00';
        const total = Math.floor(sec);
        const h = Math.floor(total / 3600);
        const m = Math.floor((total % 3600) / 60);
        const s = total % 60;
        const ss = s < 10 ? '0' + s : '' + s;
        if (h > 0) {
            const mm = m < 10 ? '0' + m : '' + m;
            return `${h}:${mm}:${ss}`;
        }
        return `${m}:${ss}`;
    }

    function parseTimeText(str) {
        if (!str) return 0;
        const parts = str.trim().split(':').map(Number);
        if (parts.some(Number.isNaN)) return 0;
        if (parts.length === 2) return parts[0] * 60 + parts[1];
        if (parts.length === 3) return parts[0] * 3600 + parts[1] * 60 + parts[2];
        return 0;
    }

    function getVideo() {
        return (
            document.querySelector('video.video-stream.html5-main-video') ||
            document.querySelector('video')
        );
    }

    function getPlayerBar() {
        return document.querySelector('ytmusic-player-bar');
    }

    function getPlayerApi() {
        const moviePlayer = document.querySelector('#movie_player');
        if (
            moviePlayer &&
            typeof moviePlayer.setVolume === 'function' &&
            typeof moviePlayer.getVolume === 'function'
        ) {
            return moviePlayer;
        }
        const bar = getPlayerBar();
        if (bar) {
            const p = bar.playerApi || bar.playerApi_;
            if (p && typeof p.setVolume === 'function') return p;
        }
        const ytmPlayer = document.querySelector('ytmusic-player');
        if (ytmPlayer) {
            const p = ytmPlayer.playerApi || ytmPlayer.playerApi_;
            if (p && typeof p.setVolume === 'function') return p;
        }
        return null;
    }

    function pickBestPlayerThumbnail(thumbs) {
        if (!Array.isArray(thumbs) || thumbs.length === 0) return '';
        const valid = thumbs.filter(
            (t) => t && typeof t.url === 'string' && t.url.startsWith('http')
        );
        if (valid.length === 0) return '';

        // On i.ytimg.com, skip 4:3 letterboxed thumbnails (480x360 / 640x480) if true 16:9 exists
        const nonLetterbox = valid.filter((t) => {
            if (!t.url.includes('i.ytimg.com')) return true;
            const w = Number(t.width) || 0;
            const h = Number(t.height) || 0;
            if (w <= 0 || h <= 0) return true;
            return w / h > 1.5;
        });
        const pool = nonLetterbox.length > 0 ? nonLetterbox : valid;

        let best = pool[pool.length - 1];
        let bestScore = -1;
        for (const item of pool) {
            const score = (Number(item.width) || 0) * (Number(item.height) || 0);
            if (score >= bestScore) {
                bestScore = score;
                best = item;
            }
        }
        return best && best.url ? best.url : '';
    }

    function getPlayerArtwork(api) {
        if (!api || typeof api.getPlayerResponse !== 'function') return '';
        try {
            const resp = api.getPlayerResponse();
            const vd = resp && resp.videoDetails;
            if (!vd || !vd.thumbnail || !Array.isArray(vd.thumbnail.thumbnails)) return '';
            const curId =
                typeof api.getVideoData === 'function' && api.getVideoData()
                    ? api.getVideoData().video_id
                    : '';
            if (curId && vd.videoId && vd.videoId !== curId) return '';
            return pickBestPlayerThumbnail(vd.thumbnail.thumbnails);
        } catch (_) {
            return '';
        }
    }

    function pickBestArtwork(artworks) {
        if (!Array.isArray(artworks) || artworks.length === 0) return '';
        let best = artworks[artworks.length - 1];
        let bestScore = -1;
        for (const item of artworks) {
            if (!item || !item.src) continue;
            let score = 0;
            if (typeof item.sizes === 'string') {
                const m = item.sizes.match(/(\d+)x(\d+)/);
                if (m) score = Number(m[1]) * Number(m[2]);
            }
            if (score >= bestScore) {
                bestScore = score;
                best = item;
            }
        }
        return best && best.src ? best.src : '';
    }

    function extractArtistFromDom(bar) {
        if (!bar) return '';
        const byline = bar.querySelector('.byline.ytmusic-player-bar');
        if (!byline) return '';
        const raw = (byline.textContent || '').trim();
        if (!raw) return '';
        const firstSegment = raw.split('•')[0];
        return (firstSegment || raw).trim();
    }

    function syncSliderVisualOnly(vol) {
        const sliders = [
            document.querySelector('ytmusic-player-bar #volume-slider'),
            document.querySelector('ytmusic-player-bar #expand-volume-slider'),
        ];
        for (const slider of sliders) {
            if (!slider) continue;
            try {
                if (Number(slider.value) !== vol) {
                    slider.value = vol;
                }
            } catch (_) {}
        }
    }

    function applyVolumeToPlayer(vol) {
        const clamped = Math.max(0, Math.min(100, Math.round(Number(vol) || 0)));
        if (clamped > 0) lastNonZeroVolume = clamped;

        const api = getPlayerApi();
        const video = getVideo();

        if (api && typeof api.setVolume === 'function') {
            if (clamped > 0 && typeof api.isMuted === 'function' && api.isMuted()) {
                api.unMute();
            }
            api.setVolume(clamped);
            if (clamped === 0 && typeof api.isMuted === 'function' && !api.isMuted()) {
                api.mute();
            }
            syncSliderVisualOnly(clamped);
            pendingVolume = null;
        } else {
            pendingVolume = clamped;
            if (video) {
                video.muted = clamped === 0;
                video.volume = clamped / 100;
            }
            syncSliderVisualOnly(clamped);
        }
    }

    function collectState() {
        const bar = getPlayerBar();
        const api = getPlayerApi();
        const video = getVideo();
        const ms = navigator.mediaSession && navigator.mediaSession.metadata;

        if (api && pendingVolume !== null) {
            applyVolumeToPlayer(pendingVolume);
        }

        let title = (ms && ms.title ? ms.title : '').trim();
        if (!title && bar) {
            const titleEl =
                bar.querySelector('.title.ytmusic-player-bar') ||
                bar.querySelector('.content-info-wrapper .title');
            if (titleEl) title = (titleEl.textContent || '').trim();
        }

        let artist = (ms && ms.artist ? ms.artist : '').trim();
        if (!artist) {
            artist = extractArtistFromDom(bar);
        }

        // Prefer uncropped original thumbnail from playerResponse (keeps true 16:9 for MVs/videos
        // and true 1:1 for album covers, instead of mediaSession's pre-cropped square artwork)
        let artwork = getPlayerArtwork(api);
        if (!artwork && bar) {
            const img =
                bar.querySelector('img.image.ytmusic-player-bar') ||
                bar.querySelector('.thumbnail-image-wrapper img');
            if (img && img.src && img.src.startsWith('http') && img.src.includes('i.ytimg.com')) {
                artwork = img.src;
            }
        }
        if (!artwork && ms) {
            artwork = pickBestArtwork(ms.artwork);
        }
        if (!artwork && bar) {
            const img =
                bar.querySelector('img.image.ytmusic-player-bar') ||
                bar.querySelector('.thumbnail-image-wrapper img');
            if (img && img.src && img.src.startsWith('http')) {
                artwork = img.src;
            }
        }

        let currentSec = 0;
        let durationSec = 0;

        if (api && typeof api.getCurrentTime === 'function') {
            const c = api.getCurrentTime();
            if (Number.isFinite(c) && c >= 0) currentSec = c;
        } else if (video && Number.isFinite(video.currentTime)) {
            currentSec = video.currentTime;
        }

        if (api && typeof api.getDuration === 'function') {
            const d = api.getDuration();
            if (Number.isFinite(d) && d > 0) durationSec = d;
        } else if (video && Number.isFinite(video.duration) && video.duration > 0) {
            durationSec = video.duration;
        }

        if (durationSec <= 0 && bar) {
            const timeInfo = bar.querySelector('.time-info.ytmusic-player-bar');
            if (timeInfo && timeInfo.textContent && timeInfo.textContent.includes('/')) {
                const [curStr, durStr] = timeInfo.textContent.split('/');
                const parsedDur = parseTimeText(durStr);
                if (parsedDur > 0) {
                    durationSec = parsedDur;
                    if (currentSec <= 0) currentSec = parseTimeText(curStr);
                }
            }
        }

        const progressPercent =
            durationSec > 0
                ? Math.min(100, Math.max(0, (currentSec / durationSec) * 100))
                : 0;

        let isPlaying = false;
        if (api && typeof api.getPlayerState === 'function') {
            isPlaying = api.getPlayerState() === 1;
        } else if (video) {
            isPlaying = !video.paused && !video.ended && video.readyState > 2;
        }

        let muted = false;
        let volume = 50;

        if (api && typeof api.getVolume === 'function') {
            muted = typeof api.isMuted === 'function' ? Boolean(api.isMuted()) : false;
            const v = api.getVolume();
            if (Number.isFinite(v)) volume = Math.round(Math.max(0, Math.min(100, v)));
        } else if (pendingVolume !== null) {
            volume = pendingVolume;
            muted = pendingVolume === 0;
        } else {
            const slider = document.querySelector('ytmusic-player-bar #volume-slider');
            if (slider && slider.value !== undefined && slider.value !== '') {
                volume = Math.round(Math.max(0, Math.min(100, Number(slider.value))));
            } else if (video) {
                volume = Math.round(Math.max(0, Math.min(100, video.volume * 100)));
            }
            if (video) muted = Boolean(video.muted);
        }

        if (!muted && volume > 0) {
            lastNonZeroVolume = volume;
        }

        return {
            hasTrack: Boolean(title),
            title: title || '',
            artist: artist || '',
            artwork: artwork || '',
            currentTime: formatTime(currentSec),
            totalTime: formatTime(durationSec),
            progressPercent: Number(progressPercent.toFixed(2)),
            isPlaying,
            volume: muted ? 0 : volume,
            muted,
        };
    }

    function sendToHost(obj) {
        try {
            if (window.ipc && typeof window.ipc.postMessage === 'function') {
                window.ipc.postMessage(JSON.stringify(obj));
            }
        } catch (_) {}
    }

    function pushState(force) {
        if (!isYtmHost()) return;
        try {
            const state = collectState();
            const serialized = JSON.stringify(state);
            if (force || serialized !== lastSentJson) {
                lastSentJson = serialized;
                sendToHost({ type: 'track_state', payload: state });
            }
        } catch (_) {}
    }

    function schedulePush(delayMs) {
        if (pushDebounceTimer) clearTimeout(pushDebounceTimer);
        pushDebounceTimer = setTimeout(() => {
            pushDebounceTimer = null;
            pushState(true);
        }, delayMs);
    }

    function bindVideoListeners() {
        const video = getVideo();
        if (!video || video === boundVideo) return;
        boundVideo = video;
        const events = ['play', 'pause', 'ended', 'loadedmetadata', 'seeked'];
        for (const ev of events) {
            video.addEventListener(ev, () => pushState(true), { passive: true });
        }
    }

    window.__ytmControl = function (cmd) {
        if (!isYtmHost() || !cmd) return;
        const bar = getPlayerBar();
        const api = getPlayerApi();
        const video = getVideo();

        try {
            switch (cmd.action) {
                case 'play_pause': {
                    const btn = bar && bar.querySelector('#play-pause-button');
                    if (btn) {
                        btn.click();
                    } else if (api && typeof api.getPlayerState === 'function') {
                        if (api.getPlayerState() === 1) api.pauseVideo();
                        else api.playVideo();
                    } else if (video) {
                        if (video.paused) video.play().catch(() => {});
                        else video.pause();
                    }
                    schedulePush(140);
                    return;
                }
                case 'prev': {
                    const btn = bar && bar.querySelector('.previous-button');
                    if (btn) {
                        btn.click();
                    } else if (api && typeof api.previousVideo === 'function') {
                        api.previousVideo();
                    }
                    schedulePush(220);
                    return;
                }
                case 'next': {
                    const btn = bar && bar.querySelector('.next-button');
                    if (btn) {
                        btn.click();
                    } else if (api && typeof api.nextVideo === 'function') {
                        api.nextVideo();
                    }
                    schedulePush(220);
                    return;
                }
                case 'set_volume': {
                    applyVolumeToPlayer(cmd.value);
                    schedulePush(120);
                    return;
                }
                case 'toggle_mute': {
                    if (api && typeof api.isMuted === 'function') {
                        const curVol = typeof api.getVolume === 'function' ? Math.round(api.getVolume()) : 0;
                        const currentlyMuted = api.isMuted() || curVol === 0;
                        if (currentlyMuted) {
                            api.unMute();
                            const target = lastNonZeroVolume > 0 ? lastNonZeroVolume : 50;
                            api.setVolume(target);
                            syncSliderVisualOnly(target);
                        } else {
                            if (curVol > 0) lastNonZeroVolume = curVol;
                            api.mute();
                            syncSliderVisualOnly(0);
                        }
                    } else if (video) {
                        video.muted = !video.muted;
                    }
                    schedulePush(80);
                    return;
                }
                case 'seek': {
                    const pct = Math.max(0, Math.min(100, Number(cmd.value) || 0));
                    let dur = 0;
                    if (api && typeof api.getDuration === 'function') dur = api.getDuration();
                    else if (video && Number.isFinite(video.duration)) dur = video.duration;
                    if (dur > 0) {
                        const target = (pct / 100) * dur;
                        if (api && typeof api.seekTo === 'function') {
                            api.seekTo(target, true);
                        } else if (video) {
                            video.currentTime = target;
                        }
                    }
                    schedulePush(140);
                    return;
                }
                case 'sync': {
                    pushState(true);
                    return;
                }
            }
        } catch (_) {}
    };

    function dismissIdleDialog() {
        if (!isYtmHost()) return;
        try {
            const dialog = document.querySelector('ytmusic-you-there-renderer');
            if (dialog && dialog.offsetParent !== null) {
                const btn = dialog.querySelector('button, yt-button-renderer, #button');
                if (btn) btn.click();
            }
        } catch (_) {}
    }

    setInterval(() => {
        if (!isYtmHost()) return;
        bindVideoListeners();
        pushState(false);
        reportAuthIfReady();
    }, 350);

    setInterval(dismissIdleDialog, 5000);

    window.addEventListener('DOMContentLoaded', () => {
        reportPageUrl();
        bindVideoListeners();
        pushState(true);
        setTimeout(reportAuthIfReady, 600);
    });
    window.addEventListener('load', () => {
        reportPageUrl();
        bindVideoListeners();
        pushState(true);
        setTimeout(reportAuthIfReady, 500);
        setTimeout(reportAuthIfReady, 1500);
    });
    // Also report immediately if script ran after DOMContentLoaded
    reportPageUrl();
    setTimeout(reportAuthIfReady, 900);
})();
