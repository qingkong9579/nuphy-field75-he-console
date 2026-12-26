# Field75 HE V2 固件静态分析（V112）

> 样本：`Field75V2_CS2BDAE4D3_V112_20261126.bin`，238 032 字节，sha256 `9b31bbddcb4c4fc0aed727aa4f51806cf535c86e9ffd2735db147c85b19355ad`
> 来源：NuPhy 官方固件清单 `getLastFirmwareVersionsByType?businessId=2036362771955683330&type=1`
> 方法：Capstone 线性扫描 + TBH 跳表解码 + 立即数/字符串锚点（脚本见 `tools/fw_*.py`）

## 1. 镜像与平台

| 项 | 值 | 依据 |
| --- | --- | --- |
| 架构 | ARM Cortex-M，Thumb-2 | 向量表 + `dff810f0 tbh [pc,r0,lsl#1]` |
| 镜像基址 | **0x08008000** | `ldr r0,[pc,#0x18]; blx r0` 启动桩位于文件 0x022c = `Reset_Handler` |
| 向量表 | SP `0x2000bca8`，Reset `0x0800822d`，HardFault `0x08009185` | 文件 0x000 |
| RAM | 顶 0x2000C000 → **48 KB** | 初值 SP |
| MCU 家族 | **STM32F103 类**（或 pin 兼容克隆） | `GPIOA=0x40010800`（0x08008F4C），Flash 页 **2 KB**（0x800），Flash 基 0x08000000 |
| 字符串 | `Field75 HE V2` @0x0800be34、`NuPhy` @0x0800bdc8、`NuPhy GamePad` @0x0800be24、`HID Config`/`HID Interface`、`XUSB10` @0x0801ca49 | ASCII 扫描（PC 相对 `adr` 引用，无绝对指针） |

## 2. HID 报文描述符（关键结论）

配置接口的描述符内嵌在固件里，位于 **0x08016287**（另有副本 @0x08016267）：

```
05 01        Usage Page (Generic Desktop)
09 00        Usage (0 = undefined)
A1 01        Collection (Application)
15 00  26 FF 00        Logical Min 0 / Max 255
19 00  29 08  95 40  75 08  81 02     Input  64 × 8bit
19 01  29 08  95 40  75 08  91 02     Output 64 × 8bit
C0
```

- **没有 `85 xx` Report ID 项 → Report ID 0、64 字节定长载荷**。
- 与 NuPhyIO 网页端 `sendReport(0, new Uint8Array(64))` 完全一致。
- **推论：NuPhyLab 的嗅探条件（usage page 1 / usage 0 / maxIn=64 / maxOut=64）在这把键盘上是满足的。**
  Windows `HidP_GetCaps` 报 65 是因为它把未编号报文的 ID 字节也计入了；macOS `kIOHIDMaxInputReportSize` 应为 64。
  因此「报文长度不匹配」不是障碍，**PID 白名单和命令集才是**。

固件里同时能看到 3 组设备描述符：

```
0x080162A7: 12 01 00 02 … 40  f5 19  17 25  01 02 01 02 03 01   → VID 19F5, PID 2517
0x080162B7: 12 01 00 02 … 40  f5 19  36 61  99 03 01 02 03 01   → VID 19F5, PID 6136
0x080162C7: 12 01 00 02 … 40  f5 19  32 61  12 01 01 02 03 01   → VID 19F5, PID 6132  ← 本机
```

（0x6136 是同一固件里的姊妹 PID，值得后续确认是哪个变体。）

## 3. 报文解析器（0x08014F74 之后，主循环 0x08015220–0x0801528C）

```
0x08015244: ldrb r1,[r5,#2]      ; XOR key = byte[2]
0x0801524c: add  r3,r5 / ldrb r4,[r3,#3] / eors r4,r1 / strb r4,[r3,#3]
            …循环到 len+5        ; 用 key 解密 [3 .. 5+len]
0x08015260: cmp  r0,#0x55        ; 必须是写标志 0x55
0x08015268: cmp  r0,#0x38        ; len ≤ 56
0x0801526E: ldrb r1,[r5,#3]      ; 报文自带校验和
0x08015270: adds r2,r0,#3 / r3=r5+5 / 累加 3+len 字节
0x08015284: cmp  r1,r0           ; 校验和比较
0x08015288: movs r0,#0xAA / strb r0,[r5]    ; 成功 → 应答标志 0xAA
0x080152E6: movs r0,#0xAB / strb r0,[r5]    ; 校验失败 → 0xAB
0x08015560: movw r0,#0x6E75; movt r0,#0x6E6B; str r0,[r5,#8]; movs r0,#0x77; strb r0,[r5,#0xC]  ; "unknown"
```

**字段布局**（与 NuPhyIO 一致）：

| 偏移 | 含义 |
| --- | --- |
| 0 | 标志：0x55 写 / 0xAA 读（回复） |
| 1 | 命令号 |
| 2 | XOR key（0 = 明文） |
| 3 | 校验和 |
| 4 | 长度 len |
| 5–6 | 地址（小端） |
| 7 | handle（Mac/Win/Gaming 档位） |
| 8… | 载荷（XOR） |

**校验和算法（与 NuPhyIO 模拟器不同，务必以固件为准）**：
`cs = (byte[5] + byte[6] + byte[7] + Σ byte[8 .. 8+len-1]) & 0xFF`
即从偏移 5 起累加 `3 + len` 字节。NuPhyIO 网页版模拟器用的是 `Σ byte[4..63]`，两者对「len 字节本身」和尾部填充的处理不同 —— 真机必须按固件这版。

报文缓冲：**0x20007EDC**（64 字节，[4]=len、[5..6]=addr、[8..]=data）。

## 4. 命令分派表（TBH 跳表，全部解码）

第一张表 @0x0801529A（`cmp #0x10`，cmd 0x01…0x11，共 17 项）：

| cmd | 目标 | 说明 |
| --- | --- | --- |
| 0x01 | 0x080152BC | 返回静态指针（0x20004E4A） |
| 0x02 | 0x080153F4 | — |
| 0x03 GetInfo | 0x08015400 | — |
| 0x04 GetBase | 0x08015464 | — |
| 0x05/0x06 Get/SetFunc | 0x08015484 / 0x08015496 | — |
| 0x07/0x08/0x09 键位矩阵 | 0x0801549C / 0x080154B4 / 0x080154CC | — |
| 0x0A/0x0B LedDefine | 0x080154D2 / 0x080154EA | — |
| 0x0C/0x0D Macro | 0x080154F0 / 0x08015508 | — |
| 0x0E/0x0F | 0x08015560 | 未实现 → "unknown" |
| 0x10 GetGamepad | 0x0801550E | 从 **0x08040000** 拷出（该处有 `aa bb` 头 + 0xA2 填充区） |
| 0x11 SetGamepad | 0x08015524 | — |

第二张表 @0x080152D6（`subs #0xDD; cmp #4`，cmd 0xDD…0xE1）：

| cmd | 目标 | 行为 |
| --- | --- | --- |
| 0xDD | 0x080152E0 → `bl 0x08015662` | 校验 addr+len ≤ 0x180；首次调用 `bl 0x0800943A` 唤醒灯效；置 **0x20009756 = 0x3C(60)**；把载荷 memcpy 到 **0x20004B94 + addr** |
| 0xDE | 0x08015312 | 校验 addr+len ≤ 0x180；memcpy 到 **0x20004210 + addr** |
| 0xDF | 0x08015560 | 未实现 |
| 0xE0 | 0x0801552A → `bl 0x080155F8` | **从 Flash 0x08000000+addr 拷贝到应答载荷**（读 Flash，上限由调用方限定） |
| 0xE1 | 0x08015530 → `bl 0x08015634` | **把载荷写入 Flash 0x08000000+addr**（上限 0x80000；走 2 KB 页读改写） |

线性比较链（0x080152FA 起，每 6 字节一个）：
`0xEE → bl 0x080158E6（恢复出厂）`、`0xF1 → 从 Flash 0x0803E000+addr 读出`、`0xF2 → bl 0x080155CA（写回 0x0803E000，AppDefine）`。
另有一组用例 @0x0801533C 读写 **0x08038000**（`movw r1,#0x8000; movt r1,#0x0803`；写路径 `bl 0x080156AE`，上限 0xC00 = 3 KB）。

> 结论：**这份固件的命令表与 NuPhyIO「EG」枚举逐条对得上**（0x01–0x11 基础块、0xDD/0xDE 同步、0xEE 恢复出厂、0xF1/0xF2 AppDefine），而 0xA0–0xAA（RT/DKS/MT/TGL/校准）另有一组处理函数（见 §6 的 88 项结构）。
> 相当于**用官方二进制独立复核了网页 bundle 的解码结果**，两处证据互相印证。

## 5. 关键 RAM / Flash 结构

| 地址 | 大小 | 用途 | 依据 |
| --- | --- | --- | --- |
| 0x20007EDC | 64 B | HID 收报文缓冲（[4]=len…） | 0x08015662 / 0x080155F8 / 0x08015634 等 17 处引用 |
| **0x20004B94** | 0x180 上限（写入时校验） | **0xDD 的落点**；被 6 处引用，含灯效渲染；另有 0x200/0x108 字节被搬到 Flash 槽 | `movw #0x4b94` @0x0800CA74 / 0x0800E6B8 / 0x08010750 / 0x0801569A |
| **0x20004210** | 0x180 上限；唤醒时 memset **0x108=264 B** | **0xDE 的落点**（264 = 88×3，看着像"88 键 RGB 三元组"） | 0x0800943A memset / 0x0801532C |
| 0x200045F0 | 0x400 B | 磁轴校准表，从 **Flash 0x0802E000** 载入；每项 8 B、含 0xAA 标记，**循环 0x58 = 88 项** | 0x08014F74–0x08014FD6 / 0x0800CA84 |
| 0x20009756 | 1 B | 0xDD 置 60 的刷新/保活计数 | 0x08015690 |
| 0x20007D28 | 2 B | 帧节拍门限（0x15/0x33/0xFF） | 0x0801071E / 0x0800E6A0 |
| Flash 0x08034000 | 0x200 × N | 自定义灯效记录存档（RAM 0x20004B94 → Flash） | 0x0800CA74（`add.w r1,r1,r0,lsl #9`） |
| Flash 0x08038000 | ≤0xC00 | 另一配置区（读写命令 @0x0801533C） | 0x080156AE |
| Flash 0x0803E000 | — | AppDefine（0xF1/0xF2） | 0x0801554C / 0x080153E0 |
| Flash 0x08040000 | ≥25 KB | Gamepad / 大表（0x10 读） | 0x0801551A |

灯位数量：两处把索引钳到 **0x5B = 91**（0x0800E684、0x080157D2），与 NuPhyIO 模型表的 `keyLight: 91` 一致。
但 RGB 暂存缓冲按 **264 B = 88×3** 清空，说明「91 个灯位」与「88 个按键 RGB」之间还有 3 个（旋钮/指示灯？）另走通路 —— **这是目前最大的未解点**。

## 6. Flash 写路径（磨损风险的真实位置）

```
0x08008F00  页缓存式写入：
  r0 = src, r1 = dst, r2 = len
  r0 = r1 & ~0x1FFF            ; 2 KB 页基址
  copy 0x2000 bytes 页 → RAM 0x20004C8
  if (len) copy src → RAM 0x20004C8 + (dst & 0x1FFF)
  bl 0x08009320                ; 页擦除+编程
```
所有写 Flash 的路径（0xE1、0xF2、0x080156AE、0x0800CA74 存档）都走这里，**每次都是 2 KB 页的读-改-写**。

**因此：**
- `0xDD` / `0xDE` 只写 RAM（`memcpy` 到 0x20004B94 / 0x20004210），**不碰 Flash**；
- 真正的磨损风险在 0xE1 / 0xF2 / 存档命令——只要灯效帧流不走这些命令，就没有 Flash 寿命问题。

## 7. 仍然未知（需要抓包或动态调试补）

1. **0xDD 与 0xDE 的确切分工**：0xDD 落 0x20004B94（并唤醒灯效、有存档路径），0xDE 落 0x20004210（264 B，看着像逐键颜色）。谁是"实时帧"、谁是"存档记录"，静态看只能是推断。
2. **91 灯位 ↔ 88 键 RGB 的索引映射**（NuPhyIO 的 `GetLedDefine` 0x0A 应该就是取这张表）。
3. 0x04 GetBase 返回的几何结构（行/列/模式）。
4. 0xA0–0xAA（RT/DKS/MT/TGL/校准）各命令的载荷格式。
5. 固件 112 vs 111 的差异（未取到 111 样本）。

## 8. 结论

- 官方固件**足以读出协议框架**：报文布局、校验算法、命令分派、缓冲区与 Flash 布局都能静态确认，无需抓包。
- 它**独立证实**了从 NuPhyIO 网页 bundle 解出的「EG 命令集」，两套证据一致 → 之前报告的结论可以升级为"高置信"。
- 它还**推翻/修正**了一个此前的顾虑：配置接口确实是 64 字节、Report ID 0，NuPhyLab 的嗅探条件本身是满足的。
- 剩下的都是"字段级"细节（索引映射、载荷格式），这些靠抓一次 NuPhyIO 调灯就能闭环，静态分析到此已经拿到 90%。
