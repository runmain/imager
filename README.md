# Imager

Imager is a desktop client for AI image generation and chat. You bring your own API providers (any OpenAI-compatible gateway, or Anthropic's Claude API). Generated images are saved as local files, and conversations are kept in a local SQLite database.

## Features

### Image generation

- Switch between three modes in the image workspace:
  - **Generate (`/images/generations`)**: generate 1–4 images per request with preset sizes (`1024×1024`, `2048×2048`, `4096×4096`), aspect ratio presets (`1:1`, `16:9`, `9:16`, `3:2`, `2:3`), or custom dimensions (`16–8192`).
  - **Edit (`/images/edits`)**: attach up to 4 reference images (pick local files, drop onto the composer, or click **用作参考图** on any generated image) plus an optional PNG mask and send a multipart edit request.
  - **Chat multi-turn image editing**: carry topic image/text history into OpenAI Responses, OpenAI Chat Completions, or Anthropic Messages endpoints for iterative visual edits, extracting returned images while displaying prose explanations. Choose a model that actually supports image generation (for example a configured `gpt-image-*` model); a text-only model can return prose without an image, and the raw response remains available for diagnosis.
- Images come back as base64 data or download links. Either way they are saved to a local folder (`~/.images/` by default) and shown from disk.
- When no image can be found in a response, the raw response is shown as text so you can see what went wrong.
- Click a thumbnail to preview the image. Scroll to zoom, drag to pan, double-click to reset and press Esc to close. You can also copy an image, use it as a reference, open its folder, inspect the raw response or retry a prompt.
- Topics are titled automatically by a text model of your choice, and you can rename them at any time.

### Chat

- Stream multi-turn conversations using the OpenAI Responses API (`/responses`), OpenAI Chat Completions API (`/chat/completions`), or Anthropic Messages API (`/messages`).
- Control active and past turns: stop streaming replies mid-generation (preserving partial text and thinking), regenerate an assistant reply, edit a user message and resend from that turn, or delete individual messages.
- Display reasoning/thinking streams (Claude `thinking_delta`, OpenAI Responses `reasoning`, Chat Completions `reasoning_content`) in a collapsible **思考过程** panel alongside token usage and sanitized raw requests.
- Configure per-assistant system prompts, `temperature`, `max_tokens`, `history_limit`, and `reasoning_effort`. The built-in `default` assistant cannot be deleted.
- Attach images (PNG/JPEG/WebP/GIF), PDFs, and UTF-8 text/code files via the attachment button, `Cmd+V` clipboard image paste, or file drag-and-drop. `Cmd+V` also pastes a PNG directly into the image Edit/Chat composer. Pending attachments stay isolated per conversation; sent attachments and inline Markdown images render with click-to-preview in the built-in viewer.
- When image/text history is about to cross to a different provider, Imager shows the target provider/model and the number of historical rounds/images first. Canceling leaves both the database and outgoing request unchanged; only **允许本次发送** commits and dispatches the request.
- Export any conversation to Markdown (including attachments and collapsible `<details>` thinking blocks).
- Chat excludes model IDs containing `image` or `video` (case-insensitive). Standard/Edit image generation lists models from enabled OpenAI-compatible providers; Chat image mode lists all enabled providers.
- Replies are rendered as Markdown: headings, lists, tables, quotes, links, inline images, and syntax-highlighted code blocks with a copy button.

### Groups and drafts

- Image topics share one set of groups. Each chat assistant has its own groups. Use **+ 分组** to create a group and the **…** or right-click menu to rename it or start a topic in it. Click a group heading to collapse or expand it; the app remembers that choice.
- To move a topic or conversation, open its **…** or right-click menu and choose **移动到分组…**. Deleting a custom group moves its contents back to the built-in `default` group, preserving messages and image files. The built-in group cannot be deleted.
- Unsent drafts stay in memory separately for each topic and conversation. Deleting an item clears its draft. Press Enter to send or Shift+Enter to insert a line break. Long drafts scroll inside the editor, keeping Send visible even at the minimum window size (900 × 600).

### General

- Manage providers (name, base URL, API key, type: OpenAI Responses, OpenAI Chat, Claude). Filter fetched models by space-separated keywords, select the matches and save the models you use.
- Choose Light, Dark, or System theme, pick a Chinese-capable system font, and adjust text size (12–18 pt). Preferences apply immediately, including to Markdown replies and code highlighting.
- Global search (`Cmd+K`) across image topics, chat conversations, and message bodies with direct jump; keyboard shortcuts `Cmd+N` (new topic/conversation) and `Cmd+1/2/3` (switch workspace).
- On macOS, closing the window hides it and its Dock icon when the menu bar icon is available. Use that icon to show Imager again or quit.

The user interface is in Chinese.

## Data storage

- Settings, providers, and chat history are stored in `~/.config/imageclient/imageclient.db`. The file is created with `0600` permissions.
- Opening a schema v1–v4 database upgrades it automatically in a single transaction to v5 without losing existing data.
- Local copies of chat attachments and reference images are stored under `attachments/` next to the database file.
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
