'use strict';

const CACHE_KEY = 'balance-dashboard-last-good-v1';

// Tauri 桥接层：把 invoke/event 封装成与 Electron preload 完全一致的 desktopAPI，
// 使其余代码无需改动。浏览器调试时不存在 window.__TAURI__，自动回退到 fetch。
(function initTauriBridge() {
  const tauri = window.__TAURI__;
  if (!tauri || !tauri.core || window.desktopAPI) return;
  const { invoke } = tauri.core;
  const { listen } = tauri.event;
  window.desktopAPI = {
    isDesktop: true,
    platform: navigator.platform || 'darwin',
    toggleFloat: () => invoke('float_toggle'),
    hideFloat: () => invoke('float_hide'),
    setOpacity: (value) => invoke('float_set_opacity', { value }),
    setAlwaysOnTop: (value) => invoke('float_set_always_on_top', { value }),
    showMain: () => invoke('window_show_main'),
    getFloatState: () => invoke('float_get_state'),
    getShortcutStatus: () => invoke('shortcut_status'),
    openSolo: () => invoke('float_open_solo'),
    onFloatState: (cb) => { listen('float:state', (event) => cb(event.payload)); },
    onFloatOpacity: (cb) => { listen('float:opacity', (event) => cb(event.payload)); },
    notifyFilters: (filters) => { invoke('notify_filters', { filters }); },
    onFilters: (cb) => { listen('view:filters', (event) => cb(event.payload)); },
    retry: () => invoke('app_retry'),
    quit: () => invoke('app_quit'),
    openExternal: (url) => invoke('open_external', { url }),
  };
})();

const PAGE_PARAMS = new URLSearchParams(window.location.search);
// Tauri 下窗口模式与透明度由 Rust 侧通过 initialization_script 注入
const APP_MODE = window.__APP_MODE__ || null;
const MODE = APP_MODE && APP_MODE.mode === 'float'
  ? 'float'
  : (PAGE_PARAMS.get('mode') === 'float' ? 'float' : 'window');
const INITIAL_FLOAT_ALPHA = Math.min(1, Math.max(0.3,
  Number(APP_MODE && APP_MODE.opacity) || Number(PAGE_PARAMS.get('opacity')) || 0.95));
const IS_DESKTOP = Boolean(window.desktopAPI && window.desktopAPI.isDesktop);
if (MODE === 'float') document.body.classList.add('mode-float');
const DEFAULT_PLATFORMS = ['glm', 'deepseek'];
const REFRESH_LABELS = { 0: '已关闭', 60: '每1分钟', 300: '每5分钟', 900: '每15分钟', 1800: '每30分钟' };

const state = {
  config: null,
  filters: [],
  items: {},
  usage: {},
  usageLoading: {},
  lastGood: loadCache(),
  loading: false,
  loadingPlatform: null,
  timer: null,
  nextAt: null,
  lastRefreshAt: null,
};

const $ = (id) => document.getElementById(id);

function providerIds() {
  return state.config && state.config.providers ? Object.keys(state.config.providers) : DEFAULT_PLATFORMS;
}

function visibleIds() {
  const ids = providerIds();
  const picked = (state.filters || []).filter((id) => ids.includes(id));
  return picked.length ? picked : ids;
}

function providerName(id) {
  const def = state.config && state.config.providers ? state.config.providers[id] : null;
  return def ? def.name : id;
}

// 各厂商标识图标，新增厂商时在此登记
const PROVIDER_LOGOS = {
  glm: './logos/glm.png',
  deepseek: './logos/deepseek.png',
  moonshot: './logos/moonshot.png',
  minimax: './logos/minimax.png',
};

function providerLogo(id) {
  return PROVIDER_LOGOS[id] || '';
}

// 控制台余额查询页面，由后端下发
function providerConsoleUrl(id) {
  const def = state.config && state.config.providers ? state.config.providers[id] : null;
  return def && def.consoleUrl ? def.consoleUrl : '';
}

// 详细信息开关：关闭后卡片只保留余额或额度主数值
function showDetailEnabled() {
  const view = state.config && state.config.view;
  return !view || view.showDetail !== false;
}

function openConsole(url) {
  if (!url) return;
  if (window.desktopAPI && window.desktopAPI.openExternal) {
    window.desktopAPI.openExternal(url);
  } else {
    window.open(url, '_blank', 'noopener');
  }
}

// ---------------------------------------------------------------- 用量明细

// 目前仅智谱与 DeepSeek 提供用量数据
const USAGE_PROVIDERS = ['glm', 'deepseek'];

function formatInt(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return esc(value);
  return n.toLocaleString('zh-CN');
}

function usageChartHtml(series, field) {
  if (!series || !series.length) return '';
  const values = series.map((p) => Number(p[field]) || 0);
  const max = Math.max(...values, 1);
  const bars = series.map((p, i) => {
    const v = values[i];
    const h = v > 0 ? Math.max(4, Math.round((v / max) * 100)) : 2;
    return `<span class="usage-bar${v > 0 ? '' : ' is-empty'}" style="height:${h}%" title="${esc(p.date)}：${formatInt(v)}"></span>`;
  }).join('');
  return `<div class="usage-chart" aria-hidden="true">${bars}</div>`;
}

function usageBlockHtml(usage) {
  if (!usage) return '';
  const title = '用量明细';
  if (usage.error) {
    return `<div class="usage"><div class="usage-title">${title}</div><div class="usage-msg">${esc(usage.error)}</div></div>`;
  }
  const s = usage.summary || {};
  const rows = [];
  if (s.totalCost) rows.push(['消费金额', `${esc(usage.currency || 'CNY')} ${esc(s.totalCost)}`]);
  if (s.totalRequests) rows.push(['API 请求次数', formatInt(s.totalRequests)]);
  if (s.totalTokens) rows.push(['Tokens', formatInt(s.totalTokens)]);
  if (s.peakDailyTokens) rows.push(['单日峰值 Tokens', formatInt(s.peakDailyTokens)]);
  if (s.cacheHitRate && Number(s.cacheHitRate) > 0) {
    rows.push(['缓存命中率', `${(Number(s.cacheHitRate) * 100).toFixed(1)}%`]);
  }
  if (s.totalCredits && Number(s.totalCredits) > 0) rows.push(['消耗积分', esc(s.totalCredits)]);

  const days = usage.rangeDays || 30;
  if (!rows.length) {
    return `<div class="usage"><div class="usage-title">${title}</div><div class="usage-msg">近 ${esc(days)} 天暂无用量记录</div></div>`;
  }

  const rowsHtml = rows.map(([label, value]) => `
      <div class="usage-row"><span class="usage-label">${esc(label)}</span><span class="usage-value">${value}</span></div>`).join('');
  const chart = usageChartHtml(usage.series, s.totalCost ? 'cost' : 'tokens');
  const models = (usage.models || []).slice(0, 4).map((m) => `
      <div class="usage-model"><span class="usage-model-name">${esc(m.model)}</span><span class="usage-model-value">${formatInt(m.tokens)} tokens${m.requests ? ` · ${formatInt(m.requests)} 次` : ''}</span></div>`).join('');

  return `<div class="usage">
      <div class="usage-title">${title} · 近 ${esc(days)} 天</div>
      <div class="usage-rows">${rowsHtml}</div>
      ${chart}
      ${models ? `<div class="usage-models">${models}</div>` : ''}
    </div>`;
}

async function loadUsage(platform) {
  if (!USAGE_PROVIDERS.includes(platform)) return;
  if (MODE === 'float' || !showDetailEnabled()) return;
  state.usageLoading[platform] = true;
  renderCards();
  try {
    state.usage[platform] = await api(`/api/usage?platform=${encodeURIComponent(platform)}&days=30`);
  } catch (err) {
    state.usage[platform] = { error: err && err.message ? err.message : '用量查询失败' };
  } finally {
    state.usageLoading[platform] = false;
    renderCards();
  }
}

function loadCache() {
  try { return JSON.parse(localStorage.getItem(CACHE_KEY)) || {}; }
  catch { return {}; }
}

function saveCache() {
  try { localStorage.setItem(CACHE_KEY, JSON.stringify(state.lastGood)); } catch { /* 隐私模式下忽略 */ }
}

function esc(value) {
  return String(value ?? '').replace(/[&<>"']/g, (c) => ({
    '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;',
  }[c]));
}

async function api(url, options) {
  // Tauri：走 IPC 命令，错误载荷结构与 HTTP 版保持一致
  const tauri = window.__TAURI__;
  if (tauri && tauri.core) {
    const { invoke } = tauri.core;
    const [path, query] = String(url).split('?');
    try {
      if (path === '/api/config') {
        if (options && options.method === 'POST') {
          const patch = options.body ? JSON.parse(options.body) : {};
          return await invoke('set_config', { patch });
        }
        return await invoke('get_config');
      }
      if (path === '/api/balance') {
        const only = new URLSearchParams(query || '').get('only');
        return await invoke('get_balances', { only });
      }
      if (path === '/api/usage') {
        const params = new URLSearchParams(query || '');
        return await invoke('get_usage', {
          platform: params.get('platform') || '',
          days: Number(params.get('days')) || 30,
        });
      }
      throw new Error(`未知接口：${url}`);
    } catch (err) {
      const info = err && typeof err === 'object' && err.code ? err : null;
      const message = info
        ? `${info.message}${info.hint ? `：${info.hint}` : ''}`
        : String(err && err.message ? err.message : err);
      const wrapped = new Error(message);
      wrapped.code = info ? info.code : 'UNKNOWN';
      throw wrapped;
    }
  }

  const response = await fetch(url, { cache: 'no-store', ...options });
  let data = null;
  try { data = await response.json(); } catch { data = null; }
  if (!response.ok) {
    const info = data && data.error;
    const message = info && typeof info === 'object' ? `${info.message}${info.hint ? `：${info.hint}` : ''}` : (info || `请求失败（HTTP ${response.status}）`);
    const err = new Error(message);
    err.code = info && typeof info === 'object' ? info.code : 'UNKNOWN';
    throw err;
  }
  return data;
}

function formatAmount(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) return esc(value);
  return n.toLocaleString('zh-CN', { minimumFractionDigits: 2, maximumFractionDigits: 2 });
}

function currencySymbol(currency) {
  return currency === 'USD' ? '$' : '¥';
}

function formatDuration(ms) {
  const n = Number(ms);
  if (!Number.isFinite(n) || n <= 0) return '';
  const minutes = Math.round(n / 60000);
  if (minutes < 60) return `${minutes}分钟`;
  const hours = Math.floor(minutes / 60);
  if (hours < 48) return `${hours}小时${minutes % 60 ? `${minutes % 60}分` : ''}`;
  return `${Math.round(hours / 24)}天`;
}

// 套餐额度窗口：进度条＋已用百分比＋重置剩余时间
function quotaWindowHtml(label, win) {
  if (!win || win.usedPercent === null || win.usedPercent === undefined) return '';
  const used = Math.max(0, Math.min(100, Number(win.usedPercent) || 0));
  const unlimited = win.status === 3;
  const exhausted = win.status === 2;
  const reset = formatDuration(win.remainsTime);
  const hint = unlimited ? '无此限制' : exhausted ? '已用尽，等待窗口刷新' : reset ? `${reset}后重置` : '';
  return `<div class="quota-row">
      <span class="quota-label">${esc(label)}</span>
      <span class="quota-value">${unlimited ? '不限' : `已用 ${esc(used)}%`}</span>
    </div>
    <div class="quota-bar${exhausted ? ' is-exhausted' : ''}"><span class="quota-fill" style="width:${used}%"></span></div>
    ${hint ? `<div class="quota-hint">${esc(hint)}</div>` : ''}`;
}

// 额度主数值：取剩余比例最紧的窗口，与金额共用同一套字号，避免中英文视觉大小不一
function quotaHeadline(quota) {
  if (!quota) return null;
  const remainOf = (win) => {
    const total = win.totalPercent === null || win.totalPercent === undefined ? 100 : Number(win.totalPercent);
    return Math.max(0, Math.round(total - (Number(win.usedPercent) || 0)));
  };
  const wins = [
    { label: '5小时剩余', win: quota.interval },
    { label: '周剩余', win: quota.weekly },
  ].filter((w) => w.win && w.win.usedPercent !== null && w.win.usedPercent !== undefined && w.win.status !== 3);
  if (!wins.length) return { unlimited: true };
  const pick = wins.reduce((a, b) => (remainOf(b.win) < remainOf(a.win) ? b : a));
  const parts = [];
  if (quota.interval && quota.interval.usedPercent !== null && quota.interval.usedPercent !== undefined) {
    parts.push(`5小时窗口已用${quota.interval.usedPercent}%`);
  }
  if (quota.weekly && quota.weekly.usedPercent !== null && quota.weekly.usedPercent !== undefined) {
    parts.push(`周窗口已用${quota.weekly.usedPercent}%`);
  }
  return {
    unlimited: false,
    label: pick.label,
    remain: remainOf(pick.win),
    exhausted: pick.win.status === 2,
    title: parts.join('，'),
  };
}

function formatTime(iso) {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return '—';
  return d.toLocaleString('zh-CN', { hour12: false, year: 'numeric', month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit', second: '2-digit' });
}

function relativeTime(iso) {
  if (!iso) return '';
  const diff = Date.now() - new Date(iso).getTime();
  if (!Number.isFinite(diff)) return '';
  if (diff < 60 * 1000) return '刚刚';
  if (diff < 60 * 60 * 1000) return `${Math.floor(diff / 60000)}分钟前`;
  if (diff < 24 * 60 * 60 * 1000) return `${Math.floor(diff / 3600000)}小时前`;
  return `${Math.floor(diff / 86400000)}天前`;
}

function showToast(message) {
  const toast = $('toast');
  toast.textContent = message;
  toast.hidden = false;
  clearTimeout(showToast.timer);
  showToast.timer = setTimeout(() => { toast.hidden = true; }, 3200);
}

// ---------------------------------------------------------------- 卡片渲染

function cardHtml(platform) {
  const current = state.items[platform];
  const cached = state.lastGood[platform];
  const fresh = current && current.ok ? current : null;
  const shown = fresh || cached || null;
  const failed = Boolean(current && !current.ok);
  const stale = Boolean(!fresh && cached);
  const error = failed ? current.error : null;

  const quota = shown && shown.quota ? shown.quota : null;

  let dotClass = 'dot-idle';
  let stateText = '等待查询';
  if (state.loading && !shown) { dotClass = 'dot-loading'; stateText = '查询中'; }
  else if (fresh) {
    dotClass = fresh.available === false ? 'dot-mixed' : 'dot-ok';
    stateText = fresh.available === false ? (quota ? '额度用尽' : '余额不足') : '正常';
  } else if (failed) { dotClass = 'dot-bad'; stateText = '查询失败'; }

  const headline = quota ? quotaHeadline(quota) : null;
  const amountHtml = headline
    ? headline.unlimited
      ? `<span class="amount amount-text">不限</span><span class="currency-badge">套餐额度</span>`
      : `<span class="amount" title="${esc(headline.title)}">${esc(headline.remain)}%</span><span class="currency-badge">${esc(headline.label)}</span>`
    : shown
    ? `<span class="amount" title="精确值：${esc(shown.balance)}">${esc(currencySymbol(shown.currency))}${formatAmount(shown.balance)}</span>
       <span class="currency-badge">${esc(shown.currency || 'CNY')}</span>`
    : `<span class="amount amount-placeholder">— —</span><span class="currency-badge">待查询</span>`;

  let note = '';
  if (state.loading && !shown) note = '正在向平台查询余额…';
  else if (fresh && fresh.available === false) note = quota ? '套餐额度已用尽，需等待窗口刷新、升级套餐或改用按量计费。' : '平台提示余额不足，API调用可能被拒绝，请及时充值。';
  else if (fresh) note = '数据来自平台实时接口。';
  else if (failed) note = '本次查询未成功，请查看下方错误提示。';
  else if (!shown) note = '点击「刷新余额」开始查询。';
  else note = '当前显示上次查询成功的数据。';

  const updatedAt = shown ? shown.updatedAt : null;
  const timeText = updatedAt ? `${formatTime(updatedAt)}（${relativeTime(updatedAt)}）` : '—';
  const metaRows = [`<div class="meta-row"><span class="meta-label">最近更新时间</span><span class="meta-value">${esc(timeText)}</span></div>`];
  if (fresh && MODE !== 'float') {
    metaRows.push(`<div class="meta-row"><span class="meta-label">接口来源</span><span class="meta-value">${esc(fresh.source || '平台接口')}</span></div>`);
    metaRows.push(`<div class="meta-row"><span class="meta-label">本次耗时</span><span class="meta-value">${esc(fresh.latencyMs)}毫秒</span></div>`);
  }

  const showDetail = showDetailEnabled();
  const breakdown = showDetail && shown && shown.breakdown && shown.breakdown.length
    ? `<div class="breakdown">${shown.breakdown.map((row) => `
        <div class="breakdown-row"><span class="breakdown-label">${esc(row.label)}</span><span class="breakdown-value">${esc(currencySymbol(shown.currency))}${formatAmount(row.value)}</span></div>`).join('')}</div>`
    : '';

  const quotaHtml = showDetail && quota
    ? `<div class="quota">${quotaWindowHtml('5小时窗口', quota.interval)}${quotaWindowHtml('周窗口', quota.weekly)}</div>`
    : '';

  // 用量明细：仅主窗口、且开启详细信息时展示
  const usageHtml = MODE !== 'float' && showDetail
    ? (state.usageLoading[platform]
        ? '<div class="usage"><div class="usage-title">用量明细</div><div class="usage-msg">正在查询…</div></div>'
        : usageBlockHtml(state.usage[platform]))
    : '';

  let alertHtml = '';
  if (error) {
    alertHtml = `<div class="alert">
      <div class="alert-title"><span class="dot dot-bad" aria-hidden="true"></span>${esc(error.message)}<span class="alert-code">${esc(error.code)}</span></div>
      <p>${esc(error.hint)}</p>
      ${error.detail ? `<p class="alert-detail">接口返回：${esc(error.detail)}</p>` : ''}
    </div>`;
  }
  const staleHtml = stale && !failed ? `<div class="stale">尚未完成本次查询，显示上次成功数据。</div>` : '';

  const platformName = providerName(platform);
  const logoSrc = providerLogo(platform);
  const logoHtml = logoSrc
    ? `<img class="card-logo" src="${esc(logoSrc)}" alt="" aria-hidden="true">`
    : '';
  const consoleUrl = providerConsoleUrl(platform);
  const consoleBtn = consoleUrl && MODE !== 'float'
    ? `<button class="card-console" type="button" data-open-console="${esc(consoleUrl)}" title="在浏览器打开${esc(platformName)}余额页面" aria-label="在浏览器打开${esc(platformName)}余额页面">↗</button>`
    : '';
  const refreshSpin = state.loadingPlatform === platform ? ' spinning' : '';
  const refreshDisabled = state.loadingPlatform ? ' disabled' : '';
  return `<article class="card" aria-label="${esc(platformName + '余额')}">
    <div class="card-head">
      <div class="card-title"><span class="dot ${dotClass}" aria-hidden="true"></span>${logoHtml}${esc(platformName)}</div>
      <div class="card-head-right">
        <div class="card-state">${esc(stateText)}</div>
        ${consoleBtn}
        <button class="card-refresh${refreshSpin}" type="button" data-refresh="${platform}" title="刷新${esc(platformName)}余额" aria-label="刷新${esc(platformName)}余额"${refreshDisabled}>↻</button>
      </div>
    </div>
    <div class="amount-block">${amountHtml}</div>
    ${quotaHtml}
    <div class="balance-note">${esc(note)}</div>
    ${showDetail ? `<div class="meta">${metaRows.join('')}</div>` : ''}
    ${breakdown}
    ${usageHtml}
    ${alertHtml}
    ${staleHtml}
  </article>`;
}

function renderCards() {
  const ids = visibleIds();
  const box = $('cards');
  box.dataset.count = String(ids.length);
  box.innerHTML = ids.map(cardHtml).join('');
}

function renderStatus() {
  const ids = visibleIds();
  const items = ids.map((p) => state.items[p]).filter(Boolean);
  const done = items.length === ids.length;
  const okCount = items.filter((i) => i.ok).length;
  const badCount = items.filter((i) => !i.ok).length;
  const scope = ids.length === providerIds().length ? `全部${ids.length}个平台` : `已选${ids.length}个平台`;
  let dotClass = 'dot-idle';
  let text = '正在载入配置…';

  if (state.loading) { dotClass = 'dot-loading'; text = `正在查询${scope}…`; }
  else if (done && badCount === 0) {
    dotClass = items.every((i) => i.available !== false) ? 'dot-ok' : 'dot-mixed';
    text = `${scope}均查询成功·${formatTime(state.lastRefreshAt)}`;
  } else if (done && okCount > 0) { dotClass = 'dot-mixed'; text = `${badCount}个平台查询失败，${okCount}个平台正常`; }
  else if (done) { dotClass = 'dot-bad'; text = `${scope}均查询失败，请查看卡片中的错误提示`; }
  else if (state.config) { text = '点击「刷新余额」获取最新余额'; }

  $('globalDot').className = `dot ${dotClass}`;
  $('globalStatus').textContent = text;
}

function renderAll() {
  renderCards();
  renderStatus();
  updateCountdown();
}

// ---------------------------------------------------------------- 自动刷新

function updateCountdown() {
  const seconds = state.config ? Number(state.config.refreshSeconds) : 0;
  $('autoStatus').textContent = `自动刷新：${REFRESH_LABELS[seconds] || `每${seconds}秒`}`;
  if (!seconds || !state.nextAt) { $('countdown').textContent = ''; return; }
  const left = Math.max(0, Math.ceil((state.nextAt - Date.now()) / 1000));
  const mm = String(Math.floor(left / 60)).padStart(2, '0');
  const ss = String(left % 60).padStart(2, '0');
  $('countdown').textContent = `距下次刷新${mm}:${ss}`;
}

function resetAutoTimer() {
  clearTimeout(state.timer);
  const seconds = state.config ? Number(state.config.refreshSeconds) : 0;
  if (!seconds) { state.nextAt = null; updateCountdown(); return; }
  state.nextAt = Date.now() + seconds * 1000;
  state.timer = setTimeout(() => { refreshAll(); }, seconds * 1000);
  updateCountdown();
}

function setLoading(loading) {
  const btn = $('refreshBtn');
  btn.disabled = loading;
  $('refreshLabel').textContent = loading ? '查询中…' : '刷新余额';
  btn.querySelector('.icon-refresh').classList.toggle('spinning', loading);
}

async function refreshAll() {
  if (state.loading) return;
  state.loading = true;
  setLoading(true);
  resetAutoTimer();
  renderAll();
  try {
    const data = await api('/api/balance');
    for (const item of data.items) {
      state.items[item.platform] = item;
      if (item.ok) state.lastGood[item.platform] = item;
    }
    saveCache();
    state.lastRefreshAt = data.serverTime;
    // 详细信息开启时追加查询用量，不阻塞余额展示
    for (const p of visibleIds()) loadUsage(p);
  } catch (err) {
    const message = err && err.message ? err.message : '未知错误';
    for (const p of providerIds()) {
      state.items[p] = {
        platform: p, ok: false, balance: null, currency: 'CNY', breakdown: [],
        updatedAt: null, source: '', latencyMs: 0,
        error: { code: 'NETWORK', message: '无法连接本地服务', hint: '请确认服务仍在运行，然后重新打开本页面。', detail: message },
      };
    }
    showToast('无法连接本地服务，请确认服务仍在运行');
  } finally {
    state.loading = false;
    setLoading(false);
    renderAll();
  }
}

/** 只刷新单个平台，不影响另一个平台的卡片与整体状态。 */
async function refreshPlatform(platform) {
  if (!providerIds().includes(platform) || state.loadingPlatform || state.loading) return;
  state.loadingPlatform = platform;
  renderAll();
  try {
    const data = await api(`/api/balance?only=${encodeURIComponent(platform)}`);
    const item = (data.items || []).find((i) => i.platform === platform);
    if (item) {
      state.items[platform] = item;
      if (item.ok) state.lastGood[platform] = item;
      saveCache();
      state.lastRefreshAt = data.serverTime;
    }
  } catch (err) {
    const message = err && err.message ? err.message : '未知错误';
    state.items[platform] = {
      platform, ok: false, balance: null, currency: 'CNY', breakdown: [],
      updatedAt: null, source: '', latencyMs: 0,
      error: {
        code: (err && err.code) || 'UNKNOWN',
        message: '查询失败',
        hint: message,
        detail: '',
      },
    };
    showToast('刷新失败：' + message);
  } finally {
    state.loadingPlatform = null;
    renderAll();
  }
}

// ---------------------------------------------------------------- 设置表单

// ---------------------------------------------------------------- 厂商标签与设置表单

function renderTabs() {
  const box = $('providerTabs');
  if (!box || !state.config) return;
  const ids = providerIds();
  const picked = visibleIds();
  const allActive = picked.length === ids.length;
  const buttons = [`<button class="provider-tab${allActive ? ' is-active' : ''}" type="button" aria-pressed="${allActive}" data-filter="all">全部</button>`];
  for (const id of ids) {
    const active = picked.includes(id);
    buttons.push(`<button class="provider-tab${active ? ' is-active' : ''}" type="button" aria-pressed="${active}" data-filter="${esc(id)}">${esc(providerName(id))}</button>`);
  }
  box.innerHTML = buttons.join('');
}

/** 设定展示范围（可多选）：立即生效、写入配置记忆，并通知其他窗口（悬浮窗同步）。 */
function setFilters(filters, options) {
  const persist = !options || options.persist !== false;
  const broadcast = !options || options.broadcast !== false;
  const ids = providerIds();
  const next = ids.filter((id) => (filters || []).includes(id));
  state.filters = next.length ? next : ids;
  renderTabs();
  renderAll();
  if (persist) {
    api('/api/config', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ view: { filters: state.filters } }),
    }).then((result) => { state.config = result.config; }).catch(() => { /* 记忆失败不影响当前展示 */ });
  }
  if (broadcast && window.desktopAPI && window.desktopAPI.notifyFilters) window.desktopAPI.notifyFilters(state.filters);
}

/** 勾选或取消某个厂商；「全部」一键全选，至少保留一家。 */
function toggleProvider(id) {
  const ids = providerIds();
  const picked = visibleIds();
  if (id === 'all') { setFilters(ids); return; }
  if (!ids.includes(id)) return;
  if (picked.includes(id)) {
    if (picked.length === 1) { showToast('至少保留一个厂商'); return; }
    setFilters(picked.filter((x) => x !== id));
  } else {
    setFilters(ids.filter((x) => x === id || picked.includes(x)));
  }
}

function fieldHtml(id, field) {
  const inputId = `f-${id}-${field.key}`;
  const label = `<label for="${inputId}">${esc(field.label)}</label>`;
  if (field.type === 'select') {
    return `${label}<select id="${inputId}">${field.options.map(([value, text]) => `<option value="${esc(value)}">${esc(text)}</option>`).join('')}</select>`;
  }
  const inputType = field.type === 'password' ? 'password' : 'url';
  return `${label}<input id="${inputId}" type="${inputType}" spellcheck="false" autocomplete="off" placeholder="${esc(field.placeholder || '')}">`;
}

function renderSettingsForm() {
  const box = $('providerForms');
  if (!box || !state.config) return;
  box.innerHTML = Object.entries(state.config.providers).map(([id, provider]) => {
    const normal = provider.fields.filter((f) => !f.advanced);
    const advanced = provider.fields.filter((f) => f.advanced);
    return `<fieldset class="field-group">
      <legend>${esc(provider.name)}</legend>
      <label for="key-${esc(id)}">API密钥</label>
      <div class="input-row">
        <input id="key-${esc(id)}" type="password" autocomplete="off" spellcheck="false" placeholder="请输入API密钥">
        <button class="btn btn-tiny" type="button" data-clear="${esc(id)}">清除</button>
      </div>
      <p class="field-hint">${esc(provider.keyHint || '密钥仅保存在本机，留空表示不修改。')}</p>
      ${normal.map((f) => fieldHtml(id, f)).join('')}
      ${advanced.length ? `<details class="advanced"><summary>高级选项</summary>${advanced.map((f) => fieldHtml(id, f)).join('')}</details>` : ''}
    </fieldset>`;
  }).join('');
}

function fillForm(cfg) {
  for (const [id, provider] of Object.entries(cfg.providers)) {
    const key = $(`key-${id}`);
    if (key) {
      key.value = '';
      key.placeholder = provider.configured ? `已配置（尾号${provider.masked.slice(-4)}），留空表示不修改` : '请输入API密钥';
    }
    for (const field of provider.fields) {
      const el = $(`f-${id}-${field.key}`);
      if (!el) continue;
      if (field.type === 'password') {
        // 敏感字段只下发掩码：留空表示不修改
        el.value = '';
        const masked = provider.values[field.key];
        el.placeholder = masked
          ? `已配置（尾号${String(masked).slice(-4)}），留空表示不修改`
          : (field.placeholder || '');
      } else {
        el.value = provider.values[field.key] ?? '';
      }
    }
  }
  $('refreshSeconds').value = String(cfg.refreshSeconds);
  const detailToggle = $('showDetail');
  if (detailToggle) detailToggle.checked = !cfg.view || cfg.view.showDetail !== false;

  const lan = cfg.server && cfg.server.lanAddresses && cfg.server.lanAddresses[0];
  $('lanHint').textContent = lan
    ? `手机访问：以HOST=0.0.0.0重新启动服务后，在同一局域网打开http://${lan}:${cfg.server.port}。`
    : '';
}

function togglePanel(open) {
  $('settingsPanel').hidden = !open;
  $('settingsBtn').setAttribute('aria-expanded', String(open));
  if (open && state.config) fillForm(state.config);
}

function collectPayload() {
  const detailToggle = $('showDetail');
  const payload = {
    refreshSeconds: Number($('refreshSeconds').value),
    view: { showDetail: detailToggle ? Boolean(detailToggle.checked) : true },
  };
  for (const [id, provider] of Object.entries(state.config.providers)) {
    const part = {};
    for (const field of provider.fields) {
      const el = $(`f-${id}-${field.key}`);
      if (!el) continue;
      const text = el.value.trim();
      if (field.required && !text) continue; // 必填项留空表示沿用原值
      if (field.type === 'password' && !text) continue; // 敏感字段留空表示不修改
      part[field.key] = text;
    }
    const key = $(`key-${id}`);
    if (key && key.value.trim()) part.apiKey = key.value.trim();
    payload[id] = part;
  }
  return payload;
}

async function saveConfig() {
  const btn = $('saveBtn');
  btn.disabled = true;
  try {
    const result = await api('/api/config', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(collectPayload()),
    });
    state.config = result.config;
    fillForm(state.config);
    togglePanel(false);
    showToast('设置已保存，正在重新查询余额');
    await refreshAll();
  } catch (err) {
    showToast(`保存失败：${err.message}`);
  } finally {
    btn.disabled = false;
  }
}

async function clearKey(platform) {
  const name = providerName(platform);
  try {
    const result = await api('/api/config', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ [platform]: { apiKey: '' } }),
    });
    state.config = result.config;
    state.items[platform] = {
      platform, name, ok: false, balance: null, currency: 'CNY', breakdown: [], updatedAt: null,
      source: '', latencyMs: 0,
      error: { code: 'NOT_CONFIGURED', message: '尚未配置API密钥', hint: `请在「设置」中填写${name}的API密钥后刷新。`, detail: '' },
    };
    const keyInput = $(`key-${platform}`);
    const part = state.config.providers[platform];
    if (keyInput && part) {
      keyInput.value = '';
      keyInput.placeholder = part.configured ? `已配置（尾号${part.masked.slice(-4)}），留空表示不修改` : '请输入API密钥';
    }
    renderAll();
    showToast(`${name}的API密钥已清除`);
  } catch (err) {
    showToast(`清除失败：${err.message}`);
  }
}

// ---------------------------------------------------------------- 初始化

// 透明度只作用于背景色，文字保持完全不透明
function applyFloatAlpha(value) {
  const alpha = Math.min(1, Math.max(0.3, Number(value) || 0.95));
  document.body.style.setProperty('--float-alpha', String(alpha));
  const slider = $('floatOpacity');
  if (slider && Number(slider.value) !== Math.round(alpha * 100)) {
    slider.value = String(Math.round(alpha * 100));
  }
}

function initFloatBar() {
  if (MODE !== 'float') return;
  const bar = $('floatBar');
  if (bar) bar.hidden = false;
  applyFloatAlpha(INITIAL_FLOAT_ALPHA);
  if (window.desktopAPI && window.desktopAPI.onFloatOpacity) {
    window.desktopAPI.onFloatOpacity((value) => applyFloatAlpha(value));
  }
  const opacity = $('floatOpacity');
  const topBtn = $('floatTopBtn');
  const refreshBtn = $('floatRefreshBtn');
  const hideBtn = $('floatHideBtn');
  const mainBtn = $('floatMainBtn');
  if (refreshBtn) refreshBtn.addEventListener('click', () => refreshAll());
  if (hideBtn) hideBtn.addEventListener('click', () => { if (window.desktopAPI) window.desktopAPI.hideFloat(); });
  if (mainBtn) mainBtn.addEventListener('click', () => { if (window.desktopAPI) window.desktopAPI.showMain(); });
  if (topBtn) {
    topBtn.addEventListener('click', () => {
      const next = !topBtn.classList.contains('is-active');
      topBtn.classList.toggle('is-active', next);
      if (window.desktopAPI) window.desktopAPI.setAlwaysOnTop(next);
    });
  }
  if (opacity) {
    opacity.addEventListener('input', () => {
      const value = Number(opacity.value) / 100;
      applyFloatAlpha(value);
      if (window.desktopAPI) window.desktopAPI.setOpacity(value);
    });
  }
  if (window.desktopAPI && window.desktopAPI.getFloatState) {
    window.desktopAPI.getFloatState().then((info) => {
      applyFloatAlpha(info.opacity ?? INITIAL_FLOAT_ALPHA);
      if (topBtn) topBtn.classList.toggle('is-active', info.alwaysOnTop !== false);
    });
  }
}

let floatStateTimer = null;
function initFloatState() {
  if (!IS_DESKTOP || !window.desktopAPI || !window.desktopAPI.onFloatState) return;
  window.desktopAPI.onFloatState((value) => {
    document.body.classList.toggle('dragging', Boolean(value && value.moving));
    document.body.classList.toggle('resizing', Boolean(value && value.resizing));
    // Rust 侧只在移动／缩放发生时推送，这里延时清除
    clearTimeout(floatStateTimer);
    floatStateTimer = setTimeout(() => {
      document.body.classList.remove('dragging', 'resizing');
    }, 220);
  });
}

function initDesktopButtons() {
  const btn = $('floatSoloBtn');
  if (!btn) return;
  if (!IS_DESKTOP || !window.desktopAPI || !window.desktopAPI.openSolo) {
    btn.remove();
    return;
  }
  btn.hidden = false;
  btn.addEventListener('click', () => window.desktopAPI.openSolo());
}

function initDesktopHints() {
  if (!IS_DESKTOP || MODE === 'float') return;
  const footer = document.querySelector('.footer');
  if (!footer) return;
  const hint = document.createElement('p');
  hint.textContent = '桌面模式快捷键：CommandOrControl+Shift+B显示或隐藏悬浮窗，CommandOrControl+Shift+W唤起主窗口。';
  footer.appendChild(hint);
  if (window.desktopAPI && window.desktopAPI.getShortcutStatus) {
    window.desktopAPI.getShortcutStatus().then((list) => {
      const failed = (list || []).filter((item) => !item.ok);
      if (!failed.length) return;
      const tip = document.createElement('p');
      tip.textContent = `提示：${failed.map((item) => item.accelerator).join('、')}未注册成功，macOS需在系统设置→隐私与安全性→辅助功能中允许本应用。`;
      footer.appendChild(tip);
    });
  }
}

function bindEvents() {
  $('refreshBtn').addEventListener('click', () => refreshAll());
  $('settingsBtn').addEventListener('click', () => togglePanel($('settingsPanel').hidden));
  $('closeSettingsBtn').addEventListener('click', () => togglePanel(false));
  $('cancelBtn').addEventListener('click', () => togglePanel(false));
  $('saveBtn').addEventListener('click', () => saveConfig());
  document.addEventListener('click', (event) => {
    const refreshBtn = event.target.closest('[data-refresh]');
    if (refreshBtn) refreshPlatform(refreshBtn.dataset.refresh);
    const clearBtn = event.target.closest('[data-clear]');
    if (clearBtn) clearKey(clearBtn.dataset.clear);
    const filterBtn = event.target.closest('[data-filter]');
    if (filterBtn) toggleProvider(filterBtn.dataset.filter);
    const consoleBtn = event.target.closest('[data-open-console]');
    if (consoleBtn) openConsole(consoleBtn.dataset.openConsole);
  });
  document.addEventListener('visibilitychange', () => {
    if (!document.hidden && state.nextAt && Date.now() >= state.nextAt && !state.loading) refreshAll();
  });
}

(async function init() {
  bindEvents();
  initFloatBar();
  initFloatState();
  initDesktopButtons();
  initDesktopHints();
  if (IS_DESKTOP && window.desktopAPI && window.desktopAPI.onFilters) {
    window.desktopAPI.onFilters((filters) => setFilters(filters, { persist: false, broadcast: false }));
  }
  renderAll();
  setInterval(updateCountdown, 1000);
  try {
    state.config = await api('/api/config');
    state.filters = (state.config.view && state.config.view.filters) || providerIds();
    renderSettingsForm();
    renderTabs();
    fillForm(state.config);
    resetAutoTimer();
    await refreshAll();
  } catch (err) {
    $('globalDot').className = 'dot dot-bad';
    $('globalStatus').textContent = `无法连接本地服务：${err.message}`;
    showToast('无法连接本地服务，请确认服务仍在运行');
  }
})();
