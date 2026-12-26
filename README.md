# NuPhy Field75 HE Console

**NuPhy Field75 HE V2 的非官方 Windows 原生灯效控制台。**  
Rust + GPUI · 83 个独立灯位 · 逐帧 RGB 实时输出 · 任意 HSV / HEX / RGB 取色 · 音频 / 图片 / GIF / 屏幕 / 游戏事件联动 · 对齐官方全局亮度 · 真机颜色回读诊断。

> 本项目不是 NuPhy 官方产品，与 NuPhyIO 官方无关联。只针对 **Field75 HE V2，PID `0x6132`，固件 112 / NuPhyIO 2.2.9 协议** 做适配与真机验证。

![Field75 HE Console — HSV / HEX / RGB 任意取色器](docs/screenshots/picker-hsv.png)

## 下载

前往 [GitHub Releases](https://github.com/qingkong9579/nuphy-field75-he-console/releases/latest) 下载 Windows x64 便携版：

**`Field75HE-v0.2.0-windows-x64.zip`**

解压后直接运行 `Field75HE.exe`，无需安装。支持 Windows 11 x64。

- 不接键盘也能打开界面预览 / 配置场景；点右下角「开始输出」才连接并写灯。
- 首次使用屏幕视觉识别时会解压内置 OCR / 检测模型到可执行文件旁边。
- SHA-256 校验文件随 Release 资产提供。

更多截图：[HSV 取色器](docs/screenshots/picker-hsv.png) · [RGB 取色器](docs/screenshots/picker-rgb.png)

## 能做什么

| 模块 | 能力 |
|---|---|
| 逐键灯效 | 渐变、常亮、手绘；波浪、呼吸、彩虹、涟漪、星光 |
| 音乐律动 | 麦克风或系统声音（WASAPI loopback）→ 16 段 FFT / 节拍 / 连续响应；多种风格含律动频谱、中心扩散、烟花、星芒、三频灯砖、双束追光、霓虹像素、心形脉冲、同心声波、声浪双翼、闪电脉冲、四束激光、霓虹都市、节奏跑道、液态流光等 |
| 光影同步 | 图片 / GIF 映射到键盘、屏幕取色；CS2 / Dota2 / osu! / 三角洲行动等游戏事件叠层（默认关闭） |
| 颜色 | 16 个快色板 + 任意 HSV 滑条、RGB 滑条、HEX / RGB 十进制输入；手绘逐键上色 |
| 亮度 | 与官方对齐的全局亮度 0–100，写 `SetFunc` 亮度字节；预览按实测增益表模拟真机输出；交还时恢复进入前亮度 |
| 云端社区 | 公开社区静态 / GIF 灯光在线预览与导入（不登录，不修改 M HUB）；每张卡片把转换后的灯位配到**本机 Field75 HE V2 实体配列**上，生成逐键缩略图；GIF 页签按转换后的帧延迟做小窗轮播 |
| 关于与更新 | 第五分区展示版本、本机适配和项目链接；从 GitHub 公开 Release 检查正式更新，显示发布说明，下载 EXE 并校验大小 / SHA-256 / PE 头，确认后退出并替换重启（旧版保留 `.old` 备份） |
| 诊断 | `0xDE` 真机颜色回读、亮度 × 回读验收、原始 HID 探针、硬件亮度状态只读 / 恢复验证 |

## 当前版本重点：v0.2.0

- **云端预设 → 本机 Field75 缩略图**：社区每张卡片直接画你这把 Field75 HE V2 的 93 个实体键与 83 个可编程灯位，不再只是抽象色条；静态显示转换首帧，GIF 页签按每张预设自己的帧耗时轮播，离开云端页自动停。
- **关于与更新中心（05）**：显示当前版本、本机适配与项目链接；检查 GitHub 最新正式 Release，展示发布说明。更新 EXE 下载到 `.update` 暂存，校验大小、SHA-256 与 PE 头；确认后保留旧版 `.old` 备份、重启替换。匿名 API 限流会自动退回 Releases Feed。
- **布局修正**：G1–G4 四颗宏键统一到同一条纵向列，主键盘与云端缩略图同步生效；窄窗口中云端卡片帧数独立成行，不挤下载 / 导入按钮。
- **v0.1.0 已有能力**：任意 HSV / HEX / RGB 取色器；官方全局亮度对齐（真机 `0 / 10 / 25 / 40 / 50 / 70 / 100` 七档 × 264 通道与预览模型 **0 不匹配**）；`0xDE` 颜色回读诊断。

完整数据与实现：[取色器与亮度对齐](docs/color-and-brightness.md) · [回读验证](docs/readback-verification.md)

## 快速使用

1. 连接 Field75 HE V2（USB），启动 `Field75HE.exe`。
2. 左侧选灯效；右侧调颜色、亮度、速度等。展开「任意取色」可输入任意 RGB888 / HEX / HSV。
3. 点右下角「开始输出」接管灯光；点「交还键盘」停止实时写入并恢复进入前的官方亮度。未开始输出时只预览，不写键盘。
4. 需要无应用常驻时，可在「我的场景」保存本机场景，或使用「云端社区」导入公开预设。

截图中的亮度默认70：预览显示的是在该官方亮度下键盘预计会显示的输出，而发给键盘的仍是全强度基准帧。

## 协议与安全边界

- **逐帧灯效**：`0xDD` 写 RAM，88 槽 × RGB = 264 字节，56 字节一块，五块；每块等键盘回 `AA DD` ACK。应用没有通过 `0xDD` 写 Flash、RT、校准表或恢复出厂。
- **亮度**：唯一新增的配置写入是官方 `SetFunc (0x06)` 的 **1 个 brightness 字节**。连接时通过 `GetBase (0x04)` 读当前模式、`GetFunc (0x05)` 读原亮度；运行中按滑块写；正常停止 / 交还时写回原值并释放设备。
- **异常退出**：若强制结束进程、断电或崩溃，恢复步骤可能来不及执行，键盘可能保留最后的硬件亮度字节。这不影响固件或校准，可重新打开应用或在官方软件 / 键盘上调整亮度。
- **模式**：实测设备为 mode 1（Windows）。只改当前 mode 的亮度；不动其他模式或主灯状态里的速度 / 方向 / 颜色等字段。
- **无官方授权声明**：写入的是本机测试键盘；请自行确认设备与风险。诊断命令会临时修改 RAM 帧 / 亮度并尝试恢复，日常运行不需要这些环境变量。

## 从源码构建

```powershell
cd field75-gpui
cargo build --release
.\target\release\field75-gpui.exe
```

- Windows 11 x64，Rust **1.95+**（实测 cargo 1.100.1），MSVC Build Tools + Windows SDK（`rc.exe` 用于图标资源）。
- 首次构建从 crates.io 获取依赖，耗时取决于网络 / 缓存。
- 布局模型与视觉资产已内嵌：`field75-gpui/assets/layout-model.json`、`assets/onnx/`、`assets/vision/`。
- 普通 `cargo build` / `cargo test` 不访问键盘；真正 HID 验证只通过显式诊断入口触发。

测试：

```powershell
cargo test --manifest-path field75-gpui/Cargo.toml
cargo test --manifest-path field75-gpui/Cargo.toml --features snapshot
```

本机最终结果：普通套件 **72 passed, 2 ignored**；`snapshot` 套件 **81 passed, 2 ignored**。后者在真实 GPUI 测试窗口里模拟点击 / 拖动取色滑条、键入 HEX / RGB、端点路由与非法输入。

## 独立 Node 探针

`probe/` 提供无需编译 Rust 的只读 / 验证工具（`npm install` 或让 `node-hid` 可用）：

```powershell
node probe/readback.mjs                 # 只读当前 0xDE 颜色输出，不发写灯命令
node probe/readback.mjs --test          # 发一帧临时 0xDD RAM 测试帧后回读并推断当前增益
node probe/readback.mjs --raw           # 同时打印完整 273 B hex
```

`probe.mjs` 是只读基础探针；`w2.mjs` 是早期逐键写帧 / 产测研究脚本（有显式 `--yes` 守卫）。详见 [probe/README.md](probe/README.md)。

## 仓库结构

```text
field75-gpui/                 原生 Windows 应用（Rust + GPUI）
  src/color_picker.rs         HSV ↔ RGB / HEX / 通道解析
  src/engine.rs               渲染、音频效果、调度、HID、硬件亮度、回读
  src/main.rs                 GPUI 界面、取色器、场景、云社区、诊断入口
  assets/                     图标、布局模型、内嵌 ONNX 运行库与模型
probe/                        Node + node-hid 探针与 readback.mjs
docs/
  color-and-brightness.md     取色器 + 官方亮度对齐实现、26档实测、验收
  readback-verification.md    0xDE 协议 / 时序 / 初始增益实验
  color-granularity.md        NuPhyIO 与实时帧的颜色控制差异
  firmware-analysis-v112.md   官方固件静态分析（V112）
  led-index-map.md            灯序号 ↔ 物理键
  development-log.md          完整开发日志（历史记录，部分早期结论已修正）
  verification/               release 真机日志、亮度表、回读原始数据
  screenshots/                本版本截图
CHANGELOG.md
THIRD_PARTY_NOTICES.md
```

## 兼容性与限制

- 仅支持 **Field75 HE V2（PID 0x6132，固件112，NuPhyIO 2.2.9 EG 协议）**；不兼容 S4 世代键盘或其他型号。
- 83 个有效可寻址灯位，88 槽中另有 5 个空槽；G1–G8、Vol-、☀+ 无独立可编程 RGB。不要按“91 个独立物理灯”宣传或配置。
- 全局亮度是全键盘一组，不是每键独立亮度；每键颜色有 24-bit RGB，但无逐键独立调光通道、色温或光学校准。
- 预览的亮度增益表在已实测档位精确匹配回读；未采样百分比用相邻实测点线性插值近似，仅用于 UI 预览。
- 回读不是每帧遥测：一次五条请求，连续动画可能跨帧；正常输出循环不做逐帧回读。
- 游戏联动 / 屏幕视觉识别只在显式开启后采集，默认关闭；部分历史研究夹具与未发行模型的基准不随仓库分发。

## 声明

本项目为个人非官方工具。NuPhy、Field75 等名称 / 标识归其权利人；第三方组件与模型来源说明见 [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)。
