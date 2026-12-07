'use strict';
/* Start-up: settings, encoders, initial files. */

/* ======================================================================
   Init
   ====================================================================== */
Bridge.on('addPaths', addPaths);                       // files dropped on the window
Bridge.on('winState', m => WinChrome.setMax(m));       // the shell reports maximize / restore

/* AVIF (libaom) settings from fae_settings.json. Settings saved before aom carry over once: SVT-AV1's CRF
   (0-63 scale) becomes Quality = 100 - CRF x 100/63 and its preset the speed; the rav1e choice kept its
   Quality (same 0-100 scale) and speed (aom's top speed is 9). */
function loadAvifPrefs(s) {
  const num = v => v != null && v !== '' && isFinite(Number(v)) ? Number(v) : null;
  const P = S.prefs;
  if (num(s.avif_q) != null) P.avif_q = clamp(Math.round(num(s.avif_q)), 0, 100);
  else if (s.avif_enc === 'aom' && num(s.aom_q) != null) P.avif_q = clamp(Math.round(num(s.aom_q)), 0, 100);
  else if (num(s.avif_crf) != null) P.avif_q = clamp(Math.round(100 - num(s.avif_crf) * 100 / 63), 0, 100);
  if (num(s.avif_speed) != null) P.avif_speed = clamp(Math.round(num(s.avif_speed)), 0, 9);
  else if (s.avif_enc === 'aom' && num(s.aom_speed) != null) P.avif_speed = clamp(Math.round(num(s.aom_speed)), 0, 9);
  else if (num(s.avif_preset) != null) P.avif_speed = clamp(Math.round(num(s.avif_preset)), 0, 9);
  if (s.avif_chroma === '444' || s.avif_chroma === '420') P.avif_chroma = s.avif_chroma;
  if (['iq', 'ssim', 'psnr'].includes(s.avif_tune)) P.avif_tune = s.avif_tune;
  if (s.avif_depth === 8 || s.avif_depth === 10) P.avif_depth = s.avif_depth;
  if (typeof s.avif_alpha_auto === 'boolean') P.avif_alpha_auto = s.avif_alpha_auto;
  if (num(s.avif_alpha_q) != null) P.avif_alpha_q = clamp(Math.round(num(s.avif_alpha_q)), 0, 100);
  if (typeof s.avif_sharp_auto === 'boolean') P.avif_sharp_auto = s.avif_sharp_auto;
  if (num(s.avif_sharp) != null) P.avif_sharp = clamp(Math.round(num(s.avif_sharp)), 0, 7);
  if (typeof s.avif_more === 'boolean') P.avif_more = s.avif_more;
}

async function init() {
  try { await initSteps(); } finally { Boot.init(); }               // the loading screen waits for this
}
async function initSteps() {
  try { WinChrome.init(await api().win_info()); } catch (_) {}      // unified header (frameless window on Windows)
  Boot.mark('window');
  try {
    const s = await api().get_settings();
    if (s && typeof s === 'object') {
      if (s.fmt) S.prefs.fmt = s.fmt;
      // Settings › Remember last session off: start blank (no tools open, the stage at its defaults)
      if (typeof s.remember === 'boolean') S.prefs.remember = s.remember;
      const session = S.prefs.remember !== false;
      if (session && Array.isArray(s.secs)) S.prefs.secs = s.secs.filter(x => SECS.includes(x));
      if (session && Array.isArray(s.collapsed)) S.prefs.collapsed = s.collapsed.filter(x => SECS.includes(x));
      if (s.jpeg_q != null) S.prefs.jpeg_q = clamp(Math.round(Number(s.jpeg_q)) || 90, 1, 100);
      if (s.jpeg_d != null && isFinite(Number(s.jpeg_d))) S.prefs.jpeg_d = clamp(Number(s.jpeg_d), 0, 25);
      if (s.jpeg_mode === 'q' || s.jpeg_mode === 'd') S.prefs.jpeg_mode = s.jpeg_mode;
      if (typeof s.webp_lossy === 'boolean') S.prefs.webp_lossy = s.webp_lossy;
      if (s.webp_q != null) S.prefs.webp_q = clamp(Math.round(Number(s.webp_q)) || 90, 0, 100);
      loadAvifPrefs(s);
      if (typeof s.split === 'boolean') S.prefs.split = s.split;
      if (typeof s.encSplit === 'boolean') S.prefs.encSplit = s.encSplit;
      if (!['WEBP', 'PNG', 'JPEG', 'AVIF'].includes(S.prefs.fmt)) S.prefs.fmt = 'WEBP';
      if (typeof s.advance === 'boolean') S.prefs.advance = s.advance;
      if (typeof s.dock === 'boolean') S.prefs.dock = s.dock;
      if (session && s.stage) S.stage = Object.assign(clone(DEFAULT_STAGE), s.stage);
      if (S.stage.mode === '720p') Object.assign(S.stage, { mode: 'preset', preset_ar: '16:9', preset_res: 720 });
    }
  } catch (_) {}
  Cmd.syncDock();
  Boot.mark('settings');
  try { const ji = await api().encoder_info(); S.cmp.jpegli = !!(ji && ji.jpegli); S.cmp.avif = !!(ji && ji.avif); S.cmp.aom = (ji && ji.aom) || ''; } catch (_) {}
  Boot.mark('encoders');
  S.committed = snapshot();
  syncPanel(); editChanged(); updateInfo();
  Presets.load();
  try { const init = await api().initial_files(); if (init && init.length) addPaths(init); } catch (_) {}
  Boot.mark('files');
}
S.E = computeEdit(effectiveEdit(S.edit));
syncPanel(); updateInfo();
Bridge.ready(init);
