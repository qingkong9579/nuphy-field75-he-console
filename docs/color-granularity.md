# NuPhy Field75 HE V2 × NuPhyIO 2.2.9：颜色控制粒度

> **公开发布说明**：本文是开发时的逆向研究记录；`lab/`、`targets/` 等目录是本地反汇编 / 解包临时产物，未随仓库分发，文中部分文件链接仅作实验索引。最终应用实现、任意取色器与亮度对齐的验收见 [color-and-brightness.md](color-and-brightness.md)。

> 调查日期：2026-12-26  
> 对象：本机已连接的 **NuPhy Field75 HE V2**（VID `19F5` / PID `6132` / 固件 `0x112`）  
> 软件：`C:\Program Files\NuPhyIO`，安装包版本 **2.2.9**  
> 方法：REA 静态应用图分析 + 官方 SDK 字符串表本地解码 + 真机只读回读 / 项目已有真机写灯记录。本轮未向键盘写入任何数据。

> **2026-12-26 后续实测补记**：`0xDE LedSyncUpload` 已真机回读成功，并接入原生应用诊断。回读 273 B = 91 逻辑灯位；应用前 264 B 对应 88 槽，但在当前亮度下返回的是机内处理后输出（三通道 792 样本全部满足 `floor(发送×86/256)`，最大 85），不是 `0xDD` 写入原值。协议、时序、代码入口与限制见 [`读回验证.md`](读回验证.md)。

> **更新：亮度语义已确认并对齐**：最初 86/256 对应设备当时实际全局亮度约 40 档；官方主灯状态 brightness（SetFunc 0x06）直接调制 0xDD 输出。应用现已接入该字节（交还恢复）、预览按实测表模拟，并加任意 HSV/HEX/RGB 取色器；以 [`取色器与亮度对齐.md`](取色器与亮度对齐.md) 为准。

## 一句话结论

**能精确到“每个真正带独立灯的键，各自指定一个 24 位 RGB 颜色”，但不能再细到一键多区、每区不同颜色，也不能单独调某个键的色温或每键独立亮度。**

对这把键盘，官方软件声明的是 `keyLight: 91, sideLight: 0` 的键盘灯逻辑通道；但按此前真机逐灯写入结果，实时帧的 `0–87` 共 88 槽里只有 **83 个实际灯位**，5 个空槽是 `11/33/43/55/77`；G1–G8、Vol-、☀+ 没有独立可编程 RGB。因此做自己的灯光工具时，**保守且可验证的独立控色单位是 83 个键，每键 3 字节**。

## 1. 控制粒度总表

| 维度 | 官方 NuPhyIO 2.2.9 / 协议能到哪一步 | 做不到 / 边界 |
|---|---|---|
| 空间：哪盏灯 | 逐键独立。官方 SDK 的 `setCustomLight(mode, keys)` 对每个选中键取 `keyPos`、换成内部灯索引、写入该键的 `R,G,B` | G1–G8、Vol-、☀+ 无独立 RGB；不能控制一颗灯内的多个子区，也没有侧灯/旋钮独立色彩通道（`sideLight: 0`） |
| 颜色：单灯色值 | **每键 24-bit RGB888**：R、G、B 各 `0–255`，名义上每键 **256³ = 16,777,216 种颜色**（含黑色） | 没有 alpha/透明度、没有 10/16-bit 色深、没有独立白光 W 通道、没有色温 CCT 数值、不能按像素调 LED 电流/PWM 曲线 |
| 官方界面：取色方式 | HSV 色轮 + HEX + RGB 数值输入；12 个预设色 + 最近使用色。HEX 支持 `#RGB` / `#RRGGBB`，后者可取任意 24-bit 值 | 预设只是快捷方式，不是只有 12 色；但最终写入设备时量化为每通道 8 bit，界面不提供超出 RGB888 的精度 |
| 官方界面：逐键绘图 | “自定义”灯效下，给选中的键逐个涂色；可让相邻键完全不同色，形成任意静态图案。SDK 把每个模式的自定义色表按 `模式号 × 512 + 灯索引 × 3` 写回 `SetLedDefine (0x0B)` | 这是静态每键颜色表，不是逐键动画时间线；官方动效面板没有“给每个键各配一条渐变/多段颜色”的编辑器 |
| 官方界面：内置动效 | Field75 HE V2 配置表列出 **20 项**：19 个内置动效 +“自定义”。非自定义项主要用一组 `模式 / 亮度 / 速度 / 方向 / isRGB / colorIndex / R,G,B` 参数；可选择一种自定义颜色，`isRGB` 位控制是否用固件内置多色方案 | 内置动效下发的是一个效果状态三元组，不是 83 套独立参数；不能把呼吸、波浪等按每键单独设频率/速度/颜色 |
| 亮度 | 官方状态字段 `brightness` 是整组背光的百分比，编码 `0–100` 整数（101 档） | 不是每键独立亮度；想制造局部亮暗要用不同 RGB 数值，实际观感还受轴体、键帽和 LED 器件影响 |
| 速度、方向 | SDK 把速度编码为整数 `0–4`（5 档）；仅部分动效开放速度；方向是 `0/1` 两档且只在支持方向的动效中生效 | 不能到毫秒级、任意贝塞尔缓动等时间参数 |
| 时间：官方写灯通路 | 官方用控制命令 `SetFunc (0x06)` 更新效果参数，用 `SetLedDefine (0x0B)` 更新逐键颜色表；一次改一个状态或若干连续字节 | 官方 UI 是“设置灯效并保存”，不是面向开发者的 60 fps 动画 API |
| 时间：底层实时帧（非官方 UI 通路） | 此前真机验证：`0xDD` 整帧写入 RAM 后每键颜色可逐帧任意变化；一帧实测为 `88 × 3 = 264 B`（其中83个有灯键有效），亮度可借每通道数值做软件调光；按块等 ACK 后实测约 86 fps 的短时上限、应用默认约 40 fps | 不是每键内部再分多个可寻址 LED；高频必须逐块等设备回 ACK，速度会随设备状态下降；官方桌面端并不用 `0xDD` 做实时流，这是自研客户端的可用通路 |

## 2. 官方 SDK 实际怎么写颜色

安装包的渲染主包 `build/static/js/main.8e5a3b17.js` 内含混淆的 EG 键盘 SDK。对字符串表做纯本地解码后，关键实现如下（解码副本与原始模块见 [`rea-color/lab`](lab/)）。

### 2.1 设备能力表：Field75 HE V2 的官方口径

原始渲染主包里的设备表条目：

```js
lightCount: { keyLight: 91, sideLight: 0 }
gradientMode: { supported: false }
lightSeparate: { supported: false }
customLightAll: { supported: true }
keyCapabilities: {
  lightKeys: [{ type: "backlight" }, { type: "sidelight" }],
  specialKeys: [{ type: "basic" }]
}
```

Field75 HE V2 是从基础条目扩展出来的，覆盖后 `customLightAll` 对所有固件版本开放，`protocol` 被覆写为 `{ baseInfoOffset: {default:0}, rtDataCheckFlag: {default:5} }`。因此不能把同系列旧条目的 `lightReportV2` 直接套到这把 V2 上；在安装版 2.2.9 的这份表里，V2 条目最终没有 `lightReportV2` 标志。它也没有 `gradientMode`、`signalCustomLightMode`、`presetShapeLightMode` 等扩展动效能力。

### 2.2 效果状态：一组颜色 + 几个整组参数

SDK 的 `serializeMainLightState` 构造 9 字节主灯状态：

| 字节 | 含义 | 取值 / 编码 |
|---|---|---|
| 0 | mode | 灯效编号 |
| 1 | brightness | `clamp(值, 0, 100)`，即整数百分比 |
| 2 | speed | `clamp(abs(值 - 4), 0, 4)`，显示层再反向映射回 `0–4` |
| 3 | direction | 支持方向的动效才有意义 |
| 4 | isRGB | 布尔，true 编码 1、false 编码 0 |
| 5 | colorIndex | 固件预设色索引 |
| 6–8 | R、G、B | **各一个 `Uint8`，0–255** |

`setLightState` 允许只发改动的字段；`serializePartialLightData` 把相邻字段合并，再由 `SetFunc (0x06)` 按模式区下发。

### 2.3 逐键自定义：每个键精确到 RGB 三元组

SDK 的 `setCustomLight` 关键逻辑：

```text
for each { keyPos, color } in selectedKeys:
  dataIndex = getKeyDataIndexByActualPos(keyPos)
  rgb = typeof color === "string" ? hexToRgb(color) : color
  customLightManager[mode].changeData(dataIndex, Uint8Array([rgb.R, rgb.G, rgb.B]))
for each modified contiguous block:
  SetLedDefine(0x0B), address = mode * 512 + block.address
```

- `hexToRgb` 只接受 3 位或 6 位 HEX，做 `parseInt(..., 16)`，直接得到每通道 `0–255`；没有 gamma/色彩空间换算，也没有 alpha。
- `setCustomLight` 先把现有 `GetLedDefine` 区读回来缓存，再只发送改动的连续块；传输每块最多 56 字节。
- 常量表：`O9=8`（载荷起点）、`ko=56`（块大小）、`Zs=512`（每个模式的自定义灯表跨度）、`sS=3`（3 个模式槽）。
- SDK 的 `customLightManager` 用 `new MemoryManager(384)`，即只缓存 `384 / 3 = 128` 个 RGB 槽；但具体哪些槽对应实际键要经过键位映射，且实际键盘只有83个已验证亮灯键。

### 2.4 回读：官方按每通道 8 bit 读回 RGB

SDK 的 `getKeysLight`：

```text
size = getKeyboardLightSize(keyboardType)    // { keyLight: 91, sideLight: 0 }
o = keyLight + sideLight
raw = getDataPackage(EG.LedSyncUpload /* 0xDE */, 0, 3 * o)   // 273 bytes
for each logical lamp u:
  R = raw[3*u], G = raw[3*u+1], B = raw[3*u+2]
  result[actualPos] = `rgb(R,G,B)`
```

这直接表明官方数据模型就是 **每个灯一个 8-bit RGB 三元组**，没有第四通道，也没有每通道更多位深。回读是 SDK 的读方向；官方控制写入走的是 `SetFunc` / `SetLedDefine`，实时整帧 `0xDD` 没有出现在官方 EG 写灯实现中（只在虚拟演示数据里出现）。

## 3. 官方 20 项灯效（按安装版字段在 Field75 HE V2 上的映射）

| 内部名 | 简体中文 | 色彩相关参数 |
|---|---|---|
| SPECTRUM | 光谱 | 速度、颜色 |
| GRADIENT / Staircase | 阶梯 | 颜色 |
| BREATHE | 呼吸 | 颜色、速度 |
| FLOWER（HundredFlowers） | 百花 | 速度、颜色 |
| CUSTOM | 自定义 | 逐键自涂 RGB |
| WAVE | 波浪 | 颜色、速度、方向 |
| WAVE_UPR | 上下波浪 | 颜色、速度、方向 |
| FOUNTAIN | 喷泉 | 颜色、速度、方向 |
| GLISTEN | 银河 | 颜色、速度 |
| VORTEX | 旋转 | 颜色、速度、方向 |
| TIDE | 潮汐 | 颜色、速度 |
| SWING | 海浪 | 颜色、速度 |
| RIPPLE | 涟漪 | 颜色、速度 |
| RIPPLE_ON | 常亮涟漪 | 颜色、速度 |
| SINGLE | 单点 | 颜色、速度 |
| CELL | 宫格 | 颜色、速度 |
| KNOCK | 钢琴 | 颜色、速度 |
| ACROSS | 流光 | 颜色、速度 |
| RAIN | 落雨 | 颜色、速度 |
| WAVE_BAR | 波带 | 颜色、速度 |

“颜色”在这里指**一个自定义色**；动效内部怎样随时间/空间变化由固件决定。只有“自定义”入口把每个键单独作为颜色对象下发。官方 UI 的“自定义颜色”标题旁还有 `isRGB` 开关：取色器写入的 RGB888 是自定义色；若走固件内置彩色方案，这个布尔位会一并下发给固件。

## 4. 本次真机只读回读

用项目已有的只读探针 `probe/probe.mjs`，仅发送白名单读命令 `GetLedDefine (0x0A)`，读取三个模式区（每区512字节）。原始回包留在 [`rea-color/live-leddefine-mode0.json`](live-leddefine-mode0.json) 等文件。

结果：

| 区域 | 成功读取 | 非零三元组 |
|---|---:|---|
| mode 0：地址 `0..511` | 512 B | 8 个 |
| mode 1：地址 `512..1023` | 512 B（504 + 8） | 8 个 |
| mode 2：地址 `1024..1535` | 512 B（504 + 8） | 8 个 |

三个区当前都读到相同的 8 个 `255,255,255` 三元组，位于索引 `5, 27, 38, 49, 60, 65, 71, 83`；其余为零。这是键盘里**已经存在**的配置状态（不是本轮写入造成的）。它至少直接证明：

1. `GetLedDefine` 的每个模式区按 **3 字节一组**保存颜色；
2. 回包实际存在 `R=G=B=255` 这样的每通道满值；
3. 每模式 512 字节的跨度及3个模式槽与 SDK 常量吻合。

本次没有发送 `0x0B SetLedDefine`、`0x06 SetFunc`、`0xDD` 或任何写命令，因此没有改动键盘颜色。

## 5. “官方 91”与“实测 83”怎么理解

这两组数字来自不同层面，不应混写：

- **官方软件口径**：SDK/设备表写 `keyLight:91`，`getKeysLight` 按 `91×3=273 B` 回读，作为其逻辑灯数组的容量。
- **真机物理映射**：项目先前用 `0xDD` 实时帧逐灯写入、肉眼核对，得到灯序号 `0–87` 覆盖83个键 + 5空槽；`88–95` 的 G1–G8 写入不点亮；Vol-/☀+ 也无独立 RGB。`field75-gpui` 最终采用“88槽→83灯位/93键帽/10无灯键”的模型，并已做真机写帧验收。

因此：

- 如果你问“**官方软件里我能精细到什么程度**”：能到官方定义的逐键自定义 RGB888；官方声明91个键灯逻辑位，但实际哪些键响应受硬件键位映射约束。
- 如果你问“**自己写控制器，最多能让多少个位置同时各出一种不同颜色**”：这把固件112的实测有效上限是 **83 个独立灯位**。协议画布按88槽、264 B发帧，空槽可留黑；不要把 G1–G8 算作额外8盏独立 RGB 灯。
- 官方91与实测83差的8，恰好等于 G1–G8 数量；仅从静态代码无法断定是固件保留逻辑位、历史兼容计数还是软件映射覆盖范围，本报告不把“91=可独立点亮91个位置”当作事实。

## 6. 对自研灯效/控制器的直接含义

1. 数据模型用 `RGB888`：`[R,G,B]` 各 `u8`；一个键一个三元组，不需要浮点/16位，也不要假设存在 alpha、W 或 CCT 通道。
2. 只做静态图案：每模式维护一份逐键色表；官方路径是 `SetLedDefine`（配置式），512 B/模式。
3. 做动画/音乐同步/屏幕同步：用已验证的 `0xDD` RAM 实时帧，264 B/帧（含5空槽）；每帧可重画全部83个有效键，颜色可逐帧任意变。
4. 全局亮度是额外的整体缩放维度，不要把“每键 24-bit 色值”误解成“每键独立 24-bit 调光”。
5. 想验证最终观感，只能以真机为准：软件只负责把数值送给 LED，不校准色域、白点、亮度线性或键帽透光差异。

## 7. 证据与复现

### 7.1 分析样本

应用版本取自 `resources/app/package.json`：`NuPhyIO 2.2.9`。

| 样本（相对安装目录 `resources/app`） | SHA-256 |
|---|---|
| `build/static/js/main.8e5a3b17.js` | `bec7c8927346a126aa6e8ef8dad387bfb1402f5c172d784cc7be2a4c126b72bf` |
| `build/static/js/779.8f606cbf.chunk.js` | `af628bd895e3a809f5f56817aa74f7ea39cf13017c46cb5f226d6bf97f8dc8b7` |
| `build/static/js/686.8c742850.chunk.js` | `7b5b0f7150009c7c89818f8bd7fa8f74b29675c87394f6fc0b26bdf32303c79e` |
| `build/static/js/276.d95728df.chunk.js` | `d32d87b4b4c8406c9ff2d9924bd69f24263e69051a2d608dc6e0b431a024ced7` |
| `electronMain/main.js` | `836cb6400e2d0312698b217b6b6155d39bccf9b9657f866875d6cbb59a3d6bc4` |

### 7.2 REA 分析记录

- `rea__analyze_javascript_application` 对安装目录的 Electron 主进程源码分析成功：`electronMain/main.js`，读入 808,174 字节；返回摘要 view `ev_a730d00b6fedf2303b6d0507f1f57af7202ddfb8d1f93b1cb2c1c849937f1fd4`，引用完整证据 `ev_4f76cb550b1b7a53c40b6b9a89029066050438b77e10a5535180f91477684161`。
- 对**原始安装包**里的灯效 UI 分包分别分析成功：
  - `779.8f606cbf.chunk.js`：19,546 字节、5,624 个 AST 节点、53 条 findings，保留 Evidence `ev_634b91bbcc676b94a5f2c0fd4c58894be11d6688966c46a4efaa43ec02f90e8e`；
  - `686.8c742850.chunk.js`：122,887 字节、31,740 个 AST 节点、133 条 findings，保留 Evidence `ev_94542963e5736d0c90bc724d1db352be87c2e1f6d7c04d1ec69bd954578b6ba5`；
  - `276.d95728df.chunk.js`：2,701 字节、910 个 AST 节点、10 条 findings，保留 Evidence `ev_da3e1f96fe653101ba58cfad74ffa0a3e0eb6ff412acdfe6df4813c6524a257a`。
- 原始 `main.8e5a3b17.js` 过大且为压缩混淆脚本，REA 的通用分析器跳过该文件；因此颜色 SDK 的具体字段由本地**纯字符串表解码**补齐（只执行混淆器的字符串解码函数，不执行 NuPhyIO 应用，不连接键盘）。解码后的6个模块（共308,699字节、88,823个 AST 节点）再由 REA 做语法/完整性检查：0 失败、0 跳过，保留 Evidence `ev_3ef9f119b684fe4e5b7f23ac190d1ae370f1eb03831ec3c6bd9b4ed30c1cfeda`。字符串解码脚本为 [`rea-color/lab/deob_module.cjs`](lab/deob_module.cjs)。
- 结论来源分级：**官方源码静态确认** = RGB888、状态布局、命令号、逐键数据结构、20项动效表；**本轮真机只读确认** = 3×512 B 的 `GetLedDefine` 回读中包含8-bit RGB三元组；**项目此前真机写入确认** = 83个有效灯位、0xDD逐帧刷新与实际观感上限。

### 7.3 关键定位

原始渲染主包是单行压缩文件；下列是解码后便于阅读的副本位置，原始字符串表调用可通过 [`rea-color/targets/nuphyio-sdk.deob.js`](targets/nuphyio-sdk.deob.js) 与 [`rea-color/lab/module-86736.direct-deob.js`](lab/module-86736.direct-deob.js) 回溯。

| 内容 | 原始模块 | 解码副本 |
|---|---|---|
| 主灯状态解析/序列化、`LIGHT_TYPE_CONFIG` | `86736` | [`module-86736.deob.pretty.js:2274–2600`](lab/module-86736.deob.pretty.js) |
| `getLightStates / setLightState` | `86736` | [`module-86736.deob.pretty.js:7977–8088`](lab/module-86736.deob.pretty.js) |
| `getCustomLight / setCustomLight` | `86736` | [`module-86736.deob.pretty.js:8340–8459`](lab/module-86736.deob.pretty.js) |
| `getKeysLight` | `86736` | [`module-86736.deob.pretty.js:10539–10618`](lab/module-86736.deob.pretty.js) |
| 自定义色存储管理 `MemoryManager(384)` | `86736` | [`module-86736.deob.pretty.js:3430–3480`](lab/module-86736.deob.pretty.js) |
| 常量 `O9/ko/Zs/sS` | `70688` | [`module-70688.deob.pretty.js`](lab/module-70688.deob.pretty.js) |
| `hexToRgb / rgbToHex` | `2489` | [`module-2489.deob.pretty.js:303–327`](lab/module-2489.deob.pretty.js) |
| `getKeyboardLightSize` | `19839` | [`module-19839.deob.pretty.js:200–210`](lab/module-19839.deob.pretty.js) |
| EG 命令枚举 | `99726` | [`module-99726.deob.pretty.js:40–69`](lab/module-99726.deob.pretty.js) |
| 官方灯效表、V2 能力项 | `main.8e5a3b17.js` | [`main.8e5a3b17.pretty.js:10058–10104`](lab/main.8e5a3b17.pretty.js)、[`10307–10347`](lab/main.8e5a3b17.pretty.js)、[`18767–19362`](lab/main.8e5a3b17.pretty.js) |
| UI 亮度/速度/取色器 | `779` | [`779.8f606cbf.chunk.pretty.js:115–347`](lab/779.8f606cbf.chunk.pretty.js)、[`560–561`](lab/779.8f606cbf.chunk.pretty.js)、[`1016–1128`](lab/779.8f606cbf.chunk.pretty.js) |
| UI 逐键涂色调用 `setCustomLight` | `686` | [`686.8c742850.chunk.pretty.js:2256–2329`](lab/686.8c742850.chunk.pretty.js) |

### 7.4 本轮只读硬件证据

- [`live-leddefine-mode0.json`](live-leddefine-mode0.json) + tail0 日志：mode0 区512 B；
- [`live-leddefine-mode1.json`](live-leddefine-mode1.json)、[`live-leddefine-mode2.json`](live-leddefine-mode2.json)：mode1/2 各504 B，再各补读末尾8 B全零；
- [`lab/live-leddefine-mode0.log`](lab/live-leddefine-mode0.log)：逐页 `0xAA` 成功应答记录。
