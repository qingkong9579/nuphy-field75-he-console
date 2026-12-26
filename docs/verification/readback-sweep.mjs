// Characterise EG 0xDE readback: settle time, RGB gain/transfer, slot mapping.
// Only temporary 0xDD RAM frames are written; no configuration, brightness or flash commands.
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";
import path from "node:path";
import fs from "node:fs";
const here = path.dirname(fileURLToPath(import.meta.url));
const requireProbe = createRequire(path.resolve(here, "../../probe/package.json"));
const { HID, devices } = requireProbe("node-hid");
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const hex = (b) => Buffer.from(b).toString("hex");
const trip = (b, i) => [b[3*i], b[3*i+1], b[3*i+2]];

class Link {
  constructor(path) {
    this.dev = new HID(path); this.dev.setNonBlocking(1); this.inbox = [];
    this.dev.on("data", (b) => this.inbox.push(Buffer.from(b)));
    this.dev.on("error", (e) => console.error("[hid]", e.message));
  }
  drain() { this.inbox.length = 0; }
  async exchange(frame, timeoutMs = 500) {
    this.drain();
    this.dev.write(Buffer.concat([Buffer.from([0]), frame]));
    const deadline = Date.now() + timeoutMs;
    while (Date.now() < deadline) {
      const raw = this.inbox.shift();
      if (!raw) { await sleep(1); continue; }
      const b = raw.length === 65 ? raw.slice(1) : raw;
      if (b.length < 64 || b[1] !== frame[1]) continue;
      return b;
    }
    return null;
  }
  close() { try { this.dev.close(); } catch {} }
}
function frame(cmd, addr, len, payload = Buffer.alloc(0), handle = 0) {
  const b = Buffer.alloc(64); b[0] = 0x55; b[1] = cmd; b[4] = len;
  b[5] = addr & 255; b[6] = (addr >> 8) & 255; b[7] = handle;
  payload.copy(b, 8, 0, Math.min(len, payload.length));
  let sum = len; for (let i = 5; i < 8; i++) sum += b[i]; for (let i = 0; i < len; i++) sum += b[8+i];
  b[3] = sum & 255; return b;
}
async function readOnce(link, total = 273, cmd = 0xde) {
  const out = Buffer.alloc(total);
  const headers = [];
  for (let off = 0; off < total; off += 56) {
    const n = Math.min(56, total - off);
    const raw = await link.exchange(frame(cmd, off, n));
    if (!raw || raw[0] !== 0xaa) throw new Error(`read fail at ${off} raw=${raw && hex(raw.slice(0,12))}`);
    headers.push({ off, n, hdr: hex(raw.subarray(0,8)) });
    out.set(raw.subarray(8, 8+n), off);
  }
  return { data: out, headers };
}
async function writeFrame(link, rgb, cmd = 0xdd) {
  for (let off = 0; off < rgb.length; off += 56) {
    const chunk = rgb.subarray(off, Math.min(off+56, rgb.length));
    const raw = await link.exchange(frame(cmd, off, chunk.length, chunk));
    if (!raw || raw[0] !== 0xaa) throw new Error(`write fail at ${off} raw=${raw && hex(raw.slice(0,12))}`);
  }
}
const dev = devices().find((d) => d.vendorId === 0x19f5 && d.productId === 0x6132 && d.usagePage === 1 && (d.usage === 0 || d.usage === undefined));
if (!dev) throw new Error("config interface not found");
const link = new Link(dev.path);
const result = { at: new Date().toISOString(), product: dev.product, tests: {} };
try {
  // A. Settling after a unique frame, no writes after each read.
  {
    const p = Buffer.alloc(264);
    for (let i = 0; i < 88; i++) { p[3*i] = (i*7+11)&255; p[3*i+1] = (i*13+37)&255; p[3*i+2] = (i*29+71)&255; }
    const t0 = performance.now();
    await writeFrame(link, p);
    const rec = [];
    for (let k = 0; k < 10; k++) {
      const r = await readOnce(link);
      rec.push({ atMs: +(performance.now()-t0).toFixed(1), data: r.data.toString("hex") });
      await sleep(3);
    }
    result.tests.settle = { sent: p.toString("hex"), rec };
    console.log("settle", rec.map((r,i)=>`${i}@${r.atMs}ms=${r.data === p.toString("hex") ? "EQ" : (r.data.startsWith("000000")?"ZERO":"DIFF")}`).join(" "));
  }
  // B. Uniform colors, read repeatedly for consistency.
  {
    const colors = [[0,0,0],[1,1,1],[2,2,2],[3,3,3],[10,20,30],[64,64,64],[84,84,84],[85,85,85],[86,86,86],[100,100,100],[127,127,127],[128,128,128],[170,170,170],[200,200,200],[254,254,254],[255,255,255],[255,0,0],[0,255,0],[0,0,255],[100,50,25],[250,125,60],[12,34,56],[11,37,71]];
    const rec = [];
    for (const c of colors) {
      const p = Buffer.from(Array.from({length:88}, () => c).flat());
      await writeFrame(link, p);
      await sleep(30);
      const r = await readOnce(link);
      rec.push({ sent:[...c], first: trip(r.data,0), read: [...r.data.subarray(0, 30)], allEqualFirst: Array.from({length:88},(_,i)=>trip(r.data,i).join()).every(x=>x===trip(r.data,0).join()) });
    }
    result.tests.uniform = rec;
    console.log("uniform:");
    for (const r of rec) console.log(`  sent=${r.sent} -> first=${r.first} allSame=${r.allEqualFirst}`);
  }
  // C. Input→readback transfer over full range, each channel sampled independently.
  // Put value v on all three channels of one lamp, rotating across lamps to exercise physical outputs.
  {
    const rec = [];
    for (let start = 0; start < 255; start += 87) {
      const p = Buffer.alloc(264);
      const vals = [];
      for (let i = 0; i < 87; i++) {
        const v = Math.min(255, start+i);
        vals.push(v);
        p[3*i]=v; p[3*i+1]=v; p[3*i+2]=v;
      }
      await writeFrame(link, p);
      await sleep(30);
      const r = await readOnce(link);
      for (let i = 0; i < 87; i++) rec.push({ sent: vals[i], got: trip(r.data,i) });
    }
    const unique = new Map(); for (const x of rec) if (x.sent <= 255) unique.set(x.sent, x.got);
    result.tests.transfer = [...unique].map(([sent, got]) => ({sent, got}));
    const rows = [...unique];
    console.log("transfer R=G=B samples:", rows.filter((_,i)=>i%8===0).map(([s,g])=>`${s}->${g[0]}/${g[1]}/${g[2]}`).join(" "));
    console.log("max readback", rows.reduce((m,[,g])=>Math.max(m,...g),0));
    const mismatched = rows.filter(([,g])=>g[0]!==g[1]||g[1]!==g[2]);
    console.log("channel mismatch", mismatched.length, mismatched.slice(0,5));
  }
  // D. All-255 frame and per-slot alignment. Also check stable reread without rewrite.
  {
    const p = Buffer.alloc(264);
    for (let i = 0; i < 88; i++) { p[3*i]=255; p[3*i+1]=128; p[3*i+2]=1; }
    await writeFrame(link, p);
    await sleep(30);
    const a = await readOnce(link);
    await sleep(80);
    const b = await readOnce(link);
    result.tests.stability = { a:a.data.toString("hex"), b:b.data.toString("hex"), headers:a.headers };
    console.log("stability same=", a.data.equals(b.data), "first5=", Array.from({length:5},(_,i)=>trip(a.data,i)).join(" | "), "slots84..87=", [84,85,86,87].map(i=>trip(a.data,i)).join(" | "));
  }
  // E. Each channel independently, all 256 inputs, with the other two channels zero.
  {
    const channels = [0,1,2], rec = [], tails = new Set();
    for (const ch of channels) {
      for (let f = 0; f < 3; f++) {
        const p = Buffer.alloc(264);
        const sent = [];
        for (let i = 0; i < 88; i++) { const v = (f*88+i)&255; sent.push(v); p[3*i+ch]=v; }
        await writeFrame(link, p);
        await sleep(30);
        const r = await readOnce(link);
        for (let i = 0; i < 88; i++) rec.push({ ch, i, sent: sent[i], got: trip(r.data,i), allRgb: r.data.subarray(3*i,3*i+3).toString("hex") });
        tails.add(r.data.subarray(264).toString("hex"));
      }
    }
    result.tests.channels = rec;
    result.tests.tails = [...tails];
    const bad = rec.filter(x => x.got.some((v,c) => v !== (c===x.ch ? Math.floor(x.sent*86/256) : 0)));
    console.log(`channels: samples=${rec.length} badVs86over256=${bad.length}`, bad.slice(0,6));
    console.log("tails beyond 88 slots:", [...tails]);
  }
  fs.writeFileSync(path.resolve(here, "readback-sweep.json"), JSON.stringify(result, null, 2));
  console.log("saved", path.resolve(here, "readback-sweep.json"));
} finally { link.close(); }
