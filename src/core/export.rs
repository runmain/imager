use std::fs;
use std::path::Path;

use crate::db::{Assistant, ChatMessage, Conversation};

pub fn format_conversation_markdown(
    conversation: &Conversation,
    assistant: &Assistant,
    messages: &[ChatMessage],
) -> String {
    let mut out = format!(
        "# {}\n\n- 助手：{}\n- 更新时间：{}\n- 导出时间：{}\n\n---\n\n",
        conversation.title,
        assistant.name,
        conversation.updated_at,
        chrono::Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false)
    );

    for m in messages {
        match m.role {
            crate::db::Role::User => {
                out.push_str(&format!("## 用户 ({})\n\n", m.created_at));
                if !m.attachments.is_empty() {
                    for att in &m.attachments {
                        out.push_str(&format!(
                            "- 附件：{} ({})\n",
                            att.filename,
                            att.kind.as_str()
                        ));
                    }
                    out.push('\n');
                }
                if !m.content.is_empty() {
                    out.push_str(&m.content);
                    out.push_str("\n\n");
                }
            }
            crate::db::Role::Assistant => {
                let heading = match &m.model_id {
                    Some(model) if !model.trim().is_empty() => {
                        format!("## 助手 · {} ({})\n\n", model, m.created_at)
                    }
                    _ => format!("## 助手 ({})\n\n", m.created_at),
                };
                out.push_str(&heading);

                if !m.thinking.trim().is_empty() {
                    out.push_str(&format!(
                        "<details>\n<summary>思考过程</summary>\n\n{}\n\n</details>\n\n",
                        m.thinking.trim()
                    ));
                }

                if !m.content.is_empty() {
                    out.push_str(&m.content);
                }

                if m.status == crate::db::Status::Interrupted {
                    if !m.content.is_empty() {
                        out.push_str("\n\n");
                    }
                    out.push_str("> [回复已中断]");
                } else if m.status == crate::db::Status::Error {
                    if !m.content.is_empty() {
                        out.push_str("\n\n");
                    }
                    out.push_str("> [回复失败]");
                }

                out.push_str("\n\n");
            }
        }
    }

    out
}

pub fn export_conversation_to_path(
    path: &Path,
    conversation: &Conversation,
    assistant: &Assistant,
    messages: &[ChatMessage],
) -> Result<(), String> {
    let content = format_conversation_markdown(conversation, assistant, messages);
    fs::write(path, content).map_err(|e| format!("导出文件失败: {e}"))
}
