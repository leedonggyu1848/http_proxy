//! Bounded, non-resolving XML reader that builds a small element tree.
//!
//! DTDs, processing instructions, custom entity references and `XInclude`
//! namespace declarations are rejected outright, so nothing outside the input
//! bytes is ever read and no entity expansion can grow the document.

use quick_xml::escape::{EscapeError, resolve_predefined_entity};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::{Reader, XmlVersion};

use super::error::{
    DashForbidden, DashLimit, DashParseError, MAX_ATTRIBUTE_BYTES, MAX_DEPTH, MAX_ELEMENTS,
    MAX_MPD_BYTES, MAX_TEXT_BYTES,
};

const XINCLUDE_NAMESPACES: &[&str] = &[
    "http://www.w3.org/2001/XInclude",
    "http://www.w3.org/2003/XInclude",
];

#[derive(Debug)]
pub(super) struct Attribute {
    pub(super) prefix: Option<String>,
    pub(super) local: String,
    pub(super) value: String,
}

#[derive(Debug)]
pub(super) struct Element {
    pub(super) prefix: Option<String>,
    pub(super) name: String,
    pub(super) attributes: Vec<Attribute>,
    children: Vec<usize>,
    pub(super) text: String,
}

impl Element {
    /// Value of an unprefixed attribute.
    pub(super) fn attr(&self, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attr| attr.prefix.is_none() && attr.local == local)
            .map(|attr| attr.value.as_str())
    }
}

#[derive(Debug)]
pub(super) struct Document {
    elements: Vec<Element>,
}

impl Document {
    pub(super) fn root(&self) -> Option<&Element> {
        self.elements.first()
    }

    pub(super) fn all(&self) -> impl Iterator<Item = &Element> {
        self.elements.iter()
    }

    /// Child elements of `parent` with local name `name`, in document order.
    pub(super) fn children<'a>(
        &'a self,
        parent: &'a Element,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Element> + 'a {
        parent
            .children
            .iter()
            .filter_map(|&index| self.elements.get(index))
            .filter(move |child| child.name == name)
    }

    /// The only child named `name`; more than one is malformed.
    pub(super) fn single_child<'a>(
        &'a self,
        parent: &'a Element,
        name: &'static str,
    ) -> Result<Option<&'a Element>, DashParseError> {
        let mut children = self.children(parent, name);
        let first = children.next();
        if children.next().is_some() {
            return Err(DashParseError::Malformed(name));
        }
        Ok(first)
    }
}

/// Parses `xml` into an element tree within the fixed size limits.
pub(super) fn parse_document(xml: &[u8]) -> Result<Document, DashParseError> {
    if xml.len() > MAX_MPD_BYTES {
        return Err(DashParseError::TooLarge);
    }
    let xml = xml.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(xml);
    let text = std::str::from_utf8(xml).map_err(|_| DashParseError::NotXml)?;
    let mut reader = Reader::from_str(text);
    let config = reader.config_mut();
    config.check_end_names = true;
    config.trim_text(true);

    let mut builder = Builder::default();
    loop {
        match reader.read_event().map_err(|_| DashParseError::NotXml)? {
            Event::Start(start) => builder.open(&start, true)?,
            Event::Empty(start) => builder.open(&start, false)?,
            Event::End(_) => builder.close()?,
            Event::Text(text) => {
                let content = text.xml10_content().map_err(|_| DashParseError::NotXml)?;
                builder.text(&content)?;
            }
            Event::CData(data) => {
                let content = data.decode().map_err(|_| DashParseError::NotXml)?;
                builder.text(&content)?;
            }
            Event::GeneralRef(reference) => builder.text(&resolve_reference(&reference)?)?,
            Event::DocType(_) => return Err(DashForbidden::Doctype.into()),
            Event::PI(_) => return Err(DashForbidden::ProcessingInstruction.into()),
            Event::Decl(_) | Event::Comment(_) => {}
            Event::Eof => break,
        }
    }
    builder.finish()
}

fn resolve_reference(reference: &BytesRef<'_>) -> Result<String, DashParseError> {
    if let Some(ch) = reference
        .resolve_char_ref()
        .map_err(|_| DashParseError::NotXml)?
    {
        return Ok(ch.to_string());
    }
    let name = reference.decode().map_err(|_| DashParseError::NotXml)?;
    resolve_predefined_entity(&name)
        .map(str::to_owned)
        .ok_or(DashParseError::Forbidden(DashForbidden::EntityReference))
}

#[derive(Default)]
struct Builder {
    elements: Vec<Element>,
    stack: Vec<usize>,
    root_closed: bool,
}

impl Builder {
    fn open(&mut self, start: &BytesStart<'_>, has_body: bool) -> Result<(), DashParseError> {
        if self.root_closed {
            return Err(DashParseError::NotXml);
        }
        if self.elements.len() >= MAX_ELEMENTS {
            return Err(DashLimit::Elements.into());
        }
        if self.stack.len() >= MAX_DEPTH {
            return Err(DashLimit::Depth.into());
        }
        let element = read_element(start)?;
        let index = self.elements.len();
        if let Some(parent) = self
            .stack
            .last()
            .and_then(|&parent| self.elements.get_mut(parent))
        {
            parent.children.push(index);
        }
        self.elements.push(element);
        if has_body {
            self.stack.push(index);
        } else if self.stack.is_empty() {
            self.root_closed = true;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<(), DashParseError> {
        self.stack.pop().ok_or(DashParseError::NotXml)?;
        if self.stack.is_empty() {
            self.root_closed = true;
        }
        Ok(())
    }

    fn text(&mut self, content: &str) -> Result<(), DashParseError> {
        let Some(element) = self
            .stack
            .last()
            .and_then(|&index| self.elements.get_mut(index))
        else {
            return if content.trim().is_empty() {
                Ok(())
            } else {
                Err(DashParseError::NotXml)
            };
        };
        if element.text.len().saturating_add(content.len()) > MAX_TEXT_BYTES {
            return Err(DashLimit::TextBytes.into());
        }
        element.text.push_str(content);
        Ok(())
    }

    fn finish(self) -> Result<Document, DashParseError> {
        if !self.root_closed || !self.stack.is_empty() {
            return Err(DashParseError::NotXml);
        }
        Ok(Document {
            elements: self.elements,
        })
    }
}

fn read_element(start: &BytesStart<'_>) -> Result<Element, DashParseError> {
    let qname = start.name();
    let name = utf8(qname.local_name().as_ref())?;
    let prefix = qname.prefix().map(|p| utf8(p.as_ref())).transpose()?;
    let mut attributes = Vec::new();
    for attr in start.attributes() {
        let attr = attr.map_err(|_| DashParseError::NotXml)?;
        if attr.value.len() > MAX_ATTRIBUTE_BYTES {
            return Err(DashLimit::AttributeBytes.into());
        }
        let value = attr
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(|err| match err {
                quick_xml::Error::Escape(EscapeError::UnrecognizedEntity(..)) => {
                    DashParseError::Forbidden(DashForbidden::EntityReference)
                }
                _ => DashParseError::NotXml,
            })?;
        let key = attr.key;
        let local = utf8(key.local_name().as_ref())?;
        let attr_prefix = key.prefix().map(|p| utf8(p.as_ref())).transpose()?;
        let declares_namespace =
            attr_prefix.as_deref() == Some("xmlns") || (attr_prefix.is_none() && local == "xmlns");
        if declares_namespace && XINCLUDE_NAMESPACES.contains(&value.trim()) {
            return Err(DashForbidden::XInclude.into());
        }
        attributes.push(Attribute {
            prefix: attr_prefix,
            local,
            value: value.into_owned(),
        });
    }
    Ok(Element {
        prefix,
        name,
        attributes,
        children: Vec::new(),
        text: String::new(),
    })
}

fn utf8(bytes: &[u8]) -> Result<String, DashParseError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| DashParseError::NotXml)
}
