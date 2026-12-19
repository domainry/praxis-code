//! Attach only bytes supplied by the renderer. Never resolve user-supplied paths.
use base64::{engine::general_purpose::STANDARD, Engine};
use image::{io::Reader, ImageFormat};
use serde_json::json;
use std::io::Cursor;

pub(super) fn prepare(
    images: &[String],
    claude: bool,
    prompt: &str,
    args: &mut Vec<String>,
) -> Result<(Vec<tempfile::NamedTempFile>, Option<String>), String> {
    prepare_with_rules(images, claude, prompt, args, None)
}

pub(super) fn prepare_with_rules(
    images: &[String],
    claude: bool,
    prompt: &str,
    args: &mut Vec<String>,
    rules: Option<&str>,
) -> Result<(Vec<tempfile::NamedTempFile>, Option<String>), String> {
    if images.is_empty() && rules.is_none() {
        return Ok((vec![], None));
    }
    let mut files = Vec::new();
    let mut content = Vec::new();
    let mut left = 10 * 1024 * 1024usize;
    for data in images {
        let bytes = STANDARD.decode(data).map_err(|_| "图片编码无效")?;
        left = left
            .checked_sub(bytes.len())
            .ok_or("图片合计不能超过 10 MB")?;
        if bytes.len() > 5 * 1024 * 1024 {
            return Err("单张图片不能超过 5 MB".into());
        }
        let fmt = image::guess_format(&bytes).map_err(|_| "图片格式无效")?;
        let ext = match fmt {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpeg",
            ImageFormat::Gif => "gif",
            ImageFormat::WebP => "webp",
            _ => return Err("不支持此图片格式".into()),
        };
        let (w, h) = Reader::with_format(Cursor::new(&bytes), fmt)
            .into_dimensions()
            .map_err(|_| "图片尺寸无效")?;
        if w == 0 || h == 0 || w > 8000 || h > 8000 || w * h > 25_000_000 {
            return Err("图片尺寸过大或无效".into());
        }
        if claude {
            content.push(json!({"type":"image","source":{"type":"base64","media_type":format!("image/{ext}"),"data":data}}));
        } else {
            use std::io::Write;
            let mut file = tempfile::Builder::new()
                .suffix(&format!(".{ext}"))
                .tempfile()
                .map_err(|e| e.to_string())?;
            file.write_all(&bytes).map_err(|e| e.to_string())?;
            // The resume subcommand owns its own --image option.
            let pos = args.len() - 2;
            args.splice(
                pos..pos,
                [
                    "--image".to_owned(),
                    file.path().to_string_lossy().into_owned(),
                ],
            );
            files.push(file);
        }
    }
    if !claude {
        return Ok((files, None));
    }
    args.extend(["--input-format".into(), "stream-json".into()]);
    if let Some(text) = rules {
        content.push(json!({"type":"text","text":format!("Project context (AGENTS.md):\n{text}")}));
    }
    content.push(json!({"type":"text","text":prompt}));
    let line = json!({"type":"user","message":{"role":"user","content":content}});
    Ok((files, Some(format!("{line}\n"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_image_inputs() {
        let mut buf = Cursor::new(Vec::new());
        image::DynamicImage::new_rgb8(4, 4)
            .write_to(&mut buf, ImageFormat::Png)
            .unwrap();
        let images = vec![STANDARD.encode(buf.into_inner())];
        for mut args in [
            vec!["exec", "--", "prompt"],
            vec!["exec", "resume", "id", "--", "prompt"],
        ]
        .map(|v| v.into_iter().map(String::from).collect::<Vec<_>>())
        {
            let (files, stdin) = prepare(&images, false, "prompt", &mut args).unwrap();
            assert!(stdin.is_none());
            let path = files[0].path().to_owned();
            assert!(path.exists());
            assert_eq!(args[args.len() - 4], "--image");
            assert_eq!(args[args.len() - 3], path.to_str().unwrap());
            drop(files);
            assert!(!path.exists());
        }
        let mut args = vec![];
        let (_, stdin) = prepare(&images, true, "abc", &mut args).unwrap();
        let line: serde_json::Value = serde_json::from_str(&stdin.unwrap()).unwrap();
        assert_eq!(line["message"]["content"][0]["source"]["data"], images[0]);
        assert_eq!(line["message"]["content"][1]["text"], "abc");
        assert!(!args.contains(&images[0]));
        assert!(prepare(&[STANDARD.encode(b"fake")], true, "abc", &mut args).is_err());
    }
}
