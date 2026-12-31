use super::*;
use std::fs;

fn encoded(format: ImageFormat, w: u32, h: u32) -> Vec<u8> {
    let mut bytes = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(w, h)
        .write_to(&mut bytes, format)
        .unwrap();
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
            assert_eq!(clipboard_text(&item, plain).as_deref(), Some(text));
        }
    }
    assert_eq!(
        clipboard_text(
            &gpui::ClipboardItem::new_image(&gpui::Image::empty()),
            false
        ),
        None
    );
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
    for name in ["note.markdown", "note.txt", "note", "../note.md"] {
        assert!(materialize(&root.join(name), &text, &pending).is_err());
    }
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
