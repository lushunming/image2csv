# image2csv

image2csv 是一个本地桌面客户端：**可以提取图片中的表格，直接转换为 Excel (.xlsx) 或 CSV 格式**。选择图片或粘贴剪贴板图片，左侧即时预览，图片加载完成后点击「开始转换」即可导出，全程在本地完成。

界面基于 [GPUI](https://gpui.rs/) 构建。

## 项目来源与致谢

本项目**基于 [pdf-to-csv-table-extractor-rust](https://github.com/vitali84/pdf-to-csv-table-extractor-rust)**（crate `pdf-to-csv-table-extractor`）构建，图片中表格的检测、OCR 识别与 CSV 序列化等核心能力均由该项目提供。在此向作者 **Vitali Mogilevsky (vitali84)** 及所有贡献者表示诚挚感谢，感谢其以 MIT 许可开源这一优秀工作。

`vendor/` 内的本地副本仅做了少量兼容性与下载镜像加速适配，未改变其识别逻辑；同时感谢 [GPUI](https://gpui.rs/) 提供跨平台 UI 框架。

## 运行

需要 Rust 1.95+（提取器 0.2.1 需要 1.92+；GPUI 0.3 用到的 `str::trim_prefix` 与 `std::mem::DropGuard` 已在 `vendor/` 中做最小稳定版兼容补丁，因此无需 nightly 或特定新版工具链）。Windows 建议在 Visual Studio Developer Prompt 中执行；Linux 需安装 GPUI 的系统依赖（X11/Wayland、Vulkan、fontconfig 等）。

```bash
cargo run --release
```

首次转换会自动下载本地 ONNX 运行时与识别模型（PDFium、ONNX Runtime、布局与 OCR 模型），之后可离线运行；模型存放在用户数据目录，可用 `PDF2CSV_OFFLINE=1` 禁止联网。

GitHub 上的模型与运行时下载默认自动加速：从 `https://git.hiwiki.org/data/mirror-speeds.json` 获取按速度排序的镜像列表，依次探测，选第一个有响应的镜像作为下载前缀（SHA-256 校验保持不变，结果在进程内缓存）。

- `PDF2CSV_GHPROXY=auto`（默认）：动态选择镜像。
- `PDF2CSV_GHPROXY=https://ghproxy.net`：固定使用指定镜像。
- `PDF2CSV_GHPROXY=off`：关闭加速，直连 GitHub。

## 快捷键

- `Ctrl/Cmd + O`：选择图片
- `Ctrl/Cmd + V`：粘贴剪贴板图片
- `Ctrl/Cmd + Enter`：开始转换

## 工作目录与导出

- 用「设置工作目录」选择导出位置（默认用户主目录）；点「开始转换」后直接输出，不再弹保存对话框。
- 文件名自动生成且好认：`图片名_表格_年月日_时分秒.csv/.xlsx`，同名自动加 `_2`、`_3` 序号；非法字符替换为 `_`。
- CSV / Excel 为分段选择按钮，选中项带 `✓` 和高亮边框。
- **CSV**：采用提取器官方 CSV 序列化（UTF-8 BOM、公式注入防护）；多表格时会在工作目录追加 `_2.csv`、`_3.csv`。
- **Excel (.xlsx)**：每个识别到的表格写入一个工作表，单元格以文本写入防止公式注入。

## 跨平台打包

`cargo build --release` 生成单文件可执行程序（Windows `target/release/image2csv.exe`，macOS/Linux `target/release/image2csv`）。
仓库附带 `.github/workflows/release.yml`，在 Windows / Linux 两个 runner 上构建压缩包；推送 `v*` tag 时会自动创建/更新 GitHub Release 并附加各平台压缩包（macOS 可本地 `cargo build --release` 构建）。

注意：默认关闭提取器的 CUDA/MIGraphX/ROCm GPU 特性，使用 CPU 推理，因此打包产物无需用户安装 CUDA 等 GPU 运行时。
