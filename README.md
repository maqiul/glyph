# Glyph

**English** | [中文](./README.zh-CN.md)

Glyph is a cross-platform desktop toolbox built with **Rust + GPUI**. The application entry is `apps/glyph-gpui`; the previous Tauri/Vue implementation is archived under `legacy/tauri-vue` and is not part of the active build or release.

Current version: **v0.2.4**.

## Tools

| Tool          | Description                                                                                                            |
| ------------- | ---------------------------------------------------------------------------------------------------------------------- |
| Markdown      | Read, edit and preview Markdown with an outline, tabs, encoding detection and local file watching.                     |
| Screenshot    | Multi-monitor capture and transparent region-selection overlay.                                                        |
| OCR           | Local OCR on Windows/Linux and native Vision on macOS; Baidu, Alibaba and Tencent cloud OCR are also supported.        |
| Developer     | HTTP client, JSON format/diff, text diff, Hex, Regex, JWT, JSON-to-TypeScript and common encoding/hash/UUID utilities. |
| PDF           | Merge, split, rotate, delete/extract pages, extract text, render pages to images and convert multiple images to PDF.   |
| File Encoding | Detect and convert text file encodings.                                                                                |
| Image         | Inspect, grayscale, rotate, resize and export images.                                                                  |
| FTP / SFTP    | Connect, browse, upload, download, delete, rename and create directories.                                              |

## Tech Stack

- **UI**: GPUI 0.2.2 + gpui-widgets 0.2.5
- **Application**: `apps/glyph-gpui`
- **Shared domain/state**: `crates/glyph-core`
- **Native services**: `crates/glyph-services`
- **GPUI views**: `crates/glyph-ui`
- **System integration**: `crates/glyph-platform`

## Development

```sh
pnpm install
pnpm dev          # cargo run -p glyph-gpui
pnpm build        # cargo build --release -p glyph-gpui
cargo test -p glyph-core
cargo clippy --workspace --all-targets -- -D warnings
```

## Packaging

Platform packaging scripts live in `scripts/`. Pushing a new semantic tag such as `v0.2.5` triggers `.github/workflows/release-gpui.yml`, which builds Windows, universal macOS and Linux artifacts.

Keep the workspace version in `Cargo.toml` and the package version in `package.json` synchronized. Never reuse or force-move a release tag.

## License

MIT
