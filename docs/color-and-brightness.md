# 任意取色器 + 官方全局亮度对齐：实现与真机验收

> 日期：2026-12-26  
> 对象：`field75-gpui`（NuPhy Field75 HE V2 本地控制台）  
> 真机：VID `19F5` / PID `6132` / 固件 `0x112`，配置接口 `usagePage 1 / usage 0`  
> 依据：[`取色粒度报告`](color-granularity.md)、[`读回验证`](readback-verification.md) 与本轮新增的官方亮度真机实验。

## 1. 交付结果

1. **任意取色器**已进入右侧「颜色」区：保留 16 个快选色板，新增 HSV 三滑条、RGB 三滑条、任意 HEX 与十进制 RGB 输入，实时写入当前目标色。
2. **全局亮度对齐官方**：应用亮度 `0–100` 不再乘进发往键盘的 RGB，而是写官方主灯状态的 `brightness` 字节（`SetFunc 0x06`，`currentMode × 64 + 9`）；实时帧保持全强度，键盘负责全局调光。交还 / 停止输出时恢复进入前的亮度。
3. **预览对齐真机输出**：使用本轮 V112 实测的亮度增益表模拟设备对全强度帧的缩放与截断，不再把“准备发送的颜色”冒充“真机将显示的颜色”。
4. **读回验证通过**：原生 release 的亮度验收对 `0/10/25/40/50/70/100` 七档逐档写 SetFunc → GetFunc 回读 → 发全强度 0xDD 测试帧 → 0xDE 回读，每档 264 通道全部与预览模型一致；最终恢复进入前亮度100。

## 2. 取色器

代码：

- 纯转换 / 解析：[`field75-gpui/src/color_picker.rs`](../field75-gpui/src/color_picker.rs)
  - `rgb_to_hsv`：RGB888 → H `0..360°`、S/V `0..1`。
  - `hsv_to_rgb`：H 归一化、S/V clamp、每通道四舍五入回 `u8`；灰 / 黑时保留用户拖出的 H，不把色相强行清零。
  - `parse_hex`：接受 `#RGB`、`#RRGGBB`、省略 `#`、大小写；拒绝 alpha、符号、错误长度。
  - `parse_channel`：只接受十进制 `0..255`。
- UI 与写回：[`field75-gpui/src/main.rs`](../field75-gpui/src/main.rs)
  - 颜色区下方「任意取色 · HSV · HEX · RGB」入口，展开后显示当前预览、HEX 输入、R/G/B 三个输入和模型页签。
  - **HSV** 页签：色相 H（0–360°）、饱和 S（0–100%）、明度 V（0–100%），三条 25 格渐变滑条，可点击并可拖出轨道连续取色。
  - **RGB** 页签：红 / 绿 / 蓝各 `0..255` 通道渐变滑条。
  - **HEX / RGB 文本**：合法输入即时生效；按 Enter 或失焦规范化；非法输入不写状态并显示错误。
  - 写回目标与旧色板完全一致：渐变等双色效果的当前端点（起点 / 终点）、中心扩散当前选中的 0–3 调色槽、单色效果当前颜色（手绘时为画笔色）。切端点 / 调色槽 / 用快选色板时取色器同步；切效果关闭。
  - 只改目标色，不触碰其它颜色槽、亮度、速度、角度、音频或场景。

截图（真实原生窗口 1800×1125）：

- HSV 面板：[`picker-hsv.png`](screenshots/picker-hsv.png)
- RGB 面板：[`picker-rgb.png`](screenshots/picker-rgb.png)

## 3. 官方亮度：从内存探针到真机对照

### 3.1 官方 SDK 字段

`getLightStates(mode)` / `setLightState(mode, Main, {brightness})`：

- 主灯状态从 `GetFunc` 返回的载荷偏移 8 开始：`[mode, brightness, speed, direction, isRGB, colorIndex, R, G, B]`。
- `brightness` 是该组第 2 字节，即载荷偏移 **9**；全局一档 `0–100` 整数。
- `SetFunc (0x06)` 地址 = `mode × 64 + 9`，只发 1 字节亮度；常见模式：0 Gaming / 1 Windows / 2 Mac。
- 当前工作模式：`GetBase (0x04)` 返回载荷首字节；本机 = **1（Windows）**。
- 本机 mode1 进入前原始主灯状态：`mode=6, brightness=100, speed=2, direction=0, isRGB=1, colorIndex=0, RGB=[214,59,131]`。应用只借 brightness 字节，交还后其余字段与整块原始值不变。

### 3.2 真机扫亮度档

实验脚本：本地实验脚本（开发记录，不随发行包分发），原始结果 [`brightness-hardware-table.json`](verification/brightness-hardware-table.json) / [`brightness-sweep.log`](verification/brightness-sweep.log)。

每档流程：`SetFunc` 写亮度 → 等待 → `GetFunc` 核对存储值 → 发一帧全强度/强变化 0xDD 测试图案 → 0xDE 稳定回读 → 扫描 `k=0..256` 找使全部通道满足 `got = floor(sent × k / 256)` 的 k。所有 26 档 `mismatch = 0`，随后恢复原始 brightness=100。

| 官方 brightness | 回读增益分子 G（/256） | 最大回读（输入最大255） |
|---:|---:|---:|
| 0 | 0 | 0 |
| 1 | 23 | 22 |
| 2 | 24 | 23 |
| 3 | 25 | 24 |
| 5 | 27 | 26 |
| 8 | 30 | 29 |
| 10 | 32 | 31 |
| 12 | 34 | 33 |
| 15 | 38 | 37 |
| 20 | 46 | 45 |
| 25 | 56 | 55 |
| 30 | 66 | 65 |
| 35 | 76 | 75 |
| 40 | 86 | 85 |
| 45 | 97 | 96 |
| 50 | 110 | 109 |
| 55 | 122 | 121 |
| 60 | 135 | 134 |
| 65 | 150 | 149 |
| 70 | 165 | 164 |
| 75 | 180 | 179 |
| 80 | 195 | 194 |
| 85 | 210 | 209 |
| 90 | 228 | 227 |
| 95 | 246 | 245 |
| 100 | 256 | 255 |

**修正之前的理解**：早先 `0xDE` 回读固定得到86/256、最大85，是因为当时键盘实际全局亮度相当于40档（尽管 mode1 配置里存着100；点亮态还受键盘自身当前亮度状态影响）。第一次写官方 brightness 后，该字节直接控制实时帧输出：25→56/256，50→110/256，100→256/256。它不是“0xDD 顶不到255”，也不是只能软件调暗。低档位曲线明显非线性；预览只在两个实测点之间线性插值未采样的整数档，是视觉近似，硬件行为永远以设备为准。

**设备最终状态说明**：本轮第一次标定写 brightness=100 时，已把键盘实际输出从初始的增益86/256 提升到 256/256；后续每次都恢复的是当时已存储的100。因此现在的真实设备状态是 **官方存储亮度100、最大回读255、输出满增益**，比本轮最早观察时更亮；没有把独立的键盘亮度热键物理档位伪装成已恢复。应用今后在每次开始输出时读取当时的官方值并在交还时写回该值。

### 3.3 应用怎么改

- [`engine.rs`](../field75-gpui/src/engine.rs)
  - `hardware_brightness_gain` / `simulate_hardware_brightness`：把上表作为预览模型，生成“真机预计输出”；全强度帧输入仍是每通道 `u8`。
  - `read_active_light_mode` / `read_hardware_brightness`：只读 `GetBase`、`GetFunc`，解析并校验回包（flag、cmd、长度、地址、校验和）。
  - `write_hardware_brightness`：只发 `SetFunc (0x06)` 的单字节亮度，等 `AA 06` ACK，最多重试一次；不发整块模式配置，不发恢复出厂 / RT / 校准 / Flash 写入命令。
  - `render_frame_state_full`：与旧渲染同算法，但全局 `k=1`，只保留效果自身的动态明暗（频谱柱、呼吸、叠层淡出等）。旧 `render_frame_state` 保留给历史测试 / 探针。
  - 预览线程：`full_frame → apply_overlay → simulate_hardware_brightness(state.brightness)` 发布给 UI；实际提交给 `0xDD` 调度的是未乘用户亮度的 `full_frame`。
  - HID writer：连接先读 mode 与原亮度；`state.brightness` 变化即写 SetFunc；重连后重新应用但保留最初备份；停止输出先写回原亮度再释放设备。
- 模式保护：若当前设备 mode 与初始不同，交还优先恢复到初始 mode 的原值；极端情况下用户运行中切换了硬件模式，不在本轮保证范围内。
- 回读探针 `FIELD75_HID_READBACK` 本身仍是诊断，正常渲染输出循环不逐帧回读。

## 4. 验收

### 4.1 纯逻辑 / 交互测试

- `color_picker::tests`：HSV 原色 / 任意值、RGB→HSV→RGB 代表性网格（14×10×10）逐值往返、HEX 大小写 / 短写 / 非法输入、RGB 0–255 输入边界。
- `engine::tests`：官方亮度锚点 / 插值 / 预览输出、全强度帧不随 state.brightness 变、GetFunc 载荷亮度偏移与校验、SetFunc 单字节请求只落 `mode1 addr73`。
- 模拟窗口 UI 测试 `color_picker_hsv_hex_rgb_inputs_and_endpoint_routing`：点击展开 → 点 H 轨道中点到180°→切 RGB 点红轨道 → **真实键入** HEX `3a7bd5` → R 框真实键入 `42` → 非法 RGB/HEX 不写状态 → 切终点写 `#FF8800` 只改 to。
- 最终普通 `cargo test`：**72 passed、0 failed、2 ignored**；`cargo test --features snapshot`（含真实窗口 UI 测试）：**81 passed、0 failed、2 ignored**。日志含开发机路径，未纳入文档；测试源码即仓库内的 `#[test]` / `#[gpui::test]`。

### 4.2 原生 release 真机亮度×回读

命令：

```powershell
$env:FIELD75_HID_BRIGHTNESS = "sweep"
.\field75-gpui\target\release\field75-gpui.exe
```

对每档只用 SetFunc 写 brightness，随后 GetFunc 复读、全强度 0xDD、0xDE 稳定回读并与应用预览模型比较。最终 release 实际运行（[`release-brightness-sweep.log`](verification/release-brightness-sweep.log)）：

| SetFunc → GetFunc | 应用预测增益 | 回读最大通道 | 264 通道不匹配 | 稳定 |
|---:|---:|---:|---:|---|
| 0 → 0 | 0/256 | 0 | 0 | true（连续2次） |
| 10 → 10 | 32/256 | 31 | 0 | true |
| 25 → 25 | 56/256 | 55 | 0 | true |
| 40 → 40 | 86/256 | 85 | 0 | true |
| 50 → 50 | 110/256 | 109 | 0 | true |
| 70 → 70 | 165/256 | 164 | 0 | true |
| 100 → 100 | 256/256 | 255 | 0 | true |

结束后 GetFunc 再读确认亮度100、mode1，与进入前一致。随后在亮度100运行原生 `FIELD75_HID_READBACK=test`：稳定 true，回读与发送的测试帧相同，增益 `256/256`、264通道0不匹配（[`release-readback-after-brightness.log`](verification/release-readback-after-brightness.log)）；Node 探针也推断256/256、0不匹配（[`probe-readback-brightness100.log`](verification/probe-readback-brightness100.log)）。这同时验证了先前“回读不总等于发送”的修正：它取决于键盘当前实际亮度，100档时可直接相等。

### 4.3 运行时线程联调

`FIELD75_HID_RUNTIME_PROBE=1` 启动与 GUI 相同的 Hub / 渲染 / 调度 / HID writer：

1. 初始读取 mode1、官方亮度100。
2. 应用自动以默认70开始输出 → GetFunc/回读路径确认 writer 写70。
3. 运行中把状态改33 → 写33。
4. 交还 → 恢复100，再外部 `FIELD75_HID_BRIGHTNESS=read` 确认。

最终 release 记录：[`release-runtime-brightness.log`](verification/release-runtime-brightness.log)。日志顺序：进入前 mode1/100 → 写70 → 写33 → 交还时恢复100 → released → 外部再读 mode1/100。验收后再次只读确认设备官方亮度为100。

## 5. 边界与注意

- **不再只是 RAM 写入**：正常实时灯效帧仍然只走 0xDD RAM；但亮度对齐后应用会写官方配置状态的一个 brightness 字节。交还 / 正常点停止会恢复进入前值；若进程被强杀、断电或崩溃，来不及恢复时该亮度字节可能保留为最后写入值（与官方调亮度一样属于配置状态）。当前测试进程均正常恢复。
- **预览不是光学仪器**：增益表来自 0xDE 回读（逻辑输出值），不含灯珠波长、键帽透光、色准、相机曝光等；实物观感仍可能不同。未实测的整数亮度档用相邻实测增益线性插值，只影响预览。
- **动态明暗 ≠ 用户全局亮度**：音频柱高、呼吸、事件叠层等仍是效果算法的一部分，发全强度基准帧时仍保留；只把用户滑块的全局亮度交给硬件。音频输出端的 gamma 曲线也仍保留，用于效果动态范围。
- **只控制当前模式的全局亮度**：不改其他模式保存的亮度，也不是每键独立亮度。
- 官方软件保存的逐键静态颜色表 / 内置效果模式没有复制到本应用；本应用仍是 PC 实时逐帧控色 + 官方全局亮度。
