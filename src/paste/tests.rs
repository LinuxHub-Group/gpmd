use super::*;
use std::fs;

fn encoded(format: ImageFormat, w: u32, h: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    let image = if format == ImageFormat::Ico {
        // Embedded PNGs in ICO must have an alpha channel.
        DynamicImage::new_rgba8(w, h)
    } else {
        DynamicImage::new_rgb8(w, h)
    };
    image.write_to(&mut bytes, format).unwrap();
    bytes.into_inner()
}

fn image() -> Attachment {
    from_image(gpui::Image::from_bytes(
        gpui::ImageFormat::Png,
        encoded(ImageFormat::Png, 2, 2),
    ))
    .unwrap()
}

#[test]
fn clipboard_preserves_plain_text_in_both_modes() {
    for text in [
        "# Title\r\n\tlet x = 2;  \n",
        "A\tB\n1\t2\n",
        "<h1>Title</h1>",
        "你好\n\n",
    ] {
        let item = gpui::ClipboardItem::new_string_with_metadata(
            text.into(),
            r#"{"html":"not a MIME flavor"}"#.into(),
        );
        for plain in [true, false] {
            assert!(
                matches!(clipboard(item.clone(), plain), Some(Paste::Text(value)) if value == text)
            );
        }
    }
    assert!(clipboard(gpui::ClipboardItem::new_image(&gpui::Image::empty()), true).is_none());
    for plain in [true, false] {
        assert!(clipboard(gpui::ClipboardItem::new_string(String::new()), plain).is_none());
    }
}

#[test]
fn mixed_clipboard_routes_one_raster_without_opening_paths_or_parsing_metadata() {
    let png = gpui::Image::from_bytes(gpui::ImageFormat::Png, encoded(ImageFormat::Png, 2, 2));
    let mut item = gpui::ClipboardItem {
        entries: vec![
            gpui::ClipboardEntry::ExternalPaths(gpui::ExternalPaths(
                vec!["missing.png".into()].into(),
            )),
            gpui::Image::empty().into(),
            gpui::Image::from_bytes(gpui::ImageFormat::Svg, b"<svg/>".to_vec()).into(),
            png.clone().into(),
        ],
    };
    assert!(matches!(clipboard(item.clone(), false), Some(Paste::Image(image)) if image == png));
    assert!(
        matches!(clipboard(item.clone(), true), Some(Paste::Text(text)) if text == "missing.png")
    );
    item.entries.push(String::from("屏幕截图").into());
    assert!(matches!(clipboard(item.clone(), false), Some(Paste::Image(image)) if image == png));
    assert!(matches!(clipboard(item.clone(), true), Some(Paste::Text(text)) if text == "屏幕截图"));
    item.entries.remove(3);
    assert!(matches!(clipboard(item, false), Some(Paste::Text(text)) if text == "屏幕截图"));
}

#[test]
fn gpui_rasters_preserve_native_web_formats_and_convert_others_to_png() {
    use gpui::ImageFormat as Native;
    for (native, format, ext) in [
        (Native::Png, ImageFormat::Png, ".png"),
        (Native::Jpeg, ImageFormat::Jpeg, ".jpg"),
        (Native::Gif, ImageFormat::Gif, ".gif"),
        (Native::Webp, ImageFormat::WebP, ".webp"),
        (Native::Bmp, ImageFormat::Bmp, ".png"),
        (Native::Tiff, ImageFormat::Tiff, ".png"),
        (Native::Ico, ImageFormat::Ico, ".png"),
        (Native::Pnm, ImageFormat::Pnm, ".png"),
    ] {
        let bytes = encoded(format, 3, 2);
        let item = gpui::Image::from_bytes(native, bytes.clone()).into();
        let Some(Paste::Image(image)) = clipboard(item, false) else {
            panic!("{native:?}")
        };
        let asset = from_image(image).unwrap();
        assert!(asset.url().ends_with(ext));
        if matches!(
            native,
            Native::Png | Native::Jpeg | Native::Gif | Native::Webp
        ) {
            assert_eq!(asset.bytes(), bytes);
        } else {
            assert_eq!(
                image::guess_format(asset.bytes()).unwrap(),
                ImageFormat::Png
            );
        }
        let decoded = image::load_from_memory(asset.bytes()).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }
}

#[test]
fn clipboard_refuses_mismatched_or_truncated_bytes_and_limits_png_writes() {
    use std::io::Write;
    for bytes in [encoded(ImageFormat::Png, 2, 2), b"II*\0".to_vec()] {
        let item = gpui::Image::from_bytes(gpui::ImageFormat::Tiff, bytes).into();
        let Some(Paste::Image(image)) = clipboard(item, false) else {
            panic!("missing worker error")
        };
        assert!(from_image(image).is_err());
    }
    let mut bytes = vec![0; MAX_BYTES - 1];
    let mut output = PngOutput {
        bytes: &mut bytes,
        overflow: false,
    };
    output.write_all(&[1]).unwrap();
    assert!(output.write_all(&[2]).is_err());
    assert!(output.overflow);
    assert_eq!(bytes.len(), MAX_BYTES);
    assert_eq!(bytes.last(), Some(&1));
}

#[test]
fn explicit_table_is_rectangular_and_escapes_markdown() {
    assert_eq!(table("产品\tCount\tNotes\r\na|b\t2\t\r\nC:\\Data\t\t[x](y)\r\n").unwrap(),
        "| 产品 | Count | Notes |\n| --- | --- | --- |\n| a\\|b | 2 |  |\n| C:\\\\Data |  | \\[x\\](y) |");
    for malformed in [
        "",
        "a\tb",
        "a\nb",
        "a\tb\nc",
        "a\tb\nc\td\te",
        "a\tb\nc\t\"d\"",
        "a\tb\nc\td\r",
        "a\tb\n\n",
    ] {
        assert_eq!(table(malformed), None);
    }
    assert!(table(&"a\tb\n".repeat(5001)).is_none());
    assert!(table(&format!("a\tb\nc\t{}", "d".repeat(1024 * 1024))).is_none());
}

#[test]
fn stage_drops_without_reusing_filenames_or_touching_disk() {
    fn send_sync<T: Send + Sync>() {}
    send_sync::<Attachment>();
    let tmp = tempfile::tempdir().unwrap();
    for (ext, format) in [
        ("PnG", ImageFormat::Png),
        ("JPEG", ImageFormat::Jpeg),
        ("jpg", ImageFormat::Jpeg),
        ("gif", ImageFormat::Gif),
        ("webp", ImageFormat::WebP),
    ] {
        let file = tmp.path().join(format!("a 屏幕 )[b].{ext}"));
        let bytes = encoded(format, 2, 2);
        fs::write(&file, &bytes).unwrap();
        let asset = from_file(&file).unwrap();
        fs::remove_file(&file).unwrap();
        assert_eq!(asset.bytes(), bytes);
        assert_eq!(asset.len(), bytes.len());
        assert!(asset.url().starts_with("assets/image-"));
        assert!(!asset.is_pdf());
        assert_eq!(asset.markdown(), format!("![image]({})", asset.url()));
        assert!(!asset.markdown().contains('屏'));
        assert_eq!(asset.clone().bytes().as_ptr(), asset.bytes().as_ptr());
    }
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
}

#[test]
fn clipboard_bitmap_becomes_png_and_invalid_images_are_refused() {
    let bitmap = gpui::Image::from_bytes(gpui::ImageFormat::Bmp, encoded(ImageFormat::Bmp, 2, 2));
    let asset = from_image(bitmap).unwrap();
    assert!(asset.url().ends_with(".png"));
    assert_eq!(
        image::guess_format(asset.bytes()).unwrap(),
        ImageFormat::Png
    );
    assert!(from_image(gpui::Image::empty()).is_err());
    assert!(from_image(gpui::Image::from_bytes(
        gpui::ImageFormat::Svg,
        b"<svg/>".to_vec()
    ))
    .is_err());
    assert!(stage(encoded(ImageFormat::Png, 8193, 1), ImageFormat::Png).is_err());
    assert!(stage(b"\x89PNG\r\n\x1a\n".to_vec(), ImageFormat::Png).is_err());
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("bad.jpg");
    fs::write(&path, image().bytes()).unwrap();
    assert!(from_file(&path).is_err());
    fs::File::create(&path)
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    assert!(from_file(&path).is_err());
    assert!(from_file(&tmp.path().join("x.pdf")).is_err());
}

const PDF: &[u8] = b"%PDF-1.7\r\n%\xff\xfe\x00\n1 0 obj\n<<>>\nendobj\n%%EOF\r\n";

#[test]
fn pdf_import_requires_a_local_single_link_pdf_with_bounded_bytes() {
    for path in [
        "https://host/report.pdf",
        "smb://host/report.pdf",
        "file://host/report.pdf",
        "data:report.pdf",
        "//host/share/report.pdf",
        r"\\host\share\report.pdf",
        r"\\?\UNC\host\share\report.pdf",
        r"\\.\pipe\report.pdf",
        r"\\?\GLOBALROOT\Device\report.pdf",
    ] {
        assert!(!local_pdf_path(Path::new(path)), "{path}");
    }
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let other = root.join("bad.pdf.txt");
    fs::write(&other, PDF).unwrap();
    assert!(from_pdf_file(&other).is_err());
    let file = root.join("bad.pdf");
    for bytes in [&b""[..], image().bytes(), b"%PDF-1.7\n", b"%PDF-1.8\n%%EOF"] {
        fs::write(&file, bytes).unwrap();
        assert!(from_pdf_file(&file).is_err());
    }
    fs::write(&file, PDF).unwrap();
    assert!(from_file(&file).is_err());
    #[cfg(unix)]
    {
        let link = root.join("link.pdf");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert!(from_pdf_file(&link).is_err());
    }
    let alias = root.join("alias.pdf");
    fs::hard_link(&file, &alias).unwrap();
    assert!(from_pdf_file(&file).is_err());
    fs::remove_file(alias).unwrap();
    fs::File::create(&file)
        .unwrap()
        .set_len(MAX_BYTES as u64 + 1)
        .unwrap();
    assert_eq!(
        from_pdf_file(&file).unwrap_err().kind(),
        io::ErrorKind::FileTooLarge
    );
}

#[test]
fn pdf_only_publishes_for_ordinary_links_and_never_clobbers() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let file = root.join("电机 )[x].PdF");
    fs::write(&file, PDF).unwrap();
    let pending = [from_pdf_file(&file).unwrap(), from_pdf_file(&file).unwrap()];
    fs::remove_file(&file).unwrap();
    let [first, removed] = &pending;
    let url = first.url();
    assert!(first.is_pdf());
    assert_eq!(first.bytes(), PDF);
    assert_ne!(url, removed.url());
    let id = url
        .strip_prefix("assets/pdf-")
        .unwrap()
        .strip_suffix(".pdf")
        .unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(first.markdown(), format!("[PDF]({url})"));
    assert_eq!(referenced(&first.markdown(), &pending).len(), 1);
    let note = root.join("n.md");
    let ignored = format!(
        "---\n[PDF]({url})\n---\n\n{url}\n\n`[PDF]({url})`\n\n```\n[PDF]({url})\n```\n\n\
         [remote](https://host/{url})\n\n![PDF]({url})\n\n![[PDF]({url})](other.png)\n\n\
         <a href=\"{url}\">PDF</a>\n\n[unused]: {url}\n"
    );
    assert!(referenced(&ignored, &pending).is_empty());
    materialize(&note, &ignored, &pending).unwrap();
    assert!(!root.join("assets").exists());
    let edited = format!("{ignored}\n[数据手册][doc]\n\n[doc]: ./{url}#page=3 \"Title\"\n");
    assert_eq!(referenced(&edited, &pending).len(), 1);
    for _ in 0..2 {
        materialize(&note, &edited, &pending).unwrap();
    }
    let dest = root.join(url);
    assert_eq!(fs::read(&dest).unwrap(), PDF);
    assert!(!root.join(removed.url()).exists());
    fs::write(&dest, b"other").unwrap();
    assert!(materialize(&note, &edited, &pending).is_err());
    assert_eq!(fs::read(&dest).unwrap(), b"other");
    assert!(!note.exists());
}

#[test]
fn mixed_publication_limits_count_referenced_files_only() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let note = root.join("n.md");
    let mut pending = vec![image()];
    pending
        .extend((0..vault::MAX_ATTACHMENTS).map(|_| Attachment::new("pdf", "pdf", PDF.to_vec())));
    let all = pending
        .iter()
        .map(Attachment::markdown)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(materialize(&note, &all, &pending).is_err());
    assert!(!root.join("assets").exists());
    let kept = format!("{}\n{}", pending[0].markdown(), pending[1].markdown());
    materialize(&note, &kept, &pending).unwrap();
    assert_eq!(fs::read_dir(root.join("assets")).unwrap().count(), 2);
}

#[test]
fn animated_gif_checks_more_than_just_the_first_frame() {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for _ in 0..=MAX_FRAMES {
            encoder
                .encode_frame(image::Frame::new(image::RgbaImage::new(1, 1)))
                .unwrap();
        }
    }
    assert!(bytes.len() < MAX_BYTES);
    assert!(stage(bytes, ImageFormat::Gif).is_err());
}

#[test]
fn simultaneous_retries_publish_one_complete_image() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let note = root.join("new.md");
    let pending = [image()];
    let text = pending[0].markdown().repeat(2);
    assert_eq!(referenced(&text, &pending).len(), 1);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| materialize(&note, &text, &pending).unwrap());
        }
    });
    assert!(!note.exists());
    assert_eq!(fs::read_dir(root.join("assets")).unwrap().count(), 1);
    assert_eq!(
        fs::read(root.join(pending[0].url())).unwrap(),
        pending[0].bytes()
    );
}

#[test]
fn publish_only_real_references_and_retry_without_overwriting() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let note = root.join("测试.MD");
    fs::write(&note, "original").unwrap();
    let pending = [image(), image()];
    let [first, second] = &pending;
    let ignored = format!(
        "---\n{}\n---\n\n{}\n\n`{}`\n\n```\n{}\n```\n\n![other](https://host/{})",
        first.markdown(),
        second.url(),
        first.markdown(),
        second.markdown(),
        first.url()
    );
    materialize(&note, &ignored, &pending).unwrap();
    assert!(!root.join("assets").exists());
    let text = format!(
        "{ignored}\n\n![new alt][pic]\n\n[pic]: ./{} \"title\"\n",
        first.url()
    );
    for _ in 0..2 {
        materialize(&note, &text, &pending).unwrap();
    }
    assert_eq!(fs::read(root.join(first.url())).unwrap(), first.bytes());
    assert!(!root.join(second.url()).exists());
    assert_eq!(fs::read_dir(root.join("assets")).unwrap().count(), 1);
    let link = format!("[download]({})", second.url());
    materialize(&note, &link, &pending).unwrap();
    assert_eq!(fs::read(root.join(second.url())).unwrap(), second.bytes());
    fs::write(root.join(first.url()), "other").unwrap();
    assert!(materialize(&note, &first.markdown(), &pending).is_err());
    assert_eq!(fs::read(root.join(first.url())).unwrap(), b"other");
    assert_eq!(fs::read(&note).unwrap(), b"original");
}

#[test]
fn requires_md_and_a_real_assets_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let pending = [image()];
    let text = pending[0].markdown();
    for name in ["note.markdown", "note.txt", "note"] {
        assert!(materialize(&root.join(name), &text, &pending).is_err());
    }
    // Keep the lexical parent traversal intact, even on verbatim Windows
    // paths where PathBuf::join would normalize the parent away.
    let mut traversal = root.as_os_str().to_owned();
    let sep = std::path::MAIN_SEPARATOR;
    traversal.push(format!("{sep}..{sep}note.md"));
    assert!(materialize(Path::new(&traversal), &text, &pending).is_err());
    assert!(!root.join("assets").exists());
    fs::write(root.join("assets"), "file").unwrap();
    assert!(materialize(&root.join("note.md"), &text, &pending).is_err());
    assert_eq!(fs::read(root.join("assets")).unwrap(), b"file");
}

#[cfg(unix)]
#[test]
fn refuses_linked_note_parent_assets_and_destination() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let base = tmp.path().canonicalize().unwrap();
    let root = base.join("notes");
    let outside = base.join("elsewhere");
    let note = root.join("note.md");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    let pending = [image()];
    let save = |path: &Path| materialize(path, &pending[0].markdown(), &pending);
    symlink(&outside, base.join("alias")).unwrap();
    assert!(save(&base.join("alias/note.md")).is_err());
    symlink(outside.join("missing"), &note).unwrap();
    assert!(save(&note).is_err());
    fs::remove_file(&note).unwrap();
    symlink(&outside, root.join("assets")).unwrap();
    assert!(save(&note).is_err());
    fs::remove_file(root.join("assets")).unwrap();
    fs::create_dir(root.join("assets")).unwrap();
    let dest = root.join(pending[0].url());
    symlink(outside.join("pic.png"), &dest).unwrap();
    assert!(save(&note).is_err());
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::write(outside.join("pic.png"), pending[0].bytes()).unwrap();
    assert!(save(&note).is_err());
    assert!(from_file(&dest).is_err());
}
