# Design：GPUI 架构迁移、输入区缺陷修复与话题分组

- **变更标识**：`gpui-migration-and-groups`
- **关联 Proposal**：[proposal.md](./proposal.md)
- **关联 Spec**：[spec.md](./spec.md)
- **关联 Plan**：[plan.md](./plan.md)

---

## 1. 现状诊断与架构目标

### 1.1 现有架构痛点

| 问题维度 | 现状代码位置 | 根因分析 |
|---|---|---|
| 多行输入区溢出 | `src/ui/chat.rs:43-46, 190-228`<br>`src/ui/conversation.rs:33-36, 152-195` | `Panel::bottom` 无高度上限，`egui::TextEdit::multiline` 未放入限高 `ScrollArea`，长文本纵向无限撑开面板，挤出输入框和“发送”按钮。 |
| 草稿跨话题残留 | `src/app.rs:131, 144, 433-463, 526-551` | 生图与聊天仅各维护一个全局 `input` / `talk_input`，未按话题/对话隔离，删除或新建话题时未清理草稿与布局状态。 |
| 缺少分组与移动 | `src/db.rs:234-315`<br>`src/ui/chat.rs:53-99`<br>`src/ui/conversation.rs:70-109` | `topics` / `conversations` 表无分组外键，也无分组表和移动操作 UI。 |
| GUI 耦合与观感局限 | `src/app.rs`、`src/fonts.rs`、`src/tray.rs`、`src/ui/*` | `App` 直接持有 `egui::Context`、`egui::TextureHandle`、`egui::Rect`，业务逻辑无法脱离 egui 独立运行；egui 即时模式在原生中文字体排版、IME 组合输入、复杂列表/右键菜单与流畅滚动方面体验有限。 |

### 1.2 目标架构（Core 与 GPUI 清晰分层）

将应用拆分为 **GUI 无关核心层** 与 **GPUI 表现层**，彻底解耦：

```text
src/
├── api.rs                 # [保持] OpenAI / Anthropic HTTP 与 SSE 流式客户端
├── extract.rs             # [保持] 图片响应解析
├── storage.rs             # [保持] 本地图片落盘与路径展开
├── title.rs               # [保持] 自动/兜底标题逻辑
├── db.rs                  # [升级 v3] SQLite 持久化 + topic_groups / conversation_groups
├── core/                  # [新增] GUI 无关应用核心（原 src/app.rs 领域逻辑下沉）
│   ├── mod.rs             # AppCore、Job、EventSink、Page/Tab/Modal 状态
│   ├── drafts.rs          # 按话题/对话隔离的草稿与编辑状态管理
│   ├── groups.rs          # 分组 CRUD、折叠、移动话题/对话业务编排
│   ├── generation.rs      # 生图发送、重试、后台完成与标题触发
│   └── chat.rs            # 聊天发送、流式增量累积、助手 CRUD
├── fonts.rs               # [改造] 保留 fontique 中文系统字体枚举，去除 egui 依赖
├── tray.rs                # [改造] macOS 菜单栏托盘 + Dock 显隐（通过 channel 通知 GPUI）
├── gpui_ui/               # [新增] Zed GPUI + gpui-component 界面层
│   ├── mod.rs             # 应用启动、GPUI RootView、后台事件轮询/通知桥接
│   ├── theme.rs           # 浅色 macOS 翠绿主题、动态字体族与 12–18pt 字号同步
│   ├── composer.rs        # 定高上限 + 内部滚动 + 锚定发送按钮的通用多行输入舱
│   ├── modals.rs          # 确认弹窗、重命名弹窗、新建/重命名分组弹窗、移动分组弹窗、Toast
│   ├── sidebar_groups.rs  # 可折叠分组列表 + 未分组区 + 右键菜单通用渲染
│   ├── image_page.rs      # 生图页（分组话题栏、选项栏、消息流、原始结果、操作栏）
│   ├── viewer.rs          # 内置图片预览浮层（滚轮缩放、拖拽平移、双击复原、复制）
│   ├── chat_page.rs       # 聊天页（助手/话题切换、分组对话栏、流式消息、模型下拉）
│   ├── markdown.rs        # 基于 pulldown-cmark + syntect/gpui-component 的 Markdown 渲染
│   └── settings_page.rs   # 设置中心（偏好/字体字号、话题标题、供应商与模型筛选弹窗、助手）
└── main.rs                # [Phase 4 切换] GPUI Application::new().run(...) 启动入口
```

---

## 2. 技术选型与备选分析

### 2.1 GPUI 依赖栈（已于 crates.io 核对版本一致）

| Crate | 版本 | 职责 | 依赖一致性说明 |
|---|---|---|---|
| `gpui` | `0.3.0` | Zed 官方 GPU 加速 UI 框架 | 核心引擎，macOS 原生 Metal + CoreText |
| `gpui_platform` | `0.3.0` | GPUI 平台后端选择器 | 与 `gpui 0.3.0` 同源同版本 |
| `gpui-component` | `1.0.0` | 桌面组件库（Input、Select、Dialog、Popover、ContextMenu、Slider、Scrollable、Theme） | 默认 feature `gpui-pre` 精确依赖 `gpui = "=0.3.0"`，含可选 `syntect` 语法高亮 |
| `gpui-kit-assets` | `1.0.0` | 内置图标与组件资产 | 与 `gpui-component 1.0.0` 配套 |

**备选方案对比**：
- **方案 A（推荐）**：`gpui 0.3.0` + `gpui_platform 0.3.0` + `gpui-component 1.0.0`。优势：多行中文 IME 输入框、下拉选择器、右键菜单、弹窗遮罩、滑块与滚动条开箱即用，工程风险低且视觉一致度高。
- **方案 B**：仅用裸 `gpui 0.3.0` 手写全部控件。劣势：需要自研完整 `EntityInputHandler`（中文拼音 IME 预编辑/选词框定位/选区/剪贴板/撤销重做）、弹出层越界避让、滚动条与无障碍交互，开发周期与缺陷风险成倍增加。

### 2.2 后台任务与 GPUI 异步桥接

现有 `src/api.rs` 使用 `reqwest::blocking` 在后台 `std::thread` 中执行网络与 SSE 流式读取。为避免不必要地重写整个 `api.rs` 网络层：
- 保留 `std::thread::spawn` + `mpsc::Sender<Job>` 驱动阻塞 HTTP/SSE 与图片磁盘解码；
- 抽象 `Notifier: Send + Sync + Clone`（核心层只调用 `notifier.notify()`）：
  - GPUI 运行时实现：通过 `async_channel` / `smol` 通道唤醒运行在 `cx.spawn(...)` 中的异步循环，收到通知即调用 `core.poll_jobs()` 并 `cx.notify()` 触发精准重绘（零轮询、零空闲 CPU 占用）；
  - 单元测试实现：`NoopNotifier` / 原子计数，核心层无需启动窗口即可全速验证全部状态流转。

---

## 3. 核心模块设计

### 3.1 SQLite Schema v3（分组数据模型与迁移）

在 `src/db.rs` 将 `SCHEMA_VERSION` 从 `2` 升级为 `3`，新增 `SCHEMA_V3`：

```sql
CREATE TABLE topic_groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    sort INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

ALTER TABLE topics ADD COLUMN group_id INTEGER REFERENCES topic_groups(id) ON DELETE SET NULL;
CREATE INDEX idx_topics_group ON topics(group_id, updated_at);

CREATE TABLE conversation_groups (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    assistant_id INTEGER NOT NULL REFERENCES assistants(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    is_default INTEGER NOT NULL DEFAULT 0,
    sort INTEGER NOT NULL DEFAULT 0,
    collapsed INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

ALTER TABLE conversations ADD COLUMN group_id INTEGER REFERENCES conversation_groups(id) ON DELETE SET NULL;
CREATE INDEX idx_conversations_group ON conversations(assistant_id, group_id, updated_at);
```

迁移原子步骤（v2 → v3 同一事务内完成）：
1. 创建 `topic_groups` 并插入内置默认分组（`name = 'default'`, `is_default = 1`, `sort = 0`, `collapsed = 0`）；
2. 给 `topics` 追加 `group_id` 列，并将所有已有 `topics.group_id` 更新为该默认生图分组 ID；
3. 创建 `conversation_groups`，为 `assistants` 表中每个现有助手插入各自的内置默认分组（`name = 'default'`, `is_default = 1`, `sort = 0`, `collapsed = 0`）；
4. 给 `conversations` 追加 `group_id` 列，并将每个已有 `conversation` 的 `group_id` 更新为其所属 `assistant_id` 对应的默认分组 ID；
5. 此后调用 `Db::add_assistant` 新增助手时，在同一事务内自动为新助手创建其 `default` 分组。

**关键设计决策**：
1. **默认分组与删除安全保障**：
   - `default` 分组（`is_default = 1`）不可删除（`delete_topic_group` / `delete_conversation_group` 返回明确错误 `"默认分组不能删除"`），列表排序遵循 `ORDER BY is_default DESC, sort, id`（与 `assistants` 完全一致）。
   - 删除自定义分组在事务内先将该分组下所有 `topics` / `conversations` 的 `group_id` 迁回对应作用域的 `default` 分组 ID，再删除分组记录，外键同时配置 `ON DELETE SET NULL` 作二次兜底，彻底保证“删除分组永不级联删除话题/对话”（满足 `BN-003`）。
   - `conversation_groups.assistant_id REFERENCES assistants(id) ON DELETE CASCADE` 保证删除助手时其私有分组自动清理，无孤儿数据。
2. **向后兼容与 DB 接口**：
   - 已有 `topics` 与 `conversations` 迁移后全部归属各自的 `default` 分组，原有消息、图片、供应商、偏好设置零变更。
   - `Db` 提供以下新接口：
     - 生图分组：`default_topic_group_id`、`list_topic_groups`、`create_topic_group`、`rename_topic_group`、`set_topic_group_collapsed`、`delete_topic_group`、`move_topic_to_group(topic_id, group_id)`、`create_topic_in_group(Option<i64>)`（`None` 时自动落入 `default` 分组）；
     - 聊天分组：`default_conversation_group_id(assistant_id)`、`list_conversation_groups(assistant_id)`、`create_conversation_group(assistant_id, name)`、`rename_conversation_group`、`set_conversation_group_collapsed`、`delete_conversation_group`、`move_conversation_to_group(conv_id, group_id)`（校验目标分组归属同一 `assistant_id`）、`create_conversation_in_group(assistant_id, Option<i64>)`（`None` 时自动落入该助手的 `default` 分组）。
3. **跨助手移动防呆**：`move_conversation_to_group` 在 SQL/逻辑层校验目标分组存在且 `assistant_id == conversation.assistant_id`，防止脏数据跨助手错挂；`move_topic_to_group` 校验目标 `topic_group` 存在。

#### 3.1.1 多级分组增量设计（2026-12-16 用户确认 A，AC-008、AC-009、BN-007、BN-008）

- **持久化**：沿用分组 ID 与成员关联。SQLite v3 → v4 在同一事务中给两张分组表追加可空、自引用的 parent_id 及索引，NULL 表示顶层；不重建历史记录。沿用外键检查，父子关系使用 NO ACTION，在语句结束时检查，兼容删除助手时同一条语句级联清理其私有数据。相比物化路径，改挂子树只更新子树根节点，避免重写全部后代。
- **写入约束**：DB 事务校验源、目标、归属，拒绝默认组改挂、跨助手、缺失目标、自指及任何后代；祖先查询防环。删除时先验证默认保护、子组是否存在，再转移直属条目并删除。即使确认弹窗打开后又产生了子组，也不得迁移任何条目。保留原有空分组与叶子组删除语义。
- **状态与展示**：Core 按作用域构建父子索引，迭代产生深度优先的有序行，侧栏仅展示可见分支，目标选择树独立于侧栏折叠。移动保留源子树内部关系、草稿和会话，展开目标路径；顶层为分组移动的合法目的地。分组菜单对有子组的节点解释“请先移走所有子分组”，禁止进入删除确认。样式、缩进和排版由用户指定的 Gemini 负责。
- **兼容和回退**：保留 v1、v2、v3 升级链和版本检测；事务失败不推进 user_version。只用隔离库做验证。上线前回退使用变更前应用和匹配的数据库备份，不在已升级库上反向删列或用旧版改写树。

### 3.2 草稿隔离状态机（解决 Bug #2）

在 `src/core/drafts.rs` 引入 `DraftStore`：

```rust
pub struct DraftStore {
    by_id: HashMap<i64, String>,
    unassigned: String, // 尚未选中/创建任何实体时的临时草稿
}
```

`AppCore` 分别持有 `topic_drafts: DraftStore` 和 `conversation_drafts: DraftStore`：
- **编辑同步**：输入框内容变化时写入当前激活 ID 对应的槽位（无选中 ID 时写 `unassigned`）。
- **切换话题/对话（`select_topic` / `select_conversation`）**：加载目标 ID 对应的草稿文本，同时递增 `draft_revision: u64`，通知 GPUI 输入框视图将文本重置为新草稿并将滚动位置复位到顶部。
- **删除话题/对话（`delete_topic(id)` / `delete_conversation(id)`）**：
  1. `drafts.remove(id)` 彻底销毁被删项草稿；
  2. 若被删项是当前选中项，且列表变空（`current = None`），同时清空 `unassigned`；
  3. 切换到下一个话题或置空时加载对应草稿并递增 `draft_revision`，强制刷新输入框内容与滚动状态。
- **新建话题/对话（`new_topic` / `new_conversation`）**：
  - 创建新实体时初始草稿为空；
  - 若触发“复用已有空话题/空对话”，加载该空话题自身草稿（若用户此前已删除原空话题，则新建的新 ID 必然对应空草稿），并在显式新建且目标为无消息空项时确保不携带其他已删话题的残留内容。
- **发送成功**：仅清空当前话题/对话的草稿并递增 `draft_revision`。

### 3.3 定高滚动输入舱布局（解决 Bug #1）

在 `src/gpui_ui/composer.rs` 实现统一的 `ComposerView`（生图页与聊天页复用）：

```text
Right Pane: flex().flex_col().size_full().min_h_0()
├── Top Bar (Options / Header): flex_none()
├── Message List:               flex_1().min_h_0().overflow_hidden()  [独立垂直滚动]
└── Composer Dock:              flex_none().px(24).pt(6).pb(16)
    └── Composer Card:          relative().w_full().border_1().rounded(10)
                                .min_h(px(84.)).max_h(composer_max_height(window_height))
        ├── Textarea:           w_full()，控件内部纵向滚动；卡片底部保留按钮安全区
        └── Send:               absolute().right(px(14.)).bottom(px(8.))，独立于滚动区域
```

**高度计算公式**：
- `composer_max_height(window_h) = (window_h * 0.28).clamp(120.0, 220.0)`
- 在默认 820px 窗口下输入舱上限约 220px（约 8–10 行文字），在最小 600px 窗口下上限约 168px（约 6 行文字），其余 72% 空间稳定留给顶栏和消息区。
- 键盘规则：`Enter`（无修饰键且非 IME 组合态）触发发送，`Shift+Enter` 插入换行；IME 中文选词按回车绝不误触发送！

### 3.4 字体、字号与 macOS 托盘/剪贴板集成

1. **字体与字号**：
   - 保留 `src/fonts.rs::chinese_families()`（基于 `fontique` 在后台线程枚举本机支持中文的字体族，已通过既有单测）；
   - 在 GPUI 主题中将 `font_family` 设为所选字体（`None` 时走 macOS 系统默认无衬线字体，由 CoreText 原生处理中文回退与真粗体），`font_size`（12–18pt）同步驱动全局正文字号、标题、小字与 Markdown 排版比例。
   - 设置二级导航（[AC-010、BN-009](proposal.md)）：由 GPUI 按当前字体和字号测量全部标签，不按字数估宽。整行按钮居中放置等宽、左对齐的文本列，宽度不超过按钮内容区。保留原按钮状态、点击逻辑与完整可访问名称。
2. **图片预览与剪贴板**：
   - 缩略图与原图使用独立后台线程解码（避免阻塞 UI 线程）并转为 GPUI `RenderImage` 缓存；
   - 预览弹窗实现 `scale`（0.1–16.0）、`offset`（鼠标拖拽平移）、滚轮限幅缩放、双击复原 1.0、`Esc` / 点击遮罩 / 左上角关闭；
   - “复制图片”将 PNG 编码或 RGBA 图像写入系统剪贴板（通过 GPUI `ClipboardItem::new_image` 或 macOS `NSPasteboard`），完成后触发底部 Toast。
3. **macOS 托盘与隐藏 Dock**：
   - `tray.rs` 保留 `tray-icon` 与 `objc2-app-kit`；去掉 `egui::Context` 参数，改为接收唤醒回调闭包（向 GPUI 通道发送 `TrayEvent::Show` / `TrayEvent::Quit`）；
   - GPUI 主窗口注册 `on_window_should_close`：当托盘已安装且非“退出”动作时，隐藏 NSWindow（`orderOut`）并切为 `Accessory` 激活策略隐藏 Dock 图标，返回 `false` 取消关闭。

### 3.5 Markdown 渲染策略

- 保留 `src/ui/markdown.rs` 中经过充分验证的 `pulldown-cmark` AST 解析器（`parse()`、`Block`、`Inline`、`Item`、`Cache`），迁入框架无关模块或 `src/gpui_ui/markdown.rs`；
- 渲染层使用 GPUI 原生元素 + `syntect`（或 `gpui-component` Markdown/高亮能力）实现：
  - 正文字号、字体严格沿用界面设置，1.6 倍行高；
  - 真实粗体、逐级标题、有序/无序/任务列表基线对齐；
  - 行内代码浅灰圆角 pill；代码块描边卡片 + 顶部语言标签 + 一键复制按钮 + 语法高亮 + 横向滚动；
  - 引用竖线、圆角边框自适应列宽表格、可点击外链（调用 `open`/`xdg-open`）。

---

## 4. 迁移路径与回滚策略

- **渐进安全迁移**：
  - Phase 1 先在保持现有代码可编译可测试的前提下完成 `db.rs` v3 升级与 `core` 解耦；
  - Phase 2–3 在 `src/gpui_ui/` 并行构建完整 GPUI 前端，确保接口锁定与模块写集正交；
  - Phase 4 完成 `main.rs` 切换、旧 `src/ui/` 与 `egui` 依赖清理、以及全量 GPUI 测试迁移。
- **回滚策略**：
  - 未推送前所有阶段均在本地分支/工作树推进，每个 Phase 通过独立 Review 后留存清晰边界；
  - 数据库迁移 v2 → v3 仅做增量建表与可空列追加，旧版本数据不 destructive 修改，如遇不可预期问题可通过备份文件或 Git 还原回退至基线提交 `35883ca`。
