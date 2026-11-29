use std::collections::BTreeMap;

use crate::error::{InterchangeError, Result};

pub const MAX_XML_DEPTH: usize = 64;
pub const MAX_XML_NODES: usize = 250_000;
pub const MAX_XML_ATTRS: usize = 64;
pub const MAX_XML_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XmlElement {
    pub name: String,
    pub attributes: BTreeMap<String, String>,
    pub children: Vec<XmlElement>,
    pub text: String,
}

impl XmlElement {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            attributes: BTreeMap::new(),
            children: Vec::new(),
            text: String::new(),
        }
    }

    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).map(String::as_str)
    }

    pub fn child(&self, name: &str) -> Option<&XmlElement> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a XmlElement> {
        self.children.iter().filter(move |c| c.name == name)
    }
}

pub fn parse_xml(input: &str) -> Result<XmlElement> {
    if input.len() > MAX_XML_BYTES {
        return Err(InterchangeError::XmlSecurity(format!(
            "XML document length {} exceeds limit {}",
            input.len(),
            MAX_XML_BYTES
        )));
    }
    let trimmed = input.strip_prefix('\u{FEFF}').unwrap_or(input);
    let mut parser = XmlParser {
        src: trimmed.as_bytes(),
        pos: 0,
        node_count: 0,
    };
    parser.parse_document()
}

struct XmlParser<'a> {
    src: &'a [u8],
    pos: usize,
    node_count: usize,
}

impl<'a> XmlParser<'a> {
    fn parse_document(&mut self) -> Result<XmlElement> {
        let mut root: Option<XmlElement> = None;
        loop {
            self.skip_ws();
            if self.pos >= self.src.len() {
                break;
            }
            if self.starts_with(b"<?") {
                self.skip_pi()?;
            } else if self.starts_with(b"<!--") {
                self.skip_comment()?;
            } else if self.starts_with(b"<!") {
                return Err(InterchangeError::XmlSecurity(
                    "DTD / ENTITY declarations are prohibited".to_owned(),
                ));
            } else if self.peek() == Some(b'<') {
                if root.is_some() {
                    return Err(InterchangeError::XmlMalformed(
                        "multiple root XML elements".to_owned(),
                    ));
                }
                root = Some(self.parse_element(0)?);
            } else {
                return Err(InterchangeError::XmlMalformed(
                    "unexpected character data outside root element".to_owned(),
                ));
            }
        }
        root.ok_or_else(|| InterchangeError::XmlMalformed("missing root XML element".to_owned()))
    }

    fn parse_element(&mut self, depth: usize) -> Result<XmlElement> {
        if depth >= MAX_XML_DEPTH {
            return Err(InterchangeError::XmlSecurity(format!(
                "XML nesting depth exceeds {MAX_XML_DEPTH}"
            )));
        }
        self.node_count += 1;
        if self.node_count > MAX_XML_NODES {
            return Err(InterchangeError::XmlSecurity(format!(
                "XML node count exceeds {MAX_XML_NODES}"
            )));
        }
        self.expect_byte(b'<')?;
        let name = self.read_name()?;
        let mut elem = XmlElement::new(name);

        loop {
            let had_ws = self.skip_ws();
            if self.starts_with(b"/>") {
                self.pos += 2;
                return Ok(elem);
            }
            if self.peek() == Some(b'>') {
                self.pos += 1;
                break;
            }
            if !had_ws {
                return Err(InterchangeError::XmlMalformed(format!(
                    "expected whitespace before attribute in <{}>",
                    elem.name
                )));
            }
            if elem.attributes.len() >= MAX_XML_ATTRS {
                return Err(InterchangeError::XmlSecurity(format!(
                    "element <{}> exceeds {MAX_XML_ATTRS} attributes",
                    elem.name
                )));
            }
            let attr_name = self.read_name()?;
            self.skip_ws();
            self.expect_byte(b'=')?;
            self.skip_ws();
            let quote = self.peek().ok_or_else(|| {
                InterchangeError::XmlMalformed("unexpected EOF in attribute".to_owned())
            })?;
            if quote != b'"' && quote != b'\'' {
                return Err(InterchangeError::XmlMalformed(format!(
                    "expected quote for attribute '{attr_name}'"
                )));
            }
            self.pos += 1;
            let raw_val = self.read_until_byte(quote)?;
            self.pos += 1;
            let val = unescape_xml(raw_val)?;
            if elem.attributes.insert(attr_name.clone(), val).is_some() {
                return Err(InterchangeError::XmlMalformed(format!(
                    "duplicate attribute '{attr_name}' on <{}>",
                    elem.name
                )));
            }
        }

        // Parse element content until </name>
        loop {
            if self.pos >= self.src.len() {
                return Err(InterchangeError::XmlMalformed(format!(
                    "unclosed element <{}>",
                    elem.name
                )));
            }
            if self.starts_with(b"</") {
                self.pos += 2;
                let close_name = self.read_name()?;
                self.skip_ws();
                self.expect_byte(b'>')?;
                if close_name != elem.name {
                    return Err(InterchangeError::XmlMalformed(format!(
                        "mismatched closing tag </{close_name}> for <{}>",
                        elem.name
                    )));
                }
                return Ok(elem);
            } else if self.starts_with(b"<!--") {
                self.skip_comment()?;
            } else if self.starts_with(b"<![CDATA[") {
                self.pos += 9;
                let end = self.find_subslice(b"]]>").ok_or_else(|| {
                    InterchangeError::XmlMalformed("unterminated CDATA section".to_owned())
                })?;
                let cdata = std::str::from_utf8(&self.src[self.pos..end]).map_err(|_| {
                    InterchangeError::XmlMalformed("non-UTF-8 CDATA section".to_owned())
                })?;
                elem.text.push_str(cdata);
                self.pos = end + 3;
            } else if self.starts_with(b"<!") {
                return Err(InterchangeError::XmlSecurity(
                    "DTD / ENTITY declarations are prohibited".to_owned(),
                ));
            } else if self.starts_with(b"<?") {
                self.skip_pi()?;
            } else if self.peek() == Some(b'<') {
                let child = self.parse_element(depth + 1)?;
                elem.children.push(child);
            } else {
                let start = self.pos;
                while self.pos < self.src.len() && self.src[self.pos] != b'<' {
                    self.pos += 1;
                }
                let raw_text = std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| {
                    InterchangeError::XmlMalformed("non-UTF-8 text node".to_owned())
                })?;
                let decoded = unescape_xml(raw_text)?;
                elem.text.push_str(&decoded);
            }
        }
    }

    fn skip_pi(&mut self) -> Result<()> {
        self.pos += 2;
        let end = self.find_subslice(b"?>").ok_or_else(|| {
            InterchangeError::XmlMalformed("unterminated processing instruction".to_owned())
        })?;
        self.pos = end + 2;
        Ok(())
    }

    fn skip_comment(&mut self) -> Result<()> {
        self.pos += 4;
        let end = self
            .find_subslice(b"-->")
            .ok_or_else(|| InterchangeError::XmlMalformed("unterminated XML comment".to_owned()))?;
        self.pos = end + 3;
        Ok(())
    }

    fn find_subslice(&self, needle: &[u8]) -> Option<usize> {
        self.src[self.pos..]
            .windows(needle.len())
            .position(|w| w == needle)
            .map(|rel| self.pos + rel)
    }

    fn read_name(&mut self) -> Result<String> {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if is_name_char(b) {
                self.pos += 1;
            } else {
                break;
            }
        }
        if self.pos == start {
            return Err(InterchangeError::XmlMalformed(
                "expected XML identifier".to_owned(),
            ));
        }
        let s = std::str::from_utf8(&self.src[start..self.pos])
            .map_err(|_| InterchangeError::XmlMalformed("non-UTF-8 XML name".to_owned()))?;
        Ok(s.to_owned())
    }

    fn read_until_byte(&mut self, delim: u8) -> Result<&'a str> {
        let start = self.pos;
        while self.pos < self.src.len() {
            if self.src[self.pos] == delim {
                return std::str::from_utf8(&self.src[start..self.pos]).map_err(|_| {
                    InterchangeError::XmlMalformed("non-UTF-8 attribute value".to_owned())
                });
            }
            if self.src[self.pos] == b'<' {
                return Err(InterchangeError::XmlMalformed(
                    "unescaped '<' inside attribute value".to_owned(),
                ));
            }
            self.pos += 1;
        }
        Err(InterchangeError::XmlMalformed(
            "unterminated attribute value".to_owned(),
        ))
    }

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        match self.peek() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            other => Err(InterchangeError::XmlMalformed(format!(
                "expected '{}', got {:?}",
                expected as char,
                other.map(|c| c as char)
            ))),
        }
    }

    fn skip_ws(&mut self) -> bool {
        let start = self.pos;
        while let Some(b) = self.peek() {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
        self.pos > start
    }

    fn starts_with(&self, prefix: &[u8]) -> bool {
        self.src[self.pos..].starts_with(prefix)
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }
}

fn is_name_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.')
}

fn unescape_xml(raw: &str) -> Result<String> {
    if !raw.contains('&') {
        return Ok(raw.to_owned());
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp_idx) = rest.find('&') {
        out.push_str(&rest[..amp_idx]);
        let after_amp = &rest[amp_idx + 1..];
        let semi_idx = after_amp.find(';').ok_or_else(|| {
            InterchangeError::XmlMalformed("unterminated XML entity reference".to_owned())
        })?;
        let entity = &after_amp[..semi_idx];
        match entity {
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "amp" => out.push('&'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                let code = u32::from_str_radix(&entity[2..], 16).map_err(|_| {
                    InterchangeError::XmlMalformed(format!("invalid hex entity '&{entity};'"))
                })?;
                let ch = char::from_u32(code).ok_or_else(|| {
                    InterchangeError::XmlMalformed(format!("invalid unicode scalar '&{entity};'"))
                })?;
                out.push(ch);
            }
            _ if entity.starts_with('#') => {
                let code = entity[1..].parse::<u32>().map_err(|_| {
                    InterchangeError::XmlMalformed(format!("invalid numeric entity '&{entity};'"))
                })?;
                let ch = char::from_u32(code).ok_or_else(|| {
                    InterchangeError::XmlMalformed(format!("invalid unicode scalar '&{entity};'"))
                })?;
                out.push(ch);
            }
            _ => {
                return Err(InterchangeError::XmlSecurity(format!(
                    "custom/unknown XML entity '&{entity};' is prohibited"
                )));
            }
        }
        rest = &after_amp[semi_idx + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn escape_xml_attr(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            other => out.push(other),
        }
    }
    out
}

pub fn escape_xml_text(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            other => out.push(other),
        }
    }
    out
}

pub fn write_xml_document(root: &XmlElement) -> String {
    let mut out = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n");
    write_element(&mut out, root, 0);
    out
}

fn write_element(out: &mut String, elem: &XmlElement, indent: usize) {
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push('<');
    out.push_str(&elem.name);
    for (k, v) in &elem.attributes {
        out.push(' ');
        out.push_str(k);
        out.push_str("=\"");
        out.push_str(&escape_xml_attr(v));
        out.push('"');
    }
    let has_text = !elem.text.trim().is_empty();
    if elem.children.is_empty() && !has_text {
        out.push_str("/>\n");
        return;
    }
    out.push('>');
    if elem.children.is_empty() {
        out.push_str(&escape_xml_text(&elem.text));
        out.push_str("</");
        out.push_str(&elem.name);
        out.push_str(">\n");
        return;
    }
    out.push('\n');
    if has_text {
        for _ in 0..(indent + 1) {
            out.push_str("  ");
        }
        out.push_str(&escape_xml_text(elem.text.trim()));
        out.push('\n');
    }
    for child in &elem.children {
        write_element(out, child, indent + 1);
    }
    for _ in 0..indent {
        out.push_str("  ");
    }
    out.push_str("</");
    out.push_str(&elem.name);
    out.push_str(">\n");
}
