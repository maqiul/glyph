# Glyph

[English](./README.md) | **中文**

Glyph 是一个基于 **Rust + GPUI** 的跨平台桌面工具箱。当前应用入口为 `apps/glyph-gpui`；原 Tauri/Vue 实现已归档到 `legacy/tauri-vue`，不再参与当前构建和发布。

当前版本：**v0.2.4**。

## 工具

| 工具       | 说明                                                                                                    |
| ---------- | ------------------------------------------------------------------------------------------------------- |
| Markdown   | 阅读、编辑、预览，支持大纲、多标签、编码检测和文件监听。                                                |
| 截图       | 多显示器捕获与透明区域选择窗口。                                                                        |
| OCR 识别   | Windows/Linux 本地 OCR、macOS 原生 Vision，并支持百度、阿里云和腾讯云 OCR。                             |
| 开发者工具 | HTTP 请求、JSON 格式化/对比、文本差异、Hex、正则、JWT、JSON 转 TypeScript 及常用编码、哈希、UUID 工具。 |
| PDF        | 合并、拆分、旋转、删除/抽取页面、提取文字、页面转图片和多图片转 PDF。                                   |
| 文件编码   | 检测并转换文本文件编码。                                                                                |
| 图片工具箱 | 查看、灰度、旋转、缩放和导出图片。                                                                      |
| FTP / SFTP | 连接、浏览、上传、下载、删除、重命名和新建目录。                                                        |

## 技术栈

- **UI**：GPUI 0.2.2 + gpui-widgets 0.2.5
- **应用**：`apps/glyph-gpui`
- **领域与状态**：`crates/glyph-core`
- **原生服务**：`crates/glyph-services`
- **GPUI 视图**：`crates/glyph-ui`
- **系统集成**：`crates/glyph-platform`

## 开发

```sh
pnpm install
pnpm dev          # cargo run -p glyph-gpui
pnpm build        # cargo build --release -p glyph-gpui
cargo test -p glyph-core
cargo clippy --workspace --all-targets -- -D warnings
```

## 打包

各平台打包脚本位于 `scripts/`。推送新的语义化 tag（如 `v0.2.5`）会触发 `.github/workflows/release-gpui.yml`，构建 Windows、universal macOS 和 Linux 产物。

请同步 `Cargo.toml` 工作区版本与 `package.json` 版本；不要复用或强制移动已发布的 tag。

## License

MIT
