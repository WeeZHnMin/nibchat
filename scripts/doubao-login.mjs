#!/usr/bin/env node
/**
 * doubao-login.mjs — 豆包登录态采集（Node + CDP，零 npm 依赖）
 *
 * 拉起正式版 Chrome/Edge（独立 profile + 远程调试端口），轮询检测登录态；
 * 登录完成后重载页面拦截 /web/r/token 拿到 strData，解密出设备指纹，
 * 连同 cookie / localStorage / UA 一起写入 --out 指定的 json。
 *
 * cookie 存两份：`cookies`（name→value，Rust 侧拼 Cookie 头用）与
 * `cookie_details`（含 domain/path/secure/httpOnly/sameSite/expires，
 * 应用内验证窗口注入 WebView2 用）。旧字段结构不变，向后兼容。
 *
 * 用法：
 *   node scripts/doubao-login.mjs --out <identity.json>
 *   node scripts/doubao-login.mjs --selftest
 *   node scripts/doubao-login.mjs --port 9333
 *
 * 需要 Node 22+（原生 fetch 与 WebSocket）。
 */

'use strict';

import fs from 'node:fs';
import path from 'node:path';
import crypto from 'node:crypto';
import { spawn } from 'node:child_process';

const DOUBAO_URL = 'https://www.doubao.com/chat';
const BOT_ID = '7338286299411103781';

const LOGIN_POLL_MS = 2000;
const LOGIN_TIMEOUT_MS = 15 * 60 * 1000;
// 不用 9222：那是 Tauri/WebView 调试的常用端口，
// 撞上会连到别的页面，导致永远检测不到豆包登录态。
const DEFAULT_PORT = 9333;

const CONST_DEVICE = {
  aid: '497858',
  real_aid: '497858',
  region: 'CN',
  sys_region: 'CN',
  language: 'zh',
  tz_name: 'Asia/Shanghai',
  os: 'windows',
  device_platform: 'web',
  doubao_device_platform: 'web',
  web_platform: 'browser',
  pkg_type: 'release_version',
  samantha_web: '1',
  use_olympus_account: '1',
  version_code: '20800',
  pc_version: '3.47.2',
  doubao_pc_version: '3.47.2',
};

// strData 解密：与 Python 版 mssdk.py 逐字节一致
const S1 = 'Dkdpgh4ZKsQB80/Mfvw36XI1R25+WUAlEi7NLboqYTOPuzmFjJnryx9HVGcaStCe';
const STD = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';

function b64S1Decode(s) {
  const toStd = {};
  for (let i = 0; i < 64; i++) toStd[S1[i]] = STD[i];
  let std = [...s].map((c) => (c === '=' ? '=' : toStd[c])).join('');
  while (std.length % 4) std += '=';
  return Buffer.from(std, 'base64');
}

function rc4(key, data) {
  const S = Array.from({ length: 256 }, (_, i) => i);
  let j = 0;
  for (let i = 0; i < 256; i++) {
    j = (j + S[i] + key[i % key.length]) % 256;
    [S[i], S[j]] = [S[j], S[i]];
  }
  let i = 0;
  j = 0;
  const out = Buffer.alloc(data.length);
  for (let k = 0; k < data.length; k++) {
    i = (i + 1) % 256;
    j = (j + S[i]) % 256;
    [S[i], S[j]] = [S[j], S[i]];
    out[k] = data[k] ^ S[(S[i] + S[j]) % 256];
  }
  return out;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

const getJson = (s) => {
  try {
    return JSON.parse(s);
  } catch {
    return {};
  }
};

/** 依次找 Chrome，找不到就用 Edge（Windows 上基本一定有）。 */
function findBrowser() {
  const pf = process.env['ProgramFiles'] || 'C:\\Program Files';
  const pf86 = process.env['ProgramFiles(x86)'] || 'C:\\Program Files (x86)';
  const local = process.env['LOCALAPPDATA'] || '';
  const candidates = [
    path.join(pf, 'Google', 'Chrome', 'Application', 'chrome.exe'),
    path.join(pf86, 'Google', 'Chrome', 'Application', 'chrome.exe'),
    path.join(local, 'Google', 'Chrome', 'Application', 'chrome.exe'),
    path.join(pf86, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
    path.join(pf, 'Microsoft', 'Edge', 'Application', 'msedge.exe'),
  ];
  return candidates.find((c) => fs.existsSync(c)) || null;
}

async function getPages(port) {
  const resp = await fetch(`http://127.0.0.1:${port}/json`);
  return resp.json();
}

function connectWS(url) {
  return new Promise((resolve, reject) => {
    const ws = new WebSocket(url);
    ws.addEventListener('open', () => resolve(ws), { once: true });
    ws.addEventListener('error', () => reject(new Error('WebSocket 连接失败：' + url)), {
      once: true,
    });
  });
}

class CDP {
  constructor(ws) {
    this.ws = ws;
    this._id = 0;
    this.events = [];
    this._pending = new Map();
    ws.addEventListener('message', (e) => this._onMessage(e.data));
  }

  _onMessage(data) {
    let msg;
    try {
      msg = JSON.parse(data);
    } catch {
      return;
    }
    if (msg.id != null && this._pending.has(msg.id)) {
      const entry = this._pending.get(msg.id);
      this._pending.delete(msg.id);
      clearTimeout(entry.timer);
      entry.resolve(msg.result || {});
    } else if (msg.method) {
      this.events.push(msg);
    }
  }

  call(method, params = {}, timeoutMs = 30000) {
    const id = ++this._id;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this._pending.has(id)) {
          this._pending.delete(id);
          reject(new Error(`CDP ${method} 超时`));
        }
      }, timeoutMs);
      this._pending.set(id, { resolve, timer });
      this.ws.send(JSON.stringify({ id, method, params }));
    });
  }

  async waitEvent(method, timeoutMs = 20000) {
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const idx = this.events.findIndex((e) => e.method === method);
      if (idx >= 0) return this.events.splice(idx, 1)[0];
      await sleep(50);
    }
    return null;
  }

  clearEvents() {
    this.events.length = 0;
  }
}

/**
 * 把 CDP 的 cookie 列表拆成两份并存的数据：
 *
 *   cookies        : name -> value，**旧格式，保持不变**
 *   cookie_details : name -> {value, domain, path, secure, httpOnly, sameSite, expires, session}
 *
 * 为什么要多一份明细：应用内验证窗口要把登录态注入 WebView2（Tauri 的 set_cookie），
 * 那需要 domain/path/secure 这些属性，而旧的扁平表把它们全丢了。
 *
 * 为什么不直接改 cookies 的结构：Rust 侧 `Identity::cookie_header` 是把 map 里
 * 的字符串值拼成 `Cookie:` 请求头，改成嵌套对象会让它拼出空头 —— 等于把登录态弄没。
 *
 * 同名 cookie 存在于不同 domain/path（如 `.doubao.com` 与 `www.doubao.com`）时，
 * 扁平表只能留一个，这与浏览器实际发的 Cookie 头一致；明细表同样后者覆盖前者。
 */
function collectCookies(cdpCookies) {
  const cookies = {};
  const details = {};
  for (const cookie of cdpCookies || []) {
    const domain = (cookie.domain || '').toLowerCase();
    if (!domain.includes('doubao')) continue;
    if (!cookie.name) continue;

    const value = cookie.value ?? '';
    cookies[cookie.name] = value;
    details[cookie.name] = {
      value,
      domain: cookie.domain || '',
      path: cookie.path || '/',
      secure: Boolean(cookie.secure),
      httpOnly: Boolean(cookie.httpOnly),
      // CDP 给的是 "Strict" / "Lax" / "None"，可能缺省（旧 cookie 常见）
      sameSite: cookie.sameSite || '',
      expires: typeof cookie.expires === 'number' ? cookie.expires : -1,
      session: Boolean(cookie.session),
    };
  }
  return { cookies, details };
}

function selftestCookies() {
  const { cookies, details } = collectCookies([
    {
      name: 'sessionid',
      value: 'abc',
      domain: '.doubao.com',
      path: '/',
      secure: true,
      httpOnly: true,
      sameSite: 'None',
      expires: 1893456000,
      session: false,
    },
    { name: 'xmst', value: 'tok', domain: 'www.doubao.com', path: '/', secure: true, session: true },
    { name: 'tracker', value: 'z', domain: '.example.com', path: '/' },
    { name: '', value: 'empty', domain: '.doubao.com', path: '/' },
  ]);

  if (cookies.sessionid !== 'abc') throw new Error('cookie 扁平表丢了 sessionid');
  if (cookies.xmst !== 'tok') throw new Error('cookie 扁平表丢了 xmst');
  if ('tracker' in cookies) throw new Error('非 doubao 域不该被采集');
  if ('empty' in cookies) throw new Error('空名 cookie 不该被采集');

  if (details.sessionid.domain !== '.doubao.com') throw new Error('domain 未采到');
  if (details.sessionid.httpOnly !== true) throw new Error('httpOnly 未采到');
  if (details.sessionid.secure !== true) throw new Error('secure 未采到');
  if (details.sessionid.sameSite !== 'None') throw new Error('sameSite 未采到');
  if (details.sessionid.expires !== 1893456000) throw new Error('expires 未采到');
  if (details.xmst.expires !== -1) throw new Error('会话 cookie 的 expires 应为 -1');
  if (details.xmst.path !== '/') throw new Error('缺省 path 应兜底成 /');

  // 关键不变量：扁平表与明细表的值必须一致，否则 Cookie 头与 set_cookie 会各说各话。
  for (const [name, value] of Object.entries(cookies)) {
    if (details[name].value !== value) throw new Error(`cookie ${name} 两份值不一致`);
  }
}

function selftest() {
  const rc4Hex = rc4(Buffer.from([0xab]), Buffer.from('hello world')).toString('hex');
  if (rc4Hex !== '93886c17f96304373e10b6') {
    throw new Error('rc4 自检失败');
  }
  const dec = b64S1Decode('DDgdDjfhkEWKdfYBpDy/pJDvgi86hvR14kL54JjUZiS=');
  const expect = Buffer.from(Array.from({ length: 32 }, (_, i) => i));
  if (!dec.equals(expect)) {
    throw new Error('b64_s1_decode 自检失败');
  }
  selftestCookies();
  console.log('selftest OK');
}

// 会话 cookie 是最可靠的登录信号（HttpOnly，只有 CDP 拿得到）
async function isLoggedIn(cdp) {
  const r = await cdp.call('Network.getAllCookies');
  const hasSession = (r.cookies || []).some(
    (c) =>
      (c.domain || '').toLowerCase().includes('doubao') &&
      (c.name === 'sessionid' || c.name === 'sessionid_ss')
  );
  if (hasSession) return true;

  const r2 = await cdp.call('Runtime.evaluate', {
    expression:
      "localStorage.getItem('xmst') || localStorage.getItem('flow_web_has_login') === 'true' || localStorage.getItem('flow_tea_user_id')",
    returnByValue: true,
  });
  return !!r2.result.value;
}

async function captureStrData(cdp) {
  const deadline = Date.now() + 20000;
  while (Date.now() < deadline) {
    const ev = await cdp.waitEvent('Network.requestWillBeSent', 20000);
    if (!ev) break;
    const url = ev.params.request.url || '';
    if (url.includes('web/r/token')) {
      let postData = ev.params.request.postData;
      if (!postData) {
        try {
          const r = await cdp.call('Network.getRequestPostData', { requestId: ev.params.requestId }, 10000);
          postData = r.postData;
        } catch {
          /* 取不到就算了 */
        }
      }
      try {
        const body = JSON.parse(postData || '{}');
        if (body.strData) return body.strData;
      } catch {
        /* 不是 JSON 就跳过 */
      }
    }
  }
  return null;
}

async function main() {
  const args = process.argv.slice(2);
  if (args.includes('--selftest')) {
    selftest();
    return;
  }

  let out = '';
  let port = DEFAULT_PORT;
  for (let i = 0; i < args.length; i++) {
    if (args[i] === '--out') out = args[++i];
    else if (args[i] === '--port') port = parseInt(args[++i], 10) || DEFAULT_PORT;
  }
  if (!out) {
    console.error('缺少 --out 参数');
    process.exit(2);
  }

  const exe = findBrowser();
  if (!exe) {
    console.error('未找到浏览器，请安装 Chrome 或 Edge');
    process.exit(1);
  }

  const profile = path.join(path.dirname(out), 'doubao_profile');
  fs.mkdirSync(profile, { recursive: true });

  // 端口已被占用说明有别的调试进程，连过去会拿到错误的页面，
  // 表现就是「网页明明登录了却一直轮询不成功」。
  try {
    const probe = await fetch(`http://127.0.0.1:${port}/json`);
    if (probe.ok) {
      console.error(
        `端口 ${port} 已被其他程序占用，请关闭它后重试，或用 --port 换一个端口。`
      );
      process.exit(1);
    }
  } catch {
    // 连不上才说明端口空闲，可以继续
  }

  const proc = spawn(
    exe,
    [
      `--remote-debugging-port=${port}`,
      `--user-data-dir=${profile}`,
      '--no-first-run',
      '--no-default-browser-check',
      DOUBAO_URL,
    ],
    { stdio: 'ignore' }
  );

  const cleanup = () => {
    try {
      proc.kill();
    } catch {
      /* 已退出 */
    }
  };

  try {
    let pages = null;
    for (let i = 0; i < 60; i++) {
      try {
        pages = await getPages(port);
        break;
      } catch {
        await sleep(500);
      }
    }
    if (!pages) {
      cleanup();
      console.error('浏览器调试端口未就绪');
      process.exit(1);
    }

    // 只接受豆包页面。如果退回到「随便挑一个 page」，
    // 万一连上别的页面就会一直找不到登录态。
    const page = pages.find(
      (p) => p.type === 'page' && (p.url || '').includes('doubao.com')
    );
    if (!page) {
      cleanup();
      console.error('没有找到 doubao.com 页面，请重新登录');
      process.exit(1);
    }

    const ws = await connectWS(page.webSocketDebuggerUrl);
    const cdp = new CDP(ws);
    await cdp.call('Network.enable');
    await cdp.call('Runtime.enable');

    console.log('请在打开的浏览器里登录 doubao.com，登录后会自动继续。');

    const start = Date.now();
    let logged = false;
    while (Date.now() - start < LOGIN_TIMEOUT_MS) {
      if (await isLoggedIn(cdp)) {
        logged = true;
        break;
      }
      await sleep(LOGIN_POLL_MS);
    }

    if (!logged) {
      ws.close();
      cleanup();
      console.error('等待登录超时');
      process.exit(1);
    }

    await sleep(1000);

    await cdp.call('Page.enable');
    cdp.clearEvents();
    await cdp.call('Page.reload');
    const strData = await captureStrData(cdp);

    const r1 = await cdp.call('Network.getAllCookies');
    const { cookies, details: cookieDetails } = collectCookies(r1.cookies);

    const r2 = await cdp.call('Runtime.evaluate', {
      expression:
        '(() => { const o = {}; for (let i=0;i<localStorage.length;i++){const k=localStorage.key(i);o[k]=localStorage.getItem(k);} return o; })()',
      returnByValue: true,
    });
    const ls = r2.result.value || {};

    const r3 = await cdp.call('Runtime.evaluate', {
      expression: 'navigator.userAgent',
      returnByValue: true,
    });
    const ua = r3.result.value || '';

    ws.close();
    cleanup();

    if (!cookies.sessionid && !cookies.sessionid_ss) {
      console.error('未抓到会话 cookie，请重试');
      process.exit(1);
    }
    if (!strData) {
      console.error('未捕获到设备指纹，请重试');
      process.exit(1);
    }

    let fingerprint;
    try {
      const raw = b64S1Decode(strData);
      const key = raw[1];
      fingerprint = JSON.parse(rc4(Buffer.from([key]), raw.slice(2)).toString('utf-8'));
    } catch (e) {
      console.error(`指纹解密失败：${e.message}`);
      process.exit(1);
    }

    const web_id = getJson(ls['__tea_cache_tokens_497858'] || '').web_id || '';
    const device_id = getJson(ls['samantha_web_web_id'] || '').web_id || '';
    const fp = cookies['s_v_web_id'] || '';
    const doubao_uid = ls['flow_tea_user_id'] || '';
    const xmst = ls['xmst'] || '';

    const identity = {
      cookies,
      // 与 cookies 并存的明细（domain/path/secure/httpOnly/sameSite/expires）。
      // Rust 侧旧代码只读 cookies，忽略这个键；应用内验证窗口读它来注入 WebView2。
      cookie_details: cookieDetails,
      device: {
        ...CONST_DEVICE,
        web_id,
        tea_uuid: web_id,
        device_id,
        web_tab_id: crypto.randomUUID(),
        fp,
        user_agent: ua,
      },
      user: { doubao_uid, bot_id: BOT_ID },
      xmst,
      fingerprint,
      captured: {
        a_bogus: '',
        msToken: xmst,
        note: '由 NibChat 登录脚本生成',
        at: new Date().toISOString(),
      },
    };

    fs.mkdirSync(path.dirname(out), { recursive: true });
    fs.writeFileSync(out, JSON.stringify(identity, null, 2) + '\n', 'utf-8');

    console.log(`已保存登录态：uid=${doubao_uid} web_id=${web_id}`);
  } catch (e) {
    cleanup();
    console.error(e.message);
    process.exit(1);
  }
}

main();
