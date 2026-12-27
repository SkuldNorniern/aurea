//! XML, as much of it as manifests and subtitles have.

use alloc::borrow::Cow;
use alloc::string::String;
use alloc::vec::Vec;

use crate::Error;

/// More than any of them has, one in the other.
const DEEPEST: usize = 32;

/// An element. Its name comes without the namespace.
#[derive(Debug, Default)]
pub(crate) struct Element<'a> {
    pub(crate) name: &'a str,
    attributes: Vec<(&'a str, String)>,
    /// What is in it, in order.
    pub(crate) nodes: Vec<Node<'a>>,
}

#[derive(Debug)]
pub(crate) enum Node<'a> {
    Element(Element<'a>),
    Text(Cow<'a, str>),
}

impl<'a> Element<'a> {
    /// The one that all of `text` is in.
    pub(crate) fn read(text: &'a str) -> Result<Self, Error> {
        let mut open: Vec<Self> = Vec::new();
        let mut rest = text;
        loop {
            let (before, after) = rest.split_once('<').ok_or(Error::Damaged)?;
            if let Some(top) = open.last_mut() {
                top.push_text(plain(before));
            }
            rest = after;
            let done = if let Some(data) = rest.strip_prefix("![CDATA[") {
                let (data, after) = data.split_once("]]>").ok_or(Error::Damaged)?;
                rest = after;
                if let Some(top) = open.last_mut() {
                    top.push_text(data.into());
                }
                None
            } else if rest.starts_with(['!', '?']) {
                rest = pass_over(rest)?;
                None
            } else {
                let (tag, after) = cut_tag(rest)?;
                rest = after;
                read_tag(tag, &mut open)?
            };
            let Some(done) = done else { continue };
            match open.last_mut() {
                Some(top) => top.nodes.push(Node::Element(done)),
                None => return Ok(done),
            }
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<&str> {
        let mut found = self.attributes.iter().filter(|(other, _)| *other == name);
        found.next().map(|(_, value)| value.as_str())
    }

    /// As [`get`](Self::get), whatever namespace the name is in.
    pub(crate) fn get_any(&self, name: &str) -> Option<&str> {
        let mut all = self.attributes.iter();
        let found = all.find(|(other, _)| without_namespace(other) == name);
        found.map(|(_, value)| value.as_str())
    }

    /// The elements in it.
    pub(crate) fn children(&self) -> impl Iterator<Item = &Self> {
        self.nodes.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            Node::Text(_) => None,
        })
    }

    pub(crate) fn all<'b>(&'b self, name: &'b str) -> impl Iterator<Item = &'b Self> {
        self.children().filter(move |child| child.name == name)
    }

    pub(crate) fn child(&self, name: &str) -> Option<&Self> {
        self.children().find(|child| child.name == name)
    }

    /// The text right in it.
    #[cfg(any(feature = "std", test))]
    pub(crate) fn text(&self) -> String {
        let texts = self.nodes.iter().filter_map(|node| match node {
            Node::Text(text) => Some(&**text),
            Node::Element(_) => None,
        });
        texts.collect::<String>().trim().into()
    }

    fn push_text(&mut self, text: Cow<'a, str>) {
        if !text.is_empty() {
            self.nodes.push(Node::Text(text));
        }
    }
}

/// Reads a tag without its brackets, and gives the element that it ends.
fn read_tag<'a>(tag: &'a str, open: &mut Vec<Element<'a>>) -> Result<Option<Element<'a>>, Error> {
    if let Some(name) = tag.strip_prefix('/') {
        let done = open.pop().ok_or(Error::Damaged)?;
        let is_same = done.name == without_namespace(name.trim());
        return if is_same {
            Ok(Some(done))
        } else {
            Err(Error::Damaged)
        };
    }
    let (tag, is_whole) = tag
        .strip_suffix('/')
        .map_or((tag, false), |tag| (tag, true));
    let end = tag.find(char::is_whitespace).unwrap_or(tag.len());
    let (name, attributes) = tag.split_at(end);
    let element = Element {
        name: without_namespace(name),
        attributes: read_attributes(attributes)?,
        ..Element::default()
    };
    if is_whole {
        return Ok(Some(element));
    }
    if open.len() == DEEPEST {
        return Err(Error::Unsupported);
    }
    open.push(element);
    Ok(None)
}

fn without_namespace(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// What follows a comment, an instruction or a document type.
fn pass_over(rest: &str) -> Result<&str, Error> {
    let end = if rest.starts_with("!--") {
        "-->"
    } else if rest.starts_with('?') {
        "?>"
    } else {
        ">"
    };
    let (_, after) = rest.split_once(end).ok_or(Error::Damaged)?;
    Ok(after)
}

/// The tag up to its bracket, which can be in the values too.
fn cut_tag(rest: &str) -> Result<(&str, &str), Error> {
    let mut quote = None;
    let end = rest.bytes().position(|byte| {
        match quote {
            Some(open) if open == byte => quote = None,
            None if matches!(byte, b'"' | b'\'') => quote = Some(byte),
            _ => {}
        }
        quote.is_none() && byte == b'>'
    });
    let end = end.ok_or(Error::Damaged)?;
    Ok((&rest[..end], &rest[end + 1..]))
}

fn read_attributes(text: &str) -> Result<Vec<(&str, String)>, Error> {
    let mut attributes = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('=').ok_or(Error::Damaged)?;
        let after = after.trim_start();
        let quote = after
            .chars()
            .next()
            .filter(|first| matches!(first, '"' | '\''));
        let quote = quote.ok_or(Error::Damaged)?;
        let (raw, after) = after[1..].split_once(quote).ok_or(Error::Damaged)?;
        attributes.push((name.trim(), plain(raw).into_owned()));
        rest = after.trim_start();
    }
    Ok(attributes)
}

/// `raw`, with the characters that its `&` names stand for.
fn plain(raw: &str) -> Cow<'_, str> {
    if !raw.contains('&') {
        return raw.into();
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some((before, after)) = rest.split_once('&') {
        out.push_str(before);
        let named = after
            .split_once(';')
            .and_then(|(name, after)| Some((character(name)?, after)));
        match named {
            Some((character, after)) => {
                out.push(character);
                rest = after;
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.into()
}

fn character(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        name => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix('x') {
                Some(digits) => u32::from_str_radix(digits, 16),
                None => number.parse(),
            };
            char::from_u32(code.ok()?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Element;

    #[test]
    fn it_reads_elements_with_what_is_in_them() {
        let text = "<?xml version='1.0'?><!-- <no> --><a:b c=\"1 > 0\" d = 'x&amp;y'>\
                    <e/> one &#x26; two<![CDATA[ <3]]></a:b>";
        let root = Element::read(text).expect("an element");
        assert_eq!(root.name, "b");
        assert_eq!(root.get("c"), Some("1 > 0"));
        assert_eq!(root.get("d"), Some("x&y"));
        assert_eq!(root.children().count(), 1);
        assert_eq!(root.text(), "one & two <3");
    }

    #[test]
    fn it_refuses_what_does_not_end() {
        for text in ["", "<a>", "<a><b></a>", "<a b=c/>", "<a", "</a>"] {
            assert!(Element::read(text).is_err(), "{text}");
        }
    }
}
