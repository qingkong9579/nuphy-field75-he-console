# 第三方组件与声明

本仓库 / Release 是非官方个人项目，与 NuPhy、MelGeek、MCHOSE / M HUB、Riot Games、Valve、Microsoft 等无隶属、赞助或背书关系。所有第三方名称、商标、模型与素材归其各自权利人。

## Rust / 前端依赖

原生应用依赖见 `field75-gpui/Cargo.toml` 与 `Cargo.lock`，包括但不限于：

- **GPUI / gpui-kit / gpui-base / gpui-component**：界面与测试支持，按其各自 crate 许可证。
- **hidapi**：USB HID 枚举 / 读写。
- **serde / serde_json / base64 / flate2 / gif / image / ureq / rustls / ring**：序列化、解码 / 网络等。
- **cpal / rustfft**：音频采集与 FFT。
- **ort**、**ONNX Runtime**：模型推理；内嵌 `onnxruntime.dll`（v1.22，API 22）按其 MIT 许可证分发，版权归 Microsoft Corporation。
- 探针使用 **Node.js** 与 **node-hid**。

完整许可证文本以各依赖分发包（crates.io / npm）与其仓库为准。

## 内嵌视觉 / OCR 模型与素材

`field75-gpui/assets/vision/`、`assets/onnx/` 中的识别模型、词表、模板索引与二进制轨迹用于游戏事件联动（默认关闭）。这些素材由本项目在互操作研究中对公开可用 / 本机已安装软件资源做格式提取、离线训练或标定整理；其原始权利不因本仓库托管而改变。若你是权利人并认为某项不应分发，请通过 Issues 联系删除。

`assets/nuphy-logo*.png`、`app-icon.*` 及屏幕截图中的产品标识仅用于兼容设备识别与项目说明，不表示官方认可。

## 云端社区与预设

云端页只读取 MCHOSE / 迈从公开社区 API 的静态公开内容用于本地预览 / 导入，不登录、不写回社区、不包含批量抓取的用户数据库。仓库不分发原始社区响应夹具；用户导入的预设与截图由使用者自行负责。

## 逆向协议资料

`docs/` 中关于 NuPhyIO 2.2.9、键盘固件 V112、EG 协议、亮度表与回读的记录是独立互操作研究；NuPhyIO 安装包、反汇编临时文件与未公开源码不在本仓库中。协议可能在其它固件 / 型号变化。

## 无担保

本项目按“现状”提供，不附带任何明示或暗示担保。硬件写入（实时帧、官方亮度字节）可能受固件版本、连接状态、供电与异常退出影响；请在可恢复的设备上自行评估使用。
