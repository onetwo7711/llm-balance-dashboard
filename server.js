'use strict';

/**
 * 大模型余额看板 · 本地服务
 * 零第三方依赖，仅使用 Node.js 内置模块（需要 Node 18+）。
 * 职责：托管静态页面、持久化本地配置、代理查询两个平台的余额接口。
 * 密钥只保存在本机的用户配置目录（macOS为~/Library/Application Support/API账户余额看板），
 * 不会回传给页面的完整明文。
 */

const http = require('node:http');
const fs = require('node:fs');
const path = require('node:path');
const crypto = require('node:crypto');
const os = require('node:os');

const PORT = Number(process.env.PORT || 8787);
const HOST = process.env.HOST || '127.0.0.1';
const ROOT = __dirname;
const PUBLIC_DIR = path.join(ROOT, 'public');
const LEGACY_DATA_DIR = path.join(ROOT, 'data');
const REQUEST_TIMEOUT = 12000;

/**
 * 按平台约定确定配置目录，使桌面应用与命令行调试共用同一份配置。
 * 可用环境变量 BALANCE_DATA_DIR 覆盖。
 */
function resolveDataDir() {
  if (process.env.BALANCE_DATA_DIR) return path.resolve(process.env.BALANCE_DATA_DIR);
  const home = os.homedir();
  if (process.platform === 'darwin') return path.join(home, 'Library', 'Application Support', 'API账户余额看板');
  if (process.platform === 'win32') return path.join(process.env.APPDATA || path.join(home, 'AppData', 'Roaming'), 'API账户余额看板');
  return path.join(process.env.XDG_CONFIG_HOME || path.join(home, '.config'), 'API账户余额看板');
}

let DATA_DIR = resolveDataDir();
let CONFIG_FILE = path.join(DATA_DIR, 'config.json');
let migrated = false;

/** 新目录尚无配置而旧目录存在时，复制旧配置过来，保证升级后密钥不丢；旧文件保留不删除。 */
function migrateLegacyConfig(targetDir) {
  const legacyFile = path.join(LEGACY_DATA_DIR, 'config.json');
  const targetFile = path.join(targetDir, 'config.json');
  if (fs.existsSync(targetFile) || !fs.existsSync(legacyFile)) return false;
  try {
    fs.mkdirSync(targetDir, { recursive: true, mode: 0o700 });
    fs.copyFileSync(legacyFile, targetFile);
    fs.chmodSync(targetFile, 0o600);
    console.log(`已把旧目录的配置迁移到：${targetFile}`);
    return true;
  } catch (err) {
    console.error('旧配置迁移失败：', err.message);
    return false;
  }
}

function ensureMigrated() {
  if (migrated) return;
  migrated = true;
  migrateLegacyConfig(DATA_DIR);
}

function setDataDir(dir) {
  DATA_DIR = dir;
  CONFIG_FILE = path.join(DATA_DIR, 'config.json');
  migrated = false;
  ensureMigrated();
}

const DEFAULTS = {
  glm: {
    apiKey: '',
    baseUrl: 'https://open.bigmodel.cn',
    customEndpoint: '',
    currency: 'CNY',
  },
  deepseek: {
    apiKey: '',
    endpoint: 'https://api.deepseek.com/user/balance',
  },
  moonshot: {
    apiKey: '',
    endpoint: 'https://api.moonshot.cn/v1/users/me/balance',
  },
  minimax: {
    apiKey: '',
    endpoint: 'https://api.minimax.cn/v1/admin/balance',
    quotaEndpoint: 'https://api.minimax.cn/backend/account/token_plan/remains_percent',
  },
  refreshSeconds: 300,
  view: { filter: 'all' },
};

const GLM_ENDPOINTS = [
  { path: '/api/biz/account/query-customer-account-report', name: '控制台账户报表' },
  { path: '/api/paas/v4/users/me/balance', name: '账户余额接口' },
  { path: '/api/coding/paas/v4/users/me/balance', name: '套餐账户余额接口' },
];

const MIME = {
  '.html': 'text/html; charset=utf-8',
  '.css': 'text/css; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.svg': 'image/svg+xml',
  '.png': 'image/png',
  '.ico': 'image/x-icon',
};

// ---------------------------------------------------------------- 配置读写

function readConfig() {
  ensureMigrated();
  let saved = {};
  try {
    saved = JSON.parse(fs.readFileSync(CONFIG_FILE, 'utf8'));
  } catch {
    saved = {};
  }
  const config = {};
  for (const [id, def] of Object.entries(PROVIDERS)) {
    config[id] = { ...def.defaults, ...(saved[id] || {}) };
  }
  config.refreshSeconds = Number.isFinite(saved.refreshSeconds) ? saved.refreshSeconds : DEFAULTS.refreshSeconds;
  // 展示范围为多选：保存的是可见厂商列表；兼容旧配置里的单值 view.filter
  const savedView = saved.view || {};
  let picked = Array.isArray(savedView.filters) ? savedView.filters.map(String) : null;
  if (!picked && typeof savedView.filter === 'string') {
    picked = savedView.filter === 'all' ? Object.keys(PROVIDERS) : [savedView.filter];
  }
  const all = Object.keys(PROVIDERS);
  const valid = all.filter((id) => (picked || all).includes(id));
  config.view = { filters: valid.length ? valid : all };
  return config;
}

function writeConfig(config) {
  ensureMigrated();
  fs.mkdirSync(DATA_DIR, { recursive: true, mode: 0o700 });
  fs.writeFileSync(CONFIG_FILE, JSON.stringify(config, null, 2), { mode: 0o600 });
  try { fs.chmodSync(CONFIG_FILE, 0o600); } catch { /* 部分文件系统不支持chmod */ }
}

function maskKey(key) {
  if (!key) return '';
  return `••••${String(key).slice(-4)}`;
}

function isValidUrl(value) {
  try {
    const u = new URL(value);
    return u.protocol === 'http:' || u.protocol === 'https:';
  } catch {
    return false;
  }
}

function publicConfig(config) {
  const providers = {};
  for (const [id, def] of Object.entries(PROVIDERS)) {
    const cfg = config[id] || def.defaults;
    const values = {};
    for (const field of def.fields) values[field.key] = cfg[field.key] ?? '';
    providers[id] = {
      name: def.name,
      configured: Boolean(cfg.apiKey),
      masked: maskKey(cfg.apiKey),
      keyHint: def.keyHint || '',
      fields: def.fields,
      values,
    };
  }
  return {
    providers,
    refreshSeconds: config.refreshSeconds,
    view: { filters: (config.view && config.view.filters) || Object.keys(PROVIDERS) },
    server: { host: HOST, port: PORT, lanAddresses: HOST === '0.0.0.0' ? lanAddresses() : [] },
  };
}

function lanAddresses() {
  const list = [];
  for (const items of Object.values(os.networkInterfaces())) {
    for (const item of items || []) {
      if (item.family === 'IPv4' && !item.internal) list.push(item.address);
    }
  }
  return list;
}

// ---------------------------------------------------------------- 错误模型

class ApiError extends Error {
  constructor(code, detail) {
    super(code);
    this.code = code;
    this.detail = detail || '';
  }
}

const ERROR_TEXT = {
  NOT_CONFIGURED: ['尚未配置API密钥', '请在「设置」中填写对应平台的API密钥后刷新。'],
  INVALID_KEY: ['API密钥无效或已过期', '请检查密钥是否填写完整、是否已被删除，以及密钥所属站点是否与接口地址匹配。'],
  INSUFFICIENT: ['账户余额不足', '平台拒绝继续提供服务，请充值后再试。'],
  RATE_LIMITED: ['请求过于频繁', '平台已限流，请稍后重试或在设置中增大自动刷新间隔。'],
  SERVER_ERROR: ['平台服务暂时不可用', '平台接口返回服务端错误，稍后会自动重试。'],
  ENDPOINT: ['接口地址不存在或已变更', '可在「设置」中填写自定义余额接口地址。'],
  TIMEOUT: ['请求超时', '网络或平台响应过慢，请检查网络与代理设置，或稍后手动刷新。'],
  NETWORK: ['网络连接失败', '无法连接到平台接口，请检查网络、代理或防火墙设置。'],
  PARSE: ['接口响应格式无法识别', '平台接口可能已变更，可在「设置」中填写自定义余额接口地址。'],
  NO_BALANCE: ['接口未返回余额数据', '该密钥类型可能不支持余额查询，请确认密钥权限或改用控制台查看。'],
  CONFIG: ['配置保存失败', '请检查填写的接口地址是否为完整的http或https地址。'],
  UNKNOWN: ['查询失败', '请查看下方详细信息，或稍后重试。'],
};

function errorPayload(err) {
  const code = err instanceof ApiError ? err.code : 'UNKNOWN';
  const [message, hint] = ERROR_TEXT[code] || ERROR_TEXT.UNKNOWN;
  const detail = err instanceof ApiError ? err.detail : (err && err.message ? String(err.message) : '');
  return {
    code,
    message,
    hint,
    detail: detail ? String(detail).slice(0, 300) : '',
  };
}

function httpError(status, raw) {
  if (status === 401 || status === 403) return new ApiError('INVALID_KEY', `HTTP ${status}`);
  if (status === 402) return new ApiError('INSUFFICIENT', `HTTP ${status}`);
  if (status === 404) return new ApiError('ENDPOINT', `HTTP ${status}`);
  if (status === 429) return new ApiError('RATE_LIMITED', `HTTP ${status}`);
  if (status >= 500) return new ApiError('SERVER_ERROR', `HTTP ${status}`);
  const snippet = (raw || '').replace(/\s+/g, ' ').slice(0, 180);
  return new ApiError('UNKNOWN', `HTTP ${status}${snippet ? `：${snippet}` : ''}`);
}

// ---------------------------------------------------------------- HTTP工具

async function requestJson(url, headers, timeout = REQUEST_TIMEOUT) {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeout);
  try {
    const response = await fetch(url, {
      method: 'GET',
      headers: { Accept: 'application/json', 'User-Agent': 'balance-dashboard/1.0', ...headers },
      signal: controller.signal,
      redirect: 'follow',
    });
    const text = await response.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch { data = null; }
    return { status: response.status, ok: response.ok, data, raw: text.slice(0, 2000) };
  } catch (err) {
    if (err && (err.name === 'AbortError' || /timeout|aborted/i.test(err.message || ''))) {
      throw new ApiError('TIMEOUT', `等待超过${Math.round(timeout / 1000)}秒`);
    }
    throw new ApiError('NETWORK', err && err.message ? err.message : '未知网络错误');
  } finally {
    clearTimeout(timer);
  }
}

function numericValue(value) {
  if (value === null || value === undefined || value === '' || typeof value === 'boolean' || typeof value === 'object') return null;
  const n = Number(value);
  return Number.isFinite(n) ? String(value) : null;
}

function pickValue(obj, paths) {
  for (const getter of paths) {
    let value;
    try { value = getter(obj); } catch { value = undefined; }
    const found = numericValue(value);
    if (found !== null) return found;
  }
  return null;
}

// ---------------------------------------------------------------- 智谱GLM

/** 新版智谱密钥形如 id.secret，官方调用方式要求用secret签发JWT。 */
function zhipuJwt(apiKey) {
  const dot = apiKey.indexOf('.');
  if (dot < 0) return null;
  const id = apiKey.slice(0, dot);
  const secret = apiKey.slice(dot + 1);
  if (!id || !secret) return null;
  const b64 = (obj) => Buffer.from(JSON.stringify(obj)).toString('base64url');
  const now = Date.now();
  const head = b64({ alg: 'HS256', sign_type: 'SIGN' });
  const body = b64({ api_key: id, exp: now + 3600 * 1000, timestamp: now });
  const unsigned = `${head}.${body}`;
  const signature = crypto.createHmac('sha256', secret).update(unsigned).digest('base64url');
  return `${unsigned}.${signature}`;
}

function zhipuAuthModes(apiKey) {
  const modes = [{ mode: 'raw', header: `Bearer ${apiKey}` }];
  const jwt = zhipuJwt(apiKey);
  if (jwt) modes.push({ mode: 'jwt', header: `Bearer ${jwt}` });
  return modes;
}

function zhipuBusinessError(data) {
  if (!data || typeof data !== 'object') return null;
  const code = data.code ?? data.errCode ?? data.error?.code;
  const msg = data.msg ?? data.message ?? data.error?.message ?? '';
  if (code === undefined || code === null) return null;
  if (Number(code) === 200 || Number(code) === 0) return null;
  const text = `${code} ${msg}`;
  if (/(1000|1001|1002|401|403|身份|认证|鉴权|api.?key|token)/i.test(text)) {
    return new ApiError('INVALID_KEY', `${code}${msg ? `：${msg}` : ''}`);
  }
  return new ApiError('UNKNOWN', `${code}${msg ? `：${msg}` : ''}`);
}

function parseGlim(data, fallbackCurrency) {
  if (!data || typeof data !== 'object') return null;
  const business = zhipuBusinessError(data);
  if (business) throw business;

  const balance = pickValue(data, [
    (o) => o?.data?.balance,
    (o) => o?.data?.balanceInfo?.balance,
    (o) => o?.balanceInfo?.balance,
    (o) => o?.balance,
    (o) => o?.data?.cashBalance,
    (o) => o?.data?.remainBalance,
    (o) => o?.data?.availableBalance,
    (o) => o?.total_balance,
    (o) => o?.data?.totalBalance,
  ]);
  if (balance === null) return null;

  const root = data.data && typeof data.data === 'object' ? data.data : {};
  const info = data.balanceInfo || root.balanceInfo || {};
  const breakdown = [];
  const add = (label, value) => {
    const v = numericValue(value);
    if (v !== null) breakdown.push({ label, value: v });
  };
  add('充值余额', root.rechargeAmount);
  add('赠金余额', root.giveAmount ?? info.giftBalance);
  add('代金券余额', info.voucherBalance);
  add('累计消费', root.totalSpendAmount);
  if (Array.isArray(data.packageInfo) && data.packageInfo.length) {
    for (const pack of data.packageInfo.slice(0, 3)) {
      add(`资源包·${pack.packageName || '未命名'}`, pack.remainingPoints);
    }
  }

  const currencyRaw = data.currency || root.currency || '';
  const currency = /^(CNY|USD)$/i.test(currencyRaw) ? currencyRaw.toUpperCase() : (fallbackCurrency || 'CNY');
  return { balance, currency, breakdown, available: Number(balance) > 0 };
}

async function queryGlim(cfg) {
  if (!cfg.apiKey) throw new ApiError('NOT_CONFIGURED');
  const base = String(cfg.baseUrl || DEFAULTS.glm.baseUrl).replace(/\/+$/, '');
  const endpoints = cfg.customEndpoint
    ? [{ url: cfg.customEndpoint, name: '自定义接口' }]
    : GLM_ENDPOINTS.map((e) => ({ url: base + e.path, name: e.name }));
  const authModes = zhipuAuthModes(cfg.apiKey);
  const errors = [];

  for (const endpoint of endpoints) {
    for (const auth of authModes) {
      try {
        const response = await requestJson(endpoint.url, { Authorization: auth.header });
        if (!response.ok) throw httpError(response.status, response.raw);
        const parsed = parseGlim(response.data, cfg.currency);
        if (!parsed) throw new ApiError('PARSE', response.raw.slice(0, 220));
        return {
          ...parsed,
          source: endpoint.name + (auth.mode === 'jwt' ? '·JWT鉴权' : ''),
        };
      } catch (err) {
        errors.push(err);
        // 裸密钥被拒绝且密钥形如id.secret时，再用JWT试同一个端点。
        if (err.code === 'INVALID_KEY' && auth.mode === 'raw' && authModes.length > 1) continue;
        break;
      }
    }
  }

  // 优先返回信息量最大的错误：无效密钥 > 其他明确错误 > 第一个错误。
  throw errors.find((e) => e.code === 'INVALID_KEY')
    || errors.find((e) => e.code !== 'ENDPOINT')
    || errors[0]
    || new ApiError('UNKNOWN');
}

// ---------------------------------------------------------------- DeepSeek

function parseDeepSeek(data) {
  const infos = data && Array.isArray(data.balance_infos) ? data.balance_infos : null;
  if (!infos || !infos.length) {
    if (data && typeof data === 'object' && (data.error || data.message)) {
      throw new ApiError('UNKNOWN', JSON.stringify(data.error || data.message).slice(0, 200));
    }
    throw new ApiError('NO_BALANCE');
  }
  const primary = infos[0] || {};
  const balance = numericValue(primary.total_balance);
  if (balance === null) throw new ApiError('PARSE', 'total_balance字段缺失或格式异常');
  const currency = /^(CNY|USD)$/i.test(primary.currency || '') ? primary.currency.toUpperCase() : 'CNY';

  const breakdown = [];
  for (const info of infos) {
    const labelPrefix = infos.length > 1 ? `${info.currency || currency}·` : '';
    for (const [label, key] of [['赠金余额', 'granted_balance'], ['充值余额', 'topped_up_balance']]) {
      const value = numericValue(info[key]);
      if (value !== null) breakdown.push({ label: labelPrefix + label, value });
    }
    if (infos.length > 1) {
      const total = numericValue(info.total_balance);
      if (total !== null) breakdown.push({ label: `${info.currency || currency}·总余额`, value: total });
    }
  }
  return {
    balance,
    currency,
    breakdown,
    available: data.is_available !== false,
    source: '官方余额接口',
  };
}

async function queryDeepSeek(cfg) {
  if (!cfg.apiKey) throw new ApiError('NOT_CONFIGURED');
  const url = cfg.endpoint || DEFAULTS.deepseek.endpoint;
  const response = await requestJson(url, { Authorization: `Bearer ${cfg.apiKey}` });
  if (!response.ok) throw httpError(response.status, response.raw);
  return parseDeepSeek(response.data);
}

// ---------------------------------------------------------------- 余额汇总

// ---------------------------------------------------------------- 平台注册表

async function queryMoonshot(cfg) {
  if (!cfg.apiKey) throw new ApiError('NOT_CONFIGURED');
  const url = cfg.endpoint || DEFAULTS.moonshot.endpoint;
  const response = await requestJson(url, { Authorization: `Bearer ${cfg.apiKey}` });
  if (!response.ok) throw httpError(response.status, response.raw);
  const data = response.data || {};
  if (data.code !== undefined && Number(data.code) !== 0) {
    throw new ApiError('UNKNOWN', `接口返回错误码${data.code}${data.message ? `：${data.message}` : ''}`);
  }
  const info = data.data || {};
  const balance = numericValue(info.available_balance);
  if (balance === null) throw new ApiError('NO_BALANCE');
  const breakdown = [];
  for (const [label, key] of [['现金余额', 'cash_balance'], ['代金券余额', 'voucher_balance']]) {
    const value = numericValue(info[key]);
    if (value !== null) breakdown.push({ label, value });
  }
  return { balance, currency: 'CNY', breakdown, available: Number(balance) > 0, source: 'Kimi余额接口' };
}

function intValue(value) {
  if (value === null || value === undefined || value === '' || typeof value === 'boolean' || typeof value === 'object') return null;
  const n = Number(value);
  return Number.isFinite(n) ? n : null;
}

// 百分比字符串，如 "8%" → 8
function percentValue(value) {
  if (value === null || value === undefined || typeof value === 'boolean' || typeof value === 'object') return null;
  const text = String(value).trim().replace(/%$/, '');
  if (!text) return null;
  const n = Number(text);
  return Number.isFinite(n) ? n : null;
}

// 解析订阅套餐额度：5 小时窗口与周窗口的已用百分比、状态与重置时间
function parseMinimaxQuota(data) {
  if (!data || typeof data !== 'object') return { error: '接口未返回额度数据' };
  const base = data.base_resp || {};
  const code = base.status_code === undefined ? 0 : intValue(base.status_code);
  if (code !== 0) {
    return { error: `接口返回错误码${code}${base.status_msg ? `：${base.status_msg}` : ''}` };
  }
  const list = Array.isArray(data.model_remains) ? data.model_remains : [];
  const item = list.find((row) => row && typeof row === 'object');
  if (!item) return { error: '接口未返回额度数据' };
  const pick = (usedKey, totalKey, statusKey, endKey, remainsKey) => ({
    usedPercent: percentValue(item[usedKey]),
    totalPercent: percentValue(item[totalKey]),
    status: intValue(item[statusKey]),
    endTime: intValue(item[endKey]),
    remainsTime: intValue(item[remainsKey]),
  });
  const interval = pick('current_interval_used_percent', 'current_interval_total_percent', 'current_interval_status', 'end_time', 'remains_time');
  const weekly = pick('current_weekly_used_percent', 'current_weekly_total_percent', 'current_weekly_status', 'weekly_end_time', 'weekly_remains_time');
  if (interval.usedPercent === null && weekly.usedPercent === null) return { error: '接口未返回额度百分比' };
  return { quota: { pool: item.model_name ? String(item.model_name) : 'general', interval, weekly } };
}

async function queryMinimax(cfg) {
  if (!cfg.apiKey) throw new ApiError('NOT_CONFIGURED');
  const headers = { Authorization: `Bearer ${cfg.apiKey}` };

  // 先按订阅 Key 查套餐额度，失败再按 Admin Key 查按量付费余额
  let quotaFailure = '';
  try {
    const quotaResponse = await requestJson(cfg.quotaEndpoint || DEFAULTS.minimax.quotaEndpoint, headers);
    if (!quotaResponse.ok) {
      quotaFailure = `HTTP ${quotaResponse.status}`;
    } else {
      const parsed = parseMinimaxQuota(quotaResponse.data);
      if (parsed.quota) {
        const { interval, weekly } = parsed.quota;
        const exhausted = [interval.status, weekly.status].some((status) => status === 2);
        return {
          kind: 'quota',
          balance: null,
          currency: 'CNY',
          quota: parsed.quota,
          breakdown: [],
          available: !exhausted,
          source: 'MiniMax 套餐额度接口',
        };
      }
      quotaFailure = parsed.error || '接口未返回额度数据';
    }
  } catch (err) {
    quotaFailure = err instanceof ApiError ? (err.detail || err.code) : String((err && err.message) || err);
  }

  const url = cfg.endpoint || DEFAULTS.minimax.endpoint;
  const response = await requestJson(url, headers);
  if (!response.ok) {
    const err = httpError(response.status, response.raw);
    throw new ApiError(err.code, `${err.detail}；套餐额度接口：${quotaFailure}`);
  }
  const data = response.data || {};
  if (data.error) throw new ApiError('UNKNOWN', `${JSON.stringify(data.error).slice(0, 200)}；套餐额度接口：${quotaFailure}`);
  const balance = numericValue(data.available_amount);
  if (balance === null) throw new ApiError('NO_BALANCE', `套餐额度接口：${quotaFailure}`);
  const breakdown = [];
  for (const [label, key] of [['现金余额', 'cash_balance'], ['代金券余额', 'voucher_balance'], ['透支额度', 'overdraft_limit'], ['欠款', 'owed_amount']]) {
    const value = numericValue(data[key]);
    if (value !== null) breakdown.push({ label, value });
  }
  const currency = /^(CNY|USD)$/i.test(data.currency || '') ? data.currency.toUpperCase() : 'CNY';
  return { kind: 'balance', balance, currency, breakdown, available: Number(balance) > 0, source: 'MiniMax Admin余额接口' };
}

// 新增厂商只需在此登记一条记录：名称、默认值、设置字段与查询函数
const PROVIDERS = {
  glm: {
    name: '智谱GLM',
    keyHint: '在标准API Key页面创建；Coding Plan套餐密钥不能查询余额。',
    defaults: DEFAULTS.glm,
    fields: [
      { key: 'currency', label: '余额币种', type: 'select', options: [['CNY', 'CNY·人民币'], ['USD', 'USD·美元']] },
      { key: 'baseUrl', label: '接口基础地址', type: 'url', placeholder: 'https://open.bigmodel.cn', required: true, advanced: true },
      { key: 'customEndpoint', label: '自定义余额接口地址', type: 'url', placeholder: '留空则依次尝试内置接口', advanced: true },
    ],
    query: queryGlim,
    fallbackCurrency: (cfg) => cfg.currency || 'CNY',
  },
  deepseek: {
    name: 'DeepSeek',
    keyHint: '在平台控制台的API Keys页面创建。',
    defaults: DEFAULTS.deepseek,
    fields: [
      { key: 'endpoint', label: '余额接口地址', type: 'url', placeholder: 'https://api.deepseek.com/user/balance', required: true },
    ],
    query: queryDeepSeek,
    fallbackCurrency: () => 'CNY',
  },
  moonshot: {
    name: 'Kimi',
    keyHint: '在Kimi开放平台的API Keys页面创建；国内站与国际站密钥互不通用。',
    defaults: DEFAULTS.moonshot,
    fields: [
      { key: 'endpoint', label: '余额接口地址', type: 'url', placeholder: 'https://api.moonshot.cn/v1/users/me/balance', required: true },
    ],
    query: queryMoonshot,
    fallbackCurrency: () => 'CNY',
  },
  minimax: {
    name: 'MiniMax',
    keyHint: '订阅Key（M Plan／Token Plan）查套餐额度百分比；Admin Key查按量付费余额金额，程序自动识别。',
    defaults: DEFAULTS.minimax,
    fields: [
      { key: 'endpoint', label: '余额接口地址', type: 'url', placeholder: 'https://api.minimax.cn/v1/admin/balance', required: true },
      { key: 'quotaEndpoint', label: '套餐额度接口地址', type: 'url', placeholder: 'https://api.minimax.cn/backend/account/token_plan/remains_percent', advanced: true },
    ],
    query: queryMinimax,
    fallbackCurrency: () => 'CNY',
  },
};

async function buildItem(platform, def, cfg) {
  const started = Date.now();
  const fallbackCurrency = def.fallbackCurrency(cfg);
  try {
    const result = await def.query(cfg);
    return {
      platform,
      name: def.name,
      ok: true,
      kind: result.kind || 'balance',
      balance: result.balance,
      currency: result.currency || fallbackCurrency,
      available: result.available,
      breakdown: result.breakdown || [],
      quota: result.quota || null,
      source: result.source || '',
      updatedAt: new Date().toISOString(),
      latencyMs: Date.now() - started,
      error: null,
    };
  } catch (err) {
    return {
      platform,
      name: def.name,
      ok: false,
      kind: 'balance',
      balance: null,
      currency: fallbackCurrency,
      available: null,
      breakdown: [],
      quota: null,
      source: '',
      updatedAt: null,
      latencyMs: Date.now() - started,
      error: errorPayload(err),
    };
  }
}

async function getBalances(config, only) {
  const ids = Object.keys(PROVIDERS).filter((id) => !only || only === id);
  const items = await Promise.all(ids.map((id) => buildItem(id, PROVIDERS[id], config[id])));
  return { serverTime: new Date().toISOString(), items };
}

// ---------------------------------------------------------------- HTTP服务

function sendJson(res, status, payload) {
  const body = JSON.stringify(payload);
  res.writeHead(status, {
    'Content-Type': 'application/json; charset=utf-8',
    'Content-Length': Buffer.byteLength(body),
    'Cache-Control': 'no-store',
  });
  res.end(body);
}

function readBody(req) {
  return new Promise((resolve, reject) => {
    let raw = '';
    req.on('data', (chunk) => {
      raw += chunk;
      if (raw.length > 64 * 1024) {
        reject(new Error('请求体过大'));
        req.destroy();
      }
    });
    req.on('end', () => {
      try { resolve(raw ? JSON.parse(raw) : {}); } catch { reject(new Error('请求体不是合法JSON')); }
    });
    req.on('error', reject);
  });
}

function serveStatic(res, pathname) {
  const relative = pathname === '/' ? 'index.html' : decodeURIComponent(pathname).replace(/^\/+/, '');
  const filePath = path.resolve(PUBLIC_DIR, relative);
  if (!filePath.startsWith(PUBLIC_DIR + path.sep) && filePath !== path.join(PUBLIC_DIR, 'index.html')) {
    res.writeHead(403); res.end('Forbidden'); return;
  }
  fs.readFile(filePath, (err, content) => {
    if (err) {
      res.writeHead(404, { 'Content-Type': 'text/plain; charset=utf-8' });
      res.end('页面不存在');
      return;
    }
    res.writeHead(200, {
      'Content-Type': MIME[path.extname(filePath).toLowerCase()] || 'application/octet-stream',
      'Cache-Control': 'no-cache',
    });
    res.end(content);
  });
}

function applyConfigPatch(config, patch) {
  const next = JSON.parse(JSON.stringify(config));
  const setKey = (target, value) => {
    if (value === undefined) return; // 留空表示不修改
    target.apiKey = String(value).trim();
  };

  for (const [id, def] of Object.entries(PROVIDERS)) {
    const part = patch[id];
    if (!part || typeof part !== 'object') continue;
    const target = next[id];
    setKey(target, part.apiKey);
    for (const field of def.fields) {
      if (part[field.key] === undefined) continue;
      const text = String(part[field.key]).trim();
      if (field.type === 'url') {
        if (text ? !isValidUrl(text) : field.required) {
          throw new ApiError('CONFIG', `${def.name}的${field.label}不是合法的http或https地址`);
        }
        target[field.key] = text ? text.replace(/\/+$/, '') : def.defaults[field.key];
      } else if (field.type === 'select') {
        if (!field.options.some(([value]) => value === text)) {
          throw new ApiError('CONFIG', `${def.name}的${field.label}取值不合法`);
        }
        target[field.key] = text;
      } else {
        target[field.key] = text;
      }
    }
  }
  if (patch.view && patch.view.filters !== undefined) {
    const list = Array.isArray(patch.view.filters) ? patch.view.filters.map(String) : [];
    const valid = Object.keys(PROVIDERS).filter((id) => list.includes(id));
    if (!valid.length) throw new ApiError('CONFIG', '至少需要选择一个厂商');
    next.view = { filters: valid };
  }
  if (patch.refreshSeconds !== undefined) {
    const seconds = Number(patch.refreshSeconds);
    if (!Number.isInteger(seconds) || seconds < 0 || (seconds > 0 && seconds < 30) || seconds > 86400) {
      throw new ApiError('CONFIG', '自动刷新间隔需为0（关闭）或30~86400之间的整数秒');
    }
    next.refreshSeconds = seconds;
  }
  return next;
}

function createRequestHandler() {
  return async (req, res) => {
  let url;
  try { url = new URL(req.url, `http://${req.headers.host || 'localhost'}`); }
  catch { sendJson(res, 400, { error: '请求地址不合法' }); return; }
  const pathname = url.pathname;

  try {
    if (pathname === '/api/config' && req.method === 'GET') {
      sendJson(res, 200, publicConfig(readConfig()));
      return;
    }
    if (pathname === '/api/config' && req.method === 'POST') {
      const patch = await readBody(req);
      const next = applyConfigPatch(readConfig(), patch);
      writeConfig(next);
      sendJson(res, 200, { ok: true, config: publicConfig(next) });
      return;
    }
    if (pathname === '/api/balance' && req.method === 'GET') {
      const onlyParam = url.searchParams.get('only');
      const only = PROVIDERS[onlyParam] ? onlyParam : null;
      sendJson(res, 200, await getBalances(readConfig(), only));
      return;
    }
    if (pathname.startsWith('/api/')) {
      sendJson(res, 404, { error: '接口不存在' });
      return;
    }
    if (req.method === 'GET' || req.method === 'HEAD') {
      serveStatic(res, pathname);
      return;
    }
    sendJson(res, 405, { error: '不支持的请求方法' });
  } catch (err) {
    const payload = errorPayload(err);
    sendJson(res, err instanceof ApiError && err.code === 'CONFIG' ? 400 : 500, { ok: false, error: payload });
  }
  };
}

function startServer(options = {}) {
  const port = Number(options.port || PORT);
  const host = options.host || HOST;
  if (options.dataDir) {
    setDataDir(options.dataDir);
  }
  const server = http.createServer(createRequestHandler());
  return new Promise((resolve, reject) => {
    server.once('error', (err) => {
      if (err.code === 'EADDRINUSE') {
        const conflict = new Error(`端口${port}已被占用`);
        conflict.code = 'PORT_IN_USE';
        reject(conflict);
      } else {
        reject(err);
      }
    });
    server.listen(port, host, () => {
      const address = `http://${host === '0.0.0.0' ? '127.0.0.1' : host}:${port}`;
      console.log('');
      console.log('  大模型余额看板已启动');
      console.log(`  本机访问：${address}`);
      if (host === '0.0.0.0') {
        for (const ip of lanAddresses()) console.log(`  局域网访问：http://${ip}:${port}`);
        console.log('  提示：仅建议在可信局域网内使用，密钥保存在本机，但页面可被同网设备访问。');
      }
      console.log('  按Ctrl+C停止服务');
      console.log('');
      resolve({ server, address, port, host });
    });
  });
}

if (require.main === module) {
  startServer().catch((err) => {
    if (err.code === 'PORT_IN_USE') {
      console.error(`${err.message}。可用 PORT=8788 node server.js 指定其他端口。`);
    } else {
      console.error('服务启动失败：', err.message);
    }
    process.exit(1);
  });
}

module.exports = { startServer };
