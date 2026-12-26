#!/usr/bin/env node
/**
 * W2 写测试工具（Field75 HE V2）
 *
 * ⚠️ 会向键盘写入数据。只使用 RAM 缓冲命令：
 *      0xDD → RAM 0x20004B94（上限 0x180）
 *      0xDE → RAM 0x20004210（上限 0x180）
 *    绝不发送 0xE0/0xE1（Flash 读写）、0xF2（写 AppDefine）、0xEE（恢复出厂）、
 *    0x09/0x0B/0x0D/0x11（配置写）、0xA0-0xAA（RT/DKS 等写）。
 *
 * 所有改动都在 RAM，拔插数据线即恢复出厂灯效（不会持久化）。
 *
 * 用法：
 *   node w2.mjs --backup ../evidence/w2-backup.json
 *   node w2.mjs --fill dd ff0000 --yes          # 全红写 0xDD
 *   node w2.mjs --fill de 0000ff --yes          # 全蓝写 0xDE
 *   node w2.mjs --index 0 00ff00 --yes          # 只把 0 号灯点亮成绿色
 *   node w2.mjs --chase --yes --delay 500       # 逐个点亮，用来做索引映射
 *   node w2.mjs --off --yes                     # 全部熄灭
 */

import { HID, devices } from 'node-hid';
import { writeFileSync } from 'node:fs';

const VID = 0x19f5;
const PID = 0x6132;
const WRITE_FLAG = 0x55;
const REPORT_SIZE = 64;
const LED_BYTES = 273; // 91 × 3

const argv = process.argv.slice(2);
const has = (n) => argv.includes('--' + n);
const arg = (n, d = null) => {
  const i = argv.indexOf('--' + n);
  if (i < 0) return d;
  const v = argv[i + 1];
  return v && !v.startsWith('--') ? v : true;
};
const num = (n, d) => {
  const v = arg(n);
  return v === null || v === true ? d : Number(v);
};

const hex = (b) => [...b].map((x) => x.toString(16).padStart(2, '0')).join(' ');
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

function checksum(buf, len) {
  let s = len;
  for (let i = 5; i < 8; i++) s += buf[i];
  for (let i = 0; i < len; i++) s += buf[8 + i];
  return s & 0xff;
}

function frame(cmd, { len, addr, payload }) {
  const buf = Buffer.alloc(REPORT_SIZE);
  buf[0] = WRITE_FLAG;
  buf[1] = cmd;
  buf[2] = 0;
  buf[4] = len;
  buf[5] = addr & 0xff;
  buf[6] = (addr >> 8) & 0xff;
  buf[7] = 0;
  payload.copy(buf, 8, 0, len);
  buf[3] = checksum(buf, len);
  return buf;
}

class Link {
  constructor(path) {
    this.dev = new HID(path);
    this.dev.setNonBlocking(1);
    this.inbox = [];
    this.dev.on('data', (b) => this.inbox.push(Buffer.from(b)));
    this.dev.on('error', (e) => console.error('[hid]', e.message));
  }
  async exchange(f, timeout = 500) {
    this.inbox.length = 0;
    this.dev.write(Buffer.concat([Buffer.from([0]), f]));
    const end = Date.now() + timeout;
    while (Date.now() < end) {
      const raw = this.inbox.shift();
      if (!raw) {
        await sleep(4);
        continue;
      }
      const buf = raw.length === 65 ? raw.subarray(1) : raw;
      if (buf.length < REPORT_SIZE || buf[1] !== f[1]) continue;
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

/** 把一段数据按 56 字节分块写进 cmd 指定的缓冲 */
async function push(link, cmd, addr0, data) {
  let written = 0;
  for (let off = 0; off < data.length; off += 56) {
    const chunk = data.subarray(off, Math.min(off + 56, data.length));
    const f = frame(cmd, { len: chunk.length, addr: addr0 + off, payload: chunk });
    const reply = await link.exchange(f);
    if (!reply || reply[0] !== 0xaa) {
      console.log(`  ✗ addr=${addr0 + off} len=${chunk.length} reply=${reply ? '0x' + reply[0].toString(16) : 'none'}`);
      return written;
    }
    written += chunk.length;
    await sleep(6);
  }
  return written;
}

function colorBuffer(hexColor) {
  const c = Buffer.from(hexColor, 'hex');
  const out = Buffer.alloc(LED_BYTES);
  for (let i = 0; i < LED_BYTES; i += 3) {
    out[i] = c[0];
    out[i + 1] = c[1] ?? c[0];
    out[i + 2] = c[2] ?? c[0];
  }
  return out;
}

async function main() {
  const all = devices().filter((d) => d.vendorId === VID && d.productId === PID);
  const dev = all.find((d) => d.usagePage === 1 && (d.usage === 0 || d.usage === undefined));
  if (!dev) {
    console.error('找不到配置接口。');
    process.exitCode = 1;
    return;
  }

  if (has('backup')) {
    const link = new Link(dev.path);
    const out = { at: new Date().toISOString(), device: dev.product, serial: dev.serialNumber, reads: {} };
    for (const [name, cmd, pages] of [
      ['info', 0x03, 1],
      ['base', 0x04, 1],
      ['func', 0x05, 1],
      ['appdefine', 0xf1, 10],
    ]) {
      let blob = Buffer.alloc(0);
      for (let p = 0; p < pages; p++) {
        const reply = await link.exchange(frame(cmd, { len: 56, addr: p * 56, payload: Buffer.alloc(0) }));
        if (!reply || reply[0] !== 0xaa) break;
        blob = Buffer.concat([blob, reply.subarray(8, 8 + reply[4])]);
        if (reply[4] < 56) break;
        await sleep(10);
      }
      out.reads[name] = blob.toString('hex');
      console.log(`${name.padEnd(10)} cmd=0x${cmd.toString(16).padEnd(3)} ${blob.length} B`);
    }
    link.close();
    const file = arg('backup');
    writeFileSync(typeof file === 'string' ? file : 'w2-backup.json', JSON.stringify(out, null, 2));
    console.log(`已保存备份: ${file}`);
    return;
  }

  if (!has('yes')) {
    console.error('这是写测试，必须加 --yes 才会真的写。当前什么都没做。');
    process.exitCode = 2;
    return;
  }

  const link = new Link(dev.path);
  const target = String(arg('fill', 'dd')).toLowerCase();
  const cmd = target === 'de' ? 0xde : 0xdd;

  if (has('off')) {
    const zeros = Buffer.alloc(LED_BYTES);
    const n = await push(link, cmd, 0, zeros);
    console.log(`熄灭: cmd=0x${cmd.toString(16)} 写入 ${n} B`);
  } else if (has('stream')) {
    // 持续刷新：用固定内容以 fps 反复下发，观察灯效是否"保持住"
    const rgb = String(arg('color', 'ff0000'));
    const fps = num('fps', 50);
    const seconds = num('seconds', 0); // 0 = 一直跑，直到 Ctrl+C / 被杀掉
    const data = colorBuffer(rgb);
    const period = 1000 / fps;
    const deadline = seconds ? Date.now() + seconds * 1000 : 0;
    let frames = 0;
    console.log(`stream cmd=0x${cmd.toString(16)} #${rgb} @${fps}fps ${seconds ? seconds + 's' : '直到中断'}`);
    process.on('SIGINT', () => {
      console.log(`\n收到中断，共 ${frames} 帧`);
      link.close();
      process.exit(0);
    });
    while (!deadline || Date.now() < deadline) {
      const t0 = Date.now();
      await push(link, cmd, 0, data);
      frames++;
      if (frames % 100 === 0) console.log(`  ${frames} 帧 …`);
      const rest = period - (Date.now() - t0);
      if (rest > 0) await sleep(rest);
    }
    console.log(`结束，共 ${frames} 帧`);
  } else if (has('marks')) {
    // 同时点亮指定的几个索引（不同颜色），持续刷新，用来人工确认映射
    // 例：--marks "0=ff0000,1=0000ff,2=00ff00"
    const spec = String(arg('marks'));
    const buf = Buffer.alloc(LED_BYTES);
    const list = [];
    for (const part of spec.split(',')) {
      const [idx, color] = part.split('=');
      const i = Number(idx);
      const c = Buffer.from(color, 'hex');
      if (!Number.isInteger(i) || i < 0 || i >= LED_BYTES / 3 || c.length !== 3) continue;
      buf[i * 3] = c[0];
      buf[i * 3 + 1] = c[1];
      buf[i * 3 + 2] = c[2];
      list.push(`${i}=#${color}`);
    }
    const seconds = num('seconds', 0);
    const deadline = seconds ? Date.now() + seconds * 1000 : 0;
    console.log(`marks cmd=0x${cmd.toString(16)}: ${list.join('  ')}`);
    let frames = 0;
    process.on('SIGINT', () => {
      console.log(`\n中断，共 ${frames} 帧`);
      link.close();
      process.exit(0);
    });
    while (!deadline || Date.now() < deadline) {
      await push(link, cmd, 0, buf);
      frames++;
      await sleep(20);
    }
    console.log(`结束，共 ${frames} 帧`);
  } else if (has('index')) {
    const i = num('index', 0);
    const rgb = String(arg('color', '00ff00'));
    const c = Buffer.from(rgb, 'hex');
    const buf = Buffer.alloc(3);
    buf[0] = c[0];
    buf[1] = c[1];
    buf[2] = c[2];
    const n = await push(link, cmd, i * 3, buf);
    console.log(`索引 ${i} ← #${rgb}，cmd=0x${cmd.toString(16)}，写入 ${n} B`);
  } else if (has('chase')) {
    const delay = num('delay', 500);
    console.log(`逐个点亮 0..${LED_BYTES / 3 - 1}，间隔 ${delay} ms，cmd=0x${cmd.toString(16)}`);
    const zeros = Buffer.alloc(LED_BYTES);
    await push(link, cmd, 0, zeros);
    for (let i = 0; i < LED_BYTES / 3; i++) {
      const one = Buffer.alloc(LED_BYTES);
      one[i * 3] = 0xff;
      one[i * 3 + 1] = 0xff;
      one[i * 3 + 2] = 0xff;
      // 每个索引持续刷新 delay 毫秒，避免被键盘自身灯效覆盖
      const end = Date.now() + delay;
      while (Date.now() < end) {
        await push(link, cmd, 0, one);
        await sleep(16);
      }
      if (i % 10 === 0) console.log(`  index ${i}`);
    }
    await push(link, cmd, 0, zeros);
    console.log('结束，已熄灭。');
  } else {
    const rgb = String(arg('color', String(arg('fill')) === 'de' ? '0000ff' : 'ff0000'));
    const data = colorBuffer(rgb);
    const n = await push(link, cmd, 0, data);
    console.log(`整帧 #${rgb} → cmd=0x${cmd.toString(16)}，写入 ${n} B（${LED_BYTES} 应为满）`);
  }

  link.close();
  console.log('完成。若灯效异常，拔插数据线即可恢复（改动只在 RAM）。');
}

main().catch((e) => {
  console.error('异常:', e);
  process.exitCode = 1;
});
