#!/usr/bin/env node
/**
 * NuPhy Field75 HE V2 — 只读协议探针
 *
 * 安全边界：
 *   - 只发送白名单里的「读」命令：0x03 GetInfo / 0x04 GetBase / 0x05 GetFunc /
 *     0x07 GetDefaultKeyMatrix / 0x08 GetUseKeyMatrix / 0x0A GetLedDefine /
 *     0x0C GetMacro / 0x10 GetGamepad
 *   - 绝不发送 0xE1(写Flash) / 0xF2(写AppDefine) / 0xEE(恢复出厂) / 0x09,0x0B,0x0D,0x11(各种写)
 *   - 绝不发送 0xA0..0xAA（这一代 0xA1 是 SetKeyRTInfo，是写）
 *
 * 用法：
 *   node probe.mjs --list
 *   node probe.mjs --dry-run
 *   node probe.mjs                      # 跑默认只读命令集
 *   node probe.mjs --monitor 3000       # 只监听入站报文
 *   node probe.mjs --cmd 0x0A --len 56 --addr 0 --handle 0
 */

import { HID, devices } from 'node-hid';
import { writeFileSync } from 'node:fs';

const VID = 0x19f5;
const PID = 0x6132;

const WRITE_FLAG = 0x55;
const FLAG_OK = 0xaa;
const FLAG_CS_ERR = 0xab;
const REPORT_SIZE = 64;

// 只读命令白名单
const READ_ONLY = new Map([
  [0x03, 'GetInfo'],
  [0x04, 'GetBase'],
  [0x05, 'GetFunc'],
  [0x07, 'GetDefaultKeyMatrix'],
  [0x08, 'GetUseKeyMatrix'],
  [0x0a, 'GetLedDefine'],
  [0x0c, 'GetMacro'],
  [0x10, 'GetGamepad'],
  [0xf1, 'GetAppDefine'], // 固件里就是从 Flash 0x0803E000 读出，纯读
]);

const argv = process.argv.slice(2);
const arg = (name, dflt = null) => {
  const i = argv.indexOf('--' + name);
  if (i < 0) return dflt;
  const v = argv[i + 1];
  return v && !v.startsWith('--') ? v : true;
};
const has = (name) => argv.includes('--' + name);
const num = (name, dflt) => {
  const v = arg(name);
  return v === null || v === true ? dflt : Number(v);
};

// ---------- 帧构造 ----------

/**
 * 校验和（固件 0x08015260..0x08015286）：
 *   累加器初值 = len，然后累加 byte[5..7] 与 payload
 *   => cs = (len + addrLo + addrHi + handle + Σpayload) & 0xFF
 * 这里提供三种候选，探针会自动试出固件接受哪一种。
 */
const CHECKSUMS = {
  fw: (buf, len) => {
    let s = len;
    for (let i = 5; i < 8; i++) s += buf[i];
    for (let i = 0; i < len; i++) s += buf[8 + i];
    return s & 0xff;
  },
  noLen: (buf, len) => {
    let s = 0;
    for (let i = 5; i < 8; i++) s += buf[i];
    for (let i = 0; i < len; i++) s += buf[8 + i];
    return s & 0xff;
  },
  np: (buf) => {
    let s = 0;
    for (let i = 4; i < REPORT_SIZE; i++) s += buf[i];
    return s & 0xff;
  },
};

function buildFrame(cmd, { len = 0, addr = 0, handle = 0, payload = Buffer.alloc(0), key = 0, sum = 'fw' } = {}) {
  const buf = Buffer.alloc(REPORT_SIZE);
  buf[0] = WRITE_FLAG;
  buf[1] = cmd;
  buf[2] = key;
  buf[4] = len;
  buf[5] = addr & 0xff;
  buf[6] = (addr >> 8) & 0xff;
  buf[7] = handle;
  payload.copy(buf, 8, 0, Math.min(payload.length, len));
  buf[3] = CHECKSUMS[sum](buf, len);
  if (key !== 0) {
    // 固件用 key 解密 [3 .. 7+len]
    for (let i = 3; i <= 7 + len; i++) buf[i] ^= key;
  }
  return buf;
}

function parseReply(buf) {
  const flag = buf[0];
  return {
    flag,
    flagName: flag === FLAG_OK ? 'OK' : flag === FLAG_CS_ERR ? 'CHECKSUM_ERROR' : '0x' + flag.toString(16),
    cmd: buf[1],
    key: buf[2],
    cs: buf[3],
    len: buf[4],
    addr: buf[5] | (buf[6] << 8),
    handle: buf[7],
    data: Buffer.from(buf.slice(8, Math.min(REPORT_SIZE, 8 + Math.max(buf[4], 0)))),
  };
}

const hex = (b) => [...b].map((x) => x.toString(16).padStart(2, '0')).join(' ');
const ascii = (b) => [...b].map((x) => (x >= 32 && x < 127 ? String.fromCharCode(x) : '.')).join('');

// ---------- 设备 ----------

function pick() {
  const all = devices().filter((d) => d.vendorId === VID && d.productId === PID);
  // 配置接口 = MI_01：usagePage 1、usage 0（hidapi 在 usage=0 时可能返回 undefined）
  const cfg = all.filter((d) => d.usagePage === 1 && (d.usage === 0 || d.usage === undefined));
  return { all, cfg };
}

function listDevices() {
  const all = devices().filter((d) => d.vendorId === VID);
  if (!all.length) {
    console.log('没有找到 VID 0x19f5 的设备。请确认键盘已用数据线连接并处于有线模式。');
    return;
  }
  for (const d of all) {
    const mark = d.productId === PID ? ' <== Field75 HE V2' : '';
    console.log(
      `PID 0x${d.productId.toString(16)}  if=${d.interface}  usagePage=${d.usagePage} usage=${d.usage}  ` +
        `release=0x${(d.release ?? 0).toString(16)}  product="${d.product}"  serial=${d.serialNumber}${mark}`
    );
  }
}

// ---------- 收发 ----------

class Link {
  constructor(path) {
    this.dev = new HID(path);
    this.dev.setNonBlocking(1);
    this.inbox = [];
    this.dev.on('data', (buf) => this.inbox.push(Buffer.from(buf)));
    this.dev.on('error', (e) => console.error('[hid error]', e.message));
  }

  drain() {
    this.inbox.length = 0;
  }

  async exchange(frame, timeoutMs = 400) {
    this.drain();
    const out = Buffer.concat([Buffer.from([0]), frame]); // report id 0 + 64 bytes
    this.dev.write(out);
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const raw = this.inbox.shift();
      if (!raw) {
        await new Promise((r) => setTimeout(r, 5));
        continue;
      }
      const buf = raw.length === 65 ? raw.slice(1) : raw;
      if (buf.length < REPORT_SIZE) continue;
      if (buf[1] !== frame[1]) continue; // 不是这条命令的应答
      return buf;
    }
    return null;
  }

  close() {
    try {
      this.dev.close();
    } catch {}
  }
}

// ---------- 探测 ----------

async function probe(link, cmd, { len = 56, addr = 0, handle = 0, sum = 'fw', key = 0 } = {}) {
  const frame = buildFrame(cmd, { len, addr, handle, sum, key });
  const reply = await link.exchange(frame);
  if (!reply) return { cmd, ok: false, reason: 'no reply', frame };
  const p = parseReply(reply);
  return { cmd, ok: p.flag === FLAG_OK, parsed: p, raw: reply, frame };
}

async function calibrateChecksum(link) {
  // 用一个 len>0 的读命令试三种校验和，看固件接受哪一种
  for (const sum of ['fw', 'noLen', 'np']) {
    const r = await probe(link, 0x03, { len: 56, sum });
    if (r.parsed && r.parsed.flag === FLAG_OK) return { sum, result: r };
    if (r.parsed && r.parsed.flag === FLAG_CS_ERR) console.log(`  校验和变体 "${sum}" → 0xAB（被拒）`);
  }
  return { sum: null, result: null };
}

async function main() {
  if (has('list')) return listDevices();

  const { cfg } = pick();
  if (!cfg.length) {
    console.log('未找到配置接口（VID 19f5 / PID 6132 / usagePage 1 / usage 0）。先跑 --list 看看。');
    return;
  }
  const dev = cfg[0];
  console.log(`设备: ${dev.product}  serial=${dev.serialNumber}  if=${dev.interface}  release=0x${(dev.release ?? 0).toString(16)}`);
  console.log(`路径: ${dev.path}`);

  if (has('dry-run')) {
    for (const [cmd, name] of READ_ONLY) {
      const f = buildFrame(cmd, { len: 56, addr: 0, handle: 0, sum: 'fw' });
      console.log(`  ${name.padEnd(20)} cmd=0x${cmd.toString(16)}  frame[0..15]=${hex(f.slice(0, 16))}`);
    }
    return;
  }

  const link = new Link(dev.path);

  if (has('monitor')) {
    const ms = Number(arg('monitor')) || 3000;
    console.log(`监听入站报文 ${ms} ms（不发送任何东西）…`);
    await new Promise((r) => setTimeout(r, ms));
    console.log(`收到 ${link.inbox.length} 条:`);
    link.inbox.slice(0, 32).forEach((b, i) => console.log(`  #${i} ${hex(b.slice(0, 32))}`));
    link.close();
    return;
  }

  const results = [];

  // 单命令模式
  if (has('cmd')) {
    const cmd = Number(arg('cmd'));
    if (!READ_ONLY.has(cmd) && !has('allow-unsafe')) {
      console.error(`拒绝发送 0x${cmd.toString(16)}：不在只读白名单里。确需发送请加 --allow-unsafe。`);
      link.close();
      process.exitCode = 2;
      return;
    }
    const pages = num('pages', 1);
    const chunk = num('len', 56);
    const baseAddr = num('addr', 0);
    let blob = Buffer.alloc(0);
    for (let p = 0; p < pages; p++) {
      const addr = baseAddr + p * chunk;
      const r = await probe(link, cmd, { len: chunk, addr, handle: num('handle', 0) });
      report(r);
      results.push(r);
      if (!r.parsed || !r.ok) break;
      blob = Buffer.concat([blob, r.parsed.data]);
      if (r.parsed.data.length < chunk) break;
      await new Promise((r2) => setTimeout(r2, 25));
    }
    if (pages > 1 && blob.length) {
      console.log(`\n合计 ${blob.length} 字节：`);
      for (let i = 0; i < blob.length; i += 16) {
        const c = blob.slice(i, i + 16);
        console.log(`  ${i.toString().padStart(4)}  ${hex(c).padEnd(47)}  ${ascii(c)}`);
      }
      results.push({ cmd, table: blob.toString('hex'), length: blob.length });
    }
  } else {
    console.log('\n== 1) 用 0x03 GetInfo 标定校验和 ==');
    const cal = await calibrateChecksum(link);
    if (!cal.sum) {
      console.log('  ✗ 三种校验和都没有拿到 0xAA 应答。');
      console.log('    可能原因：设备被其他程序占用 / 该接口不是配置口 / 需要先做别的握手。');
      console.log('    建议：node probe.mjs --monitor 3000 看有没有任何入站报文。');
    } else {
      console.log(`  ✓ 固件接受校验和变体 "${cal.sum}"`);
      results.push(cal.result);
      report(cal.result);
    }

    console.log('\n== 2) 逐条只读命令 ==');
    for (const [cmd, name] of READ_ONLY) {
      if (cmd === 0x03) continue; // 已读过
      const r = await probe(link, cmd, { len: 56, addr: 0, handle: 0 });
      console.log(`\n-- ${name} (0x${cmd.toString(16)}) --`);
      report(r, 1);
      results.push(r);
      await new Promise((r2) => setTimeout(r2, 40));
    }
  }

  link.close();

  const out = arg('json');
  if (typeof out === 'string') {
    const payload = results.map((r) => ({
      cmd: r.cmd,
      ok: r.ok,
      reason: r.reason,
      table: r.table ?? null,
      length: r.length ?? null,
      parsed: r.parsed
        ? { ...r.parsed, data: r.parsed.data.toString('hex') }
        : null,
      raw: r.raw ? r.raw.toString('hex') : null,
    }));
    writeFileSync(out, JSON.stringify({ at: new Date().toISOString(), device: dev.product, results: payload }, null, 2));
    console.log(`\n已保存: ${out}`);
  }
}

function report(r, indent = 0) {
  const pad = ' '.repeat(indent);
  if (!r.ok && !r.parsed) {
    console.log(`${pad}✗ ${r.reason}`);
    return;
  }
  const p = r.parsed;
  console.log(`${pad}← flag=0x${p.flag.toString(16)} (${p.flagName}) cmd=0x${p.cmd.toString(16)} len=${p.len} addr=${p.addr} handle=${p.handle} key=${p.key}`);
  if (p.data.length) {
    for (let i = 0; i < p.data.length; i += 16) {
      const chunk = p.data.slice(i, i + 16);
      console.log(`${pad}   +${i.toString().padStart(3)}  ${hex(chunk).padEnd(47)}  ${ascii(chunk)}`);
    }
  }
}

main().catch((e) => {
  console.error('探针异常:', e);
  process.exitCode = 1;
});
