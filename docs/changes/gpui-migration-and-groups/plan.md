# Plan：GPUI 架构迁移、输入区缺陷修复与话题分组

- **变更标识**：`gpui-migration-and-groups`
- **关联产物**：
  - Proposal：[proposal.md](./proposal.md)
  - Design：[design.md](./design.md)
  - Spec：[spec.md](./spec.md)
- **当前阶段**：`设置二级导航对齐（§10）及全量端到端复核`
- **执行状态**：`执行已完成`
- **交付状态**：`待人工验收`
- **协同编排**：
  - 主控（Gemini）：架构把关、接口锁定、并行调度、Diff 审查与最终合流
  - 开发主力：`codex` / `enc/gpt-6.3-astra`（通过 T3 `delegate_task` 依次执行 Phase 1 → 2 → 3(3A/3B/3C 并行) → 4）
  - 最终独立 Review：`claudeAgent` / `ccmax/claude-opus-5-5`（`effort: "max"`，全部 4 个 Phase 开发完成并通过机器门禁后统一做一次全量 Review；采用自然开发沟通语气，不使用审计角色设定或打分模板）

---

## 1. 分阶段规划与子任务分工（4 个 Phase，共 6 个开发子任务 + 4 轮独立 Review）

按依赖拓扑与风险隔离划分为 **4 个 Phase**（Phase 1–2 顺序筑基并锁死接口，Phase 3 按正交文件写集拆成 3 个子任务并行冲刺，Phase 4 切换收口与全量终验）：

| Phase | 子任务 | 负责角色 / 模型 | 核心交付与写集边界 | 依赖 | 对应验收编号 |
|---|---|---|---|---|---|
| **Phase 1**<br>数据层与领域核心 | **T1.1** SQLite v3 分组 Schema + Core 解耦 + 草稿状态机 | Dev: `codex`<br>(`enc/gpt-6.3-astra`) | **Owned**: `src/db.rs`、`src/core/*`、`src/fonts.rs`（保留 `chinese_families` 去重耦合）、`src/lib.rs`、`tests/repo.rs` 及 `src/app.rs` 兼容桥接（确保 Phase 1 结束后现有代码仍可编可测）<br>**内容**：Schema v3（`topic_groups`、`conversation_groups`，均含不可删 `default` 分组、`topics.group_id`、`conversations.group_id`，v2→v3 自动迁移已有项至 `default` 分组、新增助手自动建 `default` 分组）、分组 CRUD（删除自定义分组事务迁回 `default`）与移动 API、`DraftStore` 草稿隔离/删除清理、框架无关 `AppCore` + `Notifier` 抽象、TDD 红绿灯单测与集成测 | 无 | `AC-002`, `AC-003`, `AC-004`, `AC-005`, `BN-002`, `BN-003`, `BN-004`, `BN-006` |
| | **R1** Phase 1 独立 Review | Review: `claudeAgent`<br>(`claude-opus-5.5`) | 核对 SQLite 迁移幂等与外键语义、草稿状态机边界、跨助手分组隔离、Core 与 egui 解耦干净度；主控修正或派续跑闭环 | T1.1 | 同上 |
| **Phase 2**<br>GPUI 底座与通用壳体 | **T2.1** GPUI 依赖集成 + 壳体/主题/字体/托盘 + 定高滚动 Composer + 通用弹窗/分组列表组件 | Dev: `codex`<br>(`enc/gpt-6.3-astra`) | **Owned**: `Cargo.toml`（新增 `gpui 0.3.0`, `gpui_platform 0.3.0`, `gpui-component 1.0.0`, `gpui-kit-assets 1.0.0`）、`src/tray.rs`、`src/gpui_ui/{mod.rs, theme.rs, composer.rs, modals.rs, sidebar_groups.rs}`（占位页路由）<br>**内容**：验证 Rust 1.98.1 + macOS Metal 下 GPUI 顺利编译运行；实现 64px 左侧导航、浅色翠绿主题、动态字体与 12–18pt 字号、macOS 托盘与隐藏 Dock、异步 `Notifier` 唤醒桥接、**定高上限可滚动多行 `ComposerView`（含 IME 保护与锚定发送按钮）**、通用确认/重命名/新建分组/移动分组弹窗、可折叠分组列表组件，并锁定 Phase 3 共享接口 | R1 | `AC-001`, `AC-006`（壳体/托盘/主题）, `BN-001` |
| | **R2** Phase 2 独立 Review | Review: `claudeAgent`<br>(`claude-opus-5.5`) | 核对 GPUI 生命周期/内存与事件唤醒、Composer 高度夹紧与发送按钮常驻逻辑、macOS 关闭隐藏 Dock 安全性、Phase 3 接口稳定性 | T2.1 | 同上 |
| **Phase 3**<br>三大业务域 GPUI 实现<br>*(3 路独立 worktree 并行)* | **T3A** 生图工作区 + 内置图片预览器 | Dev: `codex`<br>(`enc/gpt-6.3-astra`, `isolation:"worktree"`) | **Owned**: `src/gpui_ui/image_page.rs`、`src/gpui_ui/viewer.rs`<br>**内容**：生图分组侧栏（CRUD/折叠/移动话题/右键菜单/组内新建）、顶部模型下拉与预设+自定义尺寸栏、消息流（用户气泡/复制/重试、异步缩略图、原始结果切换、打开目录、错误/部分失败块）、内置图片预览浮层（滚轮限幅缩放/拖拽平移/双击复原/复制图片/Esc 关闭）、接入 `ComposerView` 与草稿同步 | R2 | `AC-001`, `AC-002`, `AC-004`, `AC-005`, `AC-006`（生图与预览） |
| | **T3B** 聊天工作区 + 流式 Markdown 渲染 | Dev: `codex`<br>(`enc/gpt-6.3-astra`, `isolation:"worktree"`) | **Owned**: `src/gpui_ui/chat_page.rs`、`src/gpui_ui/markdown.rs`<br>**内容**：左栏“助手 \| 话题”切换、按助手隔离的分组对话栏（CRUD/折叠/移动对话/右键菜单/组内新建）、顶栏标题与过滤 image/video 的模型下拉、多轮流式对话显示、完整 Markdown 渲染（标题/粗体/列表/引用/行内代码/语法高亮代码块+复制+横向滚动/自适应表格/链接）、接入 `ComposerView` 与草稿同步 | R2 | `AC-001`, `AC-002`, `AC-004`, `AC-005`, `AC-006`（聊天与 Markdown）, `BN-006` |
| | **T3C** 设置中心（偏好/标题/供应商/助手） | Dev: `codex`<br>(`enc/gpt-6.3-astra`, `isolation:"worktree"`) | **Owned**: `src/gpui_ui/settings_page.rs`<br>**内容**：设置左栏 4 分类；偏好设置（图片目录 + `rfd` 选择 + 恢复默认、中文字体搜索下拉、12–18pt 字号滑块）；话题标题设置（供应商、自动拉取模型、提示词）；供应商列表/添加弹窗/详情（类型、API Key 显隐、删除确认）+ **模型筛选弹窗**（空格多关键字筛选/计数/全选/清空/保存/取消/Esc/重试）；助手列表与编辑（`default` 不可删） | R2 | `AC-006`（设置全项）, `BN-004` |
| | **R3** Phase 3 合流与独立 Review | 主控合流 → Review: `claudeAgent`<br>(`claude-opus-5.5`) | 主控将 T3A/T3B/T3C 接入 `src/gpui_ui/mod.rs` 路由并跑通编译；由 Opus 5.5 审查三大页面状态一致性、草稿切换刷新、分组交互细节、Markdown 排版、图片缩放与内存缓存 | T3A, T3B, T3C | `AC-001`~`AC-006` |
| **Phase 4**<br>入口切换、测试迁移与打包终验 | **T4.1** 切主入口、清理 egui、补齐 GPUI 自动化测试与打包验证 | Dev: `codex`<br>(`enc/gpt-6.3-astra`) | **Owned**: `src/main.rs`、`src/lib.rs`、`Cargo.toml`、`src/ui/*`（下线移除旧 egui 代码）、`src/app.rs`（移除旧适配壳）、`tests/ui_e2e.rs`（迁移为 GPUI `TestAppContext` 测试）、`README.md`<br>**内容**：正式切换为纯 GPUI 应用；彻底移除 `eframe`/`egui_extras`/`egui_kittest`/`egui_system_font_provider`；编写覆盖全部 AC/BN 的 GPUI 自动化测试；验证 `cargo test`、`cargo clippy --all-targets -- -D warnings` 及 `./build.sh` 生成 `dist/Imager.app` | R3 | `AC-001`~`AC-007`, `BN-001`~`BN-006` |
| | **R4** 终审 Review 与验收交付 | Review: `claudeAgent`<br>(`claude-opus-5.5`) + 主控验收 | 最终全仓 Diff Review（安全/边界/依赖清理/回归覆盖）；主控汇总证据回写本 Plan，交付人工实机验收 | T4.1 | 全部 AC / BN |

---

## 2. 测试映射矩阵

| 验收编号 | 测试层级 | 目标用例 / 验证点 | 执行命令 |
|---|---|---|---|
| `AC-003`, `BN-003`, `BN-004` | 集成（SQLite） | `tests/repo.rs`：v1/v2 旧库自动升 v3、已有数据零丢失、生图与各助手自动建立 `default` 分组、原话题/对话 `group_id` 归属各自 `default` 分组；`default` 分组不可删除；删除自定义分组后话题/对话迁回 `default` 分组且消息/图片保留；跨助手移动对话被拒绝；`default` 助手不可删除 | `cargo test --test repo` |
| `AC-004`, `AC-005` | 集成 + 单元 | `tests/repo.rs` + `core::groups::tests`：生图/聊天分组新建、空白名拒绝、重命名、折叠状态持久化、删除、移动话题/对话到分组与未分组、在分组内新建 | `cargo test --lib core` & `cargo test --test repo` |
| `AC-002`, `BN-002` | 单元 + GPUI UI | `core::drafts::tests` + GPUI 测试：A/B 切换草稿隔离；在 A 输入长文本后删除 A 再新建 B，B 草稿为空且 `draft_revision` 递增刷新编辑器状态 | `cargo test --lib core` & `cargo test --test ui_e2e` |
| `AC-001`, `BN-001` | GPUI UI 测试 | `tests/ui_e2e.rs`（`#[gpui::test]`）：在生图与聊天底部输入 80 行文本，断言输入舱外框高度 `<= max_h`、发送按钮边界完全落在窗口可视矩形内且可触发发送；窗口缩至 `900×600` 依然满足 | `cargo test --test ui_e2e` |
| `AC-006`, `BN-006` | Mock API + GPUI UI | `tests/api_mock.rs`（保持全通过）；`tests/ui_e2e.rs` 覆盖：生图发图与预览缩放/关闭、聊天流式 Markdown（含代码块/表格/字体）、供应商与模型筛选弹窗、偏好字体与字号调整、助手管理 | `cargo test` |
| `AC-007`, `BN-005` | 静态与打包门禁 | 检查 `Cargo.toml` 无 `eframe`/`egui*` 残留；`cargo clippy --all-targets -- -D warnings` 0 警告；`./build.sh` 成功构建 `dist/Imager.app` | `cargo clippy --all-targets -- -D warnings` & `./build.sh` |
| 视觉与系统集成 | 人工真机验收 | 启动 `dist/Imager.app` 实测中文拼音 IME 输入、多行滚动、分组折叠与右键移动、Markdown 观感、关闭隐藏至菜单栏与 Dock 隐藏/唤醒 | 用户实机操作 |

---

## 3. 环境准备清单

- **操作系统**：macOS（arm64/x86_64，支持 Metal 渲染与 `objc2-app-kit` / `tray-icon`）
- **工具链**：Rust `1.100.0`（通过 `rust-toolchain.toml` 项目级锁定，含 `clippy` / `rustfmt`，与 GPUI 0.3 / gpui-component 1.0 上游一致；不改动全局默认 `stable`）
- **依赖镜像**：已配置 `rsproxy-sparse` 镜像，已核实 `gpui 0.3.0`、`gpui_platform 0.3.0`、`gpui-component 1.0.0`、`gpui-kit-assets 1.0.0` 可正常拉取
- **测试环境**：本地临时目录 SQLite + `tests/common` 本地 mock HTTP 服务，零外网与真实 API Key 依赖
- **打包依赖**：`rsvg-convert`、`iconutil`、`codesign`（仅在需要重新生成 `assets/Imager.icns` 时需 `rsvg-convert`）
- **非 macOS 平台**：`not_evaluated`（本次仅在 macOS 验证运行与打包，保持 `#[cfg(target_os = "macos")]` 条件编译隔离）

---

## 4. 停止与熔断条件

遇到以下任一情况立即暂停并向用户汇报：
1. `gpui 0.3.0` / `gpui-component 1.0.0` 在当前 Rust 1.98.1 或 macOS SDK 下出现无法通过常规版本/feature 调整解决的底层编译阻塞；
2. 任何 Review（R1–R4）发现需要改动已确认产品契约（如分组作用域、删除行为、协议字段）的分歧；
3. 同一编译/测试问题连续 3 轮修复无进展；
4. 需要执行未获授权的破坏性操作（如 `git push`、覆盖用户未提交改动、修改外部全局配置）。

---

## 5. 交付门禁与退出标准

- **机器门禁**：
  1. `cargo test` 全量通过（无 ignored/弱化断言）；
  2. `cargo clippy --all-targets -- -D warnings` 退出码 0；
  3. `./build.sh` 成功生成 `dist/Imager.app`；
  4. `Cargo.toml` 中已彻底移除 `eframe` / `egui_extras` / `egui_kittest` / `egui_system_font_provider`。
- **独立 Review 门禁**：R1、R2、R3、R4 均由 `claudeAgent/claude-opus-5.5` 完成且阻塞项归零。
- **人工验收**：交付状态为“执行已完成，待人工验收”，由用户在真机运行 `dist/Imager.app` 完成最终视觉与交互验收。
- **回滚方式**：如未合流/未提交前中止，可直接通过 `git checkout` / 删除工作树回退至基线 `35883ca`；数据库采用增量 v3 迁移，可回退备份库。

---

## 6. 执行状态与恢复入口

- **唯一权威记录**：本文件（`docs/changes/gpui-migration-and-groups/plan.md`）
- **基线提交**：`35883ca`（`main` 分支，含现有未提交的迁移修改）
- **历史记录**：以下至 T4.2 的门禁及 Review 均为原版本结果。本轮验收反馈和复验结果见第 7 节。

| Phase / 子任务 | 状态 | 委派线程 / 证据 |
|---|---|---|
| Step 1–4 规划产物 | 已确认（2026-12-15 方案 A + default 分组） | `proposal.md` / `design.md` / `spec.md` / `plan.md` |
| Phase 1（T1.1） | 已验证（Green） | `cargo test` 97/97 通过、`cargo clippy` 0 警告 |
| Phase 2（T2.1） | 已验证（Green） | `cargo test` 106/106 通过（含 9 项 GPUI 无头测试）、`cargo clippy` 0 警告 |
| Phase 3（T3A / T3B / T3C） | 已验证（Green） | T3A 11 项、T3B 14 项、T3C 8 项测试全通过，各自 Clippy 0 警告 |
| Phase 4（T4.1） | 已验证（Green） | 切换纯 GPUI 入口、移除 egui/eframe、`cargo test` 118/118 通过、`./build.sh` 通过 |
| 最终独立 Review（Opus 5.5） | 已完成 | 无数据丢失/密钥泄露硬伤；指出 4 项需修复点 + 2 项真机验收项 |
| Review 闭环修复（T4.2） | 已验证（Green） | 4 项发现全修复 + 新增 8 项回归测试；`cargo test` **126/126 通过**、Clippy 0 警告、`cargo fmt --check` 通过、`./build.sh` 生成 `dist/Imager.app` 且 `codesign --verify --deep --strict` 通过 |

## 7. T4.3 macOS 原生文字渲染复验（2026-12-16）

- **依据**：实机反馈所有文字空白、出现黄色提示。沿用 [Proposal](proposal.md) AC-006、AC-007 与 [Spec](spec.md) 的字体回退要求。保持自动字体、字号、缺失提示和持久化语义不变。
- **顺序与门禁**：先用 `cargo test --test macos_text` 验证 macOS 实际平台的字体解析、排版和非空栅格，以及可用与缺失字体启动行为（AC-006）；复现后修正平台依赖特性并复测。再执行 `cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`./build.sh` 和 `codesign --verify --deep --strict dist/Imager.app`（AC-007）。
- **桌面验证**：macOS x86_64、Rust 1.100.0；只用 `IMAGECLIENT_DB=/tmp/imager-visual-check.db` 和本地样本，按 PID 截取应用窗口，检查默认文字、中文字体、字号和 Banner，退出并清理本次临时库。截图和报告放在 `docs/evidence/gpui-migration-and-groups/macos-text/`。验收由用户确认。
- **停止与回退**：遵循第 4 节；临时库路径占用或无权限时停止对应操作。回退仅还原本轮依赖特性与测试改动，重新打包，保留此前的迁移工作区。
- **Red**：`cargo test --test macos_text` 在 13px 默认字体的“生”字上报 `blank 生`（已有宽度和字形 ID，像素为空）。旧包启动成功，系统未授权屏幕录制，`screencapture -l` 报 `could not create image from window`；改用同一版 `ImagerView` + `Root` 的独立原生窗口读取 GPUI Metal 帧。旧版加载 PingFang SC 时字体列表为空、出现不可用提示，帧见 `before.png`。日志位于 `target/macos-text-check/{red,frame-before}.log`。
- **Green**：只启用 `gpui_platform/font-kit`，`cargo tree --offline -e features,no-dev -i gpui_platform_macos` 确认传递到 macOS 正式依赖，`cargo test --test macos_text` 退出 0。用户授予录屏权限后已重新按 PID 截取旧包 `before.png`，1280×852，旧进程已退出。
- **中文别名补验（AC-006）**：第一次启用后端的签名包已恢复文字，但临时库保存“苹方-简”仍误报（`alias-red.png`）。实测本机选择器 129 个名称中，57 个与 GPUI 同名，72 个是同族别名。增加启动、即时切换与改字号的别名回归，按同一字体族匹配已安装名称；不改写偏好，也不把其他字体作为匹配结果。复跑全部门禁与桌面验收，回退仅限本轮解析、平台特性和回归用例。
- **别名 Red → Green**：`tests/macos_text.rs` 增加对本机选择器中已安装字体的本地化别名、原名、缺失名的启动及切换检查。修复前保存 Heiti 别名错误提示不可用（`alias-red.log`）；启动与同步共用名称解析，先精确匹配，找不到再使用同一 fontique 索引的 FamilyId 匹配 GPUI 名单。`cargo test --test macos_text` 退出 0（`alias-green.log`）。

### 最终验证（macOS 26.7.3 x86_64，Rust 1.100.0）

- **AC-006**：退出旧包，使用隔离库分别启动最终签名包 6 次，按 PID 捕获生图窗口。自动、PingFang SC 12/13/18 pt 及“苹方-简”13 pt 均显示导航、分组、模型与尺寸、消息、占位符及发送按钮文字，未出现误报。别名与标准名 13 pt 截图的 RGB 差异为零。不存在的字体触发可读提示并保留原偏好。测试进程均已退出，临时库及其配套文件已清理。
- **AC-006 细项**：本机 129 个可选名称 × 12–18 pt 七档 × “中文图，Ab9”七字符，6,321 次原生栅格检查均有像素。另用当前代码独立原生窗口读取 Metal 帧，确认聊天输入、中英文粗体、标点、Menlo 代码和设置文字可见；设置窗口首次采集超时，重试成功。上述两张不是签名包截图。
- **AC-007**：`cargo test` 126 项通过、0 失败、0 忽略，另含 macOS 主线程测试目标 `macos_text` 退出 0；`cargo clippy --all-targets -- -D warnings` 0 警告、`cargo fmt --check`、`./build.sh`、`codesign --verify --deep --strict --verbose=2 dist/Imager.app` 全部通过。最终可执行文件 SHA-256：`9313c6b2484454d5b6f45ec8b81db80cec8b6d7f56617884c3e524095b54a9a2`。
- **本地证据**：[截图报告](../../evidence/gpui-migration-and-groups/macos-text/report.html) · [结构化结果与哈希](../../evidence/gpui-migration-and-groups/macos-text/report.json)；命令输出在 `target/macos-text-check/final-*.log`、`all-fonts-final.log`。其他平台未执行。本轮执行已完成，待人工验收。

## 8. T4.4 全界面打磨与逐功能验收（2026-12-16）

- **机器门禁已通过，签名包逐页交互已阻塞，待人工验收**。基线为 35883ca 及既有迁移工作区（target/ui-polish/before.sha256）。按本轮明确的悬浮发送、图标、配色、所有功能和表单排版要求，落实 [Proposal](proposal.md) AC-001、002、004–007，BN-001–004、006；不改业务契约。细则见 [Spec](spec.md) §1.1、[Design](design.md) §3.3。
- **顺序与验证**：先运行 `cargo test --test ui_e2e` 和相关模块用例，验证消息及预览操作的实际点击、名称和提示、色块、长草稿和末行位置；再调整共享样式、输入舱与各页面，复跑同一组测试。分组、设置、Markdown、错误、IME、草稿按既有及新增测试交叉回归。全量门禁为 `cargo test`、`cargo clippy --all-targets -- -D warnings`、`cargo fmt --check`、`./build.sh`、`codesign --verify --deep --strict dist/Imager.app`（AC-007）。
- **桌面**：macOS x86_64、Rust 1.100.0，IMAGECLIENT_DB 专用临时库与回环 Mock；通过签名包进行逐屏交互和窗口级截取，检查 900×600 / 1280×820、12–18pt、正常与异常、空态与有数据、控件对齐、无覆盖及视觉层次。几何容差 ±2px。截图及哈希、JSON、HTML 见 docs/evidence/gpui-migration-and-groups/ui-polish/。录屏可用；辅助功能权限需现场确认，受阻项独立记录。
- **停止与回退**：同第 4 节。仅回退本轮 UI、测试和文档差异并以原产物恢复，保留既有迁移。打包前保留原包，退出本轮进程并清理专用临时库。实机验收由用户确认。
- **Red**：`cargo test --test ui_e2e`（target/ui-polish/red-ui.log）13 项中 6 项失败。真实绘制的禁用发送背景是近黑色 15% 透明度，编辑区右边距 72px，复制提示词 18×16、聊天复制 50×16，添加供应商缺主色。顶栏尚缺几何定位。初版测试使用了仅 bench 可用的 rendered_scene，已改用 test-support 的 painted_quads，编译错误不计 Red。组件源码中 button_primary 等变体在加载配置时才回退到 primary，Theme::update 按字段同步，Root 不负责重载配色。
- **增量**：共享按钮、全宽编辑区、消息操作、预览和分组侧栏调整后，`cargo test --lib gpui_ui::` 45 项通过，`cargo test --test ui_e2e` 11/13 通过，剩余两项为设置和弹窗（target/ui-polish/module.log、second.log）。
- **设置与弹窗增量**：密钥显隐图标的首次实测尺寸为 30×26（red-settings.log）；设置助手首次选中为空（red-assistant.log），现已让 Core 在进入及所选助手删除后选中有效助手，不切换聊天。cargo test --lib core::tests:: 16 项通过（green-core.log）。指定视觉模型的公共弹窗任务遇到服务端 HTTP 400，工具参数中的 $schema 被拒，未写入该文件，需与后续视觉工作统一处理。
- **公共弹窗复验**：后续 Gemini 写入了公共弹窗，移动列表项借用名称导致 E0521（target/ui-polish/after-modal-check.log）。仅将传给元素的 &str 转为自有字符串并格式化，cargo check --lib、cargo test --lib gpui_ui::tests::（8/8）通过。cargo test --test ui_e2e（11/13）分组全链路通过，未通过项为设置 show-key 尺寸和 settings-dialog 选择器（target/ui-polish/third.log）。独立 GPUI 原生测试窗口截图核对新建、移动、重命名和删除确认，无遮挡，900×600、18pt 时背景生图顶栏三项尺寸均出现省略号，待视觉修正，不判通过。截图存于 ui-polish/intermediate/，非签名包。

### T4.4 修复后双验（2026-12-16，macOS 26.7.3 x86_64，Rust 1.100.0）

- **AC-001、002、004–006 / BN-001–004、006**：修复主题变体、悬浮发送、图标、分段控件、侧栏菜单、设置及弹窗问题后，独立复核发现窄窗生图模型名被供应商遮蔽、Markdown 短色值折行、模型列表外保留项统计不清。Gemini 直接修改三处并自测，主代理独立复跑；两边分别通过 UI E2E 14/14、GPUI 模块 45/45。两类 100 行草稿的编辑区宽度、末行光标、按钮位置、点击发送与复位均通过。独立原生窗口复核 80 行、12/14/18 pt、展开的下拉菜单和弹窗；图 01、02、13 的发送背景均采样到 #059669。窄窗模型名优先，收起时供应商后缀省略，展开后完整显示。
- **AC-007**：全量 `cargo test` 130 项通过、0 失败、0 忽略，另有 macos_text 主线程目标退出 0。上列格式、Clippy、打包及严格验签均通过。35 个源文件、构建输入及测试文件校验一致；签名可执行文件 SHA-256 为 `350c9de8bc36ee17aac84b0350c11bef7b3b1c9bb1eb60952efdc7a3637bc3dd`。原包保留于 `target/ui-polish/previous-1.app`。
- **实机边界与恢复**：[报告与截图索引](../../evidence/gpui-migration-and-groups/ui-polish/report.html) · [原始记录](../../evidence/gpui-migration-and-groups/ui-polish/report.json) · [哈希](../../evidence/gpui-migration-and-groups/ui-polish/SHA256SUMS)。00 为签名包启动截图；01–34 为相同应用源码的独立 GPUI 原生窗口，另有 3 张修复前对照。所有图片均为 macOS 按窗口号截取。签名包跨页、托盘和系统交互未完成：录屏可用，辅助功能及发送事件为 false。获得授权后重建隔离库、重新校验签名及哈希，按 §8 直接操作签名包补验。专用测试进程已退出，临时库已清理。其他平台未验证。

## 9. 多级分组增量（2026-12-16，用户已确认方案 A，签名包交互已阻塞）

[Proposal §6](proposal.md) 已确认父组有子组时禁止删除，须先移走所有子组。用户选择 A，批准 [Spec §1.3](spec.md)、[Design §3.1.1](design.md) 和本节执行计划。沿用 35883ca 及未提交的迁移工作区（target/ui-polish/tree-v4/before.sha256），仅用隔离库。Core 与 DB 由主代理实现；界面及其自测由一个 Gemini 3.8 Flash High 子任务负责，主代理独立复验。

| 顺序 / 状态 | 内容及验收编号 | 验证与预期 |
|---|---|---|
| 1 已验证 | 先准备并运行各层正反向用例，再实施 v4 兼容迁移与事务（AC-003、008、009，BN-003、004、007、008） | cargo test --test repo：v3 已有数据无损、重复打开、失败回滚；有子组删除无副作用，移走整棵子树后可删原叶子，跨助手和自环被拒 |
| 2 已验证 | Core 树索引、可见行、移动及路径展开（AC-002、004、005、008、009，BN-002、007、008） | cargo test --lib core::：生图、各聊天助手三级树及深树、折叠独立、重启恢复、移动前后选中项及草稿不变 |
| 3 GPUI 交互及原生渲染已验证，独立双验待补 | 一项 Gemini 视觉任务处理树形侧栏、弹窗和剩余视觉缺口；逻辑与验收分离（AC-006、008、009，BN-007、008） | cargo test --test ui_e2e：实际操作两类侧栏新建子组、折叠、移动分组和条目、禁删父组、确认时再校验；实机核对深层缩进、长名称和小窗口 |
| 4 回归与签名通过，签名包交互已阻塞 | 全量回归、签名及桌面验收（AC-007） | 复用 §8 环境与全部机器门禁、截图目录和报告；仅操作隔离测试库，缺少实机授权则记录阻塞，交用户验收 |

环境为 macOS 本地 Rust 工具链及 SQLite 临时库，无需外部账号。停止条件沿用 §4，出现数据不保真、授权不足或指定模型不可用时停止受影响部分。回退按 Design §3.1.1；不提交或推送。

### 9.1 数据层与 Core 验证

- AC-003、008、009 / BN-003、004、007、008：隔离库先运行 `cargo test --test repo v4_`，旧版三个目标失败，分别为版本停在 3、未处理索引冲突和存在子组时已尝试改写直属成员。新增 v4 事务迁移、按作用域校验祖先链及删除前置检查后，`cargo test --test repo` 24/24 通过。独立连接在确认期间插入子组，触发器验证拒绝删除先于任何成员迁移；移走所有子组后允许删除叶子，消息、图片及子树保留。
- AC-002、004、005、008、009 / BN-002、007、008：`cargo test --lib moving_entries_expands_the_whole_destination_path_in_both_trees` 在旧实现仅展开末级时失败。Core 按作用域迭代构建可见树及候选树，目标路径展开与写入共用事务。复跑 `cargo test --lib core::` 21/21 通过，覆盖 10,000 层树遍历、跨助手拒绝、同名节点、折叠及重启、消息选中与草稿隔离。
- 本轮原始日志：`target/ui-polish/tree-v4/{red-db,green-db,red-core,green-core}.log`；界面接入前源文件摘要见同目录 `pre-ui.sha256`。

### 9.2 前端接入复核（2026-12-16，已阻塞）

- AC-008、009 / BN-007、008：指定模型本轮以读取测试文件的工具文本结束，没有前端写入或自测日志。对接入前摘要执行 `shasum -a 256 -c target/ui-polish/tree-v4/pre-ui.sha256`，11 个前端源文件及 E2E 文件均未改变。复核 sidebar_groups.rs:71、160、351 与 modals.rs:131、272：两类侧栏及目标仍是平铺列表，缺少新建子组、整枝移动及父组删除确认前拦截。数据层保护已通过，界面未通过。
- AC-007：主代理独立运行 `cargo test --test ui_e2e` 14/14、`cargo test --lib gpui_ui::` 45/45；`cargo test` 当前 139 项通过、0 失败、0 忽略，macos_text 目标正常退出；`cargo fmt --check`、`cargo clippy --all-targets -- -D warnings` 通过。日志与源文件摘要：`target/ui-polish/tree-v4/review-*`。这些 UI 测试仅覆盖原有功能。
- 恢复条件：确认前端执行安排后由指定 Gemini 实现并自测，主代理复核实改与测试、复跑门禁并打包、验签和截图。不用旧版证据替代树形界面验收。保留原签名包。

### 9.3 恢复执行（2026-12-16）

用户选择 A 并明确授权在既定范围内自动按推荐执行。由 Gemini 3.8 Flash High 统一处理两类侧栏、弹窗与前端自测，同一时间仅一项任务。主代理复核文件变动、独立测试与实机证据；不以任务结束状态替代结果。

- AC-008 / BN-007：指定模型已在 tests/ui_e2e.rs 新增 `tree_v4_collapse`，主代理独立执行 `cargo test --test ui_e2e tree_v4_collapse`，双方均在点击生图父组后发现子组仍可见（exit 101）。两份日志分别为 `target/ui-polish/tree-v4/gemini-red.log`、`target/ui-polish/tree-v4/review-tree-red.log`。界面源文件此时仍与 pre-ui.sha256 一致；恢复点为接入 Core 树形数据。
- 侧栏接入两种作用域的 GroupList::Sidebar 后，Gemini 的 `tree_v4_collapse` 通过（gemini-collapse.log）。此后探测菜单 API 在 mod.rs:473 遗留缺失的临时模块引用，主代理复跑触发 E0583（review-after-probe.log），前 472 行哈希与接入前完全一致。必须清理探测引用并对最终源码重新双验，不采用中间绿灯。
- 临时模块引用已由前端实施方移除，mod.rs 与接入前哈希一致。主代理独立运行 `cargo test --test ui_e2e`（review-collapse.log），15/15 通过，含生图及聊天两页三级树折叠、展开；本次验证尚不包含新建子组、整枝移动和确认前禁删。

### 9.4 续验树形交互（2026-12-16，本地实现与机器验证执行已完成，签名包交互已阻塞，待人工验收）

本次用户要求复核并完成新建子分组、移动分组弹窗、父分组禁删提示及 E2E。复用 [Proposal §6](proposal.md)、[Spec §1.3](spec.md) 和 §9 的授权、环境、停止与回退条件。基线为 35883ca 的未提交工作区，记录目录 `target/ui-polish/tree-v4/finish/`。与 after-collapse.sha256 比较，侧栏、弹窗已有后续写入，E2E 未更新。保留既有树形视觉方案及 DB/Core 契约，补齐接入和独立验证。

1. **已验证**：`cargo test --locked --offline --test ui_e2e tree_v4_collapse` 在 tests/ui_e2e.rs:472 因新增的两种分组移动目标未穷举而失败（E0004，编译阻塞，不计行为 Red）。适配后运行 `cargo test --locked --offline --lib --test ui_e2e tree_v4_`，全量回归覆盖其余 GPUI 模块。用两类菜单、实际输入和点击验证创建、整枝移动、隐藏非法目标、折叠路径、选择与草稿、叶子删除及并发新增子组（AC-004、005、008、009，BN-007、008），独立连接复查。
2. **回归及原生渲染已验证，签名包交互已阻塞**：按结果修复并复跑，执行 §9 已批准的 UI、Core、Repo 回归及 §8 机器门禁，保留旧包。用隔离原生窗口检查两类侧栏、长名称、深层目标和小窗口，保存截图、哈希和报告，人工验收由用户确认。

- **接入基线 / Red**：修正移动目标匹配后折叠通过（baseline.log）。补充两页 E2E，新建子组、父组拦截、确认期间新增子组首次即通过。first-e2e.log 缺少精确的目标选择器，不计行为失败。加上逐组定位后，整枝移动、成员与草稿保留通过；900×600 第 32 层长名称的移动目标文字宽度为 0px（red-tree.log，4/5）。直接调用移动弹窗入口仍可选中默认组作为来源（red-modal.log，0/1）。据此补齐来源检查并限制深层缩进。
- **Green / 整理**：修复后目标 6/6（green-tree.log），合并话题、对话、整组移动的目标按钮和候选校验后复跑 6/6（unified-tree.log）。分组菜单和直接删除请求共用确认前检查，事务继续复查。修改限于 `src/gpui_ui/{modals,sidebar_groups,tests}.rs`、`tests/ui_e2e.rs` 和本计划，未变更 DB/Core。前后源码摘要为 start.sha256 和 verified.sha256。
- **AC-004、005、008、009 / BN-007、008**：`tests/ui_e2e.rs` 的 `tree_v4_` 五项覆盖折叠、子组创建与父组禁删、整枝和条目移动后删除叶子、确认间新增子组、900×600 深层目标滚动点击；模块用例 `tree_v4_protect_default_and_reject_stale_targets` 验证默认组、非法目标与助手切换。独立连接核对数据库和原直属成员，检查选择及草稿。
- **AC-007**：macOS 26.7.3 x86_64，Rust 1.100.0。首次全 UI 测试中 10 项在沙箱监听 127.0.0.1 被拒（e2e.log），获准重跑 `cargo test --locked --offline --test ui_e2e` 19/19（e2e-loopback.log）。`cargo test --locked --offline` 145 项通过、无失败或忽略（库 83、API Mock 19、Repo 24、UI E2E 19；macos_text 单独正常退出，full.log）。`cargo clippy --locked --offline --all-targets -- -D warnings`、`cargo fmt --check`、`git diff --check` 通过。复用源文件及原 build.sh 在记录目录的全新 package/ 下执行 `./build.sh` 和 `codesign --verify --deep --strict --verbose=2 dist/Imager.app`，均通过（package.log、signature.log、app.sha256），原 dist 包保留。
- **AC-006 原生窗口**：[渲染报告](../../evidence/gpui-migration-and-groups/tree-v4/report.html) · [JSON](../../evidence/gpui-migration-and-groups/tree-v4/report.json) · [哈希](../../evidence/gpui-migration-and-groups/tree-v4/SHA256SUMS)。用隔离库及相同源码的 ImagerView + Root 导出 8 张 Metal 帧（native.log），核对生图 1280×820/14px、聊天 900×600/18px 的创建、整组移动、父组提示及话题目标和叶子确认；长名截断、滚动区域与底部操作区分离。不是签名包截图。其他平台 not_evaluated。本次未取得前端原实施方对最后写入的独立自测记录。
- **签名包交互已阻塞**：两次窗口定位预检后，分别用右键、菜单按钮、辅助功能按名称触发，3 次均未写入第 10 组，已停止（first-create.log、second-create.log、signed-ui.log）。最后一轮 AX 返回按钮操作成功，但应用失焦，未见名称输入框及保存按钮，临时驱动对“名称”的宽泛匹配误中“长名称”分组；不能据此证明已提交写入。仅在三份失败测试库的副本中用本项目 Db 创建同名子组，两页各 3/3，重开均从 9 组变为 10 组，父 ID 为 3（sqlite-check.o2VujY/probe.log）。原始库字节不变。
- **恢复入口**：人工验收人用专用隔离库启动 package/dist/Imager.app，在两页分别用「…」新建子组并重开核对，确认父组提示、移动至顶层、移走全部子组后的叶子确认及成员回归 default，按 AC-008、009 / BN-007、008 留存操作与库记录。自动化复验先按角色和名称精确定位并确认窗口焦点。部署或回退遵循 §9 的匹配库备份约束。

## 10. 设置二级导航对齐（2026-12-16，执行已完成，待人工验收）

[Proposal §7](proposal.md) AC-010 / BN-009 · [Spec §1.4](spec.md) · [Design §3.4](design.md)。基线 38ef609。macOS 26.7.3 x86_64、Rust 1.100.0、GPUI Root、专用临时库，无外部服务或账号。

1. 先用 GPUI 布局测试和原生渲染复现短标签偏移；仅修改设置导航的文字布局。运行 `cargo test --locked --offline --lib gpui_ui::settings_page::tests` 和 `cargo test --locked --offline --test ui_e2e settings_`，检查列宽随字号变化、行内居中、可访问名称和整行切换。
2. 在 1280×820 与 900×600 核验 12、13、18pt 原生窗口帧：四项左边缘、最长项水平中心、各行垂直中心偏差 ≤2px，选中背景不变，无截断。证据放在 `docs/evidence/gpui-migration-and-groups/settings-nav/`，运行记录在 `target/ui-polish/settings-nav/`。通过 `cargo fmt --check`、`cargo clippy --locked --offline --all-targets -- -D warnings`、`git diff --check` 后交用户对照截图验收。
3. A 不可行时按用户授权用 B；缺权限、越界、需新决策或连续三轮无进展时停止。回退仅撤销本节相关差异。

- **Red**：`python3 target/ui-polish/settings-nav/verify.py before` 在两种窗口各 12、13、14、18pt 均失败，四项字首相差 11、12、12、15px（red-native.log，原生 Metal 帧）。整行点击和名称基线通过（baseline-e2e.log）。布局测试首轮选择器生命周期错误，修正后原按钮缺少独立文本定位，均不作为行为 Red。
- **Green**：按 A 在 `settings_page.rs` 中测量全部标签并共用居中列。上述模块 9/9、设置 E2E 2/2 通过，覆盖 12–18pt 七档、四项可访问名称和按钮边缘点击（settings.log、e2e.log、verified.sha256）。格式、Clippy、差异检查通过。
- **AC-010、BN-009**：`python3 target/ui-polish/settings-nav/verify.py after` 验证 [8 帧原生窗口报告](../../evidence/gpui-migration-and-groups/settings-nav/report.html)（[JSON](../../evidence/gpui-migration-and-groups/settings-nav/report.json) · [哈希](../../evidence/gpui-migration-and-groups/settings-nav/SHA256SUMS)）。字首相差 0–1px，水平、垂直中心误差均 ≤1px，字宽和按钮外缘背景未变。仅在隔离副本将“助手”替换为“助手与提示词管理”，13pt 时整列起点从 114 移至 92px，18pt 超宽时单行省略；四档右侧表单像素均不变（verify-length.py、future-report.json）。本次使用 ImagerView + Root 和独立库，其他平台 not_evaluated。
- **2026-12-23 全量复核**：在当前工作区完整复跑 `cargo test`（147 项全通过：库 84、`api_mock` 19、`repo` 24、`ui_e2e` 20，0 失败 0 忽略；`macos_text` 主线程目标退出 0）、`cargo clippy --all-targets -- -D warnings`（0 警告）、`cargo fmt --check`、`git diff --check`、`./build.sh` 与 `codesign --verify --deep --strict --verbose=2 dist/Imager.app` 全部通过；使用隔离临时库实机启动签名包 `dist/Imager.app` 捕获 `1280×852` 窗口并逐张核验 `settings-nav`、`tree-v4` 与 `ui-polish` 截图，未发现新增缺陷。
