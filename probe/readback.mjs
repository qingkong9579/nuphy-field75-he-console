#!/usr/bin/env node
/**
 * Field75 HE V2 真机颜色回读 — EG LedSyncUpload (0xDE)
 *
 * 用法：
 *   node readback.mjs                    # 只读：回读键盘当前显示颜色，不写灯
 *   node readback.mjs --test             # 先发一帧临时 0xDD RAM 测试图案，再回读对照
 *   node readback.mjs --json out.json    # 同上，并把原始回包/解码值写入 JSON
 *
 * 协议（NuPhyIO 2.2.9 的 EG SDK getKeysLight）：
 *   T=273 字节 = 91 个逻辑灯位 × RGB 三字节，每条最多取 56 字节：
 *   addr 0/56/112/168 各 56 字节，最后 addr 224 取 49 字节。
 *   请求 64 字节，cmd=0xDE、底层载荷全 0；应答在 [8..8+len) 返回所请求的颜色字节。
 *
 * --test 只写 0xDD 的 RAM 实时帧（与应用相同），不写 Flash，不发配置/亮度/校准命令。
 * 关闭进程后不再续帧，键盘自行恢复原灯效。
 */
import { HID, devices } from 'node-hid';
import { writeFileSync } from 'node:fs';

const VID = 0x19f5;
const PID = 0x6132;
const CMD_LED_SYNC_DOWNLOAD = 0xdd; // 实时帧，仅 --test 使用
const CMD_LED_SYNC_UPLOAD = 0xde;   // 颜色回读
const CHUNK = 56;
const REPORT = 64;
const LOGICAL_LAMPS = 91;
const READBACK_BYTES = LOGICAL_LAMPS * 3; // 273
const FRAME_LAMPS = 88;
const FRAME_BYTES = FRAME_LAMPS * 3;      // 264，应用 / 0xDD 的槽位数
const ACK_TIMEOUT_MS = 500;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const hex = (b) => Buffer.from(b).toString('hex');
const rgbText = (b, i) => `(${b[3 * i]},${b[3 * i + 1]},${b[3 * i + 2]})`;

const argv = process.argv.slice(2);
const arg = (name) => {
  const i = argv.indexOf(`--${name}`);
  return i < 0 ? null : argv[i + 1] ?? null;
};
const has = (name) => argv.includes(`--${name}`);
if (has('help') || has('h')) {
  console.log('用法: node readback.mjs [--test] [--raw] [--json out.json]');
  process.exit(0);
}

class Link {
  constructor(path) {
    this.dev = new HID(path);
    this.dev.setNonBlocking(1);
    this.inbox = [];
    this.error = null;
    this.dev.on('data', (b) => this.inbox.push(Buffer.from(b)));
    this.dev.on('error', (e) => { this.error = e; });
  }

  drain() {
    this.inbox.length = 0;
  }

  async exchange(frame, timeoutMs = ACK_TIMEOUT_MS) {
    this.drain();
    // 配置接口的 Output Report 编号为 0：写缓冲首字节是 Report ID，其后才是 64 字节协议帧。
    this.dev.write(Buffer.concat([Buffer.from([0]), Buffer.from(frame)]));
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      if (this.error) throw this.error;
      const raw = this.inbox.shift();
      if (!raw) {
        await sleep(1);
        continue;
      }
      // hidapi 在 Windows 上剥掉 Report ID；个别后端会保留，两种都兼容。
      const buf = raw.length === REPORT + 1 ? raw.subarray(1) : raw;
      if (buf.length < 8 || buf[1] !== frame[1]) continue;
      return Buffer.from(buf);
    }
    throw new Error(`等待 cmd=0x${frame[1].toString(16)} 回包超时（${timeoutMs} ms）`);
  }

  close() {
    try {
      this.dev.close();
    } catch {}
  }
}

function frame(cmd, addr, len, payload = Buffer.alloc(0)) {
  if (len > CHUNK) throw new Error('len > 56');
  const b = Buffer.alloc(REPORT);
  b[0] = 0x55;
  b[1] = cmd;
  b[2] = 0; // XOR key = 0，明文
  b[4] = len;
  b[5] = addr & 0xff;
  b[6] = (addr >> 8) & 0xff;
  b[7] = 0; // handle：官方 SDK createCommand 固定为 0
  payload.copy(b, 8, 0, Math.min(len, payload.length));
  // 与固件 / SDK 实测一致：sum(frame[4..63]) & 0xff
  let sum = 0;
  for (let i = 4; i < REPORT; i++) sum += b[i];
  b[3] = sum & 0xff;
  return b;
}

function verifyReply(raw, cmd, wantAddr, wantLen) {
  if (raw[0] !== 0xaa) throw new Error(`设备拒绝 cmd=0x${cmd.toString(16)}：flag=0x${raw[0].toString(16)}`);
  if (raw[1] !== cmd) throw new Error(`回包 cmd 不匹配：0x${raw[1].toString(16)}`);
  const gotLen = raw[4];
  const gotAddr = raw[5] | (raw[6] << 8);
  if (gotLen !== wantLen || gotAddr !== wantAddr || raw.length < 8 + wantLen) {
    throw new Error(`回包头不符：期望 addr=${wantAddr} len=${wantLen}，得到 addr=${gotAddr} len=${gotLen} bytes=${raw.length}`);
  }
  let sum = 0;
  for (let i = 4; i < raw.length; i++) sum += raw[i];
  if ((sum & 0xff) !== raw[3]) throw new Error('回包校验和不符');
}

/** 发 5 个 0xDE 读请求，拼出一个 273 字节的颜色快照。不发送任何写灯帧。 */
async function readColors(link) {
  const data = Buffer.alloc(READBACK_BYTES);
  const replies = [];
  for (let off = 0; off < READBACK_BYTES; off += CHUNK) {
    const n = Math.min(CHUNK, READBACK_BYTES - off);
    const t0 = performance.now();
    const raw = await link.exchange(frame(CMD_LED_SYNC_UPLOAD, off, n, Buffer.alloc(n)));
    verifyReply(raw, CMD_LED_SYNC_UPLOAD, off, n);
    data.set(raw.subarray(8, 8 + n), off);
    replies.push({
      addr: off,
      len: n,
      elapsedMs: +(performance.now() - t0).toFixed(2),
      header: hex(raw.subarray(0, 8)),
      raw: hex(raw),
    });
  }
  return { data, replies };
}

async function writeRamFrame(link, rgb) {
  for (let off = 0; off < rgb.length; off += CHUNK) {
    const n = Math.min(CHUNK, rgb.length - off);
    const raw = await link.exchange(frame(CMD_LED_SYNC_DOWNLOAD, off, n, rgb.subarray(off, off + n)));
    verifyReply(raw, CMD_LED_SYNC_DOWNLOAD, off, n);
  }
}

/**
 * 0xDD 刚写完时，回读缓存可能还混着上一状态或零；连续两次完整读取相同才当作稳定。
 * 内置动画一直在变时可能永远不稳定；--test 写的是静态帧，可以稳定。
 */
async function readStable(link, maxMs = 700) {
  const t0 = Date.now();
  let prev = await readColors(link);
  let passes = 1;
  while (Date.now() - t0 < maxMs) {
    const next = await readColors(link);
    passes++;
    if (next.data.equals(prev.data)) return { ...next, stable: true, passes, elapsedMs: Date.now() - t0 };
    prev = next;
    await sleep(6);
  }
  return { ...prev, stable: false, passes, elapsedMs: Date.now() - t0 };
}

/**
 * 机内 LED 输出小于发送值：本机 V112 实测逐通道逐值精确等于 floor(发送值 × 86 / 256)。
 * 86 可能随键盘当前亮度档变化，所以 --test 只是推断它，不把 86 当成跨固件常量。
 */
function inferLinearGain(sent, got) {
  let best = { numerator: null, denominator: 256, mismatches: Infinity };
  for (let k = 0; k <= 256; k++) {
    let bad = 0;
    for (let i = 0; i < FRAME_BYTES; i++) {
      if (got[i] !== Math.floor((sent[i] * k) / 256)) bad++;
    }
    if (bad < best.mismatches) best = { numerator: k, denominator: 256, mismatches: bad };
  }
  return best;
}

function testPattern() {
  const p = Buffer.alloc(FRAME_BYTES);
  for (let i = 0; i < FRAME_LAMPS; i++) {
    p[3 * i] = (i * 7 + 11) & 0xff;
    p[3 * i + 1] = (i * 13 + 37) & 0xff;
    p[3 * i + 2] = (i * 29 + 71) & 0xff;
  }
  return p;
}

function describe(data) {
  const nonzero = [];
  let max = 0;
  for (let i = 0; i < LOGICAL_LAMPS; i++) {
    const r = data[3 * i], g = data[3 * i + 1], b = data[3 * i + 2];
    max = Math.max(max, r, g, b);
    if (r || g || b) nonzero.push(i);
  }
  return { nonzero, max };
}

function ranges(values) {
  const parts = [];
  for (let i = 0; i < values.length;) {
    let j = i;
    while (j + 1 < values.length && values[j + 1] === values[j] + 1) j++;
    parts.push(i === j ? String(values[i]) : `${values[i]}–${values[j]}`);
    i = j + 1;
  }
  return parts.join(',');
}

const dev = devices().find(
  (d) =>
    d.vendorId === VID &&
    d.productId === PID &&
    d.usagePage === 1 &&
    (d.usage === 0 || d.usage === undefined),
);
if (!dev) {
  console.error('未找到 Field75 HE V2 的配置接口（VID 19F5 / PID 6132 / usagePage 1 / usage 0）。');
  process.exit(2);
}
console.log(`设备: ${dev.product}  interface=${dev.interface}  serial=${dev.serialNumber ?? '—'}`);
const link = new Link(dev.path);
const recording = {
  at: new Date().toISOString(),
  device: { product: dev.product, interface: dev.interface, serial: dev.serialNumber ?? null },
  mode: has('test') ? 'test' : 'live-readonly',
};
try {
  if (has('test')) {
    const sent = testPattern();
    const t0 = performance.now();
    await writeRamFrame(link, sent);
    const writeMs = +(performance.now() - t0).toFixed(2);
    await sleep(30);
    const back = await readStable(link);
    const got88 = back.data.subarray(0, FRAME_BYTES);
    const gain = inferLinearGain(sent, got88);
    const exactSent = got88.equals(sent);
    console.log(`--test: 已写一帧 0xDD RAM 测试帧（${FRAME_BYTES} B，${writeMs} ms），未写 Flash。`);
    console.log(`回读稳定: ${back.stable} · 连续比对 ${back.passes} 次 / ${back.elapsedMs} ms`);
    console.log(`88 槽回读 ${got88.length} B；另 ${LOGICAL_LAMPS - FRAME_LAMPS} 个逻辑槽尾部=${hex(back.data.subarray(FRAME_BYTES))}`);
    console.log(`与发送原值相同: ${exactSent}（${exactSent ? "当前官方亮度 100、增益 256/256" : "回读是机内处理后的输出，不是寄存器原值"}）`);
    console.log(`实测线性模型: floor(发送值 × ${gain.numerator} / ${gain.denominator})，264 通道样本不匹配 ${gain.mismatches} 个`);
    console.log('槽位对照（发送 -> 回读）：');
    for (let i = 0; i < 8; i++) {
      console.log(`  #${String(i).padStart(2, '0')} ${rgbText(sent, i)} -> ${rgbText(back.data, i)}`);
    }
    console.log(`  … 83 ${rgbText(sent, 83)} -> ${rgbText(back.data, 83)}；84–87 ${rgbText(sent, 84)}… -> ${rgbText(back.data, 84)}…`);
    if (has('raw')) console.log(`回读原文 273 B: ${hex(back.data)}`);
    Object.assign(recording, {
      sentHex: hex(sent),
      gotHex: hex(back.data),
      stable: back.stable,
      passes: back.passes,
      writeMs,
      gain,
      exactSent,
      replies: back.replies,
    });
  } else {
    const back = await readColors(link);
    const info = describe(back.data);
    console.log('只读模式：未发送任何写灯命令。');
    console.log(`回读 ${back.data.length} B（${LOGICAL_LAMPS} 个逻辑灯位 × RGB）；5 个请求共 ${back.replies.reduce((a, b) => a + b.elapsedMs, 0).toFixed(1)} ms`);
    console.log(`当前快照：非黑逻辑槽 ${info.nonzero.length}/${LOGICAL_LAMPS}（${ranges(info.nonzero)}），单通道最大值 ${info.max}`);
    console.log('前 16 个逻辑槽：');
    for (let i = 0; i < 16; i++) {
      console.log(`  #${String(i).padStart(2, '0')} ${rgbText(back.data, i)}`);
    }
    if (has('raw')) console.log(`回读原文 273 B: ${hex(back.data)}`);
    Object.assign(recording, { gotHex: hex(back.data), nonzero: info.nonzero, max: info.max, replies: back.replies });
  }
  const out = arg('json');
  if (out) {
    writeFileSync(out, JSON.stringify(recording, null, 2));
    console.log(`已保存: ${out}`);
  }
} catch (err) {
  console.error(`回读失败: ${err.message}`);
  process.exitCode = 1;
} finally {
  link.close();
}
