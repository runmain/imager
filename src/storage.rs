//! 图片字节处理：base64 解码、格式识别、不覆盖地落盘、`~` 展开。

use std::fs::OpenOptions;
use std::io::{Cursor, ErrorKind, Write};
use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

pub const MAX_IMAGE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_PDF_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_TEXT_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 10;
pub const MAX_TOTAL_ATTACHMENT_BYTES: usize = 40 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    Pdf,
    Text,
}

impl AttachmentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            AttachmentKind::Image => "image",
            AttachmentKind::Pdf => "pdf",
            AttachmentKind::Text => "text",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "pdf" => AttachmentKind::Pdf,
            "text" => AttachmentKind::Text,
            _ => AttachmentKind::Image,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAttachment {
    pub kind: AttachmentKind,
    pub filename: String,
    pub mime_type: String,
    pub local_path: PathBuf,
    pub size_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 使用标准 base64 引擎对字节进行编码。
pub fn encode_base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageFormat {
    Png,
    Jpeg,
    Webp,
    Gif,
}

impl ImageFormat {
    pub fn ext(self) -> &'static str {
        match self {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Gif => "gif",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ImageFormat::Png => "PNG",
            ImageFormat::Jpeg => "JPEG",
            ImageFormat::Webp => "WEBP",
            ImageFormat::Gif => "GIF",
        }
    }
}

/// 按文件头识别图片格式；非图片返回 `None`。
pub fn detect_format(bytes: &[u8]) -> Option<ImageFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(ImageFormat::Png)
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some(ImageFormat::Jpeg)
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(ImageFormat::Webp)
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some(ImageFormat::Gif)
    } else {
        None
    }
}

const LENIENT: GeneralPurposeConfig =
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
const STANDARD_LENIENT: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::STANDARD, LENIENT);
const URL_SAFE_LENIENT: GeneralPurpose = GeneralPurpose::new(&base64::alphabet::URL_SAFE, LENIENT);

/// 解码 base64；兼容 `data:image/...;base64,` 前缀、换行空白、URL-safe 字母表与缺失填充。
pub fn decode_base64(s: &str) -> Result<Vec<u8>, String> {
    let payload = match s.trim_start().strip_prefix("data:") {
        Some(rest) => rest
            .split_once(',')
            .map(|(_, b)| b)
            .ok_or("data URI 缺少逗号")?,
        None => s,
    };
    let compact: String = payload.chars().filter(|c| !c.is_whitespace()).collect();
    STANDARD_LENIENT
        .decode(&compact)
        .or_else(|_| URL_SAFE_LENIENT.decode(&compact))
        .map_err(|e| format!("base64 解码失败：{e}"))
}

/// 把开头的 `~` 展开为用户主目录。
pub fn expand_tilde(p: &str) -> PathBuf {
    let home = dirs::home_dir();
    match (p, home) {
        ("~", Some(h)) => h,
        (_, Some(h)) if p.starts_with("~/") => h.join(&p[2..]),
        _ => PathBuf::from(p),
    }
}

/// 保存为 `{dir}/{stamp}.{ext}`，`stamp` 为 `yyyyMMddHHmmssSSS`；重名追加 `_1`、`_2`…，绝不覆盖；目录不存在时创建。
pub fn save_image(
    dir: &Path,
    bytes: &[u8],
    format: ImageFormat,
    stamp: &str,
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建图片目录 {}：{e}", dir.display()))?;
    let ext = format.ext();
    for n in 0usize.. {
        let name = if n == 0 {
            format!("{stamp}.{ext}")
        } else {
            format!("{stamp}_{n}.{ext}")
        };
        let path = dir.join(name);
        // create_new 原子地保证不覆盖已有文件（含并发写入）
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut f) => {
                f.write_all(bytes)
                    .map_err(|e| format!("写入图片失败 {}：{e}", path.display()))?;
                return Ok(path);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("写入图片失败 {}：{e}", path.display())),
        }
    }
    unreachable!("unbounded range")
}

/// 保存附件字节到指定目录，自动校验文件类型与大小，并以不覆盖的方式原子落盘。
pub fn save_attachment_bytes(
    dir: &Path,
    filename: &str,
    bytes: &[u8],
) -> Result<SavedAttachment, String> {
    if bytes.is_empty() {
        return Err("附件为空文件，无法添加".to_string());
    }

    let (kind, mime_type, width, height, ext) = if let Some(fmt) = detect_format(bytes) {
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err("图片超过 20 MB 上限".to_string());
        }
        let mime = match fmt {
            ImageFormat::Png => "image/png",
            ImageFormat::Jpeg => "image/jpeg",
            ImageFormat::Webp => "image/webp",
            ImageFormat::Gif => "image/gif",
        };
        let dimensions = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()
            .and_then(|r| r.into_dimensions().ok());
        let (w, h) = match dimensions {
            Some((w, h)) => (Some(w), Some(h)),
            None => (None, None),
        };
        (AttachmentKind::Image, mime.to_string(), w, h, fmt.ext())
    } else if bytes.starts_with(b"%PDF-") {
        if bytes.len() > MAX_PDF_BYTES {
            return Err("PDF 超过 20 MB 上限".to_string());
        }
        (
            AttachmentKind::Pdf,
            "application/pdf".to_string(),
            None,
            None,
            "pdf",
        )
    } else if !bytes.contains(&0) && std::str::from_utf8(bytes).is_ok() {
        if bytes.len() > MAX_TEXT_BYTES {
            return Err("文本附件超过 2 MB 上限".to_string());
        }
        let fallback_ext = Path::new(filename)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("txt");
        (
            AttachmentKind::Text,
            "text/plain".to_string(),
            None,
            None,
            fallback_ext,
        )
    } else {
        return Err("不支持的文件类型或无法识别的二进制文件".to_string());
    };

    std::fs::create_dir_all(dir).map_err(|e| format!("无法创建附件目录 {}：{e}", dir.display()))?;

    let stamp = chrono::Local::now().format("%Y%m%d%H%M%S%3f").to_string();
    let safe_ext: String = ext
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .take(10)
        .collect();
    let final_ext = if safe_ext.is_empty() {
        "bin"
    } else {
        &safe_ext
    };

    let local_path = {
        let mut chosen = None;
        for n in 0usize.. {
            let name = if n == 0 {
                format!("{stamp}.{final_ext}")
            } else {
                format!("{stamp}_{n}.{final_ext}")
            };
            let candidate = dir.join(name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(mut f) => {
                    f.write_all(bytes)
                        .map_err(|e| format!("写入附件失败 {}：{e}", candidate.display()))?;
                    chosen = Some(candidate);
                    break;
                }
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("写入附件失败 {}：{e}", candidate.display())),
            }
        }
        chosen.ok_or_else(|| "无法分配唯一附件文件名".to_string())?
    };

    let clean_filename = Path::new(filename)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment")
        .to_string();

    Ok(SavedAttachment {
        kind,
        filename: clean_filename,
        mime_type,
        local_path,
        size_bytes: bytes.len() as u64,
        width,
        height,
    })
}

/// 从现有文件导入附件，绝不修改或删除源文件。
pub fn import_attachment_file(dir: &Path, src: &Path) -> Result<SavedAttachment, String> {
    let filename = src
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("attachment");
    let bytes =
        std::fs::read(src).map_err(|e| format!("无法读取源附件文件 {}：{e}", src.display()))?;
    save_attachment_bytes(dir, filename, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";
    const JPG: &[u8] = b"\xff\xd8\xff\xe0rest";
    const WEBP: &[u8] = b"RIFF\0\0\0\0WEBPVP8 ";
    const GIF: &[u8] = b"GIF89a....";

    #[test]
    fn detects_formats() {
        assert_eq!(detect_format(PNG), Some(ImageFormat::Png));
        assert_eq!(detect_format(JPG), Some(ImageFormat::Jpeg));
        assert_eq!(detect_format(WEBP), Some(ImageFormat::Webp));
        assert_eq!(detect_format(GIF), Some(ImageFormat::Gif));
        assert_eq!(detect_format(b"<!DOCTYPE html>"), None); // BN-011
        assert_eq!(detect_format(b""), None);
        assert_eq!(ImageFormat::Jpeg.ext(), "jpg");
        assert_eq!(ImageFormat::Webp.name(), "WEBP");
    }

    // AC-007
    #[test]
    fn decodes_variants() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(
            decode_base64("data:image/png;base64,aGVsbG8=").unwrap(),
            b"hello"
        );
        assert_eq!(decode_base64("aGVs\nbG8=\n").unwrap(), b"hello");
        assert_eq!(decode_base64("aGVsbG8").unwrap(), b"hello");
        assert_eq!(decode_base64("-_8").unwrap(), vec![0xfb, 0xff]);
        assert!(decode_base64("%%%not base64").is_err());
    }

    #[test]
    fn expands_tilde() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_tilde("~/.images/"), home.join(".images/"));
        assert_eq!(expand_tilde("~"), home);
        assert_eq!(expand_tilde("/abs/p"), PathBuf::from("/abs/p"));
    }

    // AC-004, BN-002
    #[test]
    fn saves_without_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("new").join("dir");
        let a = save_image(&dir, PNG, ImageFormat::Png, "20261116151516723").unwrap();
        assert_eq!(a, dir.join("20261116151516723.png"));
        let b = save_image(&dir, JPG, ImageFormat::Jpeg, "20261116151516723").unwrap();
        assert_eq!(b, dir.join("20261116151516723.jpg"));
        let c = save_image(&dir, PNG, ImageFormat::Png, "20261116151516723").unwrap();
        assert_eq!(c, dir.join("20261116151516723_1.png"));
        let d = save_image(&dir, PNG, ImageFormat::Png, "20261116151516723").unwrap();
        assert_eq!(d, dir.join("20261116151516723_2.png"));
        assert_eq!(std::fs::read(&a).unwrap(), PNG);
        assert_eq!(std::fs::read(&c).unwrap(), PNG);
    }

    #[test]
    fn attachment_kind_roundtrip_and_constants() {
        assert_eq!(AttachmentKind::Image.as_str(), "image");
        assert_eq!(AttachmentKind::Pdf.as_str(), "pdf");
        assert_eq!(AttachmentKind::Text.as_str(), "text");
        assert_eq!(AttachmentKind::parse("image"), AttachmentKind::Image);
        assert_eq!(AttachmentKind::parse("pdf"), AttachmentKind::Pdf);
        assert_eq!(AttachmentKind::parse("text"), AttachmentKind::Text);
        assert_eq!(AttachmentKind::parse("unknown"), AttachmentKind::Image);

        assert_eq!(MAX_IMAGE_BYTES, 20 * 1024 * 1024);
        assert_eq!(MAX_PDF_BYTES, 20 * 1024 * 1024);
        assert_eq!(MAX_TEXT_BYTES, 2 * 1024 * 1024);
        assert_eq!(MAX_ATTACHMENTS_PER_MESSAGE, 10);
        assert_eq!(MAX_TOTAL_ATTACHMENT_BYTES, 40 * 1024 * 1024);
    }

    #[test]
    fn attachment_validation_and_saving() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("attachments");

        // 1. Empty rejected
        let err_empty = save_attachment_bytes(&dir, "empty.txt", b"").unwrap_err();
        assert_eq!(err_empty, "附件为空文件，无法添加");

        // 2. Text file save
        let text_data = b"Hello UTF-8 text attachment";
        let saved_text = save_attachment_bytes(&dir, "notes.txt", text_data).unwrap();
        assert_eq!(saved_text.kind, AttachmentKind::Text);
        assert_eq!(saved_text.filename, "notes.txt");
        assert_eq!(saved_text.mime_type, "text/plain");
        assert_eq!(saved_text.size_bytes, text_data.len() as u64);
        assert_eq!(saved_text.width, None);
        assert_eq!(saved_text.height, None);
        assert_eq!(std::fs::read(&saved_text.local_path).unwrap(), text_data);

        // 3. PDF save
        let pdf_data = b"%PDF-1.4
Some dummy pdf content
%%EOF";
        let saved_pdf = save_attachment_bytes(&dir, "doc.pdf", pdf_data).unwrap();
        assert_eq!(saved_pdf.kind, AttachmentKind::Pdf);
        assert_eq!(saved_pdf.filename, "doc.pdf");
        assert_eq!(saved_pdf.mime_type, "application/pdf");
        assert_eq!(saved_pdf.size_bytes, pdf_data.len() as u64);
        assert_eq!(saved_pdf.width, None);
        assert_eq!(saved_pdf.height, None);
        assert!(saved_pdf.local_path.exists());

        // 4. Unknown binary rejected
        let unknown_bin = b"\x00\x01\x02\x03\x04";
        let err_bin = save_attachment_bytes(&dir, "test.bin", unknown_bin).unwrap_err();
        assert_eq!(err_bin, "不支持的文件类型或无法识别的二进制文件");

        // 5. Valid 1x1 PNG image with dimension extraction
        let png_1x1 = decode_base64(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==",
        )
        .unwrap();
        let saved_img = save_attachment_bytes(&dir, "dot.png", &png_1x1).unwrap();
        assert_eq!(saved_img.kind, AttachmentKind::Image);
        assert_eq!(saved_img.filename, "dot.png");
        assert_eq!(saved_img.mime_type, "image/png");
        assert_eq!(saved_img.width, Some(1));
        assert_eq!(saved_img.height, Some(1));

        // 6. import_attachment_file never modifies or deletes source
        let src_file = d.path().join("source.txt");
        std::fs::write(&src_file, b"source file content").unwrap();
        let imported = import_attachment_file(&dir, &src_file).unwrap();
        assert_eq!(imported.filename, "source.txt");
        assert_eq!(imported.kind, AttachmentKind::Text);
        assert!(src_file.exists());
        assert_eq!(std::fs::read(&src_file).unwrap(), b"source file content");
        assert_ne!(imported.local_path, src_file);
    }
}
