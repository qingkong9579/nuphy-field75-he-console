# Field75 HE V2 只读协议探针

Node + node-hid 实现，**只发读命令**，已在真机上跑通。

## 安全边界

- 只发白名单里的读命令：`0x03 GetInfo`、`0x04 GetBase`、`0x05 GetFunc`、`0x07 GetDefaultKeyMatrix`、`0x08 GetUseKeyMatrix`、`0x0A GetLedDefine`、`0x0C GetMacro`、`0xF1 GetAppDefine`。
- 绝不发送：`0xE1`（写 Flash）、`0xF2`（写 AppDefine）、`0xEE`（恢复出厂）、`0x09/0x0B/0x0D/0x11`（各种写），以及 `0xA0–0xAA`（这一代 `0xA1` 是 `SetKeyRTInfo`，是**写**）。
- 传 `--allow-unsafe` 才会发送白名单外的命令号，用于将来的写测试，默认关闭。

## 用法

```bash
npm install node-hid        # 只装这一个依赖

node probe.mjs --list                          # 列出所有 NuPhy HID 接口
node probe.mjs --dry-run                       # 只打印帧，不开设备
node probe.mjs                                 # 默认只读命令集
node probe.mjs --json out.json                 # 存原始应答
node probe.mjs --cmd 0x07 --len 56 --pages 7   # 分页拉整张表
node probe.mjs --cmd 0x04 --handle 1           # 指定档位（0=Mac 1=Win 2=Gaming）
node probe.mjs --monitor 3000                  # 只监听入站报文，不发任何东西
```

## 真机颜色回读：`0xDE LedSyncUpload`

`readback.mjs` 是 `0xDE` 的独立 Node 探针（`node-hid` 已在 `probe/node_modules`）。它按官方 EG SDK
的 `getKeysLight` 读 `91 × 3 = 273` 字节（56/56/56/56/49 五块），并校验每块回包的 flag、命令号、
长度、地址与校验和：

```bash
node readback.mjs                    # 只读：读取当前显示的机器输出，不写灯
node readback.mjs --test             # 写一帧临时 0xDD RAM 测试图案，待回读稳定后对照
node readback.mjs --test --json out.json
node readback.mjs --raw              # 同时打印完整 273 B 十六进制
```

**V112 真机结果（2026-12-26）**：默认回读延迟约 4–7 ms / 五块；对已知 `0xDD` 测试帧，回读前 264 B
对应发送的 88 槽，但通常**不等于发送原值**：输出会乘上官方全局亮度决定的增益 `G(brightness)`。
初始实测亮度状态相当于 `G=86`，R/G/B 三通道各自独立、逐值 0–255 扫频的 792 个样本全部满足
`回读 = floor(发送 × 86 / 256)`（最大输出 85）。之后用 `SetFunc (0x06)` 把官方亮度写到 100，回读变为
`floor(发送 × 256 / 256)`（最大 255）；亮度 50 时 `G=110`，亮度 0 时输出全零。因此 `--test` 的
`86/256` 不是固件常量，脚本会扫描 `k=0..256` 从样本推断当前增益。末尾 9 B 为应用帧外的 3 个逻辑位，实测为全零。
`0xDD` 刚写完时回读缓存可能短暂是旧内容/零；`--test` 会等待并连续两次读完全相同才接受，建议至少
等 30 ms。固件内置动画一直在变，单次默认回读是跨五块时刻的原始快照，不保证同帧。

完整官方亮度对照与复现实验见 [`docs/color-and-brightness.md`](../docs/color-and-brightness.md)。

## 实现要点（都已真机验证）

**帧格式**（64 字节，Report ID 0，无编号）：

| 偏移 | 值 |
| --- | --- |
| 0 | `0x55` 写标志 |
| 1 | 命令号 |
| 2 | XOR key（0 = 明文） |
| 3 | 校验和 |
| 4 | 长度 |
| 5–6 | 地址（小端） |
| 7 | handle |
| 8… | 载荷 |

**校验和**：探针内置三种候选并自动标定，结果——

```
cs = (len + addrLo + addrHi + handle + Σpayload) & 0xFF      ← 固件接受这个（"fw"）
```

这与固件 `0x08015260–0x08015286` 的反汇编一致（累加器初值 = len）。NuPhyIO 网页模拟器用的 `Σ byte[4..63]` **对不上**，真机要按前者。

## 首次运行结果（2026-12-13，固件 112，本机测试设备）

| 命令 | 结果 |
| --- | --- |
| `0x03 GetInfo` | 31 字节：`10 01` + ASCII `May 16 2026,19:26:59` + `GL8KH-PRO` |
| `0x04 GetBase` | 56 字节，含 `aa bb` 记录标记；handle=0/1 返回相同 |
| `0x05 GetFunc` | 56 字节，含 `50 00 aa bb …` 结构 |
| `0x07 GetDefaultKeyMatrix` | **336 字节 = 112 × 3**，之后是 `f0 f0 f0` 填充 |
| `0x08 GetUseKeyMatrix` | 与 0x07 相同（当前未改键） |
| `0x0A GetLedDefine` | 224 字节，几乎全 0，零星 `ff ff ff` 三元组（不是逐键映射表） |
| `0x0C GetMacro` | 全 0（没有宏） |
| `0x10 GetGamepad` | 返回 ASCII `unknw…` → **V112 未实现** |
| `0xF1 GetAppDefine` | 偏移 168 起：`1797082688238,2.2.9` → 上次写入配置的是 **NuPhyIO 2.2.9** |

### 键位表的结构（0x07）

3 字节一条记录、共 112 条：

```
10 00 0d   10 00 2f   10 00 0e   10 00 46   10 00 0c   10 00 52 …
e0 00 00   e0 01 00   e0 02 00 …（G 键区，0xE0 = GKey 类型）
f0 30 00   f0 32 00   f0 33 00   f0 3e 00 …（0xF0 = Function 类型）
```

第三字节与 HID Keyboard usage 高度吻合（`0x0d`=J、`0x2c`=Space、`0x28`=Enter、`0x29`=Esc、`0x2a`=Backspace、`0x2b`=Tab、`0x39`=Caps…），中字节像是修饰键位图（`10/20/40/08/04/02/01` 都出现过）。
**112 = 7 行 × 16 列的矩阵位置，而不是 91 个灯位** —— 所以键位表不能直接当灯位表用。

## 已知局限

- `0x0A GetLedDefine` 没有给出「灯位索引 ↔ 物理键」的映射，可能是需要特定 addr/handle，或该表在别处（`0x04 GetBase` 或 AppDefine 里）。
- 还没确认 `0xDD` / `0xDE` 谁是实时帧、谁是存档（那需要写测试，属于 W2）。
- 只在 Mac 档位（handle 0）和 Win 档位（handle 1）上试过，未覆盖 Gaming 档。

## 下一步（W2，需要明确授权）

用同一套帧去写 `0xDD`（RAM 0x20004B94）做「单灯变色」实验，验证：

1. 帧缓冲是否就是实时灯效；
2. 灯位索引与物理键的对应关系（逐颗点亮，肉眼记录）；
3. 是否需要先发 `0xDE` 或某个"进入自定义灯效"的状态切换。

写测试前建议先在 NuPhyIO 里导出一次键盘配置，便于回滚。

---

# W2 结果（2026-12-13，已实机验证）

## w2.mjs 用法

```bash
node w2.mjs --backup ./w2-backup.json               # 先备份 0x03/0x04/0x05/0xF1
node w2.mjs --fill dd ff0000 --yes                  # 整屏红写 0xDD（单发，会被收回）
node w2.mjs --stream dd ff0000 --fps 60 --yes       # 持续刷新，能稳住
node w2.mjs --marks "0=ff0000,1=0000ff" --yes       # 同时点亮指定索引，做映射
node w2.mjs --chase --yes --delay 400               # 逐个点亮
node w2.mjs --off --yes                             # 全灭
```

## 结论

1. **`0xDD`（RAM `0x20004B94`）就是实时逐键帧缓冲。**
   单发一帧只能维持很短时间（随后被键盘自身灯效收回），**以 ~60fps 持续刷新即可稳定显示**。
   对应固件里 `0xDD` 处理器设置的 `0x20009756 = 0x3C`（60 帧租约）。
2. **`0xDE`（RAM `0x20004210`）单独写没有可见效果**——它不是实时帧（可能是暂存/定义区），做灯效不需要它。
3. **帧格式**：连续 3 字节一个灯 `R,G,B`，从地址 0 起算，`len ≤ 56` 分块（273 字节 → 5 包）。
4. **索引映射破解**：灯序号 **等于** `0x07 GetDefaultKeyMatrix` 的表序号。
   实测点亮 0/1/2/3/4/5/6/7 号灯，肉眼得到 J / `[` / K / PrintScreen / I / ↑ / 0 / 右Ctrl，与键位表 8/8 吻合。
5. **完整映射表**：[`../docs/led-index-map.md`](../docs/led-index-map.md)（112 条：82 键盘键 + 8 个 G 键 + 空位/功能位）。
6. **安全性**：全程只写 RAM，未发任何写 Flash / 恢复出厂命令；拔插数据线即可回到原灯效。

## 待补

- 索引 88–90（键位表里是 G1/G2/G3）实测**没有看到亮**，需要再确认 G 键是否走 RGB 数组，或它们的灯在别处。
- 索引 11/33/43/55/77 等空位写入无效果，符合预期（无对应实体键）。
- 亮度控制：早期记录写于尚未确认硬件亮度时；后续已确认并接入官方 `SetFunc (0x06)` 全局亮度，见 `docs/color-and-brightness.md`。
