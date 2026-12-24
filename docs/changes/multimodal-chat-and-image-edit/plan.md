# Plan：多模态聊天、生图编辑模式与体验增强

- **变更标识 (`<change-id>`)**：`multimodal-chat-and-image-edit`
- **关联产物**：[proposal.md](./proposal.md) · [design.md](./design.md) · [spec.md](./spec.md)
- **当前阶段**：`Step 6 — M5 / 06 续聊与有效输入预览`
- **执行状态**：`进行中`，第 06 项待补关续聊、手选优先与无效轮次的实机对照。
- **交付状态**：M1–M4、M5 / 01–05 待人工验收；M5 / 06 自动编辑和对话改图已实调成功。
- **唯一权威状态记录**：本文件（`docs/changes/multimodal-chat-and-image-edit/plan.md`）

### M5 恢复入口（2026-12-24）

- **基线**：用户要求先提交当时工作区。分支 `feat/multimodal-chat-and-image-edit` 本地提交 `a2d643111ae7950ab5a400555ed82c88752e3fe9`，30 个文件；工作树在提交后为空。下方 §1–7 的分工与验证记录对应原阶段，不能替代 M5 验收。本轮不委派子代理。
- **实机现状（AC-009，修复前）**：macOS 27.3 arm64，现有签名包 `dist/Imager.app`，隔离库、无供应商。新建话题，选「编辑 / 3 张」，重选侧栏同一话题后窗口回退为「生图 / 1 张」，只读查询仍为 `edit / 3`。[本地截图报告](../../evidence/multimodal-chat-and-image-edit/baseline-mode-a2d6431/report.html) · [JSON](../../evidence/multimodal-chat-and-image-edit/baseline-mode-a2d6431/report.json) · [哈希](../../evidence/multimodal-chat-and-image-edit/baseline-mode-a2d6431/SHA256SUMS)。这是已有安装包的复现记录，未用当前提交重新构建。
- **确认依据**：2026-12-24 用户答复「B 供应商都可以」，[Proposal §6](./proposal.md#6-m5-增量提案历史保护续聊一致性与逐项实机验收2026-12-24) 已确认。实机逐项验证，涉及上游的改动增加受控实调；三家均为候选。
- **开发放行**：2026-12-24 用户答复「1 确认」，确认 [Design §8](./design.md#8-m5-增量设计)、[Spec §8](./spec.md#8-m5-增量行为契约)、[Plan §8](#8-m5-逐项实施与验收) 的执行、测试租户、受限凭据、模型、额度与停止条件。追加要求：聊天使用具体任务和可核对的答案，禁止无意义应答。首项以库存、交期和安全库存计算验证历史与重试。

---

## 1. 协同分工与 Orca Orchestration 约定

- **后端开发（Data / API / Core）**：全部交由 Orca orchestration Worker 执行：
  - 命令形式：`/Applications/Orca.app/Contents/Resources/bin/orca orchestration worker-start --environment local --worktree current --agent antigravity --model gemini-3.8-flash --effort high --spec-file <spec_path>`
  - 后端写集边界：`Cargo.toml`（仅依赖特性）、`src/db.rs`、`src/api.rs`、`src/extract.rs`、`src/storage.rs`、`src/title.rs`、`src/core/*`、`tests/repo.rs`、`tests/api_mock.rs`。
  - 遵循 TDD（先写红灯测试，再最小实现至绿灯），完成后通过 `worker_done` 汇报改动清单、验证命令与结果。
- **前端开发与总控合流（GPUI UI / E2E / 打包）**：由主控（Coordinator）在每个里程碑后端绿灯并复核后实施：
  - 前端写集边界：`src/gpui_ui/*`、`tests/ui_e2e.rs`、`README.md`。
  - 编写对应 GPUI E2E 红绿灯测试，完成整期回归（`cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`）。
- **串行边界**：因共享 `current` 工作树且前后端接口逐期演进，每个里程碑按 **Backend Worker（`antigravity`）→ 主控复核 → Frontend 实现与 E2E → 里程碑门禁** 严格推进，不并发写同一工作树造成冲突。

---

## 2. 分期实施计划（方案 A：4 个独立可验收里程碑）

| 里程碑 | 子任务 | 负责方 | 核心范围与写集 | 依赖 | 对应验收编号 |
| --- | --- | --- | --- | --- | --- |
| **M1**<br>多协议 Chat、流式控制与 Thinking/参数 | **M1-BE** | Orca Worker<br>`antigravity` / `gemini-3.8-flash:high` | Schema v5 完整迁移（一次升级避免多次升版本，提前落齐 v5 表结构但按里程碑启用业务）；`ProviderKind::OpenAIChat` + `/chat/completions` 流式/非流式/标题；SSE Thinking 解析与 Token 用量；`AtomicBool` 取消令牌与 `stop_chat`；`regenerate_chat` / `edit_and_resend_chat` / `delete_chat_message`；助手参数与 `history_limit`；补齐 `tests/repo.rs`、`tests/api_mock.rs`、`core` 单测 | Step 4 门禁确认 | `AC-001`, `AC-002`, `AC-003`, `AC-007`(v5), `BN-001`, `BN-002`, `BN-004` |
| | **M1-FE** | 主控（GPUI） | 设置页供应商协议三选（OpenAI Responses / OpenAI Chat / Claude）与助手参数表单（temperature / max_tokens / history_limit / reasoning_effort）；聊天页停止按钮、重新生成、编辑用户消息重发、删除单条、折叠“思考过程”卡片、Token 用量与原始请求展开；补齐 `tests/ui_e2e.rs` 用例并跑 M1 门禁 | M1-BE | `AC-001`, `AC-002`, `AC-003`, `BN-004` |
| **M2**<br>聊天图片与附件 + 回复内联图 | **M2-BE** | Orca Worker<br>`antigravity` / `gemini-3.8-flash:high` | `storage.rs` 附件校验（魔数/UTF-8/大小上限）与隔离目录保存；`db.rs` `chat_attachments` CRUD；`core/drafts.rs` 待发附件草稿隔离；`api.rs` 三协议图片/PDF/文本附件编码与 `request_json` base64 脱敏；`core/chat.rs` 带附件发送/编辑重发/历史携带；补齐 `repo` / `api_mock` / `core` 测试 | M1-FE | `AC-004`, `BN-002`, `BN-003` |
| | **M2-FE** | 主控（GPUI） | 聊天输入舱附件按钮（`rfd`）、`Cmd+V` 贴图、文件拖拽与可删减附件预览条（900×600 不越界）；聊天气泡附件缩略图/文件卡片与点击 `viewer.rs` 预览；`markdown.rs` 内联图片 AST 与异步缓存渲染；补齐 `tests/ui_e2e.rs` 用例并跑 M2 门禁 | M2-BE | `AC-004`, `BN-003`, `BN-005` |
| **M3**<br>生图三模式与多轮编辑 | **M3-BE** | Orca Worker<br>`antigravity` / `gemini-3.8-flash:high` | `Cargo.toml` 启用 `reqwest/multipart`；`api.rs` 新增 `n` 参数、`edit_images`（`/images/edits` multipart 参考图 + 蒙版）、`generate_images_via_chat`（多轮图文上下文出图）；`extract.rs` 增强 Responses/Chat 出图提取；`db.rs` + `core/generation.rs` 三模式持久化、参考图草稿与 `assistant_text`；补齐 `repo` / `api_mock` / `core` 测试 | M2-FE | `AC-005`, `BN-002`, `BN-003` |
| | **M3-FE** | 主控（GPUI） | 生图顶栏模式切换（`生图` \| `编辑` \| `对话`）、模型列表按模式动态过滤、宽高比预设与张数 `n` 选择；输入舱参考图/蒙版添加条；历史图片“用作参考图”快捷按钮；展示 `assistant_text` 与参考图缩略；补齐 `tests/ui_e2e.rs` 用例并跑 M3 门禁 | M3-BE | `AC-005`, `BN-005` |
| **M4**<br>全局搜索、导出、深色主题与快捷键 | **M4-BE** | Orca Worker<br>`antigravity` / `gemini-3.8-flash:high` | `db.rs` 全局搜索（逃逸通配符 LIKE 跨表查询）与 `ui_theme` 偏好读写；`core/search.rs` 搜索状态与导航解析；`core/export.rs` Markdown 导出生成与落盘（无密钥泄漏）；补齐 `repo` / `core` 测试 | M3-FE | `AC-006`, `BN-002` |
| | **M4-FE** | 主控（GPUI） | `theme.rs` 浅色/深色/跟随系统语义色板及全页迁移（含 Markdown 代码高亮）；全局搜索弹窗（`Cmd+K`）；聊天顶栏导出 Markdown 按钮；全局快捷键（`Cmd+N` / `Cmd+K` / `Cmd+1/2/3` / `Esc`）；补齐 `tests/ui_e2e.rs`、更新 `README.md` 并执行最终全量门禁与 `./build.sh` 打包 | M4-BE | `AC-006`, `AC-007`, `BN-005` |

---

## 3. 测试映射矩阵

| 验收编号 | 测试层级 | 目标用例与验证点 | 执行命令 |
| --- | --- | --- | --- |
| `AC-007`, `BN-001` | 集成（SQLite） | `tests/repo.rs`：v1/v2/v3/v4 旧库升 v5 幂等无损；失败事务回滚；`chat_attachments`、`message_references`、助手参数与搜索转义查询 | `cargo test --test repo` |
| `AC-001`, `AC-003`, `BN-002` | Mock HTTP | `tests/api_mock.rs`：`/chat/completions` 流式/非流式/标题/错误；三协议 thinking + usage 解析；三协议附件编码；`/images/edits` multipart；Chat 多轮生图与 `request_json` 脱敏（无 API Key / base64） | `cargo test --test api_mock` |
| `AC-002`, `AC-004`, `AC-005`, `AC-006`, `BN-003`, `BN-004` | 单元测试（Core/Storage/Extract） | `src/core/tests.rs`、`src/storage.rs`、`src/extract.rs`：取消流式后迟到 chunk 丢弃；编辑重发/重新生成/删除保持交替历史；附件魔数/大小/数量阻断与草稿隔离；导出 Markdown 无密钥 | `cargo test --lib` |
| `AC-001`~`AC-006`, `BN-003`, `BN-005` | GPUI E2E | `tests/ui_e2e.rs`：Chat Completions 配置与对话；停止/重试/编辑重发/Thinking 折叠；附件添加/预览/内联图；生图三模式切换与参考图改图；`Cmd+K` 搜索跳转、导出、深色主题切换与 900×600 布局不变式 | `cargo test --test ui_e2e` |
| `AC-007` | 静态与打包门禁 | `cargo test`（含 `macos_text`）、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`./build.sh`、`codesign --verify --deep --strict dist/Imager.app` | 全量门禁命令 |

---

## 4. 环境准备清单

- **平台**：macOS `arm64`（已就绪，Xcode 27.3 + Metal Toolchain `27C47` 已安装）
- **工具链**：Rust `1.100.0`（`clippy`、`rustfmt` 已锁定在 `rust-toolchain.toml`）
- **Orca Orchestration**：本地 Orca Runtime 已连接（`v1.4.320`），已核实 `--agent antigravity --model gemini-3.8-flash --effort high` 可用
- **测试隔离**：全部测试仅使用 `TempDir` SQLite 与本地回环 `MockServer`，零外网请求与真实 API Key
- **非 macOS 平台**：`not_evaluated`（保持条件编译不破坏，不在本次运行验证）

---

## 5. 停止与熔断条件

遇到以下情况立即暂停并向用户汇报：
1. `antigravity` Worker 出现不可恢复启动/运行故障或连续 2 次交付偏离锁定接口且无法通过 `send` 纠偏；
2. 某项 GPUI 0.3 / gpui-component 1.0 原生能力限制（如特定拖拽/剪贴板事件接口）与设计假设冲突需调整方案；
3. 同一编译或测试失败连续 3 轮无进展；
4. 需要执行未获授权的破坏性操作（`git commit`/`push`、删除非临时目录、修改系统配置）。

---

## 6. 交付门禁与退出标准

- **机器门禁**：
  1. `cargo test`（含 `lib`、`repo`、`api_mock`、`ui_e2e`、`macos_text`）全量通过，0 失败、0 弱化断言；
  2. `cargo clippy --all-targets -- -D warnings` 退出码 0；
  3. `cargo fmt --check` 退出码 0；
  4. `./build.sh` 成功打包 `dist/Imager.app` 且 `codesign --verify --deep --strict dist/Imager.app` 通过。
- **完成判定**：执行完成后向用户汇报“执行已完成，待人工验收”，并按 `AC-001`~`AC-007`、`BN-001`~`BN-005` 逐条附验证证据；不自行执行 `git commit` 或 `git push`。

---

## 7. 执行状态与恢复入口

| 阶段 / 任务 | 状态 | 负责方 | 验证证据 |
| --- | --- | --- | --- |
| Step 3 Proposal 确认 | 已确认（2026-12-23，方案 A） | 用户 | `proposal.md` |
| Step 4 Design / Spec / Plan | 已确认放行（2026-12-23） | 用户 | `design.md` / `spec.md` / `plan.md` |
| M1-BE（协议 + 流式控制 + Thinking/参数 + v5） | 已验证（Green） | `antigravity` (`gemini-3.8-flash:high`) + 主控复核修正 | `repo` 28/28, `api_mock` 26/26, `lib` 86/86, `ui_e2e` 20/20, `clippy` 0, `fmt` 通过 |
| M1-FE（对应 GPUI UI + E2E） | 已验证（Green） | 主控 | `ui_e2e` 22/22, `lib` 86/86, `repo` 28/28, `api_mock` 26/26, `clippy` 0, `fmt` 通过 |
| M2-BE（聊天附件 + 多协议编码） | 已验证（Green） | `antigravity` (`gemini-3.8-flash:high`) + 主控补齐标题兜底与测试 | `repo` 29/29, `api_mock` 27/27, `lib` 89/89, `ui_e2e` 22/22, `clippy` 0, `fmt` 通过 |
| M2-FE（输入舱附件/贴图/拖拽 + 内联图 + E2E） | 已验证（Green） | 主控 | `ui_e2e` 23/23, `lib` 89/89, `repo` 29/29, `api_mock` 27/27, `clippy` 0, `fmt` 通过 |
| M3-BE（生图三模式 + `/images/edits` + Chat 出图） | 已验证（Green） | `antigravity` (`gemini-3.8-flash:high`) | `repo` 30/30, `api_mock` 30/30, `lib` 95/95, `ui_e2e` 23/23, `clippy` 0, `fmt` 通过 |
| M3-FE（生图编辑 UI + 宽高比/张数 + E2E） | 已验证（Green） | 主控 | `ui_e2e` 24/24, `lib` 95/95, `repo` 30/30, `api_mock` 30/30, `clippy` 0, `fmt` 通过 |
| M4-BE（全局搜索 + Markdown 导出 + 主题偏好） | 已验证（Green） | `antigravity`（`export.rs`）+ 主控按方案 A 补齐剩余部分 | `repo` 31/31, `lib` 96/96, `clippy` 0, `fmt` 通过 |
| M4-FE（搜索弹窗 + 导出 + 深色主题 + 快捷键 + 终验） | 已验证（Green） | 主控 | `cargo test` 182/182 + `macos_text` 通过；`clippy` 0 警告；`fmt --check` 通过；`./build.sh` 与 `codesign` 通过 |
| 生图续聊上下文与编辑兼容修复（2026-12-24） | 已验证（Green） | 主控（方案 A） | `cargo test` **186/186** + `macos_text` 通过；`clippy` 0 警告；`./build.sh` 与 `codesign` 通过 |
| 覆盖重试统一、双页 Fork / 编辑重试与快捷键（2026-12-24） | 已验证（Green） | 主控 | `cargo test` **188/188**（`lib` 97、`api_mock` 32、`repo` 31、`ui_e2e` 28）+ `macos_text` 通过；`clippy` 0 警告；`./build.sh` 与 `codesign --verify --deep --strict dist/Imager.app` 通过 |

---

## 8. M5 逐项实施与验收

范围：[Proposal §6](./proposal.md#6-m5-增量提案历史保护续聊一致性与逐项实机验收2026-12-24) · [Design §8](./design.md#8-m5-增量设计) · [Spec §8](./spec.md#8-m5-增量行为契约)。仅主线程串行执行，§1–7 的委派、全量命令和打包授权不沿用到 M5。

### 8.1 方案 B：验证环境与实调规则

- **本机**：2026-12-24 核对 macOS 27.3 arm64，Rust / Cargo 1.100.0，窗口截取与辅助功能预检通过。使用本次编译的 `imageclient`；只操作本次启动的 PID 与窗口。非 macOS：`not_evaluated`。
- **隔离**：每项在 `target/tmp/` 下独立设置 `IMAGECLIENT_DB`、图片目录、附件和导出位置；使用空白助手、合成文本与测试图片，不设置标题模型，不复制日常库、对话或附件。先确认隔离路径和请求计数，再操作真实窗口。
- **模型**：图像选 `gpt-image-2.5-flare`，聊天选 `deepseek/deepseek-v4-flash`（Responses）与 `deepseek-v4-1-flash-1017`（Messages）。只用专用测试租户与受限凭据，不切换用户协议。未配置 Chat Completions，不能记为该协议实调。
- **凭据与计数**：仅测试时用本机受限转发器，只监听回环，隔离应用使用占位鉴权；按本次任务、指定路径和模型放行，在内存中只读取得对应鉴权并发送到原 HTTPS 测试端点。禁止任意转发、跨站重定向、记录密钥或记录完整报文。转发器不得代造业务响应。无凭据、无授权或计数失效时拒绝外发。
- **按需实调**：2026-12-24 用户确认取消本轮累计、聊天和图片的固定请求次数上限，保留逐次记录和异常停止。外发前计数，失败、停止、兼容降级各计一次，跨进程重启不重置。单次仍只请求 1 张图；聊天使用有实际任务的短输入，输出上限 256 tokens。无自动轮询、批量探活、隐式切换或额外标题请求。遇到余额不足、鉴权失败、持续超时或异常计费即停，先诊断再复验。

### 8.2 顺序与测试映射

每行内独立行为也逐个闭环。先写目标测试并看到预期失败，再修复、增量回归、实机对照；已有正确行为仅回归，不人为制造红灯。所有行适用 AC-016、BN-010；用户补充要求后，涉及模型的 E2E 均从真实窗口请求已授权的供应商，停止模拟 HTTP 应答。下表原计划中依赖回环造错的场景不再执行，未覆盖的条件如实记录。

| 顺序 / 用例前缀 | 规格与验收编号 | 目标测试层 | 实机操作与结果判定 | 实调 |
| --- | --- | --- | --- | --- |
| 01 `m5_chat_retry` | §8.1 AC-008 BN-004/006 | U R H G | 聊天非末轮重试、编辑重试；取消、缺附件、模型不可用、事务失败保留全文；成功后只替换确认的范围 | 聊天 |
| 02 `m5_image_retry` | §8.1 AC-008 BN-006 | U R H G | 生图重试、编辑重试；缺图、错误、取消不丢历史，成功后核对本轮和后续记录 | 生图 |
| 03 `m5_pair_fork` | §8.1 AC-008 BN-004/006/009 | U R G | 两页分别删单条、重启、Fork 与分支重试；检查错配、来源、分组、图片、附件、用量和原分支 | 分支重发按对应协议 |
| 04 `m5_topic_state` | §8.2 AC-009 BN-001 | U R G | 重放「编辑 / 3 张」；逐个改模型、尺寸和续聊，重选、跨话题、重启并回读 | 无网络 |
| 05 `m5_retry_count` | §8.1 AC-009 BN-006 | U R H G | 目标轮 1 张、当前 3 张，重试仍发 1 张；回环反测目标 3 张、旧记录无张数 | 生图 |
| 06 `m5_carry` | §8.2 AC-010 BN-007 | U H G | 开关续聊、标准转编辑、手选优先、历史预算、跳过无效轮；逐一比对预览、请求与成图 | 编辑、对话改图 |
| 07 `m5_consent` | §8.2 AC-010 BN-007 | U H G | 合成历史切换供应商，取消无请求；更换目标需重确认，许可后仅发送预览内容 | 许可路径 |
| 08 `m5_redact` | §8.3 AC-012 BN-002/007/008 | U R H G | 回环回显虚构标记、内联图再发一轮；核对提示、原始请求、错误、库和导出不含敏感内容 | 正常聊天 |
| 09 `m5_image_controls` | §8.2 AC-011 BN-005/009 | U R H G | 粘贴、拖入、历史引用、蒙版、切模式；慢回应时停止并再发，迟到不新增文件；核对各种终态动作 | 正常编辑 |
| 10 `m5_protocol` | §8.3 AC-012 BN-002/008 | U H R G | 逐字段触发 400、无关错误不重试、过滤回传原图；检查尝试记录、说明、正文、推理、用量和响应 | 聊天、出图 |
| 11 `m5_attachment` | §8.3 AC-013 BN-003/009 | U R H G | 真机增删附件、纯附件重发、超限拦截、取消；预览内联图、重复命中缓存、失败链接与共享文件保留 | 附件聊天 |
| 12 `m5_desktop` | §8.4 AC-014/015 BN-005 | U R G | 分项核对说明搜索、导出文件、深色与 900×600 布局、搜索开关、模态拦截、新建、关闭选择、托盘恢复与退出偏好 | 无模型请求 |
| 13a–c `m5_parity` | §8.1–3 AC-008–013 BN-006–009 | U R H G | 分别收敛聊天、生图调度和图片处理；各自以前一项绿灯为基线，逐项重跑受影响实机路径 | 各自对应协议 |
| 14 文档与交付 | §8.4 AC-016 BN-010 | 文档检查与证据复核 | 对照最终操作、实调结果和已知限制更新 README 与本计划；受后续改动影响的证据重跑 | 只补受影响路径 |

### 8.3 每项命令与可见证据

- **自动检查**：`F` 为上表目标用例前缀。U：`cargo test --lib "$F"`（`src/core/tests.rs` 或受影响模块）；R：`cargo test --test repo "$F"`；H：`cargo test --test api_mock "$F"`；G：`cargo test --test ui_e2e "$F"`。验证实际命中数，0 项不算通过。复用既有用例时按实际函数名筛选并记录。13a–c 属行为保持型重构，改前后各跑同一组用例；纯文档不做 Red。
- **实机**：逐项 `cargo build --locked --bin imageclient`，从同一合成基线分别启动改动前后构建：`IMAGECLIENT_DB="$CASE_DB" target/debug/imageclient`。由主线程实际点击、输入、拖放或发送快捷键，核对可见状态、脱敏请求摘要、`sqlite3 -readonly "$CASE_DB"` 回读及相关文件。必须实调的用例记录实际端点类型、尝试数、返回状态与落盘展示。应用构建或测试窗口不能代替这一步。
- **证据**：每项在 `docs/evidence/multimodal-chat-and-image-edit/m5/<步骤>/<行为>/` 保存前后截图、渲染与交互记录、自包含 `report.html`、`report.json`、`SHA256SUMS`。记录基线提交、工作区差异与二进制摘要、平台、时间、步骤、预期/实测、回环或实调、累计消耗；执行 `shasum -a 256 -c SHA256SUMS`。仅截目标窗口，不截凭据。每项通过后在本节追加命令、结果和可打开的报告链接，再开始下一项。
- **收尾**：`cargo fmt --check`、`cargo clippy --locked --lib --bin imageclient -- -D warnings`、`git diff --check`、文档链接及编号核对。原 AC-007 全量和打包记录限原版本；本次按影响范围验证，不默认执行全量或覆盖现有安装包。证据齐全后交由用户复核截图、交互和结果。

### 8.4 停止与恢复

任一独立行为失败、截图或实调证据缺失、模型不支持、遇到生产端点或真实用户数据、出现 §8.1 的异常或超出凭据边界、需要改变业务约定、连续三轮无进展时均停止推进。保留原记录和已用次数，不以回环替代必需实调。仅在已有授权内修复当前项并复验；需新增授权时先暂停。代码或环境有变则重跑受影响项。

### 8.5 M5 验证记录

- 01 Red：基线 `a2d6431` 重新构建，真实窗口对「补货量与整箱采购」首问重试，回环返回 503 后仅剩 2/4 行。执行 `cargo test --locked --lib --test repo --test api_mock --test ui_e2e --no-fail-fast m5_chat_retry`，缺凭据、附件缺失、事务中断、未显示确认窗 4 项均按预期失败。
- 01 Green：Red 同命令 4/4 通过；`cargo test --locked --lib regenerate_and_edit_resend_and_delete_message`、`cargo test --locked --test ui_e2e -- m1_chat_stop_regenerate m5_fork_image_edit` 3/3 通过。§8.3 构建、格式、Clippy 通过。实机 503 和不完整流保留 4/4，编辑交期后返回 24 件并成功替换；聊天累计 2/8。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/01/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/01/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/01/SHA256SUMS)。
- 02 Red：实机回环 503 后首轮回复和后续一轮消失（4→2 行）。`cargo test --locked --lib --test repo --test ui_e2e --no-fail-fast m5_image_retry` 3 项目标失败：预检、关联写入回滚、HTTP 出错。
- 02 Green：`cargo test --locked --lib --test repo --test ui_e2e --test api_mock --no-fail-fast -- m5_image_retry m3_retry_replaces m5_fork_image_edit m1_chat_stop_regenerate m5_chat_retry pending_interrupted_retry generation_b64_saved edit_images_multipart` 13/13；格式、Clippy、构建通过。实机取消和 503 保留原 4 条。真实调用前两次被转发保护拦截，第三次确认唯一内联图后返回 200，图片字节哈希与落盘一致；请求 1024×1024，供应商实际返回 1254×1254。图片累计 3/12。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/02/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/02/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/02/SHA256SUMS)。
- 03 Red：`cargo test --locked --lib --test repo --test ui_e2e --no-fail-fast m5_pair_fork` 与 `--test repo m5_pair_fork_detaches_image_reply_if_user_deleted` 共 4 项失败。实机删掉首答和次问后，次答仍能展开首问的请求，Fork 将首问来源 8 覆写为 1；生图留下指向已删除问题的父 ID。
- 03 Green：`cargo test --locked --lib --test repo --test ui_e2e --test api_mock --no-fail-fast -- m5_pair_fork m3_generate_and_edit_auto regenerate_and_edit_resend_and_delete_message m5_image_retry m3_retry_replaces m5_fork_image_edit m1_chat_stop_regenerate m5_chat_retry pending_interrupted_retry generation_b64_saved edit_images_multipart` 19/19；格式、Clippy、构建通过。实机删除、重启、带附件分支和两页分支重试通过。实调原记录各 4/4，新分支各 2 条；聊天 24 件，生图字节一致。聊天累计 3/8，图片 4/12。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/03/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/03/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/03/SHA256SUMS)。
- 04 Red：`cargo test --locked --lib --test repo --test ui_e2e --no-fail-fast m5_topic_state`；首轮 UI 夹具没有建立话题，补齐后重跑，4 项均为目标行为失败。实机重选读到旧缓存，改尺寸将库内编辑 / 3 张重置为生图 / 1 张，关闭续聊影响其他话题。[修复前报告](../../evidence/multimodal-chat-and-image-edit/m5/04/before/report.html) · [回读](../../evidence/multimodal-chat-and-image-edit/m5/04/before/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/04/before/SHA256SUMS)。
- 04 阻塞：macOS 生图模型下拉菜单拒绝后台点击，辅助功能直接选择返回 `set-value did not take effect`，回读窗口和隔离库均未切换。未使用前台操作；本项仅新增测试，未改生产代码。恢复时从 `target/tmp/m5/before04` 与 `state.py` 创建独立基线，完成模型选择后再实施、复验本项；不跳过至 05。当前累计聊天 3/8，图片 4/12。
- 04 恢复：用户答复「1」，允许本轮 E2E 在后台操作无法完成时，临时将本次创建的 Imager 测试窗口置于前台。仅操作本次创建的 PID / 窗口。
- 04 实机补测：从生图模型菜单选择隔离测试模型，库内 edit / 3 变成 generate / 1，重选后窗口也显示错误值，与尺寸改动同因。
- 04 Green：`cargo test --locked --lib --test repo --test ui_e2e -- m5_topic_state models_and_dimensions_persist_per_topic m3_image_mode m3_followup_carry m3_generate_and_edit_auto m5_pair_fork topic_switch_and_send model_fallback_honors m3_topic_mode_count` 16/16；格式、Clippy、构建通过。从实际菜单更换模型、尺寸后保留编辑 / 3 张；重选、跨话题、重启和续聊隔离已逐次回读。无模型请求。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/04/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/04/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/04/SHA256SUMS)。
- 05 Red：`cargo test --locked --lib --test api_mock --test ui_e2e --no-fail-fast m5_retry_count` 3 项失败。实机合成首轮 n=1，工具栏改为 3 后重试，回环收到 n=3。用本地回显 503 采证，不外发多张请求。
- 05 Green：`cargo test --locked --lib --test repo --test ui_e2e --test api_mock -- m5_retry_count m5_topic_state m5_image_retry m3_retry_replaces m5_fork_image_edit generation_b64_saved edit_images_multipart` 14/14，格式、Clippy 和构建通过。回环（原记录 / 当前 → 发包）：1 / 3 → 1，3 / 1 → 3，缺失 / 4 → 1。真实接口 n=1，HTTP 200，成图 1 张，工具栏和话题选择保留 3。图片累计 5/12。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/05/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/05/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/05/SHA256SUMS)。
- 06 Red：历史超出 4,000 字符，关闭续聊仍能无图编辑，两项定向断言失败。修复前实机关闭续聊后，对话请求仍带 3 条消息和 1 张旧图，已在本地拦截（503 来自本机，未外发）。按用户最新要求，停止模拟 HTTP 响应；后续供应商验收只记录真实上游结果，不能实调的场景标明缺口。
- 06 实机（2026-12-24）：统一续聊选择与预览、成功轮次过滤、编辑历史预算和本轮引用。执行 `cargo test --locked --lib m5_carry` 1/1，`cargo test --locked --test ui_e2e --no-run` 仅编译，格式、Clippy 和构建通过。Imager 两次真实请求均使用 gpt-image-2.5-flare：① 生图自动转编辑，/images/edits HTTP 200，橙色标签变绿，1254×1254 PNG 落盘与回包图片哈希一致。② /responses 发送 3 条消息、同一张原图 1 次；16:22:39 发起，16:26:41 转发器记录 TimeoutError（240 秒，短于应用的 300 秒），未取得可报告的 HTTP 状态或成图。未自动重发。累计聊天 3/8、图片 7/12；其余 5 次图片请求对应 07、09、10、13b、13c。恢复时先解决转发器早于应用超时的问题，复验对话改图并补齐关续聊、手选优先及无效轮次等实机证据。未进入 07。[实机报告](../../evidence/multimodal-chat-and-image-edit/m5/06/report.html) · [脱敏摘要](../../evidence/multimodal-chat-and-image-edit/m5/06/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/06/SHA256SUMS)。
- 06 复验（2026-12-24）：按 §8.1 取消本轮固定请求次数上限，保留累计计数、请求白名单和异常停止。仅将临时转发器等待时限改为 330 秒，应用仍为 300 秒。从相同基线打开 Imager，使用 gpt-image-2.5-flare 的 /responses，先复验原请求，再仅移除「请返回一张修改后的图像。」；对比请求体哈希确认无其他差异。两次均 HTTP 200、返回 image_generation_call，红色圆标在应用内可见，落盘图片哈希分别与对应响应相符。累计聊天 3 次、图片 9 次。[对照报告](../../evidence/multimodal-chat-and-image-edit/m5/06/phrase/report.html) · [摘要](../../evidence/multimodal-chat-and-image-edit/m5/06/phrase/report.json) · [校验](../../evidence/multimodal-chat-and-image-edit/m5/06/phrase/SHA256SUMS)。
