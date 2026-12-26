# Field75 HE Console · 原生应用

NuPhy Field75 HE V2 的非官方 Windows 灯效控制台。**Rust + GPUI** 原生桌面应用：在 PC 上实时计算 83 个可寻址灯位的颜色，通过 HID `0xDD` 写入键盘 RAM 帧缓冲；全局亮度走键盘官方 `SetFunc` 亮度字段。

> 本项目与 NuPhy / NuPhyIO 官方无关联。仅针对 **Field75 HE V2（VID `19F5` / PID `6132` / 固件 112 × NuPhyIO 2.2.9 协议）** 开发与真机验证。

![HSV / HEX / RGB 任意取色器与原生控制台](../docs/screenshots/picker-hsv.png)

## 功能

- **83 个独立灯位、每键 RGB888**：按真实布局绘制 93 个可见键帽，G1–G8、Vol-、☀+ 没有独立可编程 RGB；协议画布 88 槽（含 5 个空槽）。
- **静态灯效**：渐变（双色 + 0–360° 角度）、常亮、手绘（逐键涂色 / 右键擦除）。
- **动态灯效**：波浪、呼吸、彩虹、涟漪、星光。
- **音乐律动**：麦克风 / WASAPI 系统声音（loopback），16 段 FFT 频谱、节拍与连续响应；律动频谱、中心扩散、烟花盛放、星芒乐动及三频灯砖、双束追光、霓虹像素、心形脉冲、同心声波、声浪双翼、闪电脉冲、四束激光、霓虹都市、节奏跑道、液态流光等风格。
- **光影同步**：图片 / GIF 映射到 83 个灯位、主屏取色同步；CS2 / Dota2 / osu! / 三角洲行动等游戏事件叠层（默认关闭，只有启用后才采集）。
- **任意取色器**：保留 16 个快选色板；新增 HSV 三滑条、RGB 三滑条、HEX / RGB 十进制文本输入，写入当前渐变端点、中心扩散调色槽或单色效果 / 手绘画笔。
- **官方全局亮度 0–100**：全强度基准帧发给键盘，亮度由官方 `SetFunc (0x06)` 主灯状态字节控制；预览用 V112 实测增益表模拟真实输出；停止 / 交还时恢复进入输出前的官方亮度。
- **本地场景与云端社区**：最多 6 个本地场景（`scenes.json`）；迈从公开社区静态 / GIF 灯光预设在线预览、导入（不登录、不修改 M HUB）。社区卡片直接画 **Field75 HE V2 的完整 93 键实体缩略图**：83 个可编程灯位按转换后的当前帧逐键着色，G1–G8 / Vol- / ☀+ 保持无独立 RGB 的实物样式；GIF 灯效页签按转换后的各帧延迟轮播，离开云端页自动停止刷新。
- **灵感工坊（第 05 分区）**：文字配方 → 静态逐键或 24 帧循环；顶部 AI 服务配置默认收起，可选本机 Magpie / DeepSeek / Qwen / Kimi / 智谱 / 硅基流动 / OpenAI / Anthropic / Gemini / OpenRouter / 本机 Ollama / 自定义，Magpie 默认 `127.0.0.1:3425/v1` 免 Key；密钥遮罩输入并 DPAPI 加密保存，动态获取可用模型后在可输入筛选的下拉框点选，**保存配置后才会生效**；云端种子保留几何做色相 / 明暗 / 速度 / 余晖变奏；音乐质感画像用亮度、平坦度、能量、低频与节拍，经 150 帧（约 5 秒）稳定窗后推荐特效配色，应用时不改动当前全局亮度。不执行模型代码，不传音频，不改原云端预设，详见 [docs/creative-studio.md](../docs/creative-studio.md)。
- **关于与应用更新（第 06 分区，固定在左侧菜单最下方）**：显示当前语义版本、设备适配摘要、GitHub 源码 / Releases / Issues 入口；自动或手动检查最新稳定 Release，显示精简发布说明。更新包下载到程序旁的 `.update`，依次校验字节数、SHA-256 与 PE 头；用户确认后由隐藏安装助手在旧进程退出后替换 EXE、保留 `.old` 备份并重新启动。实时灯效输出中会先要求交还键盘；更新失败不改动旧版。
- **真机颜色回读诊断**：`0xDE LedSyncUpload` 读回 273 B（91 逻辑灯位），校验每块回包的命令、地址、长度与校验和，可与已发送测试帧对照。

![RGB 滑条页签](../docs/screenshots/picker-rgb.png)

## 下载与运行

Release 提供 Windows x64 便携版：解压后直接运行 `Field75HE.exe`，无需安装。

- Windows 11 x64；需要可用的 USB HID 配置接口。
- 不插键盘也能打开预览 / 配置场景；点「开始输出」后才连接并写灯。
- 场景、收藏与云端预览缓存写在程序旁边或用户数据目录；首次用屏幕视觉识别时会在 exe 同目录释放内嵌 ONNX Runtime 与模型。

## 安全边界

- **实时灯效帧**：`0xDD` 整帧写 RAM，每灯 3 字节 R/G/B，88 槽共 264 字节，56 字节一块、每块等 `AA DD` ACK。不改逐键配置表、不写 RT / 校准 / 恢复出厂。
- **亮度**：唯一新增的配置写入是官方 `SetFunc (0x06)` 的 **1 个亮度字节**（`当前模式 × 64 + 9`，0–100）。应用只借这一字节，交还 / 正常停止输出时写回进入前值。若进程被强杀或断电，来不及恢复时键盘可能保留最后亮度值。
- **模式**：当前工作模式从 `GetBase` 读取；本机为 mode1 Windows。不修改其他模式。
- **回读诊断**（`FIELD75_HID_READBACK=test` / `FIELD75_HID_BRIGHTNESS=sweep`）是独立命令：会临时写 RAM 测试帧或逐个亮度档，验收结束恢复进入前亮度。日常使用不需要运行。
- 本项目不是官方软件；硬件配置写入请自行判断并保留恢复手段。

## 从源码构建

环境：Windows 11 x64、Rust **1.95+**（实测 rustc/cargo 1.100.1）、MSVC Build Tools + Windows SDK（`rc.exe` 用于应用图标）。首次构建需从 crates.io 解析依赖。

```powershell
cd field75-gpui
cargo build --release
.\target\release\field75-gpui.exe
```

应用自带布局模型与运行所需素材：`assets/layout-model.json`、`assets/onnx/`、`assets/vision/` 均内嵌进二进制。字体使用系统 / GPUI 字体栈。

调试构建：

```powershell
cargo run --manifest-path field75-gpui/Cargo.toml
```

## 操作速览

1. 左侧选择灯效；右侧「颜色」区点快色板，或展开「任意取色 / HSV · HEX · RGB」自定义任意颜色。
2. 「参数」调全局亮度、动画速度、帧率等；亮度是**官方硬件全局亮度**，不是每键独立亮度。
3. 右下角「开始输出 / 交还键盘」。未开始输出时只做本地预览，不写键盘。
4. 场景栏可保存 / 载入最多 6 个场景；可在「云端社区」预览和导入公开预设。

## 诊断入口

均为环境变量，在 PowerShell 中设置后直接运行 exe（不带这些变量即正常 GUI）：

| 变量 | 作用 |
|---|---|
| `FIELD75_HID_READBACK=1` | 只读 `0xDE` 当前颜色输出（273 B），打印摘要与 raw hex，不写灯 |
| `FIELD75_HID_READBACK=test` | 发一帧临时 `0xDD` RAM 测试帧，稳定回读并推断当前线性增益；在亮度100时回读应与发送相同 |
| `FIELD75_HID_BRIGHTNESS=read` | 只读当前工作模式与官方亮度字节 |
| `FIELD75_HID_BRIGHTNESS=sweep` | 依次验证 `0/10/25/40/50/70/100`：SetFunc → GetFunc → 全强度帧 → 0xDE 回读 → 与预览模型比较；结束恢复进入前亮度 |
| `FIELD75_HID_BRIGHTNESS=<0..100>` | 只验证单个亮度档，结束恢复 |
| `FIELD75_HID_RUNTIME_PROBE=1` | 无 GUI：启动真实写入线程，自动 70% → 33% → 交还，打印每次硬件亮度与恢复结果 |
| `FIELD75_HID_PROBE=1` | 只枚举 NuPhy HID 接口 |
| `FIELD75_DEMO=1` | 合成音频，方便没有采集设备时预览音频灯效 |
| `FIELD75_COLOR_PICKER=1` / `=rgb` | 启动即展开任意取色器（HSV / RGB 页签），用于截图或 UI 排查 |
| `FIELD75_GAME_ENABLED=1` | 显式启用游戏联动采集（默认关闭） |

`0xDE` 回读不是光谱仪：它返回键盘机内处理后的数字 RGB 输出，受当前实际全局亮度影响。亮度100时实测 `G=256`；亮度40时 `G=86`。完整表与验收见 [取色器与亮度对齐](../docs/color-and-brightness.md)。

## 测试

```powershell
cargo test --manifest-path field75-gpui/Cargo.toml
cargo test --manifest-path field75-gpui/Cargo.toml --features snapshot
```

- 普通套件：纯逻辑、颜色转换、渲染 / 调光模型、协议回包校验、硬件亮度请求布局等。
- `snapshot`：增加真实 GPUI 测试窗口的点击、拖动与输入测试（包括 HSV / RGB 滑条、真实键入 HEX / RGB、非法输入、端点路由；AI 配置仅保存后生效、模型下拉 Escape / 外部输入框收起、创作应用保留亮度等）。
- 少数 `#[ignore]` 基准 / `ocr_model_bench` 与可选本地研究夹具不会随仓库分发；缺失时对应回归测试自动跳过。真正写 HID 的验收由显式诊断入口执行，普通测试不会改你的键盘。

## 目录

- `field75-gpui/`：可构建的原生应用。
  - `src/engine.rs`：渲染器、音频效果、调度、HID `0xDD`/`0xDE`、官方亮度字段、预览模拟。
  - `src/main.rs`：GPUI 界面、取色器、场景、云端页、灵感工坊与 AI 配置、诊断入口。
  - `src/creative.rs`：本地配方 / 帧生成、AI 协议与 Base URL 校验、云端种子变奏、音乐推荐与 150 帧稳定窗。
  - `src/color_picker.rs`：HSV ↔ RGB、HEX / 通道解析。
  - `src/preset_preview.rs`：云端预设缩略图选帧（静态首帧 / GIF 逐帧延迟循环）与逐键配色。
  - `src/audio.rs` `media.rs` `screen.rs` `games.rs` `vision.rs` `mhub.rs` `model.rs`。
- `probe/`：独立 Node + node-hid 只读 / 验证探针（`readback.mjs` 为颜色回读）。
- `docs/`：架构与验收记录、固件 / 协议分析、截图。
- `CHANGELOG.md` / `THIRD_PARTY_NOTICES.md`。

更详细资料：

- [取色器与官方亮度对齐：实现与真机验收](../docs/color-and-brightness.md)
- [真机颜色回读：0xDE 协议、时序与增益](../docs/readback-verification.md)
- [颜色控制粒度：官方 NuPhyIO vs 实时帧](../docs/color-granularity.md)
- [V112 固件静态分析](../docs/firmware-analysis-v112.md)
- [灯位索引表](../docs/led-index-map.md)
- [完整开发日志（历史记录）](../docs/development-log.md)
