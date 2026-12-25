//! Images and files as blocks (US-L1-06, file-format.md §4.5): a paragraph that is one inline image
//! of the workspace, or one inline link to a file under `attachments/`.

use pulldown_cmark::{Event, LinkType, Parser, Tag, TagEnd};

use crate::TextError;
use crate::inline::media_source;
use crate::options;

/// An image, or a link to a file, alone in its paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub image: bool,
    /// The alternative text of an image, the words of a link.
    pub text: String,
    /// The destination as the parser reads it.
    pub dest: String,
    /// The link's title: the caption of an image.
    pub caption: String,
}

/// Whether `dest` is a path, not a web address or data: those are never fetched, so such an image
/// stays text.
fn is_path(dest: &str) -> bool {
    let scheme = dest.split(['/', '?', '#']).next().unwrap_or("").contains(':');
    !dest.is_empty() && !scheme && !dest.starts_with(['/', '#'])
}

/// Whether `dest` leads up to the folder `attachments/`, where files are kept.
fn is_attachment(dest: &str) -> bool {
    let mut rest = dest;
    while let Some(up) = rest.strip_prefix("../") {
        rest = up;
    }
    rest.len() < dest.len() && rest.strip_prefix("attachments/").is_some_and(|name| !name.is_empty())
}

/// The image or file that the source of a paragraph is; `None` when it is a text.
pub fn read_media(source: &str) -> Option<Media> {
    let source = source.trim();
    if !(source.starts_with('[') || source.starts_with("![")) || !source.ends_with(')') {
        return None;
    }
    let mut events = Parser::new_ext(source, options()).into_offset_iter();
    if !matches!(events.next()?.0, Event::Start(Tag::Paragraph)) {
        return None;
    }
    let (first, span) = events.next()?;
    let (image, dest, title) = match first {
        Event::Start(Tag::Image { link_type: LinkType::Inline, dest_url, title, .. }) => (true, dest_url, title),
        Event::Start(Tag::Link { link_type: LinkType::Inline, dest_url, title, .. }) => (false, dest_url, title),
        _ => return None,
    };
    if span != (0..source.len()) || !(if image { is_path(&dest) } else { is_attachment(&dest) }) {
        return None;
    }
    let mut text = String::new();
    for (event, _) in events {
        match event {
            Event::Text(t) | Event::Code(t) if image => text.push_str(&t),
            Event::Text(t) => text.push_str(&t),
            Event::SoftBreak | Event::HardBreak => text.push(' '),
            Event::End(TagEnd::Image | TagEnd::Link) => break,
            // The marks of an alternative text say nothing; a link with marks stays a text.
            _ if image => {}
            _ => return None,
        }
    }
    Some(Media { image, text, dest: dest.to_string(), caption: title.to_string() })
}

/// The source of `media`. `Err` when it would not read back as the same.
pub fn write_media(media: &Media) -> Result<String, TextError> {
    let bracketed = format!("<{}>", media.dest.replace('\\', "\\\\").replace('<', "\\<").replace('>', "\\>"));
    [media.dest.as_str(), &bracketed]
        .into_iter()
        .map(|dest| media_source(media.image, &media.text, dest, &media.caption))
        .find(|source| read_media(source).as_ref() == Some(media))
        .ok_or(TextError::Unrepresentable)
}
