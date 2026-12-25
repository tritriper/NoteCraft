//! Images and files alone in a paragraph (US-L1-06): what is written reads back as the same.
use notecraft_md::{Media, read_media, write_media};

#[test]
fn what_is_written_reads_back_and_what_is_not_alone_is_a_text() {
    let words = ["", "a", "a*b*", "[x]", "a]b", "`c`", "\\", "&amp;", "é \u{1F4A1}", "!", "<b>", "a_b_", "1. x"];
    for text in words {
        for caption in words {
            for dest in [
                "../attachments/x.png",
                "../../attachments/a b.png",
                "../attachments/a(b).png",
                "../attachments/a%20&copy;.png",
                "../attachments/<x>.png",
            ] {
                for image in [true, false] {
                    let media = Media { image, text: text.trim().into(), dest: dest.into(), caption: caption.into() };
                    let source = write_media(&media).unwrap_or_else(|e| panic!("{media:?}: {e:?}"));
                    assert_eq!(read_media(&source), Some(media), "{source}");
                    assert!(!source.contains('\n'));
                }
            }
        }
    }
    for source in [
        "![a](x.png) b",
        "![a](x.png)\n![b](y.png)",
        "![a](https://e.org/x.png)",
        "![a](data:,x)",
        "![a](/x.png)",
        "![a]()",
        "[a](x.pdf)",
        "[a](attachments/x.pdf)",
        "[a](../attachments/)",
        "[*a*](../attachments/x.pdf)",
        "![a][b]\n\n[b]: x.png",
        "\\![a](x.png)",
        "[a](page.md)",
        "",
    ] {
        assert_eq!(read_media(source), None, "{source}");
    }
}
