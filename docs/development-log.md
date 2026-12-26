# Field75 HE V2 · 灯效控制台（Rust + GPUI Kit）

> **公开发布说明**：这是开发过程中的完整工程日志，按时间保留当时的测量与判断；部分早期结论后来被修正，以根 [README](../README.md) 和 [取色器与亮度对齐](color-and-brightness.md) 为准。文中 `../evidence/`、`../rea-color/` 等是本地研究临时目录，未全部随仓库分发。

NuPhy Field75 HE V2 的**非官方**本地灯效控制台，原生 Windows 桌面版。
用 Rust 重写了 `client/` 那套 Node + 浏览器 的实现，界面沿用同一套「01 静默仪器」设计语言。

参考项目：[Ray-lea/Argus](https://github.com/Ray-lea/Argus)（现代 Windows 任务管理器）——
借的是它的**分层方式**（数据模型 / 服务 / 视图三层，UI 用 GPUI，平台相关代码收敛在一处），
不是它的代码：Argus 用 `gpui-kit 0.12 + gpui-pre 0.3.15`，这里用当前版本 `gpui-kit 1.0.0`。

![渐变主界面](../evidence/native-light.png)

## 正式使用版（无控制台窗口）

- release 构建启用 Windows GUI 子系统：`main.rs` 顶部 `#![cfg_attr(all(windows, not(debug_assertions), not(test)), windows_subsystem = "windows")]`；生成的 PE `Subsystem = 2 (WINDOWS_GUI)`，双击启动只有 GPUI 主窗口，不再带后面的黑色命令提示符窗口。
- debug 构建与 `cargo test`（含 `--release` 测试）仍保留控制台子系统，方便 `--nocapture`、探针和排查；环境变量探针（如 `FIELD75_FOREGROUND_PROBE=1`、`FIELD75_CLOUD_PROBE=1`）在 release 正式版中重定向/管道调用仍能正常输出。
- 可分发目录：[`dist/Field75HE/`](../dist/Field75HE/) 内含 `Field75HE.exe`（与 `target/release/field75-gpui.exe` 同一 GUI release 构建）及 `scenes.json`。整个目录可拷贝到任意位置便携运行；`mhub-favorites.json`、`mhub-cloud/` 等用户数据会在 exe 同目录按需生成。正式版不依赖安装器或管理员权限。

## 云端社区（2026-12-25 新增 · 第四页）

![云端社区 · 静态灯光](../evidence/native-cloud-static.png)

原生客户端新增 **04 云端社区 / CLOUD** 页：运行时从迈从 M HUB 自己使用的公开列表接口动态读取社区灯光预设，不需要启动 M HUB、不需要登录、不带 cookie/token，只处理灯光类目。实现集中在 [`src/mhub.rs`](src/mhub.rs)（网络 / 解压 / 映射 / GIF 写出 / 自检）与 `src/main.rs` 的 `Page::Cloud` / `CloudUi`。

- **侧栏数据源**：`Ace 75 / G75 V2 / GT 75 / Jet 75` 四个 75% 配列；`静态灯光 1002 / GIF 灯效 1003` 两类。切换型号或类目立即清空旧结果并从第 1 页重新读取。
- **列表**：每次 24 条，按云端热门（`sort=2`），可点底部「加载更多」翻页；卡片显示云端 ID、标题、作者、下载/赞/藏、类型、帧数与时长、三色预览色块。加载 / 错误状态在状态行与列表空白区可见，失败不会清掉已经取回的结果。
- **预览**：点「预览」在该机型上即时解码转换 → 应用为当前灯效（不写 `scenes.json`）→ 跳到「灯效」页看键盘预览；回到云端页当前卡片显示「预览中」。
- **导入**：点「导入」把静态 preset 写为 `effect:"paint"` 的 88 槽 `custom` 场景；GIF preset 写为 `effect:"image"` 场景，生成的本地 GIF 放在原生 exe 同目录的 `mhub-cloud/mchose-<category2>-<id>.gif`。场景数据带可选 `cloud_id`（旧文件缺省按 None 读入）：同一云端 ID 再次导入是原位更新；没有 `cloud_id` 的旧批处理场景只在「同名且 88 色完全一致（静态）」或「素材文件名就是该 ID 的 GIF」时认回。云端标题大量重复（例如 Ace 75 有多条「爱心」「渐变粉」），同名但不同 ID 现在另存为 `基础名 · #ID`，绝不互相覆盖；已导入的卡片按钮显示「更新」。新场景沿用应用既有规则（超过 6 条丢弃最旧一条，toast 明确提示并带云端 ID/作者）。
- **GIF 转换**：与 `mhub-presets` 离线工具同一套规则——320×240 的灯位 Voronoi 色块、逐帧独立精确调色板（不经过有损 NeuQuant）、每帧 ≤240、延时归一到 10ms 且 20–2000ms；超过 240 帧按总时长等分重采样。GIF 用 `gif` crate 写出后再走**原生 `media::load_media` + `media::sample_frame` 逐帧逐灯自检**，任一灯位偏差就删掉素材并报错，不写坏场景。
- **线程模型**：`std::thread` 后台抓取 + 解码 + 预览色，`mpsc::channel` 回传；`Render::render` 开头 `try_recv` 非阻塞轮询，加载期间靠 `request_animation_frame` 驱动；不阻塞 UI 线程。网络超时 20s，错误转成中文提示。
- **搜索与本地收藏**：云端页工具栏加单行搜索框（gpui-base `InputState`，支持中文 IME/粘贴/退格/Escape 清空；非组字输入 420ms 防抖，组字期间不查）；请求体 `keyword` 走公开接口过滤，清空恢复。每张卡片「♡ 收藏/♥ 已收藏」把完整原始条目写入 exe 同目录 `mhub-favorites.json`（最多 200 条、仅本机、不登录不上传）；点工具栏「收藏 N」进入本地收藏视图，后台解码收藏卡片，支持按标题/作者/型号/ID 本地筛选，离线可预览/导入。
- **环境变量（调试）**：`FIELD75_EFFECT=cloud` 或 `FIELD75_CLOUD_PAGE=1` 启动即打开云端页；音频新风格用 `FIELD75_EFFECT=bass_tiles|spotlights|neon_matrix` 等（见第三、四轮）；`FIELD75_CLOUD_MODEL="G75 V2"`、`FIELD75_CLOUD_KIND=gif` 指定初始筛选；`FIELD75_CLOUD_PROBE=1` 走无窗口探针（实时抓 3 条并打印解码结果；`FIELD75_CLOUD_KEYWORD=爱心` 可验搜索，再加 `FIELD75_CLOUD_PROBE_WRITE=<目录>` 会实际写出/自检 GIF 后退出）；`FIELD75_FOREGROUND_PROBE=1` 打印当前前台 exe 名；`FIELD75_AUTO_SWITCH=1` 启动即打开自动切换；`FIELD75_FOREGROUND_HOLD_MS` / `FIELD75_FOREGROUND_POLL_MS` 可调前台稳定期/轮询。
- **依赖**：新增 `ureq 2.12`（rustls）、`flate2`、`base64`、`gif 0.14`。`Cargo.toml` 的 dev profile 对 `ring` 关闭调试信息，避开 MSVC `/Z7` 的 D8050（与 hidapi 相同处理，不影响 release）。
- **验证**：`cargo test --release` 59 passed + 2 ignored；`cargo test --features snapshot`（debug）67 passed + 2 ignored。新增回归：`mhub::tests::selected_fixtures_match_python_reference_library`（56 条参考库逐条对比标题/作者/帧数/总时长/未映射统计/静态 88 色）、`mhub::tests::malformed_real_presets_are_contained`、`ui_tests::cloud_cards_import_preview_and_scene_file_offline`（预览不写场景、旧版场景认回、同名不同 ID 分存、GIF 二次导入覆盖素材、88 色/延时自检）。真实网络探针实测静态/GIF 各约 0.2–0.5s；最新快照见 [`evidence/native-cloud-static.png`](../evidence/native-cloud-static.png) / [`evidence/native-cloud-gif.png`](../evidence/native-cloud-gif.png)。

### 2026-12-25 复查修复的隐藏问题

- **同名不同预设互相覆盖（高）**：社区同一型号同名但不同 ID/颜色的预设很多；原先按 `name` 更新会悄悄覆盖。改用 `Scene.cloud_id`（可选、兼容旧场景）+ 旧版识别，同名不同 ID 自动 ` · #ID` 区分；卡片「更新/导入」状态按真实 ID 判断，不再看名字。
- **GIF 写失败会删掉旧素材（高）**：原先直接覆盖最终文件后再自检，失败时删除最终路径，可能让已保存场景丢失素材。现改为写 `*.tmp.gif` → 原生逐帧逐灯 + 延时 + 总时长自检 → 再替换最终文件；任何失败只清临时文件，旧素材不受影响。
- **真实数据中的异常预设（中）**：保存的 546 条去重样本里，有 7 条 Jet75 旧版「128 个 hex 字符串数组」静态格式，当前无法确定索引布局，明确标记为不可用并显示原因，不再误当有效预设；只有侧灯/无键盘映射的预设也标记不可用，不产生假全黑场景；直接空帧的静态仍按云端原样作全熄灭。
- **响应体 / 取消 / 分页边界（中）**：公开接口响应加 32MiB 上限（防止无界读入）；切换筛选/刷新会通知旧后台线程在解帧循环中尽快取消，避免连点堆积多个解码线程；追加页返回空列表时标记已到末尾，不会在去重/下架导致 `loaded < total` 时无限点「加载更多」。
- **远端文本与 UI 性能（中）**：标题/作者/型号清理换行、控制符、零宽和双向控制符并限制长度；作者支持 `content.createName` 回退。卡片后台解码好的 `Draft` 直接复用，预览/导入不再在 UI 线程重新解 ZIP/解帧；按钮闭包只捕获数字 ID，不再每帧深拷贝整条含压缩载荷的 `CloudItem`。
- **仍存在的小限制**：上述 7 条 Jet75 旧版索引数组预设暂不支持；删除/替换场景不会立即清理 `mhub-cloud` 中不再引用的 GIF（文件较小，后续导入不会复用错误 ID 的素材）；迁移安装目录后已有 GIF 场景需重新导入（`media_path` 为绝对路径，沿用既有图片场景行为）。
> 只读公开社区列表；导入预设的原始云端 ID、标题、作者、下载数在导入提示与云端卡片可见。GIF 预览/导入会在 exe 旁 `mhub-cloud` 生成素材，移动安装目录后请在界面重新预览/导入。未对真机写灯测试（`FIELD75_AUTOSTART` 未开启，只做 UI/文件读写验证）。

### 2026-12-25 第二轮：云页搜索/收藏 + 自动切场景 + HID 所有权

- **云页搜索**：工具栏 `cloud-search` 单行输入框接 `gpui_base::input::InputState`（需要 `gpui_kit::init` 初始化 base），订阅 `Change/PressEnter/Blur`；非组字输入 420ms 防抖后把 `keyword` 交给 `mhub::load_feed_query`，请求仍带 `model/category2/page/size` 与取消标记。组字中的 Change 不查询，退格/Escape 清空会同步取消防抖，空关键词不重复请求。
- **本地收藏**：`mhub::CloudFavorite { kind, item }` 用 serde JSON 保存到 `scene_path.with_file_name("mhub-favorites.json")`；包含原始压缩载荷与元数据，离线可重解码预览/导入。最多 200 条；工具栏收藏按钮切到本地收藏视图后由后台线程逐条 `mhub::build_card`，搜索框在该视图内按标题/作者/型号/ID 本地匹配，不访问网络。支持取消收藏立即更新列表和文件；写盘失败不改内存。注意收藏完整载荷会随 GIF 体积增长，仅保存在本机。
- **前台应用监视（`src/foreground.rs`）**：常驻线程每 200ms 读前台窗口 PID 的 exe basename（`QueryFullProcessImageNameW`，管理员权限进程退回 Toolhelp32 按 PID 查名）；同一外部应用稳定 650ms 才提交，忽略 `field75-gpui.exe` 自己（回到控制台改设置不会误判离开）。只保存小写 exe 名和最近 8 个，不记录窗口标题/按键/内容。
- **自动切场景**：`Scene` 增可选 `auto_apps: Vec<String>`（旧 JSON 缺省空，手动保存/覆盖保留旧绑定，云端更新同 ID 也保留；手动覆盖保留 `cloud_id`）。inspector「我的场景」新增「自动切换」面板、最近前台应用胶囊、每个场景的绑定/解绑；绑定写入 `scenes.json`；一个 exe 只绑定一个场景。开启后后台任务每 200ms 对齐监视线程：进入绑定应用套用场景并保存进入前快照；直接切到另一绑定应用保留最初快照；离开到未绑定/空应用时，若灯效设置指纹未变则恢复快照（含媒体/音频/页面/上次效果记忆）；若用户手动改过任何灯效设置则保留手动修改。关闭自动切换也按同规则恢复。不改变当前 `running`/HID 接管状态。
- **HID 所有权/generation（`engine.rs`）**：新增 `LightingPhase { Local, Acquiring, Sync, Releasing, Failed }`、`LightingOwnershipStatus { phase, generation, owner, last_error, transitions }` 与 Hub 方法 `set_output_running/set_game_enabled/select_game_source/push_game_event_for`。输出起停、游戏总开关/来源切换都会推进 generation 并清旧叠层；引擎线程每轮捕获 generation，渲染后若已变化则整帧丢弃、不写 HID；设备打开成功进入 Sync、失败进入 Failed/保留错误、停止时 Releasing→Local。游戏/视觉/GSI/tosu 捕获 generation 后推送事件，跨代次自动丢弃（push 时持有 ownership 锁直到写完叠层，避免与关闭/切换竞态）。界面底栏与设备区显示阶段/owner/gen。未持有设备时仍不写 HID；`AUTO_SWITCH` 只切灯效配置，不自动开始/停止输出。
- **验证**：`cargo test --release` 59 passed + 2 ignored；`cargo test --features snapshot`（debug）67 passed + 2 ignored。新增 `engine::tests::ownership_generation_rejects_stale_events_and_tracks_phases`、`foreground::tests::*`、`ui_tests::cloud_search_input_handles_typing_backspace_and_escape`（真实键入 love/退格/Escape）、`cloud_favorites_persist_and_search_locally`（落盘、后台解码、防抖/组字、本地筛选、取消收藏）、`auto_switch_restores_scene_and_respects_manual_override`（多绑定保留初始快照、离开恢复、手动修改保留、关闭恢复、绑定/解绑读写）。
  
自动切换面板快照：[`evidence/native-auto-switch.png`](../evidence/native-auto-switch.png)；云页新搜索/收藏工具栏见上方两张最新 `native-cloud-*.png`。

### 2026-12-25 第三轮：迈从式音乐律动语义层 + 升级四种 + 新增三种

> 学习自 M HUB 公开前端：14 段频谱 / 2 秒相对音量 / 连续节拍通量 / 共享运动时钟 / 三频矩阵、舞台追光、霓虹矩阵等风格；本客户端保留自己的 32 段 FFT 与界面参数，不照搬其代码或素材。

- **音频语义层（`audio.rs`）**：`AudioFrame` 在原有 `bands[32] / level / bass / beat` 之外新增 `energy`（AGC 后频谱均值）、`activity_energy`（AGC 前、相邻平滑的活动能量，×8 映射）、`expansion_level`（最近 2 秒时域 RMS 的 min-max 相对起伏）、`beat_strength`（活动能量正向通量×6.4，按 60fps 的 `.82/.58` 等价换算到 dt 并快升慢落）。`active` 继续表示采集流持续产出帧（静音不变成 false，避免误重启音频源）；新增 `music_active`：活动能量超过 0.001 后刷新，5 秒静默自动 false；渲染器用 `!music_active` 进入白光待命，静默后回到待命而采集流不打断。
- **共享运动时钟（`engine.rs::MusicMotion`）**：所有音频风格统一消费 `active/energy/response/beat/impact/pulse/speed_factor/animation_time_ms/flow_travel/ripple_travel/star_rotation/expansion_scale`；`impact=max(beat×1.55, response^1.8)`（限 0..1），780ms 为弧度时间常数；能量和拍点越高，流动/旋转越快。速度滑块 0.2–4.0 直接缩放时间轴（默认 1.0 对应 M HUB 中档）。
- **升级现有四效果**：律动频谱保持时间无关的硬边柱+亮帽（色彩回归锁仍通过）；中心扩散改为响应半径（2 秒相对音量决定覆盖范围）+ `ripple_travel` 向外行进环 + 外沿前缘高光 + 4 色板沿归一化半径稳定铺设；烟花盛放接入连续节拍上升沿/冲击与响应控制环速、亮度和衰减；星芒乐动加响应长度、能量/节拍旋转、八瓣主星芒+反向次瓣+旋转光环。
- **新增三种风格**（`EffectKind` 序列化为 `bass_tiles / spotlights / neon_matrix`，旧场景不受影响；颜色区 `uses_gradient`、参数区灵敏度/节拍/速度、场景缩略色块、自动切换/云导入路径均已接线）：
  - **三频灯砖 `bass_tiles`**（默认橙红 `#FF4D1F` → 亮蓝 `#18C8FF`）：8 列×3 行灯砖，三行分别读低频前 8 段 / 中频 8..20 / 高频 20..32；每行电平决定亮度，扫描头每 260ms 走一列，碰撞到拍点时按行增益。
  - **双束追光 `spotlights`**（默认冷蓝 `#4F7DFF` → 暖金 `#FFD15C`）：两束倒锥形追光从顶部两侧按 720ms 相位摇摆，bass 推宽/推动，底端铺椭圆地面光斑；两束用标量合成并取主光束色相，避免互补色相加变灰；拍点提亮。
  - **霓虹像素 `neon_matrix`**（默认青绿 `#00E5B8` → 霓虹紫 `#FF2BD6`）：18×12 灯格，按流相位纵向滚动，每格确定性闪烁相位，亮格取对应列频段电平+能量/拍点，暗格留余辉、格间保留硬边暗缝。
- **调试与监看**：`FIELD75_EFFECT=bass_tiles|spotlights|neon_matrix` 可启动直达（配合 `FIELD75_DEMO=1` 看演示律动）；音乐页「音频监视」追加 `RESP`（相对响应）与 `BEAT` 连续强度百分比。
- **验证**：`cargo test --release` 59 passed + 2 ignored；`cargo test --features snapshot`（debug）67 passed + 2 ignored。新增 `audio::tests::semantic_signals_track_relative_volume_beat_strength_and_silence`、`engine::tests::music_motion_consumes_semantic_audio_signals`、`radial_spread_radius_follows_relative_volume_response`、`bass_tiles_reads_low_mid_high_into_three_rows`、`spotlights_and_neon_react_to_beat_and_time`、`ui_tests::added_music_styles_are_selectable_with_controls`；demo 亮度回归包含全部 7 种音频效果（平均亮灯 87–139 / 峰值 211–231）。快照：[三频灯砖](../evidence/music-bass_tiles.png)、[双束追光](../evidence/music-spotlights.png)、[霓虹像素](../evidence/music-neon_matrix.png)、[升级后的中心扩散](../evidence/music-radial_spread.png)。
- **第三轮当时的边界**：先落地 3 个新风格 + 升级 4 个；第四轮已把 M HUB 当前放行的 14 个风格全部补齐（见下），仍未移植舞台幕布/迪斯科球/偶像舞蹈等未放行储备，也未验证真机写灯。

### 2026-12-25 第四轮：M HUB 放行的 14 个音乐风格全部补齐

- **覆盖对照（M HUB 放行 key → 本客户端 `EffectKind` / 序列化键 / UI 名称）**：

| M HUB 风格 | 本客户端枚举 | 序列化键 | 音乐页名称 |
|---|---|---|---|
| `spectrum` | `RhythmSpectrum` | `rhythm_spectrum`（旧别名 `bars`） | 律动频谱 |
| `expand` | `RadialSpread` | `radial_spread`（旧别名 `spectrum`） | 中心扩散 |
| `heart` | `HeartPulse` | `heart_pulse`（启动别名 `heart`） | 心形脉冲 |
| `star` | `StarlightPulse` | `starlight_pulse`（旧别名 `pulse`；保留花瓣数/速度可调） | 星芒乐动 |
| `ripple` | `ConcentricRipple` | `concentric_ripple` | 同心声波 |
| `wings` | `SoundWings` | `sound_wings`（启动别名 `wings`） | 声浪双翼 |
| `lightning` | `LightningBolt` | `lightning_bolt`（启动别名 `lightning`） | 闪电脉冲 |
| `lasers` | `LaserBeams` | `laser_beams`（启动别名 `lasers`） | 四束激光 |
| `neon-matrix` | `NeonMatrix` | `neon_matrix` | 霓虹像素 |
| `neon-city` | `NeonCity` | `neon_city` | 霓虹都市 |
| `rhythm-runway` | `RhythmRunway` | `rhythm_runway` | 节奏跑道 |
| `liquid-metal` | `LiquidMetal` | `liquid_metal` | 液态流光 |
| `spotlights` | `Spotlights` | `spotlights` | 双束追光 |
| `bass-tiles` | `BassTiles` | `bass_tiles` | 三频灯砖 |

  另有不在放行白名单的 `FireworkBurst`（烟花盛放，升级后的旧 Hive 效果）与原有非音频 `Ripple`（涟漪）；音乐页共 15 个音频风格可选；旧的 `scenes.json` 枚举与别名全部兼容。

- **新补齐的 8 个风格都接到 `MusicMotion` / `MusicSampleRuntime` 语义（`vb` 灵敏度门限后频段、双色渐变、灵敏度/节拍/速度参数）**：
  - **心形脉冲 `HeartPulse`**（`#FF2459 → #FF9AD2`）：两段 129 点三次 Bézier 轮廓 + 点在多边形内判定；缩放 `0.5 + (f - f(1-f)·0.4·(1-pulse))·0.82`（`f=max(response, beat·0.95)`），以 `(0,30)` 为心、半径 48 做径向渐变，鼓点/相对音量推大心形。
  - **同心声波 `ConcentricRipple`**（`#18D9FF → #7C5CFF`）：`phase=mod(k·3.4 - ripple_travel,1)`，环宽 `0.042+0.046·response+0.034·impact`，中心亮斑与多圈细环分开计算；按 `k+travel·0.125` 取渐变。
  - **声浪双翼 `SoundWings`**（`#00F5C8 → #FF4FD8`）：两条关于 x 轴对称的 `±sin(x·2.2π-T)·amp` 曲线，`amp=0.28+0.25·response+0.22·impact`，线宽随响应/冲击增大；上下对称并测试锁住。
  - **闪电脉冲 `LightningBolt`**（`#FFF24F → #7A5CFF`）：三层正弦 19/47/91 组成主闪，第二层 13 频超低频错位分叉；按 88 灯位离散采样把线宽加宽到约 `0.044+0.072·impact`，核心提白、`impact` 推宽度/亮度，时间相位 260ms 步进。
  - **四束激光 `LaserBeams`**（`#FF2D55 → #2DE6FF`）：角度 `[0.42,-0.58,1.04,-1.16]`，各以 `sin(T·0.45+i·1.7)·0.22` 摆动、`sin(T+i·1.43)·0.205` 平移；逐灯取最近光束并按其索引+`flow_travel` 取色。
  - **霓虹都市 `NeonCity`**（`#1E90FF → #FF3DBE`）：18 列楼高 `0.16 + 频段电平·0.56 + impact·0.16 + 固定错落`；楼体暗光、窗格按 `mod(inside·8+flow_travel·1.6,1)` 滚动，窗格白热提亮，天空全灭形成清晰剪影。
  - **节奏跑道 `RhythmRunway`**（`#FFB000 → #FF2BD6`）：`v<=0.22` 为远景地平线柔光；下方按深度展开 13 条透视射线（`0.5+r·0.13·depth`）与 7 道沿 `flow_travel` 向前滚动的光条，射线与光条取较亮者后叠暗地面余辉，非光束区域熄灭。
  - **液态流光 `LiquidMetal`**（`#3B8CFF → #B366FF`）：7 颗光球用周期 `780+37i` / `920+29i` 的 sin/cos 游走，bass/mid 扩大轨迹，半径读 `band_at(i/6)`；取最强场强 `best^1.15·(0.72+0.48·impact)`，高光 `best^4` 向白提亮模拟金属反射，场外保持黑。
- **验证与视觉调整**：`cargo test --release` 59 passed + 2 ignored；`cargo test --features snapshot`（debug）67 passed + 2 ignored。新增 `engine::tests::heart_grows_with_response_and_ripple_moves_with_impact`、`wings_lightning_lasers_city_runway_and_metal_are_dynamic_and_reactive`（后者含双翼镜像锁）；demo 亮度回归扩到 15 个音频风格（平均亮灯 87–194，峰值 198–231）；UI 导航测试逐个点击 `nav-12..nav-22` 验证 11 个新风格可选并显示双色/灵敏度/节拍/速度。截图：[心形脉冲](../evidence/music-heart_pulse.png)、[同心声波](../evidence/music-concentric_ripple.png)、[声浪双翼](../evidence/music-sound_wings.png)、[闪电脉冲](../evidence/music-lightning_bolt.png)、[四束激光](../evidence/music-laser_beams.png)、[霓虹都市](../evidence/music-neon_city.png)、[节奏跑道](../evidence/music-rhythm_runway.png)、[液态流光](../evidence/music-liquid_metal.png)。
- **实现边界**：以 M HUB 公开前端源码的几何/动力学公式为依据，在 88 个物理灯位坐标上重新采样；为适配离散灯位调宽了细线/细环，并只保留当前放行的 14 个风格，不包含未放行的储备风格。音色/亮度均为本客户端调校，未在真机写灯验证。

### 2026-12-25 第六轮：输出调度工程（参考 M HUB 每设备输出队列）

- **线程拆分**：`engine::spawn_engine` 现在启动两条线程：渲染线程只负责预览渲染、屏幕采样、游戏叠层与提交最新帧；`field75-output` 写入线程唯一持有 HID 设备句柄、负责打开/重连/降速/交还和实际写帧。写入慢或设备忙时不会阻塞预览/音频渲染，也不会积压旧帧。
- **`OutputScheduler`（单设备输出调度器）**：
  - **latest-wins 单槽 pending**：渲染线程提交新帧时覆盖尚未发送的旧帧，只保留最新；统计 `replaced`。写入线程完成一帧写入后立刻取当前最新 pending，不按 FIFO 补发旧帧。
  - **maxFps 节流**：按 `state.rate`（20–60，设备忙降速时最多 20fps）计算最小帧间隔；未到发送时间时 pending 保留并可继续被新帧覆盖；新帧提交用 condvar 唤醒等待，等待上限 50ms 以快速响应停止/切换。
  - **帧签名去重**：与最后一次**真正写入成功**的 88 色帧完全相同且在 500ms 保活间隔内时消费掉但不写 HID，统计 `deduped`；写失败的帧不更新去重缓存，同内容重试仍会发送。
  - **保活 keepAliveMs=500**：画面长时间完全不变时，每 500ms 重发一帧同内容数据，统计 `keepalive`；避免静态场景在设备端超时/丢帧。
  - **只在成功后记账**：`on_write_success` 才更新 last_sent / last_sent_at / written / keepalive；`poll` 本身只决策，不计成功帧。
  - **generation 丢弃**：pending 的 generation 过期直接清空并计 `late_dropped`；写入前再检查一次 running/generation，防止取出后到真正写之间发生停止/切换。
  - **链路重置**：停止输出 `reset_for_idle` 清 pending 与去重状态；重连/重新打开设备 `reset_link` 清去重与节流基准，确保新链路第一帧必然真正写出。
- **写入线程状态机**：沿用原有 HID 打开退避、连续 3 次写失败重连（450ms）、失败两次内降速到 20fps、连续 16 帧成功后恢复；所有权阶段仍按 generation 标记 Acquiring/Sync/Failed/Releasing/Local，停止时先交还再本地。所有写失败/重连仍上报 `hub.error`、`hub.reconnects` 与 `ownership`。
- **诊断**：`TransportStatus` 增 `scheduler: SchedulerStats { submitted, replaced, written, deduped, keepalive, late_dropped }`；舞台底部状态栏显示「调度 · 合并 / 去重 / 保活 / 过期」。`hub.frames` / `hub.fps` 仍只统计真实写成功的帧。
- **验证**：`cargo test --release` 59 passed + 2 ignored；`cargo test --features snapshot`（debug）67 passed + 2 ignored。新增 `engine::tests::output_scheduler_latest_wins_dedupes_keepalive_and_drops_stale`（三帧覆盖只发最新、失败不进去重缓存、成功后同帧去重、500ms 保活、旧 generation 丢弃）与 `output_scheduler_throttles_while_keeping_only_newest_pending`（20fps 节流期间新帧覆盖旧帧、到点发最新、reset_link 后重发、reset_for_idle 清状态）。生产 `cargo build --release` 无警告。
- **边界**：本轮实现的是输出队列调度与线程隔离；未新增 temporalPeakHold（交互/常驻双流峰值保持）或设备能力位降级表，这两项仍需后续结合真实设备验证。没有真机写灯测试。

## 与 Argus 的对应关系

| Argus | 这里 | 说明 |
|---|---|---|
| `crates/argus-core`（跨平台数据模型） | `src/model.rs` | 键盘几何、键位定义，直接复用网页版的 `client/model.json` |
| `crates/argus-service`（后台采集服务） | `src/engine.rs` 的引擎线程 + `src/audio.rs` | 一个线程按帧率渲染 88 灯并写 HID；一个线程跑 cpal 采集 + FFT |
| `crates/argus-view-logic`（与渲染无关的视图状态） | `Field75App` 的状态字段 | 效果 / 颜色 / 角度 / 亮度 / 场景，全部与渲染解耦 |
| `crates/src-gpui`（Windows 原生 UI） | `src/main.rs` | GPUI 视图树，全部用 `div()` 手工排版，不依赖现成组件皮肤 |
| 自绘窗口标题栏（caption 区域 + 拖动） | `title_bar()` / `caption_button()` | 与 Argus 同一套做法：`WindowControlArea::Drag/Min/Max/Close` 交给 Windows 命中测试 |
| `gpui-kit` 组件库 | `gpui-kit 1.0.0` | 只用它的 `application()` / `open_window()` / `init()` 与资源系统，控件自绘 |

## 功能

- **14 种灯效**：静态（渐变、常亮、手绘）、动态（波浪、呼吸、彩虹、涟漪、星光）、
  音频（律动频谱、中心扩散、烟花盛放、星芒乐动）、
  同步（图片 / GIF、屏幕同步）；另有游戏事件叠层（见下方第五轮扩展）。
- **自绘标题栏**：44px，左边放产品标识与连接状态，整条可拖动、双击最大化；右边三个按钮是
  Windows 原生 caption 区域（`WindowControlArea`，46px 宽），所以贴边、悬停、最大化后的
  贴靠布局（Snap Layouts）都和系统窗口一致，不再显示系统默认标题栏。
- **应用图标**：从官方 NuPhy 字标里抠出 **N** 和 **P**（按透明通道做连通域），4× 超采样 +
  高斯等值线重建；上下错开排列，纸面底 `#e7e4de` + 墨色字 `#1c1c1a` + 薄荷绿状态点 `#00a984`
  （应用的配色）。`build.rs` 用 Windows SDK 的 `rc.exe` 把 `assets/app-icon.ico`（16–256 共
  9 个尺寸）以资源 ID 1 编进 exe——GPUI 的 `load_icon()` 正是取这个 ID，任务栏 / 资源管理器
  自动用同一份图标。生成脚本：`design-src/make_icon.py`。
- **93 键帽 / 83 灯位可视化舞台**：按 `model.json` 的真实几何排版，键帽底色随当前灯色实时着色，底部 2px 灯条显示该键实际 RGB。93 个可见键帽里 83 个有灯位可点涂；无灯位的 G1–G8、Vol-、☀+ 用更低透明度区分，点击会提示无独立 RGB。顶部读数写「83 灯位 / 93 键帽」；`canvasCount=88` 是含 5 个空槽位（11/33/43/55/77）的协议画布。
- **颜色**：保留 16 个快选色板；新增展开式**任意取色器**——HSV（色相 0–360° / 饱和度 / 明度）渐变滑条、RGB 三通道滑条、任意 `#RRGGBB` / `#RGB` / `RRGGBB` / RGB 十进制 `0–255` 输入。实时作用于渐变起点/终点、中心扩散所选调色槽，或单色效果的当前色（手绘时是画笔色）；旧色板快捷方式仍可点，取色器会跟随同步。40 段渐变带 + 0–360° 角度刻度尺保留。
- **参数 / 亮度**：速度、帧率（20–60）等仍用 24 格刻度尺。**全局亮度改为对齐官方**：开始输出后把应用 `0–100` 写入当前工作模式的官方 `SetFunc (0x06)` 主灯状态亮度字节（`mode × 64 + 9`），由键盘统一调制实时 `0xDD` 帧；发往键盘的基准帧保持全强度，不再先在 PC 端按用户亮度乘一遍。预览用本轮实测的“官方亮度字节 → 机内输出增益”表模拟真实衰减。交还 / 停止输出时恢复进入前的亮度字节（仅借用一个配置字节；重连保留原值，最终交还写回）。
- **音频**：麦克风 / 系统声音（WASAPI loopback，cpal 在输出设备上建输入流即自动 loopback）二选一，`rustfft` 做 2048 点 FFT，16 段对数分频 40 Hz–16 kHz，附带 BASS 与节拍检测。
- **输入 / 输出设备选择**：音频面板里两行下拉框（输入设备 / 输出设备）。默认都是「跟随系统默认」——
  系统默认设备换了（WASAPI 报 `StreamInvalidated`）会自动重建流跟到新设备。选了具体设备后
  设备被拔掉会回落系统默认；点麦克风 / 系统声音时立刻用当前选中的设备。
- **音频监视**：三种形态与键盘同源——频谱柱（16 根，色相 185+i×9）、频谱环（16 段弧，色相随能量 200→360）、脉动（同心环 + 节拍扩散）。
- **场景**：保存当前效果到 `scenes.json`（最多 6 个），点一行即载入，右侧 × 删除。现在完整保存帧率、手绘 88 色、图片 / GIF 本地路径（载入时重读）、音频采集源（载入时恢复采集）；旧场景缺字段仍可读并给出提示。写盘成功才更新内存列表，缩略色块按效果取真正的主色 / 双色。
- **安全边界**：实时灯效帧仍只写 `0xDD` RAM 帧缓冲（88×3 = 264 字节，56 字节一包，共 5 包），不写逐键配置表 / RT / 校准；**亮度对齐后唯一新增的配置写入是官方 `SetFunc` 的 1 个亮度字节**，交还时恢复进入前的值。点「交还键盘」停止实时写入并还原亮度。详见 [`rea-color/取色器与亮度对齐.md`](../rea-color/取色器与亮度对齐.md)。
- **真机颜色回读（诊断）**：`0xDE LedSyncUpload` 按 91 个逻辑灯位读回 273 B，其中前 264 B 对应应用的 88 槽。真机实测它是**机内处理后的输出**而非写入原值：实测为 `floor(输入 × G(官方亮度) / 256)`；初始未调亮度时 G=86（最大 85），把官方亮度写到 100 后 G=256（可到 255）。回读码在 `FIELD75_HID_READBACK` 诊断入口，不占正常输出路径。详见 [`rea-color/读回验证.md`](../rea-color/读回验证.md)。

## 运行

```powershell
# 依赖：Rust 1.95+（实测 1.100.1），MSVC 工具链
$cargo = "$env:USERPROFILE\.cargo\bin\cargo.exe"
& $cargo run --manifest-path field75-gpui/Cargo.toml
```

没插键盘也能开：界面照常渲染，状态显示「未接管」，点开始输出会提示 `未找到 Field75 HE V2`。

调试用的环境变量（都不影响正常使用）：

| 变量 | 作用 |
|---|---|
| `FIELD75_DEMO=1` | 没有音频设备时注入合成频谱，便于看音频三种可视化 |
| `FIELD75_EFFECT=bars` | 启动即切到指定效果（`gradient`/`solid`/`paint`/`wave`/`breath`/`rainbow`/`ripple`/`sparkle`/`rhythm_spectrum`/`radial_spread`/`firework_burst`/`starlight_pulse`/`image`/`screen`）；`game` 打开「光影同步 → 游戏联动」页；旧名 `bars`/`spectrum`/`pulse` 仍接受（映射到律动频谱/中心扩散/星芒乐动） |
| `FIELD75_GAME_TAB=cs2` | 游戏联动页默认选中的游戏（`cs2` / `dota2` / `osu` / `deltaforce` / `custom`；**VALORANT 页签已屏蔽**，写 `valorant` 会回落到 `cs2`） |
| `FIELD75_GAME_ENABLED=1` | 启动即打开游戏联动总开关并只启用所选页签对应的来源（默认**关闭**；不设时不会启动 GSI / tosu / 抓屏 / 游戏音频采集） |
| `FIELD75_VISION_GAME=deltaforce` | 强制屏幕视觉识别目标（`deltaforce` / `off`；默认按进程名自动选）。**VALORANT 已屏蔽**：写 `valorant`/`val`/`vv` 按 `off` 处理 |
| `FIELD75_VISION_FPS=5` | 屏幕视觉识别抓屏频率（1–15，默认 5；debug 构建下 2560×1440 归一化较慢，release 更流畅） |
| `FIELD75_VISION_PROBE=<截图>` | 对单张 2560×1440 或任意分辨率截图跑一次诊断并打印分数后退出（只跑三角洲行动；传 `FIELD75_VISION_GAME=valorant` 会直接报错「已屏蔽」） |
| `FIELD75_VISION_REPLAY=<目录>` | 按文件名顺序回放目录里的 png/jpg 帧并打印事件时间戳（视频逐帧测试用；`FIELD75_VISION_REPLAY_FPS` 默认 5；默认且只支持 `deltaforce`，传 `valorant` 报错「已屏蔽」） |
| `FIELD75_OCR_MODEL=<onnx>` / `FIELD75_OCR_DICT=<txt>` / `FIELD75_OCR_BGR=1` | 仅 OCR 基准测试用：临时替换 OCR 模型 / 词表 / 通道顺序（不设则用内嵌 PP-OCRv3 与默认词表） |
| `ORT_DYLIB_PATH=<onnxruntime.dll>` | 覆盖内嵌 ONNX Runtime 1.22 DLL（测试其他 ORT 版本；需与 ort crate API 兼容） |
| `FIELD75_VISION_HERO_THRESHOLD=0.55` / `FIELD75_VISION_KILL_THRESHOLD=0.60` / `FIELD75_VISION_SPIKE_THRESHOLD=0.55` / `FIELD75_VISION_DF_THRESHOLD=0.78` | 模板匹配 NCC 阈值（三角洲图标默认 0.78；Hive 配置 0.83，可设回）；Spike 是「深红二值形状一致性」阈值 0.55（量纲不同，见文末补丁） |
| `FIELD75_VISION_KILL_CNN_THRESHOLD=0.5` | Hive `kill_detector.onnx` 概率阈值（sigmoid 后，模板未命中时的兜底） |
| `FIELD75_VISION_LOW_HP=30` | 低血量事件阈值（`valorant_hp_e2e.onnx` 解出的 HP ≤ 此值触发，8 秒冷却） |
| `FIELD75_VISION_ROUND_MS=350` | 回合横幅 PP-OCRv3 识别间隔（毫秒；同一结论连续 2 次才发事件） |
| `FIELD75_VISION_IDENTIFY_MS=600` | 英雄识别重试间隔（毫秒） |
| `FIELD75_VISION_ROUND=0` | 关闭 VALORANT 回合胜负 OCR（默认开启） |
| `FIELD75_VISION_DF_OCR_MS=400` | 三角洲行动 OCR 间隔（毫秒；破解成功 / 撤离成功 + 大厅判断） |
| `FIELD75_VISION_ARC_RADIUS=410` / `FIELD75_VISION_ARC_THICKNESS=10` / `FIELD75_VISION_ARC_MIN_POINTS=600` | VALORANT 受击红弧环带检测参数（Hive 默认值：半径 / 环带宽度 / 最少红像素点） |
| `ORT_DYLIB_PATH` | 可指定现成的 `onnxruntime.dll`（默认用内嵌的 Hive 1.22 DLL，释放到 exe 同目录 `field75-onnx/`） |
| `FIELD75_AUTOSTART=1` | 启动即开始写键盘 |
| `FIELD75_HID_PROBE=1` | 只枚举同 VID 的 HID collection 后退出（只读） |
| `FIELD75_HID_BENCH=10` | 连续写 10 秒 `0xDD` 帧做压力测试（只写 RAM），打印成功 / 失败帧数 |
| `FIELD75_AUDIO_PROBE=system` | 采 3 秒系统声音并打印频段后退出 |
| `FIELD75_AUDIO_PROBE_DEVICE=<id>` | 配合 `FIELD75_AUDIO_PROBE` 指定设备 id（不设则跟随系统默认） |
| `FIELD75_AUDIO_DEVICES=1` | 列出当前输入 / 输出设备（`*` 为系统默认）后退出 |
| `FIELD75_OPEN_PICKER=output` | 调试：启动时展开输出设备下拉框，方便截图 |
| `FIELD75_MEDIA=<路径>` | 启动即载入图片 / GIF 并切到「图片 / GIF」效果 |
| `FIELD75_MEDIA_PROBE=<路径>` | 载入图片 / GIF，打印帧数、尺寸、总时长与中心采样色后退出 |
| `FIELD75_SCREEN_PROBE=1` | 用 GDI 抓 3 帧主屏，打印采样色统计后退出（不写键盘） |
| `FIELD75_GSI_INSTALL=1` | 找 CS2 / Dota2 并在其 cfg 目录写入 GSI 配置后退出 |
| `FIELD75_GAME_DEMO=1` | 启动即放一个 6 秒的击杀叠层（截图 / 验证叠层用） |
| `FIELD75_HID_ACK_PROBE=1` | 逐块发 0xDD 帧并打印每块回包与耗时；加 `FIELD75_HID_BURST=1` 改为连发不等回包的对照探针 |
| `FIELD75_HID_READBACK=1` | 真机颜色回读（只发 0xDE 读当前输出，不写灯）：打印 273 B 中应用 88 槽摘要、帧外 3 槽与原始十六进制；`=test` 先发一帧临时 0xDD RAM 测试图案再连续回读，对照发送 / 回读并推断实测线性增益。也可用单独 Node 探针 `node probe/readback.mjs [--test]` |
| `FIELD75_HID_BRIGHTNESS=read` | 只读当前工作模式（`GetBase 0x04`）与官方全局亮度字节（`GetFunc 0x05`），不写任何东西 |
| `FIELD75_HID_BRIGHTNESS=sweep` 或 `=0..100` | 验收：设置官方亮度 → GetFunc 核对 → 发全强度 0xDD 测试帧 → 0xDE 回读 → 与预览模型逐通道比对。`sweep` 验证 `0/10/25/40/50/70/100`，数字只验证该档；结束必定恢复进入前的亮度并复读确认。只为验收临时改亮度，正常使用请用界面亮度滑块 |
| `FIELD75_COLOR_PICKER=1` 或 `=rgb` | 启动即展开右侧任意取色器，分别用于 HSV / RGB 页签截图与 UI 检查（不改灯） |
| `FIELD75_HID_RUNTIME_PROBE=1` | 无 GUI 联调：启动真实渲染 / 调度 / HID writer 线程，自动开始输出（默认 70% → 改到 33% → 交还），日志确认硬件亮度随之更新并在交还后恢复进入前值 |
| `FIELD75_HID_OVERLAY_PROBE=1` | 走应用同路径循环播放 6 个游戏事件叠层（默认渐变 → render_frame_ext → apply_overlay → 0xDD），每段 3s；`FIELD75_HID_TEST_SECS=<轮数>` 改轮数（默认 2） |
| `FIELD75_OVERLAY_PROBE_STATIC=1` | 配合 `FIELD75_HID_OVERLAY_PROBE`：每段整 3s 恒亮纯事件色（不衰减、无间隔），核对颜色用 |
| `FIELD75_ACK_TIMEOUT_MS=150` | 等回包的基础超时（毫秒）；`write_frame` 会按实测耗时在 80–400ms 间自适应 |
| `FIELD75_GSI_PORT=39200` / `FIELD75_TOSU_HOST=127.0.0.1:24050` / `FIELD75_STEAM_DIR=<路径>` | 游戏联动的端口 / tosu 地址 / 强制指定 Steam 目录 |

截图（开发用）：`cargo build --features snapshot` 后设 `FIELD75_SNAPSHOT=<路径>`，
窗口起来约 1.8 秒后用 `Window::render_to_image()` 存 PNG，不依赖桌面截屏。

## 验证记录（2026-12-14）

- `cargo build` 通过，0 warning；窗口默认 1440×900。
- 真机 HID 写入验证：`0x19F5:0x6132`，选中 `usage_page=1 usage=0 interface=1` 那条 collection，写 5 包 `0xDD` 帧返回成功。
- 音频：本机 `cpal` 的 WASAPI 枚举不到任何输入/输出端点（`没有可用的音频设备`），所以音频链路用 `FIELD75_DEMO` 的合成信号验证；代码路径已就绪，换到有声卡的机器上点「麦克风 / 系统声音」即可。
- 截图见 `evidence/native-light.png`、`native-audio-bars.png`、`native-audio-spectrum.png`、`native-audio-pulse.png`。

## 修复记录：接管后闪退再接管（2026-12-15）

**症状**：点「开始输出」后键盘只被接管一瞬间，随即交还，过一两秒又被接管，反复循环。

**原因**：`hidapi` 的 Windows 写是同步的，设备会把 `0x55` 写请求回显到 IN 端点；
程序从不读 IN，回显堆积后 `WriteFile` 偶发超时，旧代码把**单帧写失败**直接当成掉线——
立刻关设备、清连接标记，2 秒后再重连，于是形成「接管 → 掉线 → 接管」的循环。

**修复**：

- 设备以非阻塞模式打开，每帧写之前把回显读空（`drain_input`），不再让 IN 管道堆积。
- 写失败改为连续 20 帧（约 0.5 秒）才判定掉线，单帧抖动只记日志、不切状态。
- 帧循环改成固定节拍（渲染 + 写入耗时从间隔里扣掉），避免忽快忽慢被键盘判成断流。
- 重连期间保持「已连接」状态不闪，只在真正断开时显示「重连中」。
- 单实例互斥（`Local\Field75LightingConsole`）：开两个窗口会互相抢 HID，灯会交替闪，现在第二个实例直接退出。
- 底栏新增「重连 N」计数，方便确认是否还在抖。

**验证**：连续输出 3 分 20 秒，只有 1 次连接、0 次重连（旧代码 25 秒内就出现 2 次连接）；
手动开始 / 交还各两轮，每次点开始只连接一次，没有多余的重连。

## 标题栏（2026-12-15）

参考 Argus 的 `caption.rs`：窗口用 `TitlebarOptions { appears_transparent: true }` 去掉系统标题栏，
但保留 `WS_THICKFRAME`，所以边框、阴影、缩放和贴靠都还在；标题栏内容自己画：

- 左段（logo + 产品名 + 状态）整块是 `WindowControlArea::Drag`，Windows 用 `HTCAPTION`
  命中，拖动、双击最大化、拖到屏幕边缘贴靠都由系统完成。
- 右侧三个按钮是 `WindowControlArea::Min / Max / Close`，命中测试分别返回
  `HTMINBUTTON / HTMAXBUTTON / HTCLOSE`，所以最大化按钮自带 Snap Layouts 浮层，
  关闭按钮的悬停红色也是系统级行为。
- 最大化时按钮图标切成「还原」的双层方框（用 `window.is_maximized()` 判断）。

实测（`WM_NCHITTEST`）：标题栏拖动区返回 `2 (HTCAPTION)`，最小化 `8`，最大化 `9`，关闭 `20`；
窗口客户端高度与窗口高度只差 8px 边框，确认系统标题栏已不再绘制。

## 自查修复（2026-12-15 第二轮）

对全部源码做了一遍走查（`engine.rs` / `audio.rs` / `model.rs` / `main.rs`），修掉的问题：

- **标题栏按钮双触发**：caption 按钮同时挂了 `WindowControlArea` 和 `on_click`。GPUI 会把
  `WM_NCLBUTTONDOWN/UP` 当普通鼠标事件派发，于是 GPUI 的 `on_click` 和 Windows 的原生 caption
  处理各执行一次（最大化靠「一次 zoom + 一次 SW_NORMAL」碰巧抵消，属于撞运气）。按 Argus 的
  做法删掉兜底 `on_click` / `start_window_move`，只保留 `WindowControlArea`；改完实测命中测试
  仍返回 `HTCAPTION(2) / HTMINBUTTON(8) / HTMAXBUTTON(9) / HTCLOSE(20)`。
- **音频类效果没有输入源时键盘几乎全黑**：按网页版一致，渲染 196–255 的待命白光呼吸（不乘亮度）。
- **「手绘」的右键擦除没实现**：补上右键把按键涂黑（与网页版一致）。
- **停掉音频后可能卡在「麦克风」**：停流先 `join` 线程再清帧，旧回调无法在清帧之后写回
  `active=true`；设备报错回调也会把界面切回「待命」。
- **切离音频效果后麦克风仍在后台采集**：切换非音频效果 / 载入非音频场景时自动停止采集。
- **最小宽度 1280 会把键盘右侧裁掉**（键盘固定 820，188+338+56+820=1402）：最小宽度改为 1410。
- **场景保存失败仍提示「已保存」、编号会重复**：写入失败提示错误，编号取「已有最大 + 1」。
- **停止输出后残留错误文字**：停止时一并清掉。
- 杂项：`Instant::now() - Duration` 改 `checked_sub` 防极端情况 panic；打开 HID 失败时继续尝试
  其余 collection；bench 的输入排空加了上限。

## 音频设备选择（2026-12-15 第三轮）

音频面板新增两行下拉框：**输入设备**（给「麦克风」用）与 **输出设备**（给「系统声音」的 loopback 用）。

- 默认都是「跟随系统默认」：`AudioController::start(mode, None)` 时用 cpal 的
  `default_input_device` / `default_output_device`；WASAPI 在系统默认设备切换时回报
  `StreamInvalidated`，`run_stream` 的清空 → 250 ms 后重建逻辑会重新解析默认设备，于是自动跟上新设备。
- 手动选择后会传 `cpal::DeviceId` 字符串（`DeviceId::to_string()` 形如
  `wasapi:{…}.{GUID}`），`host.device_by_id` 精确打开这台设备；如果它已经不可用就退回系统默认并打日志。
- 下拉列表里默认设备排第一并标「默认」；空列表显示「没有检测到设备」。正在采集的那个来源
  会换成对应设备重启（输入行只影响麦克风，输出行只影响系统声音）。
- 列表用 `deferred()` 画在后续内容之上，`WM_LBUTTONDOWN/UP` 命中的是列表项自身。

验证（本机只有一个输出设备「远程音频」、没有输入设备）：

- `FIELD75_AUDIO_DEVICES=1` → 输入为空，输出 `* 远程音频 [wasapi:{3.0.0.00000002}.{6C26…}]`。
- `FIELD75_AUDIO_PROBE=system`（默认）→ `active=true source=系统声音`；带
  `FIELD75_AUDIO_PROBE_DEVICE=<该 id>` → 同样 `active=true`。
- 通过窗口消息模拟点击：点开输出下拉框 → 选「远程音频」→ 行内文字变为「远程音频」（截图
  `design-src/crops/device-selected3.png`）；点开时下拉框见 `device-picker-output.png`。
- `FIELD75_AUDIO_PROBE=mic` 在没有输入设备时 → `active=false source=待命`（重试 10 秒后放弃）。

## 应用图标（2026-12-15 第四轮）

![应用图标](../evidence/app-icon.png)

字标来源：`design-src/brand/nuphy-logo.png`（官方 100×28 PNG）。做法见 `design-src/make_icon.py`：

1. 透明通道阈值 → 8 邻域连通域，取最左的那个（**N**，x 0–21）与 x 38–54 的那个（**P**），
   连同 1px 抗锯齿边缘一起裁出来；避免把相邻的 u / h 带进去。
2. **超分辨率**：双三次放大到 4× 目标尺寸 → 二值化 → 高斯平滑等值线（σ ≈ 字高 0.9%）→
   对比拉回（斜率 3.0）→ 缩回目标尺寸。平滑这一步把 22px 原图带来的锯齿和抖动磨圆，
   转折与笔画边缘比直接放大明显圆润；`icon-sizes-final.png` 里是 16–256 的实际效果。
3. **排版**：N 在左上（0.10, 0.12）、P 在右下（0.50, 0.46），字高 0.42，上下错开；
   圆角底板 22.3%、四周 5.5% 透明边。
4. **配色**：底板纸面 `#e7e4de`、字形墨色 `#1c1c1a`、右下薄荷绿状态点 `#00a984`——就是应用的
   PAPER / INK / MINT 三个令牌（薄荷绿仍只做「状态点」这一个信号，不铺底）。
5. 输出 `assets/app-icon.ico`（16/20/24/32/40/48/64/128/256）与 512px 预览 PNG。

**打进 exe**：`build.rs` 扫 `Windows Kits\10\bin\*\x64\rc.exe`（也可用 `RC_EXE` 指定），
生成 `1 ICON "…app-icon.ico"` 的 .rc 并编译，把 .res 作为链接参数交给 link.exe。
GPUI 在 Windows 上 `LoadImageW(module, 1, IMAGE_ICON, …)` 取的正是资源 ID 1，所以窗口 / 任务栏
图标与 Explorer 里的 exe 图标是同一份。找不到 rc.exe 时只在 build 里打 warning，不拦构建。

**验证**：`ExtractAssociatedIcon(field75-gpui.exe)` 取出的 32px 图标即 NP 标；运行时
`GetClassLongPtrW(hwnd, GCLP_HICON)` 非零，`DrawIconEx` 画出来确认是圆角版 NP（见
`evidence/app-icon.png` 与 `design-src/crops/icon-sizes-final.png`）。

## 官方网页驱动的发包规则（2026-12-16）

对照对象：`drive.nuphyio.com` 的 `static/js/main.*.js`（已抓存的副本在
`../nuphylab-notes/webapp/main.js`，字典解码脚本 `design-src/decode_nuphyio_sdk.mjs` /
`decode_nuphyio_methods.mjs`）。与这把键盘相关的规则：

- **传输**：WebHID `sendReport(0, Uint8Array(64))` —— report ID 0、**64 字节**载荷；
  回包走 `inputreport`。
- **命令帧**（`createCommand`）：`[0]=0x55`（写标志 WriteCommand）、`[1]=cmd`、`[2]=XOR key=0`、
  `[3]=校验和`、`[4]=len`、`[5..6]=addr 小端`、`[7]=handle`、`[8..]=payload`；
  校验和 = `Σ bytes[4..63] & 0xFF`（SDK 的 `parse` 用 `calculateChecksum(e.slice(4,64))` 对回包验算，
  与固件 `0x0801526E` 一致）。
- **分块**：块大小 **56**（`Ie.ko = 56`），载荷起点偏移 8（`Ie.O9 = 8`）；多块写
  （`setDataPackage` / `getDataPackage`）按 `createCommand(cmd, len, addr+off, slice)` 逐块发。
- **串行化**：全部命令过一个队列（`commandQueue` / `processing` 标志），同一时间只有一条命令在途；
  发完用 `writeCommandAndReadReport` 等一个 `inputreport`，合法判定就是 `reply[1] === cmd`
  （`isValidReport`）；等不到就重试（默认 3 次、间隔 200 ms），重试前 `clearBuffers()`。
  也就是严格的「**发一条 → 等一条回包 → 再发下一条**」，没有任何背靠背连发路径。
- **官方不用 0xDD 做 60fps 实时流**：官方改灯是通过 `SetFunc`（内置灯效参数）与 `SetLedDefine`
  （自定义逐键颜色）写设备配置；`LedSyncDownload`（0xDD）只出现在虚拟数据表里。
  所以「高频连发」没有官方先例可参考，可参考的就是这条串行回包规则。

**实测本机键盘（firmware 112）**：对 0xDD 的每个 56 字节分块，键盘在 **1–4 ms** 内回 64 字节
`AA DD 00 cs 38 addrLo addrHi 00 ...`（`AA` 应答、`DD` 命令号、len/addr 回显请求值）。
于是 `write_frame` 改成与官方同规则：**每发一块等回包（`wait_ack`，默认 150 ms 超时并自适应，
`FIELD75_ACK_TIMEOUT_MS` 可调）再发下一块**；回包校验 `buf[0]==0xAA && buf[1]==0xDD`，
0x55 回显与其它报文跳过。新探针 `FIELD75_HID_ACK_PROBE=1` 会打印每块的回复与耗时。

压测（`FIELD75_HID_BENCH=6`，按新路径连发）：6 秒 517 帧、0 错误、平均 **11.6 ms/帧 ≈ 86 fps**
（这是等回包后的自然上限；应用默认 40fps 限速到 25 ms 一帧）。

**这也解释了「偶尔个别键变绿」**：之前 5 块背靠背写完不等回包，键盘的接收缓冲
`0x20007EDC` 可能在主循环解析上一包时被下一包覆盖，导致地址 / 数据错位——纯红帧
（`FF 00 00`）错位一字节就成了绿色（`00 FF 00`）。改成逐块等回包后键盘处理完一块才会收到下一块。

## 第五轮扩展：传输状态机 / 音频律动 / 图片 GIF / 屏幕同步 / 游戏联动（2026-12-16）

参考 MelGeek Hive 2.1.12 的灯效架构（逆向笔记见 `../rea-hive/NOTES.md`）补的五大块。
新增模块：`src/media.rs`（图片 / GIF 解码与采样）、`src/screen.rs`（GDI 抓屏）、
`src/games.rs`（GSI / tosu / 事件）；`src/engine.rs` 与 `src/main.rs` 做了对应扩展。

### 传输状态机

- `write_frame`：每块等 `AA DD` 回包；单块超时重发一次；超时从 150 ms 起、按实测回包自适应
  （<25 ms 收紧到 80 ms；慢回包放宽到实测 3 倍、上限 400 ms）。
- 引擎线程维护 `TransportMode::{Idle, Connecting, Normal, Slowed}`：
  - 连续成功：正常输出；降速后连续 16 帧成功 → 升回正常并打印 `[hid] recovered → N fps`；
  - 一帧失败（重试后仍失败）：进入 `Slowed`，有效帧率降到 ≤20 fps；
  - 连续 3 帧失败：丢弃设备、`reconnects += 1`、450 ms 后重连（打开失败退避 0.5/1/2/3 s 封顶）；
  - 停止输出：`[hid] released`，回 `Idle`。
- `Hub.transport` 发布给界面：底部状态条显示「有效 fps · 写入 ms」/「设备忙 · 已降速至 20 fps」，
  降速时状态点变琥珀色。
- 2026-12-16 下午复测（`FIELD75_HID_ACK_PROBE`）：键盘对 0xDD 的回包从上午的 1–4 ms 变成
  **70–80 ms/块**（写本身 0 ms）→ 逐块等回包整帧约 0.4–0.5 s（≈2 fps）；`FIELD75_HID_BENCH=10`
  为 20 帧/10.3 s、0 错误。这是设备侧的回包速度，不是软件卡顿；自适应超时能避免把慢回包误判为失败。
  `FIELD75_HID_BURST=1` 探针：5 块背靠背写只收到 **1 条**回包（addr 0），其余块没有 ACK——说明必须逐块等回包。

### 音频律动参数化

- 新增 4 种 Hive 风格音频效果：**律动频谱**（方向 上 / 下 / 双向 + 灵敏度 + 节拍 + 渐变双色）、
  **中心扩散**、**烟花盛放**、**星芒乐动**。
- 所有音频效果共用新参数：`灵敏度`（0.2–3.0）、`节拍`（0.2–3.0）；新增 4 种还有 `速度`；
  渐变双色复用颜色区的起点 / 终点色板（原频谱柱 / 频谱环 / 脉动行为不变，只叠加灵敏度 / 节拍）。
- 新效果与场景：`Scene` 新增 `sensitivity / beat_sens / direction / scale / saturation`（旧
  `scenes.json` 缺字段时用默认值，可兼容读取）。

### 图片 / GIF 灯效（`src/media.rs`）

- 效果「图片 / GIF」：`FIELD75_MEDIA=<路径>` 或检查器「选择图片 / GIF…」（GPUI `prompt_for_paths`
  原生文件框）；支持 PNG / JPG / BMP / GIF（`image` features 增加 jpeg/bmp/gif）。
- 解码后统一缩到 ≤320×240（GIF 最多 240 帧、帧延时 20–2000 ms、alpha 按黑底合成），按 83 个灯位的
  `(u, v)` 双线性采样；参数：`缩放`（0.5–2.0，居中放大）、`饱和`（0–1.8）、`速度`（GIF 倍速 0.2–4）、
  `亮度`、`帧率`。
- 探针：`FIELD75_MEDIA_PROBE=<path>` 打印 `MEDIA frames=.. animated=.. size=.. total_ms=.. center=[..]`；
  实测 `test.png` → `frames=1 64×32`，`test.gif` → `frames=3 animated=true 32×16 total_ms=300`。

### 屏幕同步（`src/screen.rs`，GDI）

- 效果「屏幕同步」：引擎线程按 ≤30 fps 用 `BitBlt` 从主屏 `GetDC(NULL)` 抓到 `CreateCompatibleBitmap`
  的 32 位位图，`GetDIBits` 后按 88 个灯位坐标做加权平均（邻域半径 0.35–2.55 个 160 宽缩略图等效像素，
  按屏幕分辨率放大），再乘 `亮度`、套 `饱和`（0–1.8）。
- 只读桌面画面、不接触任何进程；失败时 `Hub.screen_error` 在检查器与底部状态条显示原因并回退暗色呼吸。
- 验证情况：本会话里 `BitBlt` 返回 `Win32 错误 6`（同会话 .NET `CopyFromScreen` 也报「句柄无效」，
  锁屏 / 远程会话下桌面不允许抓屏），所以只验证了 UI、错误提示与回退路径；正常桌面下的实际像素采样
  待本机确认（`FIELD75_SCREEN_PROBE=1` 可独立验证）。

### 游戏联动（`src/games.rs`）

- 本地 GSI 监听 `127.0.0.1:39200`（`FIELD75_GSI_PORT` 可改），接收游戏 POST 的 JSON：
  - **CS2**：`player.state.round_kills / round_killhs / health`、`map.team_*` 得分、`round.phase / bomb`
    → 击杀、爆头击杀、玩家死亡、炸弹安装、回合胜利 / 失败。
  - **Dota2**：`player.kills / deaths`、`map.game_state`、`map.win_team` → 击杀英雄、阵亡、游戏胜利 / 失败。
  - 检查器「写入 GSI 配置」按钮 → `install_gsi_configs()`：注册表 `HKCU\Software\Valve\Steam`
    + 常见路径 + `libraryfolders.vdf` 找 Steam 库，写入
    `…/Counter-Strike Global Offensive/game/csgo/cfg/gamestate_integration_field75.cfg` 与
    `…/dota 2 beta/game/dota/cfg/gamestate_integration/gamestate_integration_field75.cfg`
    （`FIELD75_STEAM_DIR` 可强制只扫指定目录，测试用）。
  - **osu!**：每 450 ms 轮询 tosu HTTP API `http://127.0.0.1:24050/json`（`FIELD75_TOSU_HOST` 可改）：
    `menu.state == 2` 视为游玩中，`gameplay.combo` 每跨过 100 的倍数触发 Combo；离开游玩时
    `hits.miss == 0 && 总命中 ≥10` 触发 Full Combo，否则「游戏结束」。
  - **通用事件**：`POST /event`，JSON `{"game":"valorant","event":"skill","label":"...","duration":0.8}`；
    颜色按事件名（kill / headshot / death / bomb / win / lose / skill / combo / fc…）映射。
- 事件 → 叠层：`Hub.push_game_event` 写 `GameOverlay{color,start,duration}`，引擎每帧 `apply_overlay`
  在基灯效上叠「中心扩散光环 + 整体闪光」（`t` 0→1，衰减 `(1-t)^1.6`，环半径随进度外扩）。
  检查器「游戏联动」区：开关、GSI 端口状态、tosu 状态、最近事件、「写入 GSI 配置」「测试事件」按钮；
  `FIELD75_GAME_DEMO=1` 启动即放 6 秒击杀叠层用于验证。
- 实测（本机，假 GSI 载荷）：`freezetime → live(爆头) → over(CT 得分)` 依次触发
  `[game] headshot: 爆头击杀`、`[game] win: 回合胜利`；`POST /event` 正常触发 `valorant:skill` 叠层；
  模拟 Steam 目录写入两个 GSI 配置文件成功。
- **Muse Dash**：不做专门识别；按用户要求用「音频律动」效果即可（WASAPI 系统音频回环驱动）。
- **当时未做**（后来在第七轮补上）：VALORANT / Delta Force 的屏幕视觉识别；见下方第七轮。

## 第六轮：分区布局与可拖动滑块（2026-12-16）

**先看 Hive 的功能分区**（`translations/zh_CN.json` 的 `lightsync.*` 文案 + `lighting_resources`）：
Hive 的「灯效」顶层只有 3 个页签——**自定义灯效**（原有灯效 + GIF 灯效，细节参数只有亮度 / 饱和，图片可编辑缩放）、
**音乐律动**（选择灯效：律动频谱 / 中心扩散 / 烟花盛放 / 星芒乐动 + 每个效果自己的细节参数）、
**光影同步**（游戏模式：选择游戏 [无畏契约 / 三角洲行动 / CS2 / Dota2 / osu! …] + 游戏事件 + 实时同步画面 / 亮度；
电影模式：亮度 / 播放速度）。**游戏联动属于「光影同步 → 游戏模式」**，不是每个灯效页都有的公共面板。

照这个分区把 `field75-gpui` 的界面改成三级结构：

- 左栏顶部新增 **功能分区 SECTIONS**：`01 灯效 / 02 音乐律动 / 03 光影同步`（当前分区墨色高亮）。
- 每个分区只列自己的子项：
  - 灯效：静态（渐变 / 常亮 / 手绘）· 动态（波浪 / 呼吸 / 彩虹 / 涟漪 / 星光）· 自定义（图片 / GIF）；
  - 音乐律动：选择灯效（频谱柱 / 频谱环 / 脉动 / 律动频谱 / 中心扩散 / 烟花盛放 / 星芒乐动）；
  - 光影同步：同步模式 → 屏幕同步（电影模式 · 主屏取色）/ 游戏联动（游戏模式 · GSI / tosu）。
- 切分区恢复该分区上次选中的效果：灯效 → 渐变或上次效果；音乐律动 → 律动频谱或上次音频效果；
  光影同步 → 屏幕同步；游戏联动保留当前基础灯效。**基础灯效**在游戏页只读显示，去「灯效 / 音乐律动」切换。
- 游戏联动改成独立页（只在这一页出现）：开关、基础灯效、选择游戏（CS2 / Dota2 / osu! / 通用）、
  游戏事件图例（带颜色圆点）、接入状态（GSI / tosu / 最近事件）、写入 GSI 配置、测试事件；
  舞台标题变为 `LIGHT STAGE / SYNC · GAME`，「游戏事件灯环叠层 · 基础灯效：xxx」。
- 普通灯效 / 音乐律动 / 屏幕同步页的检查器只保留颜色、参数、素材、音频、场景、设备；不再重复出现游戏联动。

**滑块拖动**：24 格刻度滑块原来只能点单格。现在整条轨道是一个可交互区域：

- `tick_slider` 用 `gpui::canvas` 每帧 prepaint 记下轨道 bounds；`on_mouse_down` 把鼠标 x 换成数值（点哪设哪）；
- 用 GPUI 的 `on_drag` + `on_drag_move`（与 gpui-base 的 Slider 同一套：按下建立 active_drag，之后每次 move
  触发 `on_drag_move`）跟随指针，拖出轨道范围也继续有效；`on_drag_move` 按 `SliderDrag.param` 只更新对应滑块；
- 方向滑块（上 / 下 / 双向）是 3 格，点 / 拖到左 / 中 / 右三分之一即可。

**验证**（`cargo test --features snapshot` 新增 `ui_tests` 模块，使用 GPUI test-support 的
`VisualTestContext::simulate_mouse_*` 与 `debug_bounds`）：

- `dragging_brightness_slider_follows_pointer`：真实渲染窗口后按下亮度轨道 20% 处、连续移动到 85%、松开，
  断言 `hub.state().brightness` 落在 80..=90（通过）；只发一次 move 时停在 20%——GPUI 在第一次超过阈值的
  move 才建立 active_drag，`on_drag_move` 从下一次 move 起收到事件（真实拖动是连续 move，因此正常）。
- `page_tabs_switch_and_game_panel_is_its_own_page`：依次点 02 音乐律动 / 03 光影同步 / 屏幕同步 / 游戏联动 /
  01 灯效，断言分区与效果切换正确（音乐律动自动选音频效果、光影同步默认 Screen、回灯效恢复 Gradient），
  且 `game-toggle` 只在游戏联动页存在（其余页面 `debug_bounds("game-toggle") == None`）。
- 截图：`design-src/crops/v3-effects.png`、`v3-music.png`、`v3-sync-screen.png`、`v3-sync-game.png`。
- `FIELD75_EFFECT=game` 启动即打开游戏联动页；`FIELD75_GAME_TAB=dota2|osu|valorant|deltaforce|custom` 选默认游戏页签。
- 屏幕同步复测：`FIELD75_SCREEN_PROBE=1` 抓屏成功（`avg=(217,218,220) nonblack_leds=83`），
  `v3-sync-screen.png` 中键盘底部灯条带上了桌面采样色（早先一次 BitBlt 失败是会话 / 锁屏状态的偶发）。

## 小修：只统计真正的输出帧（2026-12-16）

- 之前引擎循环每渲染一帧就 `frames += 1` 并计算 FPS，所以没点「开始输出」时舞台右上角 FPS 也显示 40、帧数一直涨。
- 现在只有 `write_frame` 成功写进键盘的帧才计入 `hub.frames` / `hub.fps`：未开始输出时两者归零、界面 FPS 显示 `—`、
  帧数 0；连接中 / 重连时重置 FPS 窗口；停止输出后也归零。预览渲染仍照常更新（键盘预览动画还要用），
  但不再被当成输出帧统计。截图：`design-src/crops/v3-idle-frames.png`。

## 去重：音乐律动只留 Hive 的 4 种（2026-12-16）

- 之前「音乐律动」页列了 7 项：旧的频谱柱 / 频谱环 / 脉动 + 新的律动频谱 / 中心扩散 / 烟花盛放 / 星芒乐动。
  其中旧 3 个与新 4 个概念重复：频谱柱 ≈ 律动频谱（都是横向频段映射，新版多了柱高 / 方向 / 渐变双色）；
  频谱环 ≈ 中心扩散（按频段在平面上铺开）；脉动则是最简单的整板节拍亮度，已被烟花盛放 / 星芒乐动的节拍响应覆盖。
- 现在删掉旧 3 个效果（`Bars` / `Spectrum` / `Pulse`），音乐律动页只列 Hive 同款 4 个：
  **律动频谱 / 中心扩散 / 烟花盛放 / 星芒乐动**；音频监视面板里仍保留「柱状 / 环形 / 脉动」三种视图形态。
- 兼容：`EffectKind` 给新枚举加了 `#[serde(alias)]`——旧 `scenes.json` 的 `bars` / `spectrum` / `pulse`
  分别读成 律动频谱 / 中心扩散 / 星芒乐动；`FIELD75_EFFECT` 旧名同样接受。新存档只写新名字。

## 第七轮：VALORANT / 三角洲行动 屏幕视觉识别 + 直接照抄 Hive 的 ONNX（2026-12-16）

按 Hive 的做法把 VALORANT 与三角洲行动的屏幕视觉补上（`src/vision.rs` + `src/onnx_infer.rs`，只读桌面画面，
不碰游戏内存）。素材全部解自 Hive 的 `lighting_resources`（`34afedd0998a.rcc`、`2d8ee1064b1b.rcc`、
`dd65611c255d.rcc`）与 app 目录里的 `onnxruntime.dll`（1.22.20250508.2），由 `design-src/make_vision_assets.py`
和复制操作放进 `assets/vision/`、`assets/onnx/`（均 `include_bytes!` 内嵌进 exe）。

### 模板匹配部分（不需要 ONNX）

- **统一把主屏帧双线性归一化到 2560×1440**（Hive 的 HUD 坐标基准）；1920×1080 / 2K / 4K 自动缩放对齐
  （非 16:9 屏幕横向位置可能偏，见限制）。
- **VALORANT**（`heroes.json` 的 ROI：`skill_icon` x=1002,y=1308,w=102,h=63,`block_width`=150；
  `kill_area` x=1140,y=1010,280×280；`spike.area` x=1225,y=20,110×100）：
  - **英雄识别**：30 英雄 × 4 技能图标模板（多数 64×64，个别 102×63 / 58×58 等原生裁剪尺寸）在四格
    技能栏做 2× 粗匹配 + 全分辨率细化，取平均 NCC 最高者（默认阈值 0.55；合成图实测 1.000，第二名 0.388）。
  - **技能释放**：识别英雄后跟踪四格图标的亮度比（相对模板均值）与 NCC；某格连续 2 帧亮度
    < 0.70×历史最大值或 NCC < 历史最大 - 0.28 → `valorant_skill`（「<hero> · 技能 N」）；
    回到亮态连续 3 帧重新武装，650ms 冷却。
  - **击杀**：63 张击杀徽章模板（`kill/template/*.png`，280×280 RGBA 缩到 70×70，取 alpha>160 像素的
    亮度做 NCC，±2 格平移搜索）；沿用 Hive 的 `min_diff` / `max_diff` / `trigger_frames` / `cooldown_ms`
    做帧差门控（8 / 80 / 2 帧 / 1500ms），模板阈值默认 0.60；触发 `valorant_kill`（「击杀」）。
  - **Spike 已安装**：Spike 图标（34×31）在顶部 Spike 区做 2× 粗匹配 + 细化，阈值默认 0.40（Hive 配置值）；
    连续 2 帧出现触发 `valorant_spike_planted`（「Spike 已安装」）。
- **三角洲行动（Delta Force）**（`detection.json`：`icons.iconSize=80, threshold=0.83`）：
  - 半分辨率（1280×720）找近白像素（luma>215、饱和度<45）的 8 连通域 → 合并相距 ≤7px 的碎块
    （如「爆头击倒」的准星 + 爬行人形）→ 过滤尺寸 / 纵横比 / 密度 → 紧包围盒归一化到 64×64 与
    5 个图标模板（kill / assist / knockdown / headshot_knockdown / headshot_kill，来源 `icons/*.png`
    的 alpha 形状）做 NCC（默认阈值现为 0.78，见性能一节）；连续 2 帧命中触发：
    `deltaforce_kill` 击杀、`deltaforce_headshot_kill` 爆头击杀、`deltaforce_knockdown` 击倒、
    `deltaforce_headshot_knockdown` 爆头击倒、`deltaforce_assist` 助攻（1200ms 冷却）。

### 直接照抄 Hive 的 ONNX（`src/onnx_infer.rs`）

推理用 `ort = 2.0.0-rc.15`（`default-features = false`，`features = ["std", "load-dynamic", "api-22"]`）+
Hive 的 `onnxruntime.dll`（API 22）。DLL 内嵌后在首次使用时释放到 exe 同目录 `field75-onnx/onnxruntime.dll`
（目录不可写退到 `%TEMP%\field75-onnxruntime-1.22\`，也可用 `ORT_DYLIB_PATH` 指定）；三个模型都用
`commit_from_memory` 直接读内嵌字节，不依赖运行目录里的模型文件。

| Hive 原模型 | 来源 | 输入 → 输出 | 本项目用途 |
|---|---|---|---|
| `kill_detector.onnx` (243 KB) | `valorant/kill/` | `[1,1,128,128]` → `[1,1]`（logit） | VALORANT 击杀 CNN（模板没命中时的泛化兜底） |
| `valorant_hp_e2e.onnx` (366 KB) | `valorant/model/` | `[1,1,32,64]` → `d1/d2/d3` 各 `[1,11]` | VALORANT 血量数字 + 低血量事件 |
| `ch_PP-OCRv3_rec_infer.onnx` (10.7 MB) + `ppocr_keys_v1.txt` | `common/model/` | `[1,3,48,W]` → `[1,T,6625]` CTC | VALORANT 回合横幅 OCR（VICTORY / DEFEAT） |
| `onnxruntime.dll` (12.4 MB) | app 目录 | — | 运行时（与 Hive 同版本 1.22） |

- **击杀 CNN**：帧差门控通过且 63 模板没达到阈值时，把 `kill_area` 缩到 128×128 灰度（/255）跑模型；
  输出是 logit，sigmoid 后 ≥ `FIELD75_VISION_KILL_CNN_THRESHOLD`（默认 0.5，Hive 配置）即算命中。
  探针（`design-src/crops/vision-probe-valorant2.png`）：合成徽章 prob **1.0000**；普通桌面截图
  logit −6.43（prob 0.0016）。
- **HP / 低血量**：每帧把 HP 区（x=770,y=1345,100×45）缩到 64×32 灰度（/255）跑模型；三个 11 类头的
  argmax 中 0–9 为数字、10 为空位，跳过空位拼成 0–100 的 HP。用 Hive 的 `num/*.png` 数字模板拼出
  「100」放进 HP 区的合成图，探针输出 `raw=[(1,…),(0,…),(0,…)] decoded=Some(100)`；空画面解出 None。
  HP 在 1..=`FIELD75_VISION_LOW_HP`（默认 30）且已重新武装、距上次 8 秒以上 → `valorant_low_health`
  （「血量过低 · HP N」，图例「血量过低」）；HP > 40 或解不出（离开对局）后重新武装。已识别英雄时接入状态
  显示「· HP N」。
- **回合胜负（OCR）**：`round_config.text_area`（x=1160,y=210,240×115）裁剪后等比缩到高 48（宽上限 640），
  `(v/255−0.5)/0.5` 转 NCHW，跑 PP-OCRv3 rec，CTC 贪心解码（`ppocr_keys_v1.txt` 6623 字 + 空位 + 空格）。
  文字含 `VICTORY` /「胜」→ 胜，含 `DEFEAT` /「败」→ 负；每 `FIELD75_VISION_ROUND_MS`（默认 350ms）识别一次，
  同一结论连续 2 次且距上次 8 秒以上 → `valorant_win`（回合胜利）/ `valorant_lose`（回合失败）。
  默认开启（`FIELD75_VISION_ROUND=0` 关闭）；拼「VICTORY」横幅的合成图 OCR 返回 `"VICTORY"` → Some(true)。
  原先的红/绿主色启发式已删除（在亮色普通界面上会误报）。
- **切换 / 降级**：任一 ONNX 调用失败只提示一次并记到 `onnx_note`，界面状态追加「ONNX 不可用（仅模板识别）」，
  其余模板识别 / 技能 / 三角洲图标照常工作。

### 事件接线与界面

- 视觉事件与 GSI / tosu 一样走 `hub.push_game_event` → 键盘灯环叠层；游戏联动页「选择游戏」为
  3 列 × 2 行：CS2 / Dota2 / osu! · VALORANT / 三角洲行动 / 通用；新增两个页签的图例（VALORANT 含
  「血量过低」）、`hub.vision` 状态（运行中 · fps · 帧数 · 英雄 / HP / 匹配）、测试按钮。
- 进程自动选择：`CreateToolhelp32Snapshot` 找 `VALORANT-Win64-Shipping.exe` /
  `DeltaForceClient-Win64-Shipping.exe`；`FIELD75_VISION_GAME=valorant|deltaforce` 可强制；
  `game_enabled` 总开关关闭时视觉线程停下。后台默认 5fps（`FIELD75_VISION_FPS`）。

### 验证

- 单元测试（`cargo test`）：视觉 8 项全部通过——`hero_identification_from_skill_bar`（jett/sage/chamber）、
  `skill_release_triggers_on_icon_darkening`、`kill_badge_template_triggers_after_two_frames`、
  `spike_icon_template_triggers`、`round_ocr_text_keywords`、`hp_digits_decode_to_number`、
  `deltaforce_icon_matches_by_white_glyph_shape`、`onnx_models_run_on_synthetic_crops`（kill CNN 空白
  < 0.2 / 徽章 > 0.5，HP 空画面 None）。
- 合成截图探针（`FIELD75_VISION_PROBE=<png>`，图在 `design-src/crops/vision-probe-*.png`）：
  - VALORANT（`vision-probe-valorant2.png`，含 jett 技能栏、徽章、「100」血量和 VICTORY 横幅）：
    `hero best = jett (avg coarse ncc 1.000)`、`kill best template ncc=0.688`、
    `onnx kill prob (x/255): 1.0000`、`onnx hp decoded=Some(100)`、
    `onnx ocr round text_area: "VICTORY" -> Some(true)`、`spike full=1.000`；
  - 三角洲行动：`headshot_kill score=0.891`、`knockdown score=0.837`（阈值 0.83）。
- 实时循环：`FIELD75_VISION_GAME=valorant` 强制跑桌面，页面显示运行状态与 fps（debug 构建）；
  一次 BitBlt 抓屏失败也只在页面上显示原因，不崩。
- **未在真实对局验证**：本机没有跑 VALORANT / 三角洲行动对局。模型与阈值来自 Hive 配置 + 合成截图；
  真实 HUD 的比例 / 字体 / 语言（中文客户端的回合文字为「胜利 / 失败」已按关键字兼容，但未验证）与 ROI
  仍需用真实截图校准：`FIELD75_VISION_PROBE=<png>` 会打印模板分数、CNN 概率、HP 解码与 OCR 文本。
- **当时仍未做的 Hive 部分**：受击方向弧线、三角洲 `rare_loot.onnx` 音频、保险箱 / 撤离 OCR、脚步 ONNX——
  前几项已在下一节「第七轮补充」里补上，脚步 ONNX 仍因 Hive 包里没有模型文件而缺。
- **分发注意**：`onnxruntime.dll` 是 MIT 的 Microsoft ONNX Runtime；ONNX 模型与键表来自 Hive 安装包，
  照用户要求本地照抄使用，若要对外分发请先确认 MelGeek 的许可。内嵌后 exe 体积增加约 24 MB。

### 第七轮补充：受击弧线 / 三角洲 OCR / rare_loot 音频（2026-12-16）

继续把上一节里「仍未做」的几项按 Hive 素材补齐（模型与规则仍照抄 Hive）：

- **三角洲行动 OCR（破解成功 / 撤离成功 / 大厅）**——逆向 `MelGeek Lighting Effect Service.exe` 找回 Hive 的规则表：
  - 坐标系是 **1280×720 基准**，运行时按 `min(w/1280, h/720)` 等比缩放并居中（Hive `0x1400cdf50`）；
  - 规则表（`.data` `0x1401b31c0`，每条 64 字节）：
    - `safe_unlocked`：矩形 (742, 349, 147, 32)，阈值 0.07，id 4，关键字 **破解成功 / CRACKED**；
      缩放后到 2560×1440 为 (1484, 698, 294, 64)；命中且 10 秒冷却（`detection.json` 的
      `cooldowns.safeUnlockedSeconds`）→ `deltaforce_safe_unlocked`（「破解成功」）。
    - `extraction_succeeded`：矩形 (320, 266, 640, 122)，阈值 0.1，id 5，关键字 **撤离成功 / EXTRACTED**；
      缩放后 (640, 532, 1280, 244)；10 秒冷却 → `deltaforce_extraction_succeeded`（「撤离成功」）。
    - 大厅判断（`0x1400d2150` / `0x1400d1a70`）：顶部两个小矩形 (92, 29, 74, 35)、(91, 18, 68, 29) 做 OCR，
      命中「含『游戏』/ ≤4 字且以『开始』开头 / START / GAME」→ 大厅，每秒重查、离开 4 秒后解除；
      大厅期间抑制稀有物资音频提示（Hive 的 `[DeltaForce] rare loot lobby check` 同义）。
  - 每个矩形先按亮像素占比预筛（<0.008 跳过 OCR），再走 PP-OCRv3 rec；文本去空白后中英文关键字比。
- **三角洲行动 rare_loot.onnx 音频**：
  - 模型 `rare_loot.onnx`（来源 `deltaforce/model/`，输入 `[1,32000]` float32 / 16 kHz 2 秒波形，
    输出 `[1,1]` 概率），参数取 `detection.json` / `rare_loot.json`：阈值 0.8、rearm 0.4、冷却 0.5s、
    `stereo_mix=(L+R)/√2`。
  - 新增 `src/game_audio.rs`：在默认输出设备开独立 WASAPI loopback 流（cpal，与音乐律动页互不干扰），
    原生采样率混成单声道存约 2.4 秒环形缓冲，线性重采样出 16 kHz × 2 秒窗口；视觉线程每 200ms 取窗口跑
    `rare_loot.onnx`，非大厅且 ≥0.8 → `deltaforce_rare_loot`（「稀有物资」）。
  - 设备失效（StreamInvalidated / DeviceNotAvailable）会重建，Xrun 忽略；无设备时界面追加「音频采集不可用」，
    每 5 秒重试。**实测**：本机 cpal loopback 启动成功（44.1 kHz），播放测试音时 `window_16k()` 能取到完整
    32000 点窗口；零波形输入模型输出 0.1082（<0.8）。
- **VALORANT 受击方向弧线（近似 Hive 参数）**：
  - Hive 用 OpenCV 拟合红色受击弧线（`0x1400decf0`，环带/圆弧/角度计算），参数默认值在 `0x1400deb70`：
    `search_radius=410`、`arc_thickness=10`、`min_arc_points=600`（可被 `plugins/valorant.json` 的 `arc`
    对象覆盖）。事件是 `valorant_hp` 里带 `arc_start / arc_end / arc_length`（`0x1400dac50`）。
  - 本版没有逐像素复刻 OpenCV 拟合，而是用同参数做了**环带红色像素直方图**：以画面中心为圆心，
    半径 410 ± thickness/2 的环带里找亮红像素（r>135 且 r-g>45、r-b>35），按 1° 分桶（0°=正上顺时针），
    找连续弧段（允许 2° 小缝），像素数 ≥ `min_arc_points` 即判受击，按角加权中心映射成八方向
    （上 / 右上 / 右 / 右下 / 下 / 左下 / 左 / 左上）→ `valorant_damage`（「受击 · 左」等，1.1s 冷却）。
    环境变量 `FIELD75_VISION_ARC_RADIUS` / `FIELD75_VISION_ARC_THICKNESS` / `FIELD75_VISION_ARC_MIN_POINTS`
    可调。
  - **HP 变化事件**：`valorant_hp_e2e.onnx` 解出的 HP 变化（≥300ms 间隔）→ `valorant_hp`（「HP 100 ↓ 85」）；
    低血量仍单独发 `valorant_low_health`。
  - 合成图探针（`vision-probe-valorant3.png`，左侧 270° 画 30° 红弧）：`damage arc: Some("270.0° 左 / 2021 px")`；
    空画面 `None`。
- **三角洲 OCR 合成图探针**（`vision-probe-deltaforce2.png`）：`ocr deltaforce_safe_unlocked: text="破解成功" -> true`、
  `ocr deltaforce_extraction_succeeded: text="撤离成功" -> true`、两个大厅矩形识别出「开始游戏」→ lobby=true；
  图标 `headshot_kill 0.891` / `knockdown 0.837` 不变。
- **仍未做**：三角洲行动脚步 ONNX——Hive 安装包任何 rcc/app 文件里都没有该模型（`detection.json` 里
  `audio.footstep.enabled=false`，只有加载失败字符串「Expected verified 16 kHz, one-second footstep model」）；
  三角洲行动低血量 / 其它 OCR 区域没有对应配置表，未猜；VALORANT 受击弧线是近似实现，未在真实对局校准。
- **新增测试**（`cargo test` 视觉 13 项全部通过）：`deltaforce_text_rules`、`valorant_damage_arc_points_left`、
  `deltaforce_rare_loot_state_machine`、`rare_loot_onnx_runs`、`game_audio_tap_starts_without_panicking`
  （无音频设备时跳过，有设备时最多等 4.5 秒看 `window_16k`）。

### 性能：ROI 裁剪归一化 + release 基准（2026-12-16）

**1. 去掉整屏重采样（ROI 裁剪归一化）**
- 之前 `Frame::from_bgra_2560` 每帧把整个屏幕双线性缩放到 2560×1440（1080p 下 debug 实测 236 ms/帧，是最大瓶颈）。
- 现在 `Frame` 直接保存**原生分辨率缓冲**（抓屏 BGRA / 探针 RGB），逻辑坐标仍是 2560×1440：
  - 点采样（三角洲白色掩码扫描、受击红弧环带、`luma_clamped`）用预计算的 `sx_scale / sy_scale` 做最近邻映射；
  - ROIs（英雄模板细化 `region_luma`、HP/kill CNN `resize_gray_roi`、回合/三角洲 OCR `crop_rgb_roi`）和三角洲图标 patch 采样
    直接按逻辑 ROI 双线性采原生缓冲（`luma_logical_center` / `rgb_logical_center`），不再经过整屏中间图；
  - 2560×1440 原生输入（测试/探针）时映射是恒等 + 整数像素采样，结果与原实现逐像素一致。
- 三角洲图标 patch 改为双线性后，1080p 合成图分数从 `headshot 0.835 / knockdown 0.804` 提升到
  `0.846 / 0.819`；`FIELD75_VISION_DF_THRESHOLD` 默认从 0.83 调到 **0.78**（Hive 配置 0.83 离本实现
  半分辨率掩码 + 紧包围盒 NCC 的上限 0.84–0.89 太近；要严格照 Hive 可设回 0.83）。
- 1080p 原生探针（`vision-probe-*-1080p.png`）验证全部识别仍正常：
  VALORANT `hero jett coarse ncc 0.983` / `kill template 0.691` / `spike 0.931` / `damage arc 1957 px 左` /
  `HP 100` / `OCR "VICTORY" -> Some(true)`；三角洲 `headshot_kill 0.846` / `knockdown 0.819` /
  OCR 破解成功、撤离成功、开始游戏（lobby=true）全部通过。

**2. release 基准**（`cargo test --release bench_timing -- --ignored --nocapture`；合成 1080p 原生帧，
VALORANT 20 帧含 jett 技能栏/徽章/HP100/VICTORY，三角洲 20 帧含图标/OCR + rare_loot 音频）

| 项目 | debug | release |
|---|---|---|
| 整屏 1080p→2560×1440 双线性归一化 | 236 ms/帧 | 已移除（每帧只复制原生 BGRA，约 1 ms 内） |
| VALORANT `detect` 平均 | 26.7 ms → 37.4 fps | **6.0 ms → 166.7 fps** |
| 三角洲 `detect` 平均（图标 + OCR 分摊） | 109.9 ms → 9.1 fps | **22.6 ms → 44.3 fps** |
| 三角洲 rare_loot 音频推理（热） | — | 1.9 ms / 每次 200ms 窗口（分摊约 0.95 ms/帧） |
| `kill_detector.onnx` 单次 | ~0.21 ms | ~0.21 ms（C++ ORT 本身已优化） |
| `valorant_hp_e2e.onnx` 单次 | ~0.11 ms | ~0.10 ms |
| PP-OCRv3 rec 640×244 单次 | ~8.3 ms | ~6.8–7.6 ms |

- 视觉循环默认 `FIELD75_VISION_FPS=5`（200ms 预算）在 release 下余量很大（VALORANT 6ms、三角洲 22.6ms+音频约 1ms）；
  可调到 `FIELD75_VISION_FPS=15`（预算 66ms），VALORANT 与三角洲都能跟上；抓屏（GDI BitBlt）耗时另计。
- 结论：ONNX 只占小头，真正的提速来自去掉整屏重采样 + release 优化；GPU（DirectML）在现有模型上最多再省
  每次 OCR 几毫秒、音频几毫秒，不是必需。若仍要接 GPU，只对 OCR 与 `rare_loot` 开 DirectML EP、其余留 CPU。

### 第八轮：2560×1600（16:10）视频校准 — VALORANT（2026-12-16）

用真实 2560×1600 视频校准并验证（用户提供：`E:\Users\Star\Videos\NVIDIA\Valorant\Valorant 2026.06.03 - 17.00.54.01.mp4`，
2560×1600 / 60fps / 33.9s；画面是游戏回放的录屏，底部和顶部带视频播放器控件条）：

```powershell
ffmpeg -i <video> -vf fps=5 -q:v 2 -y <dir>\f_%04d.jpg
$env:FIELD75_VISION_REPLAY="<dir>"; $env:FIELD75_VISION_REPLAY_FPS="5"; $env:FIELD75_VISION_GAME="valorant"
field75-gpui.exe   # 按文件名顺序回放图片、用真实检测器状态机推进时间，打印带时间戳的事件
```
（`FIELD75_VISION_REPLAY` 是新增的 CLI 入口：读目录里排序后的 png/jpg，逐帧喂给检测器，不启动 GUI。）

**校准结论与改动**

1. **16:10 HUD 坐标映射**：VALORANT 在 2560×1600 上是**以顶边中点为中心、按高度等比放大**
   `scale = sh/1440 = 1.111`：`x' = sw/2 + (x-1280)*scale`、`y' = y*scale`。
   实测：Sage 技能图标在原生 71×71、左上角 x=992/1159/1327/1494、y=1452；HP「100」在原生 x=719..816、y=1494..1544 —
   与 2560×1440 逻辑坐标按上式映射完全吻合（`Frame.scale` 统一改为 `sh/1440` 的等比缩放；16:9 分辨率结果不变，
   如 1920×1080 仍是 `s=0.75`）。
2. **英雄模板取反**：Hive 的 `hero/*.png` 是「白底黑图标」负片，游戏画面里是「白图标 + 动态场景背景」。
   加载时反转亮度（`255 - luma`）后真实画面 NCC 0.92–0.98（Sage 平均 0.873；修正前只有 0.16）。
   原有合成探针 `vision-probe-valorant*.png` 也同步改为反转图标 + Spike 3× 尺寸。
3. **Spike 红三角**：真实画面里顶部红三角约 106×108（Hive 模板 34×31 的约 3 倍），灰度 NCC 只有 0.24；
   改为**红色掩码形状匹配**（`R>100 & R-G>40 & R-B>40`，红像素包围盒归一到模板红掩码 32×30 算 IoU，阈值 0.4）：
   画面有红三角时 0.50–0.85，没有时 0.0（视频里 0.2s 检出 `valorant_spike_planted`）。
4. **回合横幅 OCR（力克千钧）**：Hive `text_area` 240×115 放不下 2560×1600 的「力克千钧」横幅
   （实测横跨原生 x1045..1510、y250..365）。`round_ocr_step` 先照旧 OCR `text_area`（VICTORY/DEFEAT 不变），
   返回 `None` 时再用宽区域逻辑 ROI `(1020,195,520,170)` 兜底；关键词加入 `千均/千钧`，命中「力克千钧」→ `valorant_win`。
5. **HP 数字**：Hive 的 `valorant_hp_e2e.onnx` 在真实画面上会在手部遮挡、低血量红底时误读
   （100→10/1，8→5/1）。新增 Hive `num/0..9.png` 模板（`assets/vision/valorant/num.bin`，字形裁切后 24×32 二值）
   做白度通道 `min(R,G,B)`（白色与低血量粉红数字都 >205，皮肤/红底/场景被压掉）→ 8 连通域 → 与 0..9 模板 IoU（≥0.72）
   → 槽位布局校验（1/2/3 位数字居中位置）→ 解码 HP；模板不可靠时保持上次稳定值，ONNX 模型仅作兜底。
   视频回放中 HP 事件精确为 **100 → 74 → 34 → 8 → 100**。
6. **击杀 CNN 门控**：视频底部播放器控件条正落在击杀 ROI 里，12.0s 时模板被控件骗到 0.696（但 CNN 概率只有 0.0002）；
   两次真实击杀则是模板 0.54/0.45、CNN 0.75/0.67–0.97。改为模板命中还要求 CNN ≥0.05（或 CNN ≥0.5 单独命中），
   16:9 真实击杀在 17.8s（击杀播报「羲和泉 [手枪] ChiliAim」）与 30.6s（「羲和泉 [手枪] 索尼克」）都命中，12.0s 误报消失。
7. **受击弧线**：环带扫描改回逻辑坐标（2560×1440 圆心/半径 410，映射到 2560×1600 是原生圆心 (1280,800)、半径 ~455 的正圆，
   不再是拉伸椭圆）；并且只在「HP 能读出且 1.5s 内刚掉过血」时判受击，避免购买阶段/回放控件红元素误报。
8. **技能释放检测**：旧实现按整块亮度/NCC 判断，场景背景变化会误触发、暗的终极技能图标抖动也会误报。
   改为**字形/背景不透明度** `alpha=(字形均值-背景均值)/max(40,255-背景均值)`，并以绝对下限 0.55 才认为「亮起可用」；
   同帧多槽同时变化（回合结束/购买阶段整体变暗）忽略，回合结算时重置英雄/技能基线。视频里只剩 13.6s 的
   `sage · 技能1`（C 屏障图标 alpha 从 0.84 掉到 0.20 后一直保持暗色，真实释放/冷却）。

**视频回放结果（5fps，170 帧，共 12 个事件）**

| 时间 | 事件 | 画面核对 |
|---|---|---|
| 0.20s | `valorant_spike_planted` | 顶部红色 Spike 指示在 0–24s 持续可见，约 28s 后消失 |
| 13.60s | `valorant_skill` sage · 技能1 | C 屏障图标 alpha 0.84→0.20（进入冷却） |
| 17.80s | `valorant_kill` 击杀 | 击杀播报「羲和泉 [手枪] ChiliAim」+ 中央击杀徽章 |
| 26.60s | `valorant_hp` 100 ↓ 74、`valorant_damage` 受击·右 | 交火掉血与受击方向 |
| 27.00s | `valorant_hp` 74 ↓ 34 | 连续掉血 |
| 27.20s | `valorant_win` 回合胜利 | 顶部「力克千钧」横幅 |
| 27.40s | `valorant_hp` 34 ↓ 8、`valorant_low_health` HP 8 | 低血量 |
| 27.80s | `valorant_damage` 受击·右 | 仍在上次掉血 1.5s 窗口内的受击弧线 |
| 30.60s | `valorant_kill` 击杀 | 击杀播报「羲和泉 [手枪] 索尼克」 |
| 32.80s | `valorant_hp` 8 ↑ 100 | 下一回合重生/购买阶段 |

- 核对：2 次击杀与右上角击杀播报一致；12.0s 的控件误报击杀、21.0/26.8s 的假治疗、31.8s 的购买阶段假技能全部消除；
  HP 变化与画面数字一致；回合胜利、Spike 已安装、Sage 技能1 均与 HUD 状态一致。
- 局限：视频是 5fps 抽帧、且是「回放的回放」（带播放器控件覆盖），不是完整实机对局；低血量/遮挡帧读不出数字时会保持上次 HP；
  受击弧线仍是环带直方图（未做 Hive 的 OpenCV 圆弧拟合），方向/角度只作近似；三角洲行动未提供 16:10 视频，
  其 OCR ROI 仍按 2560×1440 逻辑坐标（图标/音频与分辨率无关，16:10 未验证）。
- 改动后 release 基准（更新过的合成探针）：VALORANT `detect` 6.05ms → **165.2 fps**（detect only）；三角洲仍走同一
  `Frame` 路径（16:9 行为不变）。实时视觉循环默认 5fps（可调 10–15fps）余量充足。

### 升级 PP-OCR 模型 / ONNX Runtime 的性能实测（2026-12-16）

问题：换更新的 PP-OCR rec 模型、或升级 ONNX Runtime 版本，能不能让识别更快？结论：**不能，当前 Hive PP-OCRv3 + ORT 1.22 已经最快**，不建议升级。

**测试方法**：同一份 `ocr_text`（RGB、高 48 等比缩放、`(v/255-0.5)/0.5`、CTC 贪心解码、CPU EP 单线程 `intra_threads=1`），
用真实裁剪图各跑 3 组 × 20 次取平均；模型分别来自 ModelScope RapidOCR v3.4.0：
- PP-OCRv3：Hive 自带 `ch_PP-OCRv3_rec_infer.onnx`（10.2MB，6625 类，当前默认）
- PP-OCRv4：`ch_PP-OCRv4_rec_infer.onnx`（10.4MB，6625 类，`ppocr_keys_v1.txt`）
- PP-OCRv5 mobile：`ch_PP-OCRv5_rec_mobile_infer.onnx`（15.9MB，18385 类，`ppocrv5_dict.txt`）
- ONNX Runtime：Hive 的 1.22 DLL（11.8MB）vs 官方 1.32.0 win-x64 DLL（19.6MB；`ort` rc.15/api-22 可直接加载）

**延迟（ms/次，CPU 单线程）**

| 配置 | VICTORY 探针 240×115（tw=100） | 力克千钧 520×170（tw=147） | 三角洲 破解成功 294×64（tw=221） | 三角洲 撤离成功 1280×244（tw=252） |
|---|---|---|---|---|
| **v3 + ORT 1.22（现状）** | **5.86** | 8.70 | **12.00** | **13.86** |
| v3 + ORT 1.32 | 5.82 | 8.18 | 12.34 | 13.80 |
| v4 + ORT 1.22 | 6.80 | 9.74 | 14.56 | 16.63 |
| v4 + ORT 1.32 | 7.06 | 9.78 | 14.75 | 17.33 |
| v5 mobile + ORT 1.22 | 6.80 | 9.84 | 14.63 | 16.64 |
| v5 mobile + ORT 1.32 | 7.07 | 9.76 | 15.12 | 17.37 |

（另一轮 `tw=101` 大厅裁剪：v3 5.88、v4 7.14–7.32、v5 7.03–7.85ms，趋势一致。）

- **OCR 模型升级**：v4 / v5 mobile 比 v3 慢约 **15–25%**（模型更深、v5 输出类别 18385 vs 6625，体积 +56%）。
- **ONNX Runtime 升级**：1.32 与 1.22 在所有裁剪上差异在 ±5% 噪声内，没有实质提速；DLL 从 11.8MB 涨到 19.6MB。
  `bench_timing` 小模型同样无变化（kill 0.206ms / hp 0.098ms / rare_loot 2.0ms / VALORANT detect 5.3–5.6ms）。
- **准确率（同样裁剪）**：宽区域「力克千钧」三个模型都读对；「破解成功」都对；v4 把大厅「开始游戏」读对（v3 读「并始游戏」），
  但 v5 在撤离成功裁剪上多输出「破腰功力」、大厅读「升始游戏」；窄 text_area 都是残句（我们本来就靠宽区域兜底）。
  当前关键词规则用 v3 已能命中，换模型没有实际收益。
- **真正的耗时变量是输入宽度**（v3 单线程）：tw=64→3.9ms、100→5.8ms、147→8.2–8.7ms、221→12ms、252→13.9ms、
  320→17.4ms、640→36.8ms（约 0.055ms/px，近似线性）。想省 OCR 时间应缩窄 ROI / 降低 OCR 频率，而不是升级模型。
- 单线程是应用的刻意选择（后台灯效不抢 CPU）；GPU/DirectML 路径未测（官方 GPU 包体积大，且这几个毫秒级小模型收益有限）。

复现：`FIELD75_OCR_MODEL=<onnx> FIELD75_OCR_DICT=<dict.txt> [FIELD75_OCR_BGR=1] [ORT_DYLIB_PATH=<dll>] cargo test --release ocr_model_bench -- --ignored --nocapture`
（默认不设这些环境变量时仍用内嵌 PP-OCRv3 + ORT 1.22，行为与之前完全一致）。

## 第九轮：游戏叠层颜色映射校准（2026-12-17）

用户反馈「颜色映射不太对」「色相整体偏移」。逐项排查后定位到三处叠加因素，均已修并实机确认：

### 1. 0xDD 帧通道顺序核对：每灯 3 字节就是 R,G,B

- `FIELD75_HID_TEST_HEX=FF0000`（纯红字节）→ 键盘亮红；纯绿 → 绿；纯蓝 → 蓝；复测 `#FFD23C` → 金黄、`#00FF00` → 绿。
- 排查中曾因「叠层里的金色/红色看着发蓝」怀疑成 BGR，改过一版打包顺序；复测确认那是**误判**，
  已恢复 RGB 直发（`pack_led_bytes` 恒等，注释写明不要交换通道），并加单元测试 `led_bytes_are_packed_rgb`。
- 0xDD 回包探针：每块 `AA DD` 回包 1–2 ms，帧写入即时生效，不是传输延迟。

### 2. 叠层混合公式（`engine.rs::apply_overlay`）

- **旧公式**：`base*(1-amt) + event*amt`，环外固定 30% 混合（环处 `0.30+0.85`），再用 `(1-t)^1.6` 衰减。
  在默认青→粉渐变（70% 亮度）上，红色事件在左半会被混成灰蓝（约 `#4C7A8F`），半程就衰减到 ~10% —— 肉眼
  很难分辨事件色，看起来像「颜色传错/偏色」。
- **新公式**：整把键盘先**覆盖为事件原色**（中心扩散环处 100%、其余 80%，只做亮度调制不改色相），
  随 `t` 按 `1-t` 变暗，末段 30% 交叉淡回基础灯效。叠层期间的色相就是事件色本身，与界面图例一致。
- 单测 `overlay_replaces_with_event_color_then_fades_back`：`t=0` 纯红（青底不渗入）、`t=0.5` 变暗但不混色、`t=1` 还原基础灯效。

### 3. 事件配色调整（`games.rs::color_for` 与界面图例 `main.rs::game_events` 同步）

| 事件 | 旧色 | 新色 | 原因 |
|---|---|---|---|
| VALORANT 击杀 | 橙 `#FF7828` | 金 `#FFD23C` | 和受击红几乎分不清（实测反馈） |
| VALORANT 血量变化 | 橙 `#FFA050` | 蓝 `#4C8DFF` | 和击杀橙/受击红挤在一起 |
| 受击方向 / Spike 已安装 / 血量过低 / 炸弹安装 | 浅红 `#FF3C3C` / `#FF5050` | 纯红 `#FF0000` | 浅红偏粉，键盘上看着不像红色（实测反馈「浅红」问题） |
| 技能紫 | 蓝紫 `#AA5AFF` | `#D04DFF` | 偏蓝，看着像蓝紫 |
| 失败灰 | `#6E6E8C` | 中性灰 `#8C8C8C` | B 偏高，看着偏蓝 |

（CS2 / Dota2 / 通用 页与切换事件里有共用 match 分支，已同一批更新；`deltaforce_rare_loot` 仍为金 `#FFD23C`。）

### 4. 新增叠层实测探针

- `FIELD75_HID_OVERLAY_PROBE=1`：走与应用完全相同的路径（默认渐变 70% → `render_frame_ext` → `apply_overlay` → 0xDD），
  依次循环 6 个 VALORANT 事件（击杀 / 受击 / 技能 / 回合胜利 / 血量变化 / 回合失败），每段 3 秒，默认 2 轮；
  `FIELD75_HID_TEST_SECS=<轮数>` 可改轮数。
- 加 `FIELD75_OVERLAY_PROBE_STATIC=1` 时每段整 3 秒**恒亮纯事件色**（`t=0`，不衰减、无间隔），用于逐色核对。
- 本体路径（`push_game_event` → 引擎线程 `apply_overlay` → `write_frame`）未改，只改 `apply_overlay` 与 `color_for`。

### 5. 实机确认（2560×1600 桌面，用户肉眼）

- 静态模式六段纯色循环：金 `#FFD23C` → 纯红 `#FF0000` → 紫 `#D04DFF` → 绿 `#00DCAA` → 蓝 `#4C8DFF` → 灰 `#8C8C8C`，
  用户确认「六段都对」。
- 动态叠层（整把先事件色再 1.8s 淡回渐变）下，红/金不再被青底混成蓝；视觉图例与键盘实际颜色一致。
- 回归：`cargo test` 25 通过（+2 ignored），`--features snapshot` 27 通过（+2 ignored）。

## 第十轮：Hive 式音频律动重建（2026-12-17）

用户反馈「那几个音频律动效果都不是很明显」。对照 Hive 的 `MelGeek Lighting Effect Service.exe`（四个渲染器类的
vtable / 反汇编，见 `../rea-hive/NOTES.md`）重做了分析链路与四个渲染器。Hive 侧证据：`MusicEffect`（vtable 0x1401727c8）
每帧把频谱 + dt（clamp 0–0.1 s）+ 灯位交给实现 `IAudioEffectRenderer` 的四个类：`DynamicFrequencyRenderer`
（vtable 0x140171108）、`RadialPulseRenderer`（0x140171140）、`BeatCircleRenderer`（0x140171178）、
`KaleidoscopeRenderer`（0x1401711b0）。每类持有自己的状态；render 里能看到 `clamp(0,1.4)`、噪声门 `0.035`、
`pow(v,1.05)`、`pow(v,0.82)*0.78`、`expm1` 平滑（τ=0.04/0.22/0.12 s）、gamma `0.454545 = 1/2.2` 等常量。
参数与默认色来自服务端默认配置构建函数 0x14004cc20：频谱 #FF0000→#0000FF、centerColor0..3
#FF0000/#BE00FF/#FFF500/#00FF46、beatSpotColor #FFFFFF、kaleido #1941FF/#FF145F、petalCount 8、expansionRange 0.92。

### 1. 音频分析（src/audio.rs）

- 频段 16 → **32 个对数频段（40 Hz–16 kHz）**；`AudioFrame.bands` 仍是固定数组（保持 Copy）。
- 分析周期 50 ms → **33 ms**（2048 点 Hann 窗，44.1/48k 下约 46 ms 窗、有重叠，不漏瞬态）。
- **AGC**：按全局峰值归一化（峰值每帧 ×0.994 缓慢回落），相对值再开平方把 5–20% 的弱频段抬到 0.2–0.45；
  高段加 +0.045/段的倾斜补偿。`AudioFrame.bands` 输出 AGC 后的 0..1，灵敏度/门限/pow 交给渲染层（与 Hive 分工一致）。
- **攻击/释放平滑**：τ=40 ms（上升）/220 ms（回落），`state += (target-state)*(1-exp(-dt/τ))`。
- **节拍**：低频（40–123 Hz 六段）最大值的上升通量 > 0.03 + 超过慢均值 18% + >0.35，150 ms 不应期；
  命中后包络 `exp(-t/0.11)`，0.30 s 后归零（不再用线性 220 ms）。
- 实测：`FIELD75_AUDIO_PROBE=system` 播 60/440/2000 Hz 合成测试音，系统回环读到 level 0.53 / bass 0.50 /
  低频段 0.36–0.64 / 440 Hz 段 0.47 / 2 kHz 段 0.21（旧实现整体被压到 0.1 左右）。

### 2. 渲染器（src/engine.rs）

- 新增 `AudioFxState`（引擎线程循环外常驻）：`prev_beat`、烟花环 `burst_r/burst_e`、扩散相位、星芒相位；
  `render_frame_state(..., &mut fx)` 是引擎入口；`render_frame_ext` 每次新建状态（单测 / 探针兼容）。
- 渲染层预处理同 Hive：`v = clamp(x·sens·1.4, 0, 1.4)` → `v < 0.035` 记 0 → `pow(v, 1.05)` 限 1。
- 输出端：`audio_shape = pow(v, 0.82) * 0.80` + **gamma 2.2**（`x/255*k` 后 `pow(1/2.2)`）；非音频效果输出路径未动。
- 四个效果：
  - **律动频谱**：方向 0/1/2 的柱高 + 柱顶亮帽（σ=0.035 的高斯）+ 节拍脉冲；颜色沿 x 由起点→终点。
  - **中心扩散**：按 (u,v) 到中心距离的径向环（相位向外推进）、4 色调色板按半径循环、节拍内圈脉冲；
    参数 `expansionRange`（默认 0.92）/`expansionSpeed`。
  - **烟花盛放**：节拍上升沿触发；窄高斯主环（σ=0.11）+ 内副环（0.62r）+ 中心白色高光（σ=0.12）；
    环半径按 `radiusScale`、推进按 `expansionSpeed`、能量按 τ=0.36 s 衰减；颜色起点→终点、高光 #FFFFFF。
  - **星芒乐动**：`petalCount`（默认 8）个花瓣 `max(cos(kθ+phase), 0)^1.2`，径向 + 节拍衰减，起点/终点双色。
- 参数滑块（按效果显示）：律动频谱=灵敏度/节拍/方向；中心扩散=灵敏度/范围/扩散速度；烟花=节拍/灵敏度/半径/扩散速度；
  星芒=灵敏度/节拍/花瓣/速度；亮度与帧率共用。新参数进 `LightState` / `Scene`（serde 带默认值，旧 scenes.json 可读）。
- 默认色：律动频谱 #FF0000→#0000FF、烟花 #FF5A1F→#FFFFFF、星芒 #1941FF→#FF145F；中心扩散 4 色色板在颜色区展示。
  切换音频效果且当前颜色仍是默认值（或上一音频效果的 Hive 默认色）时自动换成该效果的默认配色。
- 节拍触发判定用原始包络 `> 0.45` 的上升沿（与「节拍」滑块的强度缩放解耦，低帧率 / 低节拍灵敏度也能触发）；
  0.11 s 的包络在 20 fps 下也一定能被采到。

### 3. 验证

- `cargo test`：29 passed（+2 ignored）；`--features snapshot`：31 passed（+2 ignored）。
- 新增单测：`analyzer_bands_peak_near_sine_frequency`（500 Hz → 第 13 段）、`analyzer_detects_bass_beats`、
  `analyzer_music_like_signal_has_usable_levels`（合成 120 BPM 鼓 + 和弦，平均段幅 0.16）、
  `audio_effects_are_bright_with_demo_audio`（demo 音频 3 秒：四效果峰值 211–225，亮灯通道均值 88–120）。
- 4 张界面快照（`FIELD75_DEMO=1`）：`../shots/audio-rhythm.png`、`../shots/audio-radial.png`、
  `../shots/audio-firework.png`、`../shots/audio-starlight.png`。
- **未在真实音乐 + 实机上由用户确认**，这一步留给用户试听反馈。

## 补丁：VALORANT「Spike 已安装」误报修复（2026-12-17）

用户实机日志里 `[game] valorant_spike_planted: Spike 已安装` 整场反复刷屏（掉血 / 低血量 / 买枪阶段都会冒），
远多于「每回合最多一次」。排查后确认是评分公式问题，不是采样/时序问题。

### 先看 Hive 的实际情况（反汇编 `MelGeek Lighting Effect Service.exe`）

- `heroes.json → spike_config`：`area {1225, 20, 110, 100}`（顶栏中间）、`threshold 0.4`、
  `template_image spike_icon.png`（34×31）、`effect_path spike_effect.png`。
- spike 检测器构造函数 `0x1400e51a0`（对象 0x80 字节，挂在 pipeline+0x38）：读 `area`、`padding`（默认 10）、
  `threshold`、`template_image`；用 OpenCV `imdecode` 读模板，再把模板转成 **纯红掩码**（`R>50 && G<5 && B<5`，
  260/1054 像素）存成 `Mat` —— 和我们的「红掩码」是同一思路。
- Hive 的 `valorant_spike_planted` 事件在回合结算函数 `0x1400db7e0` 里和 `valorant_win/lose` 一起发出，
  条件是 pipeline+0x98 的字节非 0；但在这版二进制里 `pipeline+0x98` **只有清零没有置 1**
  （0x1400db88c / 0x1400de287 / 构造 0x1400d9a13），而 `pipeline+0x38` 的 spike 对象除构造/析构外没有代码读它
  （逐帧函数 `0x1400dddf0` 只调 HP / 技能 / 击杀 / 回合 4 个检测器）。也就是说 Hive 2.1.12 的 spike 识别
  实际上**没接上**，没有可照抄的完整实现；只能沿用它的 ROI / 模板 / 红掩码思路。

### 我们此前的 bug

旧 `spike_step`：ROI 上做 `R>100 && R-G>40 && R-B>40` 红掩码 → 取红 bbox → 把模板 32×30 掩码对齐到 bbox
算 **IoU（只看红色）**，阈值用 Hive 的 0.4。

- 模板红色填充率本身就是 **0.479**（32×30 里 460 px 红）→ **整块纯红的 IoU 就是 0.48 ≥ 0.4**。
- 用实拍帧复核：图标 + 大片红覆盖的帧 IoU 只有 0.44–0.54，仍然过 0.4；实拍正常图标 0.62–0.85。
  阈值 0.4 根本区分不开。
- 实机顶部 ROI 在**受伤闪红 / 低血量红边 / 红色技能 / 红背景**下会变成整片红 → 连续 2 帧就报；
  3 秒看不到又会被重新武装 → 8 秒冷却后再报 → 整场刷屏（日志里 `valorant_spike_planted` 紧贴
  `valorant_low_health: HP 6` 就是原因）。

### 新算法（`vision.rs::spike_step`）

1. **深红掩码**（模板与实拍同一套阈值）：`R>130 && G<90 && B<90 && R-G>90 && R-B>90`。
   实拍图标是饱和深红；受伤红晕/红背景是粉红（G/B 高）或半透明红，进不来。模板红占比降为 0.338。
2. **形状门槛**：红 bbox 宽高都 ≥ ROI 的 55%，长宽比 0.80–1.35（实拍图标 ~106×96 / ROI 110×100）。
   红条、红横幅、零星红块直接 0。
3. **二值形状一致性**：模板掩码按 bbox 映射到实拍掩码，逐格算 `live == template` 的比例（红格与非红格都得对上）。
   纯红块只有模板红占比 **0.338**；实拍 `2026.06.08` 回放 78 个 5fps 图标帧：min **0.713** / p10 0.743 /
   中位 0.793 / max 0.911；`2026.06.03` 回放（大片红场景）26 帧：min 0.671 / 中位 0.825；无图标帧全 0。
   默认阈值 **0.55**（`FIELD75_VISION_SPIKE_THRESHOLD` 可改；不再是 Hive 的 0.4，量纲不同）。
4. **状态机**：连续 2 帧 ≥ 阈值触发、冷却 8 秒不变；重新武装从「15 帧（3 秒）没看到」改为**连续 5 秒没看到**
   （`spike_absent_since` 按时间算），避免红晕导致分数瞬间跌落又在同回合重报。

### 验证（实拍回放，非合成）

- 用 `E:\Users\Star\Videos\NVIDIA\Valorant\` 的 3 段 2560×1600 视频，ffmpeg 抽帧后走 `FIELD75_VISION_REPLAY`：
  - `2026.06.08`（5fps 88 帧；0–15.4s 是 Spike 已安装状态，含多处大片红晕帧）：全段 **只发 1 次**
    `valorant_spike_planted`（t=0.2s），回合胜利 OCR 正常（t=16.8s）；1fps 18 帧同样 1 次。
  - `2026.06.06`（无 Spike 图标）：**0 次**。
  - `2026.06.03`（回放 HUD 的 Spike 图标常驻 26s + 红色背景）：1 次（t=1.0s）。
- 新增单测 `spike_red_block_and_pink_vignette_do_not_trigger`（整块纯红 ROI / 粉红红晕各连跑 4 帧都不发事件）；
  旧 `spike_icon_template_triggers`（真实 RGB 画 3× 图标）仍通过。
- `cargo test`：30 passed（+2 ignored）；`--features snapshot`：32 passed（+2 ignored）。
- **待用户实机复测**：真实对局里受伤红晕场景是否完全压住，需下一次对局确认。

## 屏蔽 VALORANT（无畏契约）相关功能（2026-12-18）

用户反馈 VALORANT 相关功能不好用，要求整体屏蔽。**产品路径全部关闭，代码与素材原样保留**（以后要恢复只需
还原下面几处判断）。历史上第七～九轮与「补丁：Spike」的 VALORANT 内容仅作记录，不再是当前功能。

### 改了什么

- **界面**：游戏联动的「选择游戏」从 6 个页签减到 5 个：CS2 / Dota2 / osu! / 三角洲行动 / 通用。
  `GameTab::Valorant` 枚举、VALORANT 页签、事件图例、说明文字、「测试 · 技能释放」按钮全部移除；
  页签列表收敛为 `main.rs` 的 `GAME_TABS` 常量，单测 `game_tab_tests::valorant_tab_is_gone` 锁住。
  `FIELD75_GAME_TAB=valorant` 不再选中任何 VALORANT 页（回落到 CS2）。
- **自动识别（核心）**：`vision.rs` 不再检查 `VALORANT-Win64-Shipping.exe` 进程（`running_target_processes`
  → 只查三角洲的 `deltaforce_running()`）；`FIELD75_VISION_GAME=valorant|val|vv` 经 `game_choice()`
  直接判为 `Off`（不会落回自动探测，开着游戏也不会触发）；`vision_loop` 只会创建 `DeltaForceDetector`。
  → **不再读屏识别 VALORANT，也不会再发任何 `valorant_kill / valorant_skill / valorant_hp /
  valorant_low_health / valorant_damage / valorant_spike_planted / valorant_win / valorant_lose` 事件。**
- **命令行探针**：`FIELD75_VISION_PROBE` 不指定游戏时只跑三角洲诊断，传 `valorant` 返回
  `VALORANT 屏幕视觉已屏蔽（2026-12-18 用户要求）…`；`FIELD75_VISION_REPLAY` 默认目标改为 `deltaforce`，
  显式传 `valorant/val/vv` 直接报错「已屏蔽」，不再有你之前的「全屏截图塞 2560×1440 抓错区域」。
- **保留但不参与产品运行**：`ValorantDetector` 及其 30 英雄/击杀/HP/OCR 检测代码与 `assets/vision/valorant/*`、
  VALORANT 单测（`vision::tests` 仍会跑，证明代码没被删坏）、`games::color_for` 里的 `valorant_*` 颜色映射
  （通用 `/event` 入口仍可手动喂这些事件名）、`engine.rs` 的 `FIELD75_HID_OVERLAY_PROBE` 调试探针。
  这些不会自己触发。

### 验证

- `cargo test`：**32 passed**（+2 ignored）；`--features snapshot`：**34 passed**（+2 ignored）。
- 新增单测 `vision::tests::valorant_vision_is_blocked`：`valorant/VALORANT/ val /vv/off` 都判 `Off`、
  `deltaforce/df` 判 `DeltaForce`、回放 `valorant` 报错且只接受 `deltaforce`、`game_choice(None)` 自动模式
  即使被强制也绝不会返回 `valorant`。
- 界面快照（`FIELD75_EFFECT=game`，见 `../shots/game-no-valorant.png`）：右侧只有 CS2 / Dota2 / osu! /
  三角洲行动 / 通用 五个页签，无 VALORANT；`FIELD75_GAME_TAB=valorant` 时（`../shots/game-tab-valorant-fallback.png`）
  选中的是 CS2。
- 命令行实测：`FIELD75_VISION_GAME=valorant` + `FIELD75_VISION_PROBE` → 报错已屏蔽；不带游戏 → 只输出
  「三角洲行动 图标诊断」；`FIELD75_VISION_REPLAY` + `FIELD75_VISION_GAME=valorant` → 报错已屏蔽；
  不带游戏 → `replay done: … (game=deltaforce)`。

## 第十一轮：音乐律动配色动态化（2026-12-20）——已撤掉（见第十三轮）

用户反馈音乐律动的灯效配色「太固定」，希望更灵动。上一轮只做了 Hive 的强度/几何还原，颜色本身是静态的：
频谱柱永远红→蓝、中心扩散永远同一组 4 色环、烟花永远橙白环、星芒永远蓝红花瓣。这一轮把颜色本身做成随音乐流动的：

### 1. 默认配色（从 Hive 原色换成「极光 / 霓虹」锚色）

| 效果 | 锚色（起点 → 终点 / 4 色板） | 说明 |
|---|---|---|
| 律动频谱 | `#00E5FF` → `#FF2BD6`（电青 → 霓虹粉） | 沿 x 的渐变锚色，色相再整体流动 |
| 中心扩散 | `#00E5FF` / `#7C5CFF` / `#FF4FA3` / `#FFD84D`（青 / 紫 / 粉 / 金） | 4 色板随色流滚动、每圈波环换色 |
| 烟花盛放 | `#FF4D6D` → `#FFD84D`（玫红 → 金），中心高光仍纯白 | 环上铺方位角色环，白芯不染 |
| 星芒乐动 | `#3EE8FF` → `#A855F7`（冰青 → 紫罗兰） | 由内向外色相渐变 + 旋转 |

`main.rs::audio_default_colors` / `default_palette` 换成上面这套；`LEGACY_AUDIO_COLORS` 保留旧的
Hive 默认色（红→蓝 / 橙→白 / 蓝→红）用于识别「用户没改过的旧默认」——切换效果时仍会自动换成新默认，
但旧 `scenes.json` 里用户自己存的颜色照旧保留。调色板区文字更新为「极光 4 色锚点（青 / 紫 / 粉 / 金）· 色板随色流滚动」。

### 2. 颜色怎么流动（engine.rs）

- 新增通用色相工具 `rgb_hsl`（RGB→HSL）与 `flow_hue(c, deg, sat_gain)`：绕色环旋转色相、低饱和白/灰不变（白热高光不被染色）。
- `AudioFxState` 增加 `hue_phase`（0..1 圈）与 `burst_hue`：每帧 `hue_phase += dt * (0.045 + 0.11·level + 0.16·beat) · color_flow`
  —— 静音也慢转（约 16°/s），越响转得越快，踩到节拍再加速。全部音频渲染器共享这一个色相进度。
- 四个效果各自的动态色：
  - **律动频谱**：锚色渐变 `mix(起点,终点,u)` 不动，叠加 `hue_phase·360° + beat·42° + (频段能量−0.45)·52° + 横扫色波 20°·sin(2πu+1.7t)`；
    响的柱「变调」；柱顶亮帽再泛白 `cap·(0.30+0.45·beat)`。
  - **中心扩散**：4 色板索引 `dn·1.5 + hue_phase·2.0 + beat·0.12` 滚动；结果再叠 `hue_phase·300° + beat·38° + 波峰条纹 26°`；
    节拍落点中心泛白。
  - **烟花盛放**：环颜色按方位角 `atan2(dy,dx)` 铺整圈色相（彩虹环）+ `hue_phase` 旋转；每次节拍上升沿
    `burst_hue += 0.137` 圈 —— 每一发烟花换一个主色；白热高光仍纯白。
  - **星芒乐动**：锚色按花瓣波取，叠 `hue_phase·360° + beat·40° + 半径·120° + 角向色波`，花心略白；
    花瓣旋转的同时整个色环也在转。
- 新增 `LightState.color_flow: f32`（默认 1.0，范围 0–3；`Scene` 同名字段带 serde 默认，旧场景读入为 1.0）。
  滑块「色流」出现在所有音频效果参数区；**拖到 0 就是旧的锚色静态观感**（锚色渐变/固定 4 色按半径），
  调到 3 时色相转速 ×3。`set_param` / `save_scene` / `apply_scene` 已接入。
- 界面里的音频监视器（`audio_visual`）的频谱柱与扩散圆点色相也跟随 `color_flow` 和时间转动，与键盘一致；
  颜色区提示「锚色 · 色相随节拍 / 频谱流动」。

### 3. 验证

- 新增单测：`audio_colors_flow_with_music`（用脉冲音频跑 4 个效果各 130 帧：前后窗口的亮灯中
  `RhythmSpectrum` 75 盏 / `RadialSpread` 66 盏 / `FireworkBurst` 82 盏 / `StarlightPulse` 72 盏
  色相变化 > 12°，亮灯 83 盏；旧静态实现此处为 0）；`audio_color_flow_zero_keeps_anchor_colors_static`
  （色流 0 时 90 帧内同一灯颜色逐字节不变，色流 1 时 83 盏里 78 盏变色）；`hsl_roundtrip_and_hue_rotation`
  （红 +120°→绿；白色高光不被染色）；原有 `audio_effects_are_bright_with_demo_audio` 仍过（峰值/均值未变暗）。
- `cargo test`：**35 passed**（+2 ignored）；`--features snapshot`：**37 passed**（+2 ignored）。
- `FIELD75_DEMO=1` 界面快照：`../shots/audio-rhythm-a.png`（1.6s）与 `../shots/audio-rhythm-b.png`（4.2s）
  同一效果键盘预览色相明显不同（1.6s 青绿紫 ↔ 4.2s 绿/蓝）；`audio-radial.png`、`audio-firework.png`、
  `audio-starlight.png` 显示新色板 / 新锚色与「色流」滑块、音频监视器色相流动；调色板说明文字与「锚色 · 色相随…」提示可见。
- **未在实机键盘 + 真实音乐上确认**：以上为单元测试与 `FIELD75_DEMO` 预览截图；请用户用真实音乐试听再调「色流」与锚色。

## 第十二轮：音乐律动「全彩铺开」（2026-12-23）——已撤掉（见第十三轮）

用户反馈「现在音乐律动永远都是蓝色，我希望更多样一点」。

### 原因：第十一轮只是整把键盘一起转色相

- 第十一轮的色相偏移 `hue_phase·360°` 对所有灯是**同一个值**（每盏灯只在锚色渐变上有一点点差），
  所以**任意一帧整把键盘都是同一色系**；再加上默认锚色全是冷色（电青 / 冰青 / 紫罗兰 / 霓虹粉，中心扩散 4 色也偏青紫），
  开头十几秒看起来就是「永远蓝色」。用 demo 音频测（`diag_hue_timeline`）也证实：色相确实在转（每秒均值 307°→26°→40°→111°…），
  但单帧的色相跨度只有锚色那一段（频谱青→粉约 140°），不是用户要的「多样」。

### 改法：色相在空间上铺满整圈（每帧同时多色），再随时间滚动

`engine.rs` 四个音频渲染器的色相偏移，在原来 `flow × (时间/节拍/能量项)` 里加上「空间铺开」项：

| 效果 | 新增空间项（× `color_flow`） | 效果 |
|---|---|---|
| 律动频谱 | `u·360°`（横向） | 从左到右走完整圈彩虹（叠加锚色渐变的 140° 后约 500° 跨度，相邻键色相相差约 20°+） |
| 中心扩散 | `dn·360°`（归一化半径） | 半径从中心到边角走完整圈彩虹，外圈不断换色 |
| 烟花盛放 | `ang.to_degrees() + d·180°`（方位角 + 半径） | 环上按角度一整圈，内圈外圈相差 180°（互补色环） |
| 星芒乐动 | `ang.to_degrees() + d·200°`（角度 + 半径） | 每片花瓣、每个半径都不同色，不再只是蓝/紫交替 |

- 空间项乘以 `color_flow`：**色流 0 = 退回锚色静态**（旧观感），1 = 默认全彩铺开，数值越大铺得越开、转得越快。
- 时间滚动略提速：`hue_phase` 每秒 `(0.06 + 0.14·level + 0.20·beat)·flow` 圈（静音约 22°/s）。
- `色流` 0 时行为完全不变（`audio_color_flow_zero_keeps_anchor_colors_static` 仍然通过）。
- 界面音频监视器同步改为全彩：频谱柱 32 根 `i·360°/32` 铺满彩虹并随色流滚动；中心扩散 16 个点按角度铺满彩虹 + 能量偏色。
- 颜色区提示文案更新：「锚色 · 色流 > 0 时全彩沿横向铺开并随节拍滚动；色流 0 = 只用锚色」/
  「色流 > 0：全彩沿半径铺开，每圈波环换色；色流 0 = 只用锚色」。锚色（起点/终点、4 色板）仍可自选，作为色相基底。

### 验证

- 新增单测 `audio_colors_span_many_hues_in_a_single_frame`：demo 音频 12 秒、每 0.2 秒一帧，把有亮度且饱和的灯按 30° 分 12 个色相扇区，
  要求**最差的一帧**也 ≥ 6 个扇区、中位 ≥ 8 个（旧的「只转色相」一帧只有 3–4 个）。实测：
  律动频谱 worst 7 / median 10；中心扩散 worst 9 / median 12；烟花盛放 worst 10 / median 12；星芒乐动 worst 10 / median 12。
- `cargo test`：**34 passed**（+2 ignored）；`--features snapshot`：**36 passed**（+2 ignored）。
- `FIELD75_DEMO=1` 快照：`../shots/audio-rainbow-rhythm-a.png`、`audio-rainbow-rhythm-b.png`（律动频谱 1.5s / 3.6s 全彩滚动）、
  `audio-rainbow-radial.png`、`audio-rainbow-firework-b.png`（节拍爆发时刻）、`audio-rainbow-starlight-b.png`
  显示键盘预览每帧都是多种色相同时存在；右侧音频监视器（频谱柱 / 圆点）为全彩。
- **未在实机键盘 + 真实音乐上确认**：以上为单元测试与 demo 预览；请用户实际听歌确认，若仍觉得偏向冷色，可再调锚色或色流。

## 第十三轮：配色回退到 12 月 18 日版本（Hive 原色）（2026-12-23）

用户实机反馈：第十二轮预览里的彩虹没问题，但**肉眼在键盘上看到的「基本都是蓝绿色」**，并指出
**「在 12 月 18 日的版本颜色不是那么固定的」**。第十一、十二轮是两次不成功的配色实验，全部撤回，
恢复 12 月 18 日（第十轮 Hive 重建）的配色与默认色。

### 为什么撤

- 第十一轮：四个效果整把键盘**共用同一个 `hue_phase`**，任意一帧整把只有同一色系；锚色又全是青/蓝/紫/粉，
  所以看起来「永远蓝色」。
- 第十二轮：改成沿位置铺满一圈彩虹 + 慢速整体转色相。预览是混色示意图（键帽底 34% 混色）看着均匀，
  但真实灯珠上：① 绿色/青色在感知亮度里权重远高于红/紫，彩虹里偏冷的那段显得最亮；② `flow_hue` 在 HSL
  中等亮度旋转后再过 gamma 2.2，中间通道被抬高，颜色发灰发粉，实物像一片淡青绿；③ 柱顶亮帽又混白，
  最亮的部分更淡。结果就是键盘上「基本只剩蓝绿色」，而且配色是固定在灯位上的彩虹，不再跟着音乐变。
- 12 月 18 日版本（第十轮 Hive 原色）的颜色本来就是**随音乐/波环/花瓣在变**的，并没有被「固定」：

| 效果 | 12 月 18 日配色（本轮恢复） | 颜色怎么随音乐变 |
|---|---|---|
| 律动频谱 | 起点 `#FF0000` 红 → 终点 `#0000FF` 蓝，沿 x 渐变 | 各频段柱高随音乐起伏：低频段（左）亮红色、高频段（右）亮蓝色，哪段响哪段的颜色就亮 |
| 中心扩散 | 4 色调色板 `#FF0000` 红 / `#BE00FF` 紫 / `#FFF500` 黄 / `#00FF46` 绿，按半径循环（`dn·1.5`） | 向外推进的波环走过红→紫→黄→绿，每颗键的亮暗带着颜色一圈圈往外扫 |
| 烟花盛放 | 起点 `#FF5A1F` 橙 → 终点 `#FFFFFF` 白，环上按方位角过渡（相位随爆发半径转）；中心白热高光纯白 | 每踩一拍从中心炸开橙白环，半径变大时环上颜色相位跟着转 |
| 星芒乐动 | 起点 `#1941FF` 蓝 ↔ 终点 `#FF145F` 红/玫红，按 `cos(kθ+star_phase)` 在花瓣间交替 | 花瓣随 `star_phase` 旋转，每颗键的颜色在蓝↔红之间来回扫 |

### 改了什么

- `engine.rs`：删除 `rgb_hsl` / `flow_hue`、`AudioFxState.hue_phase` / `burst_hue`、`LightState.color_flow`；
  四个音频分支恢复 Hive 原色公式（律动频谱 `mix(from,to,u)`、中心扩散 `palette_at(palette, dn·1.5)`、
  烟花 `mix(from,to, 0.5+0.5·cos(ang+burst_r·2.4))` + 白热高光、星芒 `mix(from,to, 0.5+0.5·wave)`），
  去掉柱顶混白、中心泛白、花心混白、每发换主色等第十一/十二轮加的染色。
- `main.rs`：`default_palette` 恢复红/紫/黄/绿；`audio_default_colors` 恢复 Hive 原色；删除 `Param::ColorFlow`、
  `Scene.color_flow`、「色流」滑块与锚色提示；`audio_visual` 的频谱柱（`185+i·9`）与扩散圆点（`200+e·160`）恢复原色。
- 兼容：`RETIRED_AUDIO_COLORS` / `RETIRED_PALETTE` 识别第十一/十二轮存下的极光锚色与调色板——旧场景里若还是那套
  默认值，载入时自动换回 Hive 原色；场景 JSON 里多出的 `color_flow` 字段被 serde 忽略，旧场景仍可读。
  用户自己改过的颜色不动。

### 验证

- 新增回归测试：`engine::tests::audio_effects_keep_dec18_hive_colors`（律动频谱同一帧最左灯红色、最右灯蓝色且不随时间漂移；
  星芒旋转时同一颗灯颜色改变、亮花瓣覆盖多个色相扇区；中心扩散 5 秒内亮灯覆盖红/橙/黄/绿/青/紫 10 个色相扇区）；
  `audio_color_tests::audio_defaults_are_back_to_dec18_hive_colors`（默认色、调色板、旧场景兼容）。
- 用真实音乐（一段 163 秒 BGM 经真实 FFT 分析 + 按引擎公式重算）模拟 12 月 18 日版律动频谱：
  可见灯（通道 ≥ 60）平均 16.2 盏/帧，色相集中在红→紫→品红段（由左到右），与「整把偏蓝绿」完全不同。
- `cargo test`：**36 passed**（+2 ignored）；`--features snapshot`：**38 passed**（+2 ignored）。
- **实机确认待用户**：本轮只回退了配色代码并重建 exe；请重新打开 `field75-gpui\target\release\field75-gpui.exe`
  （旧进程占用时无法覆盖，已先关闭）用真实音乐再看一次键盘。

## 已知限制
- 只支持 Windows（WASAPI loopback、HID 都用平台 API）；GPUI 本身跨平台，但音频与设备发现需要重写。
- 不支持改键 / 快速触发 / 宏，只做灯效——和网页版一致。
- 新场景已保存帧率、手绘 88 色、图片 / GIF 路径与音频源；但旧版 `scenes.json` 里没存过的手绘 / 素材无法凭空恢复，界面会明确提示。图片素材不复制进场景，只存路径，原文件被移走 / 删除时会在图片卡片与 toast 里报错。素材仍限制解码到 ≤320×240、GIF ≤240 帧。
- 音频默认设备切换 / 仅所选设备被拔掉时会自动回落到系统默认并重建流；界面会把失效的手动选择清回「跟随系统默认」。原设备恢复后不会自动切回手动设备，需要再选一次。
- 屏幕同步依赖桌面抓屏：锁屏 / 部分远程会话下会失败并在界面提示原因，需在正常桌面会话使用。
- 游戏联动支持 CS2 / Dota2（Valve GSI）、osu!（tosu）、三角洲行动（屏幕视觉图标 + 破解 / 撤离 / 大厅 OCR + `rare_loot.onnx` 音频）、通用 `/event`。总开关默认关闭；开启后**只启用当前页签对应的一种来源**（GSI / tosu / 视觉+音频 / event），切换页签立即停用上一个来源。阈值 / 模型来自 Hive；三角洲 16:10 未校准，真实对局表现仍需实机确认；脚步 ONNX 因 Hive 包缺模型未做。
- 知识库 / 旧文档中关于 VALORANT 自动识别的内容已废弃：VALORANT 页签与自动识别仍按 2026-12-18 的决定保持屏蔽，只保留代码与单测。

## 目录

```
field75-gpui/
  Cargo.toml
  src/main.rs     视图树、状态、窗口（约 2.2k 行）
  src/engine.rs   灯效公式、88 灯渲染、HID 写入、引擎线程、传输状态机、游戏叠层
  src/audio.rs    cpal 采集 + rustfft 分析 + 节拍检测
  src/media.rs    图片 / GIF 解码、缩放、按灯位采样
  src/screen.rs   GDI 主屏抓屏、按灯位取平均色
  src/games.rs    CS2 / Dota2 GSI、tosu 轮询、事件 → 叠层、GSI 配置写入
  src/vision.rs   VALORANT / 三角洲行动 屏幕视觉识别（模板匹配、状态机、探针）
  src/onnx_infer.rs Hive ONNX 模型推理封装（kill_detector / valorant_hp_e2e / PP-OCRv3 rec / rare_loot）
  src/game_audio.rs 三角洲行动 rare_loot 用的 WASAPI loopback 音频采集（原生率环形缓冲 → 16 kHz 2s 窗口）
  assets/vision/  视觉识别素材包（heroes.bin / kill.bin / spike.bin / deltaforce icons.bin）
  assets/vision/deltaforce/ rare_loot.onnx / detection.json / rare_loot.json
  assets/vision/models/ kill_detector.onnx / valorant_hp_e2e.onnx / ch_PP-OCRv3_rec_infer.onnx / ppocr_keys_v1.txt
  assets/onnx/    onnxruntime.dll（Hive 1.22，内嵌后在 exe 旁释放）
  src/model.rs    model.json 反序列化与 LED 位置归一化
  assets/         NuPhy 标识（浅色 / 白色）
```

素材预处理脚本：`design-src/make_vision_assets.py`（从 `rea-hive/` 里解出的 Hive 资源生成 `assets/vision/*.bin`）。

## 第十四轮：操作 / 界面 / 无效配置排查修复（2026-12-23）

对照完整报告：`../audit/排查报告-gpui操作与界面.md`（其中第十节为验收记录）；修复前源码备份在 `../audit/_baseline/`，修复后关键页面快照在 `../audit/after/`。

- **控件按能力表显示**：`engine.rs` 新增 `uses_single_color / uses_speed / effect_is_animated`。彩虹、星光不再显示不读取的颜色区；渐变、手绘不再显示无效的「速度」；星光的速度真正接入渲染（`ts = sec * speed`，speed=1 与原输出逐字节一致）；图片 / GIF 未选素材时不显示缩放 / 饱和 / 速度，静态图不显示速度；中心扩散的 4 色调色板可点选槽位后用色板替换，并随场景保存。
- **渐变公式与方向**：去掉多余的 ×0.5，0° 时左端=起点色、右端=终点色，90° 时上端=起点、下端=终点；色阶条不再画伪指针和 0–360° 刻度，方向文案按角度动态显示（0° 左→右、90° 上→下、180° 右→左…）。
- **音频生命周期**：`desired_audio` 记住用户选择的采集源；交还键盘 / 离开音频效果只暂停采集，重新开始输出、切回音乐页、载入带来源的音频场景时自动恢复。点「停」才清空意图；音频卡片会显示「尚未选择音频源」「已记住音频源」「音频采集不可用：原因」。`AudioController` 回传最后错误与实际设备 id，手动选的设备失效回落系统默认时界面自动清回「跟随系统默认」；设备下拉限高可滚动。
- **游戏联动真实路由**：`GameSource` 进入 `Hub`，页签点击 / 总开关都会更新它。总开关默认关闭（`FIELD75_GAME_ENABLED=1` 可调试开启，`FIELD75_GAME_DEMO=1` 也会临时打开以放叠层）；开启后同一时刻只启用所选游戏的一种来源：CS2 / Dota2 → GSI 只处理对应 tracker 并只写对应配置；osu! → 只轮询 tosu；三角洲 → 才启动抓屏 + 环回音频识别；通用 → GSI 端口只收 `/event`。关闭后 `gsi_ok / tosu_ok` 如实为 false；状态区只显示当前页签相关来源与真实状态；调试文案（Hive 规则、rare_loot.onnx、footstep.enabled=false、FIELD75_VISION_PROBE、VALORANT 已屏蔽等）已从界面移除，三角洲运行详情改为中文事件名。「测试事件」改名「预览叠层」，关闭时点击提示先开总开关，并注明它只演示叠层、不验证接入。
- **场景完整性**：`Scene` 新增 `rate / custom / media_path / audio_source`（旧场景缺省 40 / None 兼容读）；保存帧率、手绘 88 色、图片路径、音频源；载入时重新读取素材、恢复手绘与采集源；旧场景缺手绘 / 素材时明确报错而不是沿用无关内容。写盘成功才替换内存列表；新增行内「覆盖」与「×」删除并落盘；缩略色块按效果取色（渐变显示起点→终点，中心扩散取色板，彩虹/星光/图片/屏幕有各自代表色）。重命名属可选增强未做内联输入，可直接改 `scenes.json` 的 `name` 字段。
- **布局与文案**：参数标签列 32px → 48px 且不换行；键盘高度用 `bounds.height(7.56u)` 修正底行顶出机壳；无灯键 G1–G8 / Vol- / ☀+ 降到 0.42 透明并点击提示无独立 RGB；顶部 / 底部计数改为 83 灯位 · 93 键帽 / 10 无灯键；标题栏文案改为「未接管 · 点右下角『开始输出』」；侧栏连接块有 hover + 手型；检查器与游戏页各自独立 `ScrollHandle`；最小窗口宽度 1436（覆盖 850px 键盘外框 + 两栏 + 舞台边距）。
- **提示与可靠性**：素材载入失败原因常驻图片卡片（`last_media_error`）；标题栏 logo 改为 `include_bytes!` 内嵌 PNG，不再依赖构建机源码路径；单实例互斥锁移到所有 CLI 探针之后，主程序开着也能跑 `FIELD75_*_PROBE`；空闲时引擎动态效果 ≤20fps、静态 4fps，界面在静态空闲且无 toast / 叠层 / 连接过渡时不再无条件请求下一帧（交互后保留 600ms 重绘宽限期，snapshot 构建保持逐帧直到截图完成）。
- **验证**：`cargo test --offline` 42 passed + 2 ignored；`cargo test --features snapshot --offline` 45 passed + 2 ignored（含新增的控件显隐 UI 回归）；`audit/after/` 重新渲染 gradient / rainbow / sparkle / paint / image / radial / firework / starlight / game 各状态快照确认。
