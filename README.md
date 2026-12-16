# Imager

Imager is a desktop client for AI image generation and chat. You bring your own API providers (any OpenAI-compatible gateway, or Anthropic's Claude API). Generated images are saved as local files, and conversations are kept in a local SQLite database.

## Features

### Image generation

- Send a text prompt to any OpenAI-compatible `/images/generations` endpoint.
- Choose a preset size (1024 × 1024, 2048 × 2048, 4096 × 4096) or enter a custom width and height (16–8192 pixels per side).
- Images come back as base64 data or download links. Either way they are saved to a local folder (`~/.images/` by default) and shown from disk.
- When no image can be found in a response, the raw response is shown as text so you can see what went wrong.
- Click a thumbnail to preview the image. Scroll to zoom, drag to pan, double-click to reset and press Esc to close. You can also copy an image, open its folder, inspect the raw response or retry a prompt.
- Topics are titled automatically by a text model of your choice, and you can rename them at any time.

### Chat

- Stream multi-turn conversations using the OpenAI Responses API or the Anthropic Messages API.
- Create assistants with separate system prompts and conversations. The built-in `default` assistant cannot be deleted.
- Chat excludes model IDs containing `image` or `video` (case-insensitive). Image generation lists models from enabled OpenAI-compatible providers only.
- Replies are rendered as Markdown: headings, lists, tables, quotes, links, and syntax-highlighted code blocks with a copy button.

### Groups and drafts

- Image topics share one set of groups. Each chat assistant has its own groups. Use **+ 分组** to create a group and the **…** or right-click menu to rename it or start a topic in it. Click a group heading to collapse or expand it; the app remembers that choice.
- To move a topic or conversation, open its **…** or right-click menu and choose **移动到分组…**. Deleting a custom group moves its contents back to the built-in `default` group, preserving messages and image files. The built-in group cannot be deleted.
- Unsent drafts stay in memory separately for each topic and conversation. Deleting an item clears its draft. Press Enter to send or Shift+Enter to insert a line break. Long drafts scroll inside the editor, keeping Send visible even at the minimum window size (900 × 600).

### General

- Manage providers (name, base URL, API key, type). Filter fetched models by space-separated keywords, select the matches and save the models you use.
- Choose a Chinese-capable system font and adjust text size (12–18 pt). Preferences apply immediately, including to Markdown replies.
- On macOS, closing the window hides it and its Dock icon when the menu bar icon is available. Use that icon to show Imager again or quit.

The user interface is in Chinese.

## Data storage

- Settings, providers, and chat history are stored in `~/.config/imageclient/imageclient.db`. The file is created with `0600` permissions.
- Opening a schema v2 database upgrades it to v3. Existing topics and conversations start in their respective `default` groups.
- API keys are stored only in this local database.
- To use a different database file, set the `IMAGECLIENT_DB` environment variable.
- Generated images go to `~/.images/` by default. You can change this in Settings → 偏好设置 (Preferences).

## Build and run

The native UI uses GPUI 0.3, gpui_platform 0.3 and gpui-component 1.0. The window and controls live in `src/gpui_ui/`; the UI-independent `AppCore` in `src/core/` owns drafts, selections and job results. Background workers notify the UI when HTTP, streaming or font work is ready. SQLite persistence lives in `src/db.rs`.

Use rustup with Rust 1.100.0 (edition 2024). The project pins the toolchain, rustfmt and Clippy in `rust-toolchain.toml`. The font tests require a system font that supports Chinese.

```sh
cargo run --release   # build and start the app
cargo test            # includes GPUI interaction tests, temporary databases and loopback HTTP mocks
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

To package a macOS app bundle at `dist/Imager.app`:

```sh
./build.sh                  # current architecture
```
