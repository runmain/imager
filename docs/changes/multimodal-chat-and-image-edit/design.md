# Design：多模态聊天、生图编辑模式与体验增强

- **变更标识 (`<change-id>`)**：`multimodal-chat-and-image-edit`
- **关联产物**：[proposal.md](./proposal.md) · [spec.md](./spec.md) · [plan.md](./plan.md)
- **版本边界**：§1–7 为 M1–M4 原设计与历史分工；M5 以 §8 的差异为准。确认与执行状态见 [Plan](./plan.md)。

---

## 1. 架构总览与前后端写集边界

为匹配本项目“领域核心与 UI 解耦”的既有架构及“后端交由 Orca orchestration `antigravity` (`gemini-3.8-flash`, `high`) 开发、主控负责 GPUI 前端与合流验证”的分工，将变更划分为清晰的后端域与前端域：

| 层次 | 目录 / 文件写集 | 职责 | 负责方 |
| --- | --- | --- | --- |
| **后端域（Data / API / Core）** | `Cargo.toml`（仅 `reqwest` features）、`src/db.rs`、`src/api.rs`、`src/extract.rs`、`src/storage.rs`、`src/title.rs`、`src/core/*`、`tests/repo.rs`、`tests/api_mock.rs` | Schema v5 迁移与 DAO、多协议 HTTP/SSE/Multipart、流式取消令牌、附件校验/落盘/脱敏、多轮生图/改图调度、全局搜索与 Markdown 导出引擎、后端单测与 Mock 集成测试 | Orca Worker：`--agent antigravity --model gemini-3.8-flash --effort high` |
| **前端域（GPUI UI / 主题 / E2E）** | `src/gpui_ui/*`、`tests/ui_e2e.rs`、`README.md` | 聊天流式停止/重试/编辑/删除 UI、Thinking 折叠卡片与 Token/原始请求面板、输入舱附件条/贴图/拖拽、Markdown 内联图与暗色语法高亮、生图三模式与参考图栏、全局搜索弹窗、主题切换与快捷键、GPUI E2E 验证 | 主控（Coordinator） |

每期里程碑（M1–M4）均先由后端 Worker 按锁定接口完成数据层、协议层、Core 层及 `repo`/`api_mock`/`core` 测试并汇报证据，主控复核后实现对应 GPUI 前端与 `tests/ui_e2e.rs`，完成整期回归。

---

## 2. 数据库 Schema v4 → v5 迁移设计（`src/db.rs`）

`SCHEMA_VERSION` 从 `4` 升级为 `5`，在 `migrate()` 同一事务中按 `if version < 5` 执行增量 DDL，保持 v1–v4 历史数据零丢失：

### 2.1 `providers` 协议兼容（零 DDL 破坏）
- 复用现有 `providers.kind TEXT NOT NULL DEFAULT 'openai'` 列，扩展枚举值：
  - `ProviderKind::OpenAI` → `"openai"`（保持向后兼容，走 `/responses`）
  - `ProviderKind::OpenAIChat` → `"openai_chat"`（新增，走 `/chat/completions`）
  - `ProviderKind::Anthropic` → `"anthropic"`（保持不变，走 `/messages`）
- 旧库中的 `"openai"` 与 `"anthropic"` 无需迁移改写，行为 100% 保持。

### 2.2 `assistants` 模型参数扩展
```sql
ALTER TABLE assistants ADD COLUMN temperature REAL;
ALTER TABLE assistants ADD COLUMN max_tokens INTEGER;
ALTER TABLE assistants ADD COLUMN history_limit INTEGER;
ALTER TABLE assistants ADD COLUMN reasoning_effort TEXT;
```
- 全为可空列（`NULL` 表示沿用协议默认行为），对既有助手无侵入。
- `reasoning_effort` 取值：`None`（关闭/默认）| `Some("low" | "medium" | "high")`。
- `history_limit` 取值：`None`（不限）| `Some(n)`（仅携带最近 `n` 轮已完成对话 + 当前输入）。

### 2.3 `chat_messages` 推理与用量扩展
```sql
ALTER TABLE chat_messages ADD COLUMN thinking TEXT NOT NULL DEFAULT '';
ALTER TABLE chat_messages ADD COLUMN response_body TEXT;
ALTER TABLE chat_messages ADD COLUMN input_tokens INTEGER;
ALTER TABLE chat_messages ADD COLUMN output_tokens INTEGER;
```
- `thinking` 存完整推理文本，与正文 `content` 分离，避免污染后续多轮上下文。
- `input_tokens` / `output_tokens` 在 SSE 终态事件或非流式 JSON `usage` 字段中提取记录。

### 2.4 `chat_attachments` 表（聊天附件）
```sql
CREATE TABLE chat_attachments (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES chat_messages(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,           -- 'image' | 'pdf' | 'text'
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    local_path TEXT NOT NULL,
    size_bytes INTEGER NOT NULL,
    width INTEGER,
    height INTEGER,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_chat_attachments_message ON chat_attachments(message_id);
```
- `chat_messages` 查询批量关联附件列表（与 `messages` 关联 `message_images` 同模式）。

### 2.5 生图模式与参考图扩展
```sql
ALTER TABLE topics ADD COLUMN last_mode TEXT NOT NULL DEFAULT 'generate';
ALTER TABLE topics ADD COLUMN last_count INTEGER NOT NULL DEFAULT 1;
ALTER TABLE messages ADD COLUMN mode TEXT NOT NULL DEFAULT 'generate';
ALTER TABLE messages ADD COLUMN assistant_text TEXT;
CREATE TABLE message_references (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    message_id INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    role TEXT NOT NULL,           -- 'reference' | 'mask'
    local_path TEXT NOT NULL,
    filename TEXT NOT NULL,
    mime_type TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX idx_message_references_message ON message_references(message_id);
```
- `topics.last_mode`：`generate`（标准生图）| `edit`（`/images/edits`）| `chat`（多轮 Chat 生图）。
- `messages.assistant_text`：用于保存 Chat 多轮生图模式中模型附带的文本说明（与图片一并展示）。

### 2.6 `preferences` 主题配置
- 复用现有键值表 `preferences`，新增键 `ui_theme`（`"light"` | `"dark"` | `"system"`，缺失时默认 `"light"` 保持历史行为）。

---

## 3. 协议与网络层设计（`src/api.rs`、`src/extract.rs`、`src/storage.rs`）

### 3.1 Chat 三协议统一抽象
1. **OpenAI Responses（`ProviderKind::OpenAI`，`POST /responses`）**
   - 输入内容块：文本 `{ "type": "input_text", "text": ... }`、图片 `{ "type": "input_image", "image_url": "data:<mime>;base64,..." }`、PDF `{ "type": "input_file", "filename": ..., "file_data": "data:application/pdf;base64,..." }`、纯文本代码文件以 `\n\n--- 文件: <name> ---\n<content>` 拼入 `input_text`。
   - 推理参数：`reasoning_effort` 非空时传 `"reasoning": { "effort": effort }`。
   - SSE 解析：正文 `response.output_text.delta`；思考 `response.reasoning_summary_text.delta` / `response.reasoning_text.delta`；用量从 `response.completed` 的 `response.usage.{input_tokens, output_tokens}` 提取。
2. **OpenAI Chat Completions（`ProviderKind::OpenAIChat`，`POST /chat/completions`）**
   - 请求体：`model`、`messages`（系统提示词放首条 `{"role":"system","content":...}`；含图片附件的 user 消息使用 `content: [{"type":"text",...}, {"type":"image_url","image_url":{"url":"data:..."}}]`；纯文本 user/assistant 用字符串）、`stream: true`、`stream_options: {"include_usage": true}`、可选 `temperature` / `max_tokens` / `reasoning_effort`。
   - SSE 解析：逐行解析 `choices[0].delta.content`（正文）、`choices[0].delta.reasoning_content` 或 `choices[0].delta.reasoning`（思考）、`usage.{prompt_tokens, completion_tokens}`、`[DONE]` 或 `finish_reason` 终态；非 SSE 响应回退解析 `choices[0].message.{content, reasoning_content}`。
   - 标题生成：`generate_title` 同步支持 `ProviderKind::OpenAIChat`（非流式 `/chat/completions`）。
3. **Anthropic Messages（`ProviderKind::Anthropic`，`POST /messages`）**
   - 输入内容块：文本 `{"type":"text","text":...}`、图片 `{"type":"image","source":{"type":"base64","media_type":...,"data":...}}`、PDF `{"type":"document","source":{"type":"base64","media_type":"application/pdf","data":...}}`。
   - 推理参数：`reasoning_effort` 非空时附加 `"thinking": {"type": "enabled", "budget_tokens": ...}`（low=2048, medium=4096, high=8192，并确保 `max_tokens > budget_tokens`；启用 thinking 时省略 `temperature` 以符合 Anthropic API 规范）。
   - SSE 解析：正文 `content_block_delta` (`text_delta`)；思考 `content_block_delta` (`thinking_delta` -> `delta.thinking`)；用量从 `message_start`（`message.usage.input_tokens`）与 `message_delta`（`usage.output_tokens`）合并提取。

### 3.2 流式中断（Cancel / Abort）设计
- 为每个进行中的流式请求创建 `Arc<AtomicBool>` 取消标记，保存在 `AppCore::chat_cancels: HashMap<i64, Arc<AtomicBool>>`。
- `stream_chat` 接收 `cancel: &AtomicBool`，在每个 SSE 行读取与事件派发前检查 `cancel.load(Ordering::Relaxed)`；同时客户端设合理读超时并在被取消时立即关闭流返回 `ChatOutcome { cancelled: true, text, thinking, .. }`。
- 点击“停止”时：
  1. 立即置位 `cancel.store(true, Ordering::Relaxed)`；
  2. `AppCore::stop_chat(conversation_id)` 立即将当前 pending 消息按已收到的 `streaming` + `streaming_thinking` 落库为 `Status::Interrupted` 并移除 `pending_replies` 映射；
  3. 后台线程随后退出投递的 `ChatDelta` / `ChatDone` 因 `pending_replies` 已不匹配而被 `AppCore` 静默忽略，彻底消除竞态回写（满足 `BN-004`）。

### 3.3 生图三模式网络层
1. **标准生图（`POST /images/generations`）**：`GenerateRequest` 新增 `n: u8`（夹紧 `1..=4`），复用现有 `extract::extract_candidates` 与落盘逻辑。
2. **图像编辑（`POST /images/edits`）**：
   - `Cargo.toml` 为 `reqwest` 启用 `multipart` feature。
   - 构造 `multipart::Form`：单张参考图用字段名 `image`，多张参考图用 `image[]`；如有蒙版附加 `mask`；附带 `model`、`prompt`、`n`、`size`、`response_format=b64_json`（通过表单文本字段）。
   - 响应解析与落盘完全复用 `generate_images` 的提取/脱敏流水线。
3. **Chat 多轮生图/改图模式**：
   - 将当前话题的历史用户消息（文本 + 关联参考图）与历史成功助手消息（已生成图片 + `assistant_text`）组装为多模态多轮历史，调用当前供应商对应的聊天协议端点（OpenAI Responses / OpenAI Chat Completions / Anthropic Messages，非流式或流式接收）。
   - 从完整响应中调用 `extract::extract_candidates`（增强对 Responses `image_generation_call.result`、Chat Completions `images` 字段及 Markdown data URI/URL 的识别）提取图片并落盘；剩余可读文本清理掉 data URI 后存入 `messages.assistant_text`。
   - 请求体落库前对所有 base64 字段执行占位脱敏（`request_json` 不含原图 base64 与 API Key）。

### 3.4 附件校验与存储（`src/storage.rs`）
- 附件目录：默认位于数据库同级目录下的 `attachments/`（通过 `Db` 路径派生，避免测试污染 `~/.config`；独立隔离测试自动写入 `TempDir`）。
- 支持类型与上限：
  - 图片：`png / jpg / jpeg / webp / gif`（通过魔数 `detect_format` 二次校验），单文件 ≤ 20 MB。
  - PDF：魔数 `%PDF-` 校验，单文件 ≤ 20 MB。
  - 文本/代码：常见文本扩展名且必须通过严格 UTF-8 校验，单文件 ≤ 2 MB（或截断提示）。
  - 单条消息总附件数 ≤ 10、总大小 ≤ 40 MB。
- 导入附件时以原子 `create_new` 复制一份到本地 `attachments/`，绝不修改或删除用户原文件。

---

## 4. Core 与交互状态机设计（`src/core/`）

1. **草稿扩展（`src/core/drafts.rs`）**：
   - `DraftStore` 继续保留纯文本草稿语义，新增对称的附件草稿映射 `AttachmentDraftStore`（按 `Option<i64>` 隔离，切换/删除/发送时同步清空并递增 `revision`），使聊天未发送附件和生图待编辑参考图均严格按话题/对话隔离。
2. **消息编辑重发与重新生成（`src/core/chat.rs`）**：
   - `regenerate_chat(assistant_message_id)`：定位紧邻其前的 `Role::User` 消息，在事务中删除该 `assistant_message_id` 及其后的所有消息，以当前选中的模型重新发起流式请求。
   - `edit_and_resend_chat(user_message_id, new_content, attachments)`：在事务中更新该条用户消息内容/附件并删除其后所有消息，重新发起请求；保持 `build_history` 的 `user / assistant` 严格交替不变式。
   - `delete_chat_message(message_id)`：删除指定单条消息（并由外键级联清理其附件记录）；若正在生成该对话则拒绝操作并提示。
3. **全局搜索与导出（`src/core/search.rs`、`src/core/export.rs`）**：
   - `Db::search(query, limit)` 使用参数化 `LIKE`（逃逸 `%` / `_`）跨 `topics`、`messages`、`conversations`、`chat_messages` 检索，返回按更新时间排序的命中列表（含所属模块、ID、标题、摘要片段与高亮位置）。
   - `export_conversation_markdown(&conversation, &assistant, &messages)` 纯函数生成标准 Markdown（标题、助手名、时间戳、用户消息含附件清单、助手回复含 `<details><summary>思考过程</summary>...</details>` 与正文），不含 API Key。

---

## 5. GPUI 前端与主题设计（`src/gpui_ui/`）

1. **动态语义主题（`src/gpui_ui/theme.rs`）**：
   - 将当前固定 `u32` 浅色常量重构为 `Palette` 结构体（提供 `LIGHT` 与 `DARK` 两套高对比度语义色板，保留翠绿 `ACCENT` 品牌色），根据 `ThemePreference::{Light, Dark, System}` 与窗口系统外观（`window.appearance()`）实时解析并同步 `gpui_component::Theme`。
   - 代码块高亮（`syntect`）与 Markdown 表格/引用/思考卡片均从当前活跃色板取色，消除硬编码白底色值。
2. **输入舱升级（`src/gpui_ui/composer.rs`）**：
   - 底部安全区左侧增加工具按钮（聊天：添加附件按钮；生图编辑/Chat 模式：添加参考图/蒙版按钮），右侧在生成中切换为“停止”按钮，空闲时为“发送”按钮。
   - 文本区上方按需显示可横向滚动的附件/参考图预览芯片条（缩略图 + 文件名 + 删除 `×`），高度纳入 `composer_max_height` 统一约束，保证 900×600 下发送/停止按钮永不越界（`BN-005`）。
   - 支持剪贴板粘贴图片（读取 GPUI `ClipboardEntry::Image` 并转为临时 PNG 写入待发附件）与文件拖拽（`ExternalPaths`）。
3. **Markdown 内联图片与 Thinking 卡片（`src/gpui_ui/markdown.rs`、`chat_page.rs`）**：
   - `markdown::Block` 新增 `Image { alt, url }` 节点；渲染时通过异步图片缓存加载本地路径、data URI 或 `http(s)` 缓存文件，点击直接打开 `viewer.rs` 大图查看器。
   - 助手气泡新增可点击展开/收起的“思考过程”折叠区（默认收起，流式思考中显示“思考中…”并可展开），底部工具栏提供复制、重新生成、查看原始请求、删除及 Token 用量标签；用户气泡提供复制、编辑、删除。
4. **生图三模式与参数栏（`src/gpui_ui/image_page.rs`）**：
   - 顶部工具栏保留紧凑单行高度：模式分段切换（`生图` | `编辑` | `对话`）、模型选择（`对话` 模式可选用全量多模态/聊天模型）、尺寸/宽高比预设（`1:1`、`16:9`、`9:16`、`3:2`、`2:3` + 自定义宽高）、张数选择器（`1`–`4`，编辑/生图模式可用）。
   - 每张历史生成图的动作栏增加“用作参考图”按钮，一键加入当前话题待编辑参考图条并切入编辑/对话改图。
5. **全局搜索弹窗与快捷键（`src/gpui_ui/modals.rs`、`mod.rs`）**：
   - 注册 GPUI Keymap 动作：`Cmd+K` 打开全局搜索弹窗、`Cmd+N` 在当前页新建话题/对话、`Cmd+1/2/3` 切换生图/聊天/设置、`Esc` 关闭当前浮层/搜索弹窗。

---

## 6. 备选方案与取舍

- **协议配置粒度**：放在供应商级别（`OpenAI Responses` / `OpenAI Chat Completions` / `Anthropic Messages`），而非每个模型单独配置。原因：同一 API 网关的协议通常统一，配置成本低；如果同一服务同时需要两种协议，用户可建两个供应商条目，且兼容既有 `ProviderKind` 结构。
- **附件存储位置**：统一复制到数据库同级 `attachments/` 目录而非仅存外部原始路径。原因：防止用户移动/删除原文件导致历史对话破图，同时保证测试隔离在 `TempDir` 内。
- **流式中断实现**：采用 `Arc<AtomicBool>` 协作取消 + Core 立即落盘终态屏蔽迟到事件，无需引入异步 Tokio 运行时替换现有 `reqwest::blocking` 架构，改动小且零架构震荡。

---

## 7. 回滚策略

- 4 个里程碑（M1–M4）均按模块顺序推进；任一里程碑验证未通过或中止时，可按该里程碑文件集合直接回退，不影响已完成里程碑。
- SQLite v4 → v5 迁移包裹在单个事务中，失败自动回滚不破坏原库；已有用户库升级前建议保留默认本地备份机制。

---

## 8. M5 增量设计

对应 [Proposal §6](./proposal.md#6-m5-增量提案历史保护续聊一致性与逐项实机验收2026-12-24)。复用 Rust、GPUI、阻塞 HTTP 后台任务与 SQLite v5；不改第三方接口、不引入新运行时。以下设计替代 §3–5 中冲突的部分，尤其是“先截断、再发送”。

### 8.1 历史替换与分支（AC-008、BN-004、BN-006、BN-009）

- **先准备，再提交**。`core/chat.rs`、`core/generation.rs` 根据所属对话或话题、目标用户消息 ID 和原历史构建候选请求。验证归属、空闲状态、已启用的模型、协议、凭据完整性、附件可读性与请求可构造性。GPUI 根据同一快照显示覆盖范围、分支和跨供应商确认；输入、目标或历史改变即作废，禁止在后台重新选取模型或引用。
- **原历史保留至成功**。重试期间用独立任务 ID 展示临时回复，不复用旧回复 ID。后台不持有数据库事务；成功后 `db.rs` 在短事务内复核原轮与受影响的后缀，更新用户内容、请求与附件，替换目标回复并截断已确认的后续消息，任一操作失败即回滚。取消、失败或中断撤销预览，原历史仍可见。普通首发仍走持久化 Pending → 终态路径。任务完成事件必须同时匹配归属和任务 ID。
- **回复归属唯一**。生图用 `messages.parent_id`。聊天 v5 没有父列，新回复在 `chat_messages.response_body` 以带版本的本地封装分隔原用户 ID 与脱敏响应，界面只展开响应部分。旧数据只认同对话内可确定的相邻问答，删除或 Fork 前固定现有配对，歧义项标为无关联；不向前搜索其他问题。重试、历史、原始请求共用配对规则。
- **Fork** 用现有复制事务，校验切点归属，建立旧 ID → 新 ID 映射，重映射回复关联；读取每行 `provider_id`，不用 `last_provider_id` 回填整段历史。仅复制文件引用和元数据。独立 Fork 不发请求；分支重试只替换新分支。

### 8.2 话题与续聊（AC-009–011、BN-007）

- `image_page.rs` 不再分散写入选择。Core 按话题保存模型、尺寸、模式和张数，成功后同步当前选择与 `topics` 缓存，失败保留旧值。续聊开关用 `preferences` 按话题 ID 隔离，缺省开，分支复制、删除话题时清除对应键。历史张数读目标请求的 `n`，不取工具栏当前值。
- 发送、预览与重试共用一次解析的结果：目标供应商、用户选择模式、实际模式、历史截止点、可发送提示词、有效参考图、蒙版与来源。只处理截止点前成对且成功的轮次。手选、历史引用及自动续接均保留来源；无法确认旧资料来源时也要求用户确认。确认仅对本次快照有效。
- 生成任务在后台解析候选、下载及解码，文件先临时暂存，匹配有效任务后才发布到输出目录并关联消息。取消、落库失败、迟到或过滤时只回收本任务未被引用的临时产物；不删原图、共享文件或用户输入。

### 8.3 协议、附件与显示（AC-012–015、BN-002、BN-003、BN-008）

- `api.rs` 将实际发送内容与可持久化副本分开；仅指定字段触发一次 400 降级。用户行保留最终脱敏请求，回复侧记录尝试顺序、状态及首发差异，沿用原始响应查看能力。进入错误、SSE 事件、持久化、导出及 UI 前脱敏，先清理再截断；下一轮历史不携带推理，脱敏不破坏线上图片输入。
- `storage.rs` 在读取前检查文件与剩余容量，按类型限量读取并再次校验；编辑附件使用独立副本清单。GPUI 复用缩略图与查看器，外链缓存后台处理，限制大小、超时和并发，不携带供应商鉴权；完成时检查消息仍有效。
- 搜索沿用转义查询，补入 `assistant_text`；导出在写文件时取得时间。主题复用语义色；快捷键先判断浮层与当前页面，再分派动作。
- 目标行为验证通过后，只收敛聊天首发/重试、生图首发/重试、图片候选处理三处重复逻辑。每次提取前后比较请求、界面及落盘，不把两页强行合并成一种状态机。

### 8.4 兼容与回滚（AC-016、BN-001、BN-010）

保留 v5 表结构和旧请求、旧响应读取路径，不批量改写历史。相比新增列，复用已有存储避免升级用户库，代价是无法从缺失的旧记录推断关联或张数，按 [Spec §8](./spec.md#8-m5-增量行为契约) 保守处理。仅在隔离库验证，出现不兼容即停，保留当前项差异和证据，使用上一通过版本与独立测试副本对照，不覆盖工作树或日常库。
