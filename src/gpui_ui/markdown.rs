//! 缓存与字体无关的 Markdown 语法树，绘制时使用窗口当前的主题与版面。
use super::{ImagerView, image_page, theme::*};
use crate::storage;
use gpui::{
    Bounds, Div, FontStyle, FontWeight, InteractiveText, Pixels, RenderImage, SharedString,
    StrikethroughStyle, StyleRefinement, StyledText, TextLayout, TextRun, UnderlineStyle, Window,
    canvas, div, fill, font, img, point, prelude::*, px, relative, size,
};
use gpui_component::{
    ActiveTheme, IconName,
    text::{TextView, TextViewStyle},
};
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::net::IpAddr;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Inline {
    pub text: String,
    pub strong: bool,
    pub emph: bool,
    pub strike: bool,
    pub code: bool,
    pub link: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Para(Vec<Inline>),
    Heading(u8, Vec<Inline>),
    Code {
        lang: String,
        text: String,
    },
    List {
        start: Option<u64>,
        items: Vec<Item>,
    },
    Quote(Vec<Block>),
    Table {
        head: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
    Image {
        alt: String,
        url: String,
    },
    Rule,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    pub task: Option<bool>,
    pub blocks: Vec<Block>,
}

// ---------- 解析 ----------

pub fn parse(text: &str) -> Vec<Block> {
    let opts = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut it = Parser::new_ext(text, opts).peekable();
    parse_blocks(&mut it, |_| false, &mut None)
}

type Events<'a> = std::iter::Peekable<Parser<'a>>;

fn is_block_start(e: &Event) -> bool {
    matches!(
        e,
        Event::Start(
            Tag::Paragraph
                | Tag::Heading { .. }
                | Tag::CodeBlock(_)
                | Tag::List(_)
                | Tag::BlockQuote(_)
                | Tag::Table(_)
                | Tag::HtmlBlock
        ) | Event::Rule
    )
}

/// 读取块，直到 `is_end` 命中的结束事件（消费掉）或事件流结束。
fn parse_blocks(
    it: &mut Events,
    is_end: fn(&TagEnd) -> bool,
    task: &mut Option<bool>,
) -> Vec<Block> {
    let mut blocks = Vec::new();
    while let Some(e) = it.peek() {
        if let Event::End(end) = e
            && is_end(end)
        {
            it.next();
            break;
        }
        // 松散列表把任务标记放在首段内部，紧凑列表则直接放在 Item 下。
        if let Event::TaskListMarker(done) = e {
            *task = Some(*done);
            it.next();
            continue;
        }
        // 紧凑列表项里的文字不在段落中：收集到下一个块或结束事件为止
        if !is_block_start(e) && !matches!(e, Event::Start(_) | Event::End(_)) || is_inline_start(e)
        {
            let inlines = parse_inlines(it, |e| {
                is_block_start(e) || matches!(e, Event::End(t) if !is_inline_end(t))
            });
            if !inlines.is_empty() {
                blocks.push(Block::Para(inlines));
            }
            continue;
        }
        let Some(e) = it.next() else { break };
        match e {
            Event::Start(Tag::Paragraph) => {
                if let Some(Event::TaskListMarker(done)) = it.peek() {
                    *task = Some(*done);
                    it.next();
                }
                let mut parts = Vec::new();
                while let Some(next) = it.peek() {
                    if matches!(next, Event::End(TagEnd::Paragraph)) {
                        it.next();
                        break;
                    }
                    if matches!(next, Event::Start(Tag::Image { .. })) {
                        let Some(Event::Start(Tag::Image { dest_url, .. })) = it.next() else {
                            break;
                        };
                        let mut alt = String::new();
                        for ev in it.by_ref() {
                            match ev {
                                Event::Text(t) | Event::Code(t) => alt.push_str(&t),
                                Event::End(TagEnd::Image) => break,
                                _ => {}
                            }
                        }
                        if !parts.is_empty() {
                            blocks.push(Block::Para(std::mem::take(&mut parts)));
                        }
                        blocks.push(Block::Image {
                            alt,
                            url: dest_url.into_string(),
                        });
                        continue;
                    }
                    let chunk = parse_inlines(it, |e| {
                        matches!(
                            e,
                            Event::End(TagEnd::Paragraph) | Event::Start(Tag::Image { .. })
                        )
                    });
                    parts.extend(chunk);
                }
                if !parts.is_empty() {
                    blocks.push(Block::Para(parts));
                }
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let inlines = parse_inlines(it, |e| matches!(e, Event::End(TagEnd::Heading(_))));
                it.next();
                blocks.push(Block::Heading(level as u8, inlines));
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(l) => {
                        l.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                let mut text = String::new();
                for e in it.by_ref() {
                    match e {
                        Event::Text(t) => text.push_str(&t),
                        Event::End(TagEnd::CodeBlock) => break,
                        _ => {}
                    }
                }
                let text = text.trim_end_matches('\n').to_string();
                blocks.push(Block::Code { lang, text });
            }
            Event::Start(Tag::HtmlBlock) => {
                let mut text = String::new();
                for e in it.by_ref() {
                    match e {
                        Event::Html(t) | Event::Text(t) => text.push_str(&t),
                        Event::End(TagEnd::HtmlBlock) => break,
                        _ => {}
                    }
                }
                let text = text.trim_end().to_string();
                if !text.is_empty() {
                    blocks.push(Block::Para(vec![Inline {
                        text,
                        ..Default::default()
                    }]));
                }
            }
            Event::Start(Tag::List(start)) => {
                let mut items = Vec::new();
                while let Some(e) = it.next() {
                    match e {
                        Event::Start(Tag::Item) => {
                            let mut task = None;
                            let blocks = parse_blocks(it, |t| matches!(t, TagEnd::Item), &mut task);
                            items.push(Item { task, blocks });
                        }
                        Event::End(TagEnd::List(_)) => break,
                        _ => {}
                    }
                }
                blocks.push(Block::List { start, items });
            }
            Event::Start(Tag::BlockQuote(_)) => {
                blocks.push(Block::Quote(parse_blocks(
                    it,
                    |t| matches!(t, TagEnd::BlockQuote(_)),
                    &mut None,
                )));
            }
            Event::Start(Tag::Table(_)) => {
                let (mut head, mut rows, mut row) = (Vec::new(), Vec::new(), Vec::new());
                while let Some(e) = it.next() {
                    match e {
                        Event::Start(Tag::TableCell) => {
                            row.push(parse_inlines(it, |e| {
                                matches!(e, Event::End(TagEnd::TableCell))
                            }));
                            it.next();
                        }
                        Event::End(TagEnd::TableHead) => head = std::mem::take(&mut row),
                        Event::End(TagEnd::TableRow) => rows.push(std::mem::take(&mut row)),
                        Event::End(TagEnd::Table) => break,
                        _ => {}
                    }
                }
                blocks.push(Block::Table { head, rows });
            }
            Event::Rule => blocks.push(Block::Rule),
            _ => {}
        }
    }
    blocks
}

fn is_inline_start(e: &Event) -> bool {
    matches!(
        e,
        Event::Start(
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Link { .. } | Tag::Image { .. }
        )
    )
}

fn is_inline_end(t: &TagEnd) -> bool {
    matches!(
        t,
        TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough | TagEnd::Link | TagEnd::Image
    )
}

/// 读取行内内容，遇到 `stop` 命中的事件时停下（不消费）。
fn parse_inlines(it: &mut Events, stop: impl Fn(&Event) -> bool) -> Vec<Inline> {
    let (mut strong, mut emph, mut strike) = (0u32, 0u32, 0u32);
    let mut link: Option<Arc<str>> = None;
    let mut out: Vec<Inline> = Vec::new();
    while let Some(e) = it.peek() {
        if stop(e) {
            break;
        }
        let Some(e) = it.next() else { break };
        let mut push = |text: &str, code: bool| {
            let style = Inline {
                text: String::new(),
                strong: strong > 0,
                emph: emph > 0,
                strike: strike > 0,
                code,
                link: link.clone(),
            };
            // 相邻同样式片段合并，减少排版段数
            match out.last_mut() {
                Some(last)
                    if last.strong == style.strong
                        && last.emph == style.emph
                        && last.strike == style.strike
                        && last.code == style.code
                        && last.link == style.link =>
                {
                    last.text.push_str(text)
                }
                _ => out.push(Inline {
                    text: text.to_string(),
                    ..style
                }),
            }
        };
        match e {
            Event::Text(t) | Event::InlineHtml(t) | Event::Html(t) => push(&t, false),
            Event::Code(t) | Event::InlineMath(t) | Event::DisplayMath(t) => push(&t, true),
            // 聊天回复里的单换行按换行显示
            Event::SoftBreak | Event::HardBreak => push("\n", false),
            Event::FootnoteReference(t) => push(&format!("[{t}]"), false),
            Event::Start(Tag::Strong) => strong += 1,
            Event::End(TagEnd::Strong) => strong = strong.saturating_sub(1),
            Event::Start(Tag::Emphasis) => emph += 1,
            Event::End(TagEnd::Emphasis) => emph = emph.saturating_sub(1),
            Event::Start(Tag::Strikethrough) => strike += 1,
            Event::End(TagEnd::Strikethrough) => strike = strike.saturating_sub(1),
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => {
                link = Some(dest_url.as_ref().into())
            }
            Event::End(TagEnd::Link | TagEnd::Image) => link = None,
            _ => {}
        }
    }
    out
}

// ---------- 缓存 ----------

/// 按消息 ID 缓存解析结果；内容哈希变化（流式增量）时重新解析。
#[derive(Default)]
pub struct Cache(HashMap<i64, (u64, Arc<Vec<Block>>)>);

impl Cache {
    pub fn get(&mut self, id: i64, text: &str) -> Arc<Vec<Block>> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        text.hash(&mut h);
        let hash = h.finish();
        match self.0.get(&id) {
            Some((k, blocks)) if *k == hash => blocks.clone(),
            _ => {
                let blocks = Arc::new(parse(text));
                self.0.insert(id, (hash, blocks.clone()));
                blocks
            }
        }
    }
}

// ---------- 排版 ----------

const BODY_LEADING: f32 = 1.6;
const HEADING_LEADING: f32 = 1.4;
const HEADING_SCALE: [f32; 6] = [1.65, 1.48, 1.33, 1.2, 1.1, 1.];

pub(super) enum InlineImage {
    Loading,
    Ready(String, Arc<RenderImage>),
    Failed,
}

#[derive(Default)]
pub struct InlineImageCache {
    entries: HashMap<String, (bool, InlineImage)>,
    running: HashSet<String>,
}

impl InlineImageCache {
    pub(super) fn contains_image(&self, image: &Arc<RenderImage>) -> bool {
        self.entries.values().any(
            |(_, res)| matches!(res, InlineImage::Ready(_, cached) if Arc::ptr_eq(cached, image)),
        )
    }

    // 渲染只登记本帧需要的资源。切会话或移除消息后，旧请求仍占用并发槽，直到任务结束。
    pub(super) fn resolve(&mut self, source: &str) -> &InlineImage {
        if !self.entries.contains_key(source) {
            self.entries
                .insert(source.to_owned(), (false, InlineImage::Loading));
        }
        let (seen, res) = self.entries.get_mut(source).unwrap();
        *seen = true;
        res
    }

    pub(super) fn release_unused(
        &mut self,
        preview: Option<&Arc<RenderImage>>,
        window: &mut Window,
        cx: &mut gpui::App,
    ) {
        self.entries.retain(|_, (seen, res)| {
            if std::mem::take(seen) {
                return true;
            }
            if let InlineImage::Ready(_, img) = res
                && !preview.is_some_and(|cur| Arc::ptr_eq(cur, img))
            {
                cx.drop_image(img.clone(), Some(window));
            }
            false
        });
    }

    pub(super) fn start_pending(
        &mut self,
        conversation: Option<i64>,
        dir: PathBuf,
        cx: &mut Context<ImagerView>,
    ) {
        for (source, (_, res)) in &self.entries {
            if self.running.len() >= 2 {
                break;
            }
            if !matches!(res, InlineImage::Loading) || !self.running.insert(source.clone()) {
                continue;
            }
            let source = source.clone();
            let key = source.clone();
            let dir = dir.clone();
            let job = cx
                .background_executor()
                .spawn(async move { load_inline(&source, &dir) });
            cx.spawn(async move |view, cx| {
                let result = job.await;
                let _ = view.update(cx, |view, cx| {
                    let state = &mut view.chat_state;
                    let cache = &mut state.inline_images;
                    cache.running.remove(&key);
                    if view.core.current_conversation == conversation
                        && state.last_conversation == conversation
                        && let Some((_, res @ InlineImage::Loading)) = cache.entries.get_mut(&key)
                    {
                        *res = match result {
                            Some((path, image)) => InlineImage::Ready(path, image),
                            None => InlineImage::Failed,
                        };
                        let scroll = &state.message_scroll;
                        if scroll.offset().y + scroll.max_offset().y <= px(1.) {
                            scroll.scroll_to_bottom();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

fn load_inline(source: &str, dir: &Path) -> Option<(String, Arc<RenderImage>)> {
    let from_file = |path: &str| {
        let (img, _) = image_page::decode_image(path, true).ok()?;
        Some((path.to_owned(), img))
    };
    let data = source.trim_start().starts_with("data:image/");
    if !data && !source.starts_with("https://") && !source.starts_with("http://") {
        return from_file(source);
    }
    let mut h = std::hash::DefaultHasher::new();
    source.hash(&mut h);
    let name = format!("md_inline_{:016x}", h.finish());
    for ext in ["png", "jpg", "webp", "gif"] {
        let path = dir.join(&name).with_extension(ext);
        if path.is_file()
            && let Some(hit) = from_file(path.to_str()?)
        {
            return Some(hit);
        }
    }
    let bytes = if data {
        storage::decode_base64(source).ok()?
    } else {
        download_inline(source)?
    };
    if bytes.len() > storage::MAX_IMAGE_BYTES {
        return None;
    }
    let format = storage::detect_format(&bytes)?;
    let image = image::load_from_memory(&bytes).ok()?;
    let path = storage::save_image(dir, &bytes, format, &name).ok()?;
    Some((
        path.display().to_string(),
        image_page::render_image(image, true).0,
    ))
}

// 回复中的 URL 由模型提供。只连接已检查的公网地址，不跟随重定向或复用供应商客户端。
fn public_address(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !v4.is_private()
                && !v4.is_loopback()
                && !v4.is_link_local()
                && !v4.is_documentation()
                && !matches!(
                    (a, b, c),
                    (0 | 224.., _, _)
                        | (100, 64..=127, _)
                        | (192, 0, 0)
                        | (192, 88, 99)
                        | (198, 18..=19, _)
                )
        }
        IpAddr::V6(v6) => {
            let [a, b, ..] = v6.segments();
            matches!(a, 0x2000..=0x3fff)
                && !matches!((a, b), (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _))
        }
    }
}

fn download_inline(source: &str) -> Option<Vec<u8>> {
    let url = reqwest::Url::parse(source).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    let addresses = url.socket_addrs(|| None).ok()?;
    if addresses.is_empty() || addresses.iter().any(|addr| !public_address(addr.ip())) {
        return None;
    }
    let response = reqwest::blocking::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .resolve_to_addrs(url.host_str()?, &addresses)
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .ok()?
        .get(url)
        .send()
        .ok()?;
    let limit = storage::MAX_IMAGE_BYTES as u64;
    if !response.status().is_success() || response.content_length().is_some_and(|n| n > limit) {
        return None;
    }
    let mut bytes = Vec::new();
    response.take(limit + 1).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

pub(super) fn render_blocks_with_images(
    blocks: &[Block],
    images: &mut InlineImageCache,
    window: &Window,
    cx: &Context<ImagerView>,
) -> Div {
    block_stack(blocks, TEXT, false, images, window, cx)
}

fn block_stack(
    blocks: &[Block],
    foreground: u32,
    compact: bool,
    images: &mut InlineImageCache,
    window: &Window,
    cx: &Context<ImagerView>,
) -> Div {
    let body = cx.theme().font_size;
    div()
        .w_full()
        .min_w_0()
        .font_family(cx.theme().font_family.clone())
        .text_size(body)
        .line_height(relative(BODY_LEADING))
        .text_color(surface(foreground, cx))
        .children(blocks.iter().enumerate().map(|(i, block)| {
            let gap = match (i, block) {
                (0, _) => 0.,
                (_, Block::Heading(1 | 2, _)) => 1.25,
                (_, Block::Heading(..)) => 1.1,
                _ if matches!(blocks[i - 1], Block::Heading(..)) => 0.5,
                _ if compact => 0.3,
                _ => 0.75,
            };
            let inner = match block {
                Block::Para(inlines) => Paragraph::new(inlines, false, foreground, cx)
                    .render()
                    .debug_selector(|| "md-paragraph".into()),
                Block::Heading(level, inlines) => {
                    let level = *level;
                    Paragraph::new(inlines, true, foreground, cx)
                        .render()
                        .debug_selector(move || format!("md-h{level}"))
                        .text_size(body * HEADING_SCALE[usize::from(level - 1)])
                        .line_height(relative(HEADING_LEADING))
                }
                Block::Code { lang, text } => code_card(lang, text, window, cx),
                Block::List { start, items } => list(*start, items, foreground, images, window, cx),
                Block::Quote(children) => div()
                    .debug_selector(|| "md-quote".into())
                    .border_l_2()
                    .border_color(color(ACCENT))
                    .pl(body)
                    .child(block_stack(children, MUTED, false, images, window, cx)),
                Block::Rule => div()
                    .debug_selector(|| "md-rule".into())
                    .w_full()
                    .h(px(1.))
                    .bg(surface(BORDER, cx)),
                Block::Table { head, rows } => table(head, rows, window, cx),
                Block::Image { alt, url } => match images.resolve(url) {
                    InlineImage::Loading => div()
                        .debug_selector(|| "md-image-loading".into())
                        .text_color(surface(MUTED, cx))
                        .child("正在加载图片…"),
                    InlineImage::Ready(path, render_img) => {
                        let sz = render_img.size(0).to_pixels(1.);
                        let max_side = f32::from(sz.width.max(sz.height)).max(1.0);
                        let scale = (360.0_f32 / max_side).min(1.0);
                        let shown = sz.map(|side| (side * scale).max(px(24.)));
                        let open_path = path.clone();
                        div().child(
                            div()
                                .id(("md-image", i))
                                .debug_selector(|| "md-image".into())
                                .w(shown.width)
                                .h(shown.height)
                                .cursor_pointer()
                                .role(gpui::Role::Button)
                                .aria_label(if alt.is_empty() {
                                    "预览图片".to_owned()
                                } else {
                                    alt.clone()
                                })
                                .on_click(cx.listener(move |v, _, w, cx| {
                                    v.set_viewer(Some(open_path.clone()), Some(w), cx);
                                }))
                                .child(
                                    img(render_img.clone())
                                        .w(shown.width)
                                        .h(shown.height)
                                        .rounded(px(CONTROL_RADIUS)),
                                ),
                        )
                    }
                    InlineImage::Failed
                        if !url.starts_with("http://") && !url.starts_with("https://") =>
                    {
                        div()
                            .text_color(surface(MUTED, cx))
                            .child(if alt.is_empty() {
                                "图片加载失败".to_owned()
                            } else {
                                format!("图片：{alt}")
                            })
                    }
                    InlineImage::Failed => {
                        let open_url = url.clone();
                        let label = if alt.is_empty() {
                            format!("图片：{url}")
                        } else {
                            format!("图片：{alt}")
                        };
                        div().child(
                            div()
                                .id(("md-image-link", i))
                                .debug_selector(|| "md-image-link".into())
                                .text_color(surface(ACCENT_HOVER, cx))
                                .cursor_pointer()
                                .child(label)
                                .on_click(move |_, _, cx| {
                                    cx.open_url(&open_url);
                                }),
                        )
                    }
                },
            };
            div()
                .id(("md-block", i))
                .min_w_0()
                .w_full()
                .pt((body * gap).round())
                .child(inner)
        }))
}

// 所有行内样式共享一次断行。链接和行内代码的位置都用合并后文本的 UTF-8 字节范围。
struct Paragraph {
    text: SharedString,
    runs: Vec<TextRun>,
    code: Vec<Range<usize>>,
    links: Vec<(Range<usize>, reqwest::Url)>,
}

impl Paragraph {
    fn new(inlines: &[Inline], bold: bool, foreground: u32, cx: &Context<ImagerView>) -> Self {
        let mut text = String::new();
        let mut runs = Vec::with_capacity(inlines.len());
        let mut code = Vec::new();
        let mut links = Vec::new();
        for span in inlines {
            let start = text.len();
            if span.code {
                text.push('\u{2002}');
            }
            text.push_str(&span.text);
            if span.code {
                text.push('\u{2002}');
                code.push(start..text.len());
            }
            let mut face = font(if span.code {
                cx.theme().mono_font_family.clone()
            } else {
                cx.theme().font_family.clone()
            });
            if bold || span.strong {
                face.weight = FontWeight::BOLD;
            }
            if span.emph {
                face.style = FontStyle::Italic;
            }
            let url = span
                .link
                .as_deref()
                .and_then(|s| reqwest::Url::parse(s).ok())
                .filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host());
            let linked = url.is_some();
            if let Some(url) = url {
                links.push((start..text.len(), url));
            }
            runs.push(TextRun {
                len: text.len() - start,
                font: face,
                color: surface(if linked { ACCENT_HOVER } else { foreground }, cx),
                underline: linked.then(|| UnderlineStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                strikethrough: span.strike.then(|| StrikethroughStyle {
                    thickness: px(1.),
                    ..Default::default()
                }),
                ..Default::default()
            });
        }
        Self {
            text: text.into(),
            runs,
            code,
            links,
        }
    }

    fn render(self) -> Div {
        let styled = StyledText::new(self.text).with_runs(self.runs);
        let mut p = div().relative().min_w_0().w_full();
        if !self.code.is_empty() {
            let layout = styled.layout().clone();
            p = p.child(
                canvas(
                    |_, _, _| (),
                    move |_, _, window, cx| {
                        paint_code_pills(&layout, &self.code, window, surface(INLINE_CODE_BG, cx));
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        if self.links.is_empty() {
            return p.child(styled);
        }
        let (ranges, urls): (Vec<_>, Vec<_>) = self.links.into_iter().unzip();
        p.child(
            InteractiveText::new("md-link", styled)
                .on_click(ranges, move |i, _, cx| cx.open_url(urls[i].as_str())),
        )
    }
}

// 以 GPUI 的实际折行边界逐行裁剪，避免把跨行代码涂成覆盖整段的矩形。
fn paint_code_pills(
    layout: &TextLayout,
    mut spans: &[Range<usize>],
    window: &mut Window,
    background: gpui::Hsla,
) {
    let origin = layout.bounds().origin;
    let height = layout.line_height();
    let inset = height * 0.09;
    let mut y = origin.y + inset;
    let mut base = 0;
    for line in layout.line_layouts() {
        let mut start = 0;
        let ends = line
            .wrap_boundaries()
            .iter()
            .map(|b| line.runs()[b.run_ix].glyphs[b.glyph_ix].index)
            .chain(std::iter::once(line.len()));
        for end in ends {
            let x = |i| line.unwrapped_layout.x_for_index(i);
            while let Some(span) = spans.first() {
                if span.start >= base + end {
                    break;
                }
                let left = x(span.start.saturating_sub(base).max(start));
                let right = x((span.end - base).min(end));
                let bounds = Bounds::new(
                    point(origin.x + left - x(start) + inset, y),
                    size(right - left - inset * 2., height - inset * 2.),
                );
                if bounds.size.width > px(0.) {
                    window.paint_quad(fill(bounds, background).corner_radii(px(4.)));
                }
                if span.end > base + end {
                    break;
                }
                spans = &spans[1..];
            }
            start = end;
            y += height;
        }
        base += line.len() + 1;
    }
}

fn list(
    start: Option<u64>,
    items: &[Item],
    foreground: u32,
    images: &mut InlineImageCache,
    window: &Window,
    cx: &Context<ImagerView>,
) -> Div {
    let body = cx.theme().font_size;
    div()
        .debug_selector(|| "md-list".into())
        .w_full()
        .min_w_0()
        .children(items.iter().enumerate().map(|(i, item)| {
            let mut marker = div().flex_none().text_color(surface(MUTED, cx));
            if let Some(Block::Heading(level, _)) = item.blocks.first() {
                marker = marker
                    .text_size(body * HEADING_SCALE[usize::from(*level - 1)])
                    .line_height(relative(HEADING_LEADING));
            }
            marker = match (item.task, start) {
                (Some(true), _) => marker
                    .debug_selector(|| "md-task-done".into())
                    .text_color(surface(ACCENT_HOVER, cx))
                    .child("☑"),
                (Some(false), _) => marker.debug_selector(|| "md-task-open".into()).child("☐"),
                (_, Some(n)) => marker.child(format!("{}.", n.saturating_add(i as u64))),
                _ => marker.child("•"),
            };
            div()
                .id(("md-item", i))
                .flex()
                .items_start()
                .gap(body * 0.5)
                .when(i != 0, |row| row.pt(body * 0.3))
                .child(marker.min_w(body))
                .child(div().flex_1().min_w_0().child(block_stack(
                    &item.blocks,
                    foreground,
                    true,
                    images,
                    window,
                    cx,
                )))
        }))
}

fn natural_width(text: SharedString, runs: &[TextRun], body: Pixels, window: &Window) -> Pixels {
    window
        .text_system()
        .shape_text(text, body, runs, None, None)
        .into_iter()
        .flatten()
        .map(|line| line.width().ceil())
        .max()
        .unwrap_or_default()
}

fn table(
    head: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    window: &Window,
    cx: &Context<ImagerView>,
) -> Div {
    let body = cx.theme().font_size;
    let padding = body * 0.7;
    let mut widths = vec![px(0.); head.len()];
    let cells: Vec<Vec<_>> = std::iter::once(head)
        .chain(rows.iter().map(Vec::as_slice))
        .enumerate()
        .map(|(i, row)| {
            row.iter()
                .zip(&mut widths)
                .map(|(cell, max)| {
                    let p = Paragraph::new(cell, i == 0, TEXT, cx);
                    *max = (*max).max(natural_width(p.text.clone(), &p.runs, body, window));
                    p
                })
                .collect()
        })
        .collect();
    // 各行用相同的列约束。短列止于自然宽度，剩余宽度平分给长列，达到下限再横滚。
    let column = |width: Pixels| width + padding * 2. + px(1.) + px(8.);
    let floor = |width: Pixels| column(width.min(body * 4.));
    let min_width = widths.iter().copied().map(floor).fold(px(2.), |a, b| a + b);
    let max_width = widths
        .iter()
        .copied()
        .map(column)
        .fold(px(2.), |a, b| a + b);
    let grid = div()
        .debug_selector(|| "md-table-grid".into())
        .w_full()
        .min_w(min_width)
        .max_w(max_width)
        .rounded(px(CONTROL_RADIUS))
        .border_1()
        .border_color(surface(BORDER, cx))
        .overflow_hidden()
        .bg(surface(CHAT_BG, cx))
        .children(cells.into_iter().enumerate().map(|(i, row)| {
            div()
                .id(("md-row", i))
                .flex()
                .w_full()
                .when(i == 0, |d| d.bg(surface(BORDER_LIGHT, cx)))
                .when(i != 0, |d| d.border_t_1().border_color(surface(BORDER, cx)))
                .children(row.into_iter().enumerate().map(|(j, p)| {
                    div()
                        .id(("md-cell", j))
                        .debug_selector(move || format!("md-cell-{j}"))
                        .flex_1()
                        .min_w(floor(widths[j]))
                        .max_w(column(widths[j]))
                        .px(padding)
                        .py(body * 0.4)
                        .when(j != 0, |d| d.border_l_1().border_color(surface(BORDER, cx)))
                        .child(p.render())
                }))
        }));
    div().child(
        div()
            .id("table-scroll")
            .debug_selector(|| "md-table".into())
            .w_full()
            .min_w_0()
            .overflow_x_scroll()
            .restrict_scroll_to_axis()
            .child(grid),
    )
}

fn code_card(lang: &str, text: &str, window: &Window, cx: &Context<ImagerView>) -> Div {
    let body = cx.theme().font_size;
    let mono = cx.theme().mono_font_family.clone();
    let run = TextRun {
        len: text.len(),
        font: font(mono.clone()),
        ..Default::default()
    };
    let width = natural_width(text.to_owned().into(), &[run], body, window);

    // 仅将孤立的代码块交给组件的 Syntect 渲染。围栏长于正文中的任何连续波浪号，
    // 信息串限定为语言标识，不能让代码中的 Markdown 被解析成额外的可交互内容。
    let fence = "~".repeat(
        1 + text
            .split(|c| c != '~')
            .map(str::len)
            .max()
            .unwrap_or(0)
            .max(2),
    );
    let language = lang.to_ascii_lowercase();
    let syntax = match language.as_str() {
        "shell" | "bash" | "zsh" => "sh",
        "golang" => "go",
        "python3" => "python",
        name if name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+#-_.".contains(c)) =>
        {
            name
        }
        _ => "",
    };
    let source = format!("{fence}{syntax}\n{text}\n{fence}");
    let style = TextViewStyle::default().code_block(
        StyleRefinement::default()
            .p_0()
            .border_0()
            .rounded_none()
            .bg(surface(CODE_BG, cx))
            .whitespace_nowrap()
            .font_family(mono)
            .text_size(body)
            .line_height(relative(BODY_LEADING)),
    );
    let code = TextView::markdown("code", source)
        .style(style)
        .code_block_actions(|_, _, _| div());
    let copy = text.to_owned();
    div()
        .w_full()
        .min_w_0()
        .rounded(px(CONTROL_RADIUS))
        .overflow_hidden()
        .border_1()
        .border_color(surface(BORDER, cx))
        .bg(surface(CODE_BG, cx))
        .child(
            div()
                .flex()
                .items_center()
                .px(px(12.))
                .py(px(2.))
                .text_size(px(12.))
                .bg(surface(BORDER_LIGHT, cx))
                .gap(px(8.))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(surface(MUTED, cx))
                        .child(if lang.is_empty() {
                            "纯文本".into()
                        } else {
                            lang.to_owned()
                        }),
                )
                .child(
                    icon_button("copy-code", IconName::Copy, "复制代码", cx)
                        .debug_selector(|| "md-copy-code".into())
                        .on_click(cx.listener(move |view, _, _, cx| {
                            view.copy_text(copy.clone(), "已复制代码", cx)
                        })),
                ),
        )
        .child(
            div()
                .id("code-scroll")
                .debug_selector(|| "md-code".into())
                .w_full()
                .min_w_0()
                .overflow_x_scroll()
                .restrict_scroll_to_axis()
                .child(
                    div()
                        .debug_selector(|| "md-code-content".into())
                        .min_w_full()
                        .w(width + px(26.))
                        .p(px(12.))
                        .child(code),
                ),
        )
}

#[cfg(test)]
mod tests {
    // gpui-migration-and-groups AC-006; assistant-chat AC-015/016 and BN-009/010/011.
    use super::*;
    use crate::gpui_ui::chat_page::tests::{click, fixture, reply, settle};
    use gpui::{TestAppContext, point, px};
    use gpui_component::ActiveTheme;

    const DOCUMENT: &str = "# 标题\n\n普通 **粗体** *斜体* ~~删除~~ `inline` [链接](https://example.org/)\n换行\n\n3. 从三开始\n   - 嵌套\n\n- [x] 已完成\n- [ ] 待办\n\n> 引用\n\n---\n\n| 名称 | 列 |\n|---|---|\n| 值 | **较长内容** |\n\n~~~rust title\nfn main() {}\n~~~";

    #[test]
    fn m5_inline_only_public_targets_and_valid_image_bytes() {
        for ip in [
            "127.0.0.1",
            "::ffff:127.0.0.1",
            "::1",
            "169.254.169.254",
            "10.1.2.3",
            "100.64.1.1",
            "fc00::1",
            "fe80::1",
        ] {
            assert!(!public_address(ip.parse().unwrap()), "{ip}");
        }
        assert!(public_address("151.101.0.223".parse().unwrap()));
        let dir = tempfile::tempdir().unwrap();
        assert!(load_inline("data:image/png;base64,iVBORw0KGgo=", dir.path()).is_none());
        assert_eq!(dir.path().read_dir().unwrap().count(), 0);
        let mut png = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(3, 4)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        let data = format!(
            "data:image/png;base64,{}",
            storage::encode_base64(png.get_ref())
        );
        let (path, _) = load_inline(&data, dir.path()).unwrap();
        assert_eq!(load_inline(&data, dir.path()).unwrap().0, path);
        assert_eq!(load_inline(&path, dir.path()).unwrap().0, path);
        assert_eq!(dir.path().read_dir().unwrap().count(), 1);
    }

    #[gpui::test]
    fn m5_desktop_dark_markdown_runs_follow_the_active_theme(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let blocks = parse("建议补货 **24 件**，按 `12 件/箱` 下单。");
        let Block::Para(inlines) = &blocks[0] else {
            panic!("expected a paragraph")
        };
        for (mode, expected) in [
            (gpui_component::ThemeMode::Dark, DARK_TEXT),
            (gpui_component::ThemeMode::Light, TEXT),
        ] {
            view.update(&mut cx, |_, cx| {
                apply_theme_with_mode(cx, None, 14, mode);
                let paragraph = Paragraph::new(inlines, false, TEXT, cx);
                assert!(paragraph.runs.len() >= 3);
                for run in paragraph.runs {
                    assert_eq!(run.color, color(expected));
                }
            });
        }
    }

    #[test]
    fn parses_structural_blocks_and_inline_styles() {
        let blocks = parse(DOCUMENT);
        assert!(matches!(&blocks[0], Block::Heading(1, p) if p[0].text == "标题"));
        let Block::Para(p) = &blocks[1] else {
            panic!("{blocks:?}")
        };
        assert!(p.iter().any(|i| i.strong && i.text == "粗体"));
        assert!(p.iter().any(|i| i.emph && i.text == "斜体"));
        assert!(p.iter().any(|i| i.strike && i.text == "删除"));
        assert!(p.iter().any(|i| i.code && i.text == "inline"));
        assert!(
            p.iter()
                .any(|i| i.link.as_deref() == Some("https://example.org/"))
        );
        assert!(p.last().unwrap().text.ends_with("\n换行"));
        assert!(matches!(&blocks[2], Block::List { start: Some(3), items }
            if matches!(&items[0].blocks[1], Block::List {start: None, ..})));
        assert!(matches!(&blocks[3], Block::List { items, .. }
            if items[0].task == Some(true) && items[1].task == Some(false)));
        assert!(matches!(&blocks[4], Block::Quote(q) if matches!(&q[0], Block::Para(_))));
        assert_eq!(blocks[5], Block::Rule);
        assert!(
            matches!(&blocks[6], Block::Table {head, rows} if head.len() == 2 && rows[0][1][0].strong)
        );
        assert!(
            matches!(&blocks[7], Block::Code {lang, text} if lang == "rust" && text == "fn main() {}")
        );
    }

    #[test]
    fn loose_task_lists_keep_markers_and_multiple_paragraphs() {
        let blocks = parse("- [x] 完成\n\n  补充\n\n- [ ] 待办");
        let Block::List { items, .. } = &blocks[0] else {
            panic!()
        };
        assert_eq!((items[0].task, items[1].task), (Some(true), Some(false)));
        assert_eq!(items[0].blocks.len(), 2);
    }

    #[test]
    fn cache_reuses_unchanged_messages_and_reparses_stream_deltas() {
        let mut cache = Cache::default();
        let first = cache.get(7, "**流");
        assert!(Arc::ptr_eq(&first, &cache.get(7, "**流")));
        assert!(!Arc::ptr_eq(&first, &cache.get(8, "**流")));
        let next = cache.get(7, "**流式**");
        assert!(!Arc::ptr_eq(&first, &next));
        assert!(matches!(&next[0], Block::Para(p) if p[0].strong && p[0].text == "流式"));
        assert!(!Arc::ptr_eq(&next, &cache.get(7, "**更新**")));
    }

    #[gpui::test]
    fn every_block_paints_and_code_copy_excludes_the_fence(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        cx.simulate_resize(gpui::size(px(900.), px(1200.)));
        view.update(&mut cx, |v, cx| {
            reply(v, DOCUMENT);
            cx.notify();
        });
        settle(&mut cx);
        for selector in [
            "md-h1",
            "md-paragraph",
            "md-list",
            "md-task-done",
            "md-task-open",
            "md-quote",
            "md-rule",
            "md-table",
            "md-code",
        ] {
            let b = cx
                .debug_bounds(selector)
                .unwrap_or_else(|| panic!("missing {selector}"));
            assert!(
                b.size.width > px(0.) && b.size.height > px(0.) && b.right() <= px(900.),
                "{selector}: {b:?}"
            );
        }
        let copy = cx.debug_bounds("md-copy-code").unwrap();
        cx.simulate_click(copy.center(), Default::default());
        settle(&mut cx);
        assert_eq!(
            cx.read_from_clipboard().unwrap().text().unwrap(),
            "fn main() {}"
        );
        view.read_with(&cx, |v, _| {
            assert_eq!(v.toast.as_ref().unwrap().text, "已复制代码")
        });
    }

    #[gpui::test]
    fn heading_scale_line_height_and_external_links_follow_the_theme(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        cx.simulate_resize(gpui::size(px(900.), px(1000.)));
        view.update(&mut cx, |v, cx| {
            reply(v, "# A\n## B\n### C\n#### D\n##### E\n###### F\n\n[打开](https://example.org/) **加粗** `行内`\n第二行");
            cx.notify();
        });
        for font in [12, 18] {
            view.update(&mut cx, |v, cx| {
                v.core.set_font_size(font);
                cx.notify();
            });
            settle(&mut cx);
            let mut h = px(100.);
            for id in ["md-h1", "md-h2", "md-h3", "md-h4", "md-h5", "md-h6"] {
                let next = cx.debug_bounds(id).unwrap().size.height;
                assert!(next < h, "{id}: {next:?} >= {h:?}");
                h = next;
            }
            let p = cx.debug_bounds("md-paragraph").unwrap();
            assert!(
                (p.size.height - px(1.6 * f32::from(font)).round() * 2.).abs() <= px(2.),
                "{p:?}"
            );
            assert!(
                cx.update(|window, _| window.painted_quads().iter().any(|q| {
                    q.background == crate::gpui_ui::theme::color(0xe9edf2).into()
                        && q.corner_radii.top_left.0 > 0.
                }))
            );
        }
        let p = cx.debug_bounds("md-paragraph").unwrap();
        cx.simulate_click(p.origin + point(px(4.), px(9.)), Default::default());
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.org/"));
        view.update(&mut cx, |v, cx| {
            v.core.chat_messages[0].content = "[本地文件](file:///tmp/blocked)".into();
            cx.notify();
        });
        settle(&mut cx);
        let p = cx.debug_bounds("md-paragraph").unwrap();
        cx.simulate_click(p.origin + point(px(4.), px(9.)), Default::default());
        assert_eq!(cx.opened_url().as_deref(), Some("https://example.org/"));
    }

    #[gpui::test]
    fn task_markers_share_the_first_line_and_nested_content_is_indented(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        view.update(&mut cx, |v, cx| {
            reply(v, "- [ ] 第一行");
            v.core.set_font_size(18);
            cx.notify();
        });
        settle(&mut cx);
        let mark = cx.debug_bounds("md-task-open").unwrap();
        let first = cx.debug_bounds("md-paragraph").unwrap();
        assert!(first.left() > mark.right());
        assert!((mark.top() - first.top()).abs() <= px(2.));
        assert!((mark.bottom() - first.bottom()).abs() <= px(2.));
        view.update(&mut cx, |v, cx| {
            v.core.chat_messages[0].content.push_str("\n  - [x] 嵌套");
            cx.notify();
        });
        settle(&mut cx);
        let nested = cx.debug_bounds("md-task-done").unwrap();
        assert!(nested.left() >= first.left() && nested.top() >= first.bottom());
        assert!((nested.top() - first.bottom() - px(0.3 * 18.)).abs() <= px(2.));
    }

    #[gpui::test]
    fn wide_tables_and_long_code_lines_scroll_inside_the_card(cx: &mut TestAppContext) {
        let (_dir, view, mut cx) = fixture(cx);
        let long = "x".repeat(300);
        let table = format!(
            "|{}\n|{}\n|{}",
            "Column 123|".repeat(14),
            "---|".repeat(14),
            "value|".repeat(14)
        );
        view.update(&mut cx, |v, cx| {
            reply(v, &format!("{table}\n\n~~~unknown-language\n{long}\n~~~"));
            cx.notify();
        });
        settle(&mut cx);
        for (inner, outer) in [
            ("md-table-grid", "md-table"),
            ("md-code-content", "md-code"),
        ] {
            let before = cx.debug_bounds(inner).unwrap();
            let viewport = cx.debug_bounds(outer).unwrap();
            if outer == "md-code" {
                let body = cx.update(|_, cx| cx.theme().font_size);
                assert!(before.size.height <= body * 1.6 + px(26.), "{before:?}");
            }
            assert!(
                before.size.width > viewport.size.width && viewport.right() <= px(900.),
                "{before:?} vs {viewport:?}"
            );
            cx.simulate_event(gpui::ScrollEvent {
                position: viewport.center(),
                delta: gpui::ScrollDelta::Pixels(point(px(-80.), px(0.))),
                ..Default::default()
            });
            settle(&mut cx);
            assert!(
                cx.debug_bounds(inner).unwrap().left() < before.left(),
                "{inner} did not scroll"
            );
        }
        view.read_with(&cx, |v, _| {
            assert_eq!(v.chat_state.message_scroll.max_offset().x, px(0.))
        });
        click(&mut cx, "md-copy-code");
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), long);
        view.update(&mut cx, |v, cx| {
            v.core.chat_messages[0].content =
                "| A | B |\n|---|---|\n| x | 较长的中文内容 |\n\n~~~\n纯文本\n~~~".into();
            cx.notify();
        });
        settle(&mut cx);
        let small = cx.debug_bounds("md-cell-0").unwrap();
        let big = cx.debug_bounds("md-cell-1").unwrap();
        assert!(big.size.width > small.size.width && big.size.height == small.size.height);
        let body = cx.update(|_, cx| cx.theme().font_size);
        let grid = cx.debug_bounds("md-table-grid").unwrap();
        assert!(
            (grid.right() - big.right()).abs() <= px(2.),
            "{big:?} / {grid:?}"
        );
        assert!(big.size.height < body * 3.2);
        click(&mut cx, "md-copy-code");
        assert_eq!(cx.read_from_clipboard().unwrap().text().unwrap(), "纯文本");
    }
    // GPUI's headless platform doesn't rasterize glyphs. Observe the colors passed
    // to the actual glyph painter and the fonts resolved during text shaping.
    #[derive(Default)]
    struct TextProbe {
        colors: std::sync::Mutex<Vec<gpui::Hsla>>,
        fonts: std::sync::Mutex<Vec<gpui::Font>>,
    }

    impl gpui::PlatformTextSystem for TextProbe {
        fn glyph_dilation_for_color(&self, color: gpui::Hsla) -> u8 {
            self.colors.lock().unwrap().push(color);
            0
        }
        fn font_id(&self, font: &gpui::Font) -> gpui::Result<gpui::FontId> {
            self.fonts.lock().unwrap().push(font.clone());
            gpui::NoopTextSystem.font_id(font)
        }
        fn all_font_names(&self) -> Vec<String> {
            vec!["Fixture Sans".into()]
        }
        fn add_fonts(&self, fonts: Vec<std::borrow::Cow<'static, [u8]>>) -> gpui::Result<()> {
            gpui::NoopTextSystem.add_fonts(fonts)
        }
        fn font_metrics(&self, id: gpui::FontId) -> gpui::FontMetrics {
            gpui::NoopTextSystem.font_metrics(id)
        }
        fn typographic_bounds(
            &self,
            id: gpui::FontId,
            g: gpui::GlyphId,
        ) -> gpui::Result<gpui::Bounds<f32>> {
            gpui::NoopTextSystem.typographic_bounds(id, g)
        }
        fn advance(&self, id: gpui::FontId, g: gpui::GlyphId) -> gpui::Result<gpui::Size<f32>> {
            gpui::NoopTextSystem.advance(id, g)
        }
        fn glyph_for_char(&self, id: gpui::FontId, ch: char) -> Option<gpui::GlyphId> {
            gpui::NoopTextSystem.glyph_for_char(id, ch)
        }
        fn glyph_raster_bounds(
            &self,
            p: &gpui::RenderGlyphParams,
        ) -> gpui::Result<gpui::Bounds<gpui::DevicePixels>> {
            gpui::NoopTextSystem.glyph_raster_bounds(p)
        }
        fn rasterize_glyph(
            &self,
            p: &gpui::RenderGlyphParams,
            b: gpui::Bounds<gpui::DevicePixels>,
        ) -> gpui::Result<(gpui::Size<gpui::DevicePixels>, Vec<u8>)> {
            gpui::NoopTextSystem.rasterize_glyph(p, b)
        }
        fn layout_line(
            &self,
            text: &str,
            size: gpui::Pixels,
            runs: &[gpui::FontRun],
        ) -> gpui::LineLayout {
            gpui::NoopTextSystem.layout_line(text, size, runs)
        }
        fn recommended_rendering_mode(
            &self,
            id: gpui::FontId,
            size: gpui::Pixels,
        ) -> gpui::TextRenderingMode {
            gpui::NoopTextSystem.recommended_rendering_mode(id, size)
        }
    }

    #[gpui::test]
    fn syntect_paints_tokens_and_body_uses_real_font_variants(cx: &mut TestAppContext) {
        let probe = Arc::new(TextProbe::default());
        let mut app =
            TestAppContext::build_with_text_system(cx.dispatcher.clone(), None, probe.clone());
        let (_dir, view, mut cx) = fixture(&mut app);
        let string_color = cx.update(|_, cx| {
            cx.theme()
                .highlight_theme
                .style("string")
                .unwrap()
                .color
                .unwrap()
        });
        for lang in ["", "unknown-language", "rust", "python", "bash"] {
            probe.colors.lock().unwrap().clear();
            view.update(&mut cx, |v, cx| {
                v.core.set_ui_font(Some("Fixture Sans".into()));
                let source = format!("**Bold** *italic* ~~strike~~\n\n~~~{lang}\n\"quoted\"\n~~~");
                if v.core.chat_messages.is_empty() {
                    reply(v, &source);
                } else {
                    v.core.chat_messages[0].content = source;
                }
                cx.notify();
            });
            settle(&mut cx);
            let colors = probe.colors.lock().unwrap();
            assert_eq!(
                colors.contains(&string_color),
                matches!(lang, "rust" | "python" | "bash"),
                "{lang:?}"
            );
        }
        let fonts = probe.fonts.lock().unwrap();
        assert!(
            fonts
                .iter()
                .any(|f| f.family == "Fixture Sans" && f.weight == gpui::FontWeight::BOLD)
        );
        assert!(
            fonts
                .iter()
                .any(|f| f.family == "Fixture Sans" && f.style == gpui::FontStyle::Italic)
        );
        assert!(!cx.update(|w, _| w.painted_underlines().is_empty()));
        drop(fonts);
        app.quit();
    }
}
