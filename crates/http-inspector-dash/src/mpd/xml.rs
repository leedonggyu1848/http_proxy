//! Bounded, non-resolving XML reader that builds a small element tree.
//!
//! DTDs, processing instructions, custom entity references and `XInclude`
//! namespace declarations are rejected outright, so nothing outside the input
//! bytes is ever read and no entity expansion can grow the document.

use quick_xml::escape::{EscapeError, resolve_predefined_entity};
use quick_xml::events::{BytesRef, BytesStart, Event};
use quick_xml::name::{Namespace, NamespaceResolver, PrefixDeclaration, QName, ResolveResult};
use quick_xml::{Reader, XmlVersion};

use super::error::{
    DashForbidden, DashLimit, DashParseError, MAX_ATTRIBUTE_BYTES, MAX_DEPTH, MAX_ELEMENTS,
    MAX_MPD_BYTES, MAX_TEXT_BYTES,
};

const MAX_NS_DECLARATIONS_PER_ELEMENT: usize = 256;
const XINCLUDE_NAMESPACES: &[&str] = &[
    "http://www.w3.org/2001/XInclude",
    "http://www.w3.org/2003/XInclude",
];

#[derive(Debug)]
pub(super) struct Attribute {
    pub(super) namespace: Option<String>,
    pub(super) local: String,
    pub(super) value: String,
}

#[derive(Debug)]
pub(super) struct Element {
    pub(super) namespace: Option<String>,
    pub(super) name: String,
    pub(super) attributes: Vec<Attribute>,
    children: Vec<usize>,
    pub(super) text: String,
}

impl Element {
    /// Value of an unprefixed (no-namespace) attribute.
    pub(super) fn attr(&self, local: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attr| attr.namespace.is_none() && attr.local == local)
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

    /// Resolved XML namespace of the document's root element.
    pub(super) fn root_namespace(&self) -> Option<&str> {
        self.root().and_then(|root| root.namespace.as_deref())
    }

    /// Reports whether `element` belongs to the same XML namespace as the root `<MPD>`.
    pub(super) fn is_root_namespace(&self, element: &Element) -> bool {
        element.namespace.as_deref() == self.root_namespace()
    }

    /// Child elements of `parent` in the root namespace with local name `name`, in document order.
    pub(super) fn children<'a>(
        &'a self,
        parent: &'a Element,
        name: &'a str,
    ) -> impl Iterator<Item = &'a Element> + 'a {
        let root_ns = self.root_namespace();
        parent
            .children
            .iter()
            .filter_map(|&index| self.elements.get(index))
            .filter(move |child| child.namespace.as_deref() == root_ns && child.name == name)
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
    resolver: NamespaceResolver,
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
        let next_level = u16::try_from(self.stack.len() + 1).map_err(|_| DashLimit::Depth)?;
        self.resolver.set_level(next_level);
        let element = read_element(start, &mut self.resolver)?;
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
        } else {
            self.resolver.pop();
            if self.stack.is_empty() {
                self.root_closed = true;
            }
        }
        Ok(())
    }

    fn close(&mut self) -> Result<(), DashParseError> {
        self.stack.pop().ok_or(DashParseError::NotXml)?;
        self.resolver.pop();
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

struct RawAttribute<'a> {
    key: QName<'a>,
    value: String,
}

fn read_element(
    start: &BytesStart<'_>,
    resolver: &mut NamespaceResolver,
) -> Result<Element, DashParseError> {
    let mut raw_attributes = Vec::new();
    let mut ns_declarations = 0usize;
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
        if let Some(declaration) = attr.key.as_namespace_binding() {
            register_namespace(resolver, declaration, &value, &mut ns_declarations)?;
        } else {
            raw_attributes.push(RawAttribute {
                key: attr.key,
                value: value.into_owned(),
            });
        }
    }
    let qname = start.name();
    if qname
        .prefix()
        .is_some_and(|prefix| prefix.as_ref() == b"xmlns")
    {
        return Err(DashParseError::NotXml);
    }
    let (resolved_ns, local_name) = resolver.resolve_element(qname);
    let namespace = resolve_result(&resolved_ns)?;
    let name = utf8(local_name.as_ref())?;
    let mut attributes = Vec::with_capacity(raw_attributes.len());
    for raw in raw_attributes {
        let (attr_ns, attr_local) = resolver.resolve_attribute(raw.key);
        attributes.push(Attribute {
            namespace: resolve_result(&attr_ns)?,
            local: utf8(attr_local.as_ref())?,
            value: raw.value,
        });
    }
    Ok(Element {
        namespace,
        name,
        attributes,
        children: Vec::new(),
        text: String::new(),
    })
}

fn register_namespace(
    resolver: &mut NamespaceResolver,
    declaration: PrefixDeclaration<'_>,
    value: &str,
    count: &mut usize,
) -> Result<(), DashParseError> {
    if XINCLUDE_NAMESPACES.contains(&value.trim()) {
        return Err(DashForbidden::XInclude.into());
    }
    if *count >= MAX_NS_DECLARATIONS_PER_ELEMENT {
        return Err(DashParseError::NotXml);
    }
    *count += 1;
    // XML Namespaces 1.0 forbids binding a named prefix to the empty URI.
    if matches!(declaration, PrefixDeclaration::Named(_)) && value.is_empty() {
        return Err(DashParseError::NotXml);
    }
    resolver
        .add(declaration, Namespace(value.as_bytes()))
        .map_err(|_| DashParseError::NotXml)
}

fn resolve_result(result: &ResolveResult<'_>) -> Result<Option<String>, DashParseError> {
    match result {
        ResolveResult::Bound(ns) => utf8(ns.as_ref()).map(Some),
        ResolveResult::Unbound => Ok(None),
        ResolveResult::Unknown(_) => Err(DashParseError::NotXml),
    }
}

fn utf8(bytes: &[u8]) -> Result<String, DashParseError> {
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| DashParseError::NotXml)
}
