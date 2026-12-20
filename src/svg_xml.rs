//! Small, strict XML reader for SVG import (T197).
//!
//! Dave decided 2026-12-20 to read XML in-tree instead of adding a crate.
//! This reader covers what SVG files use and refuses the rest:
//! - elements and attributes (`"` or `'` quoted), namespace prefixes kept in
//!   the name (`svg:path`, `xlink:href`); [`XmlElement::local`] strips them,
//! - the five predefined entities and numeric character references,
//! - comments, CDATA sections, processing instructions (`<?xml ...?>`),
//! - a DOCTYPE without an internal subset.
//!
//! Refused (an `Err`, never a guess): mismatched or unclosed tags, duplicate
//! attributes, unknown entities, a DOCTYPE with an internal subset (no entity
//! expansion, so no "billion laughs"), more than [`MAX_DEPTH`] levels or
//! [`MAX_NODES`] elements. Errors name the line and column.

use std::collections::HashSet;

/// Deepest element nesting accepted.
pub const MAX_DEPTH: usize = 256;
/// Most elements in one document.
pub const MAX_NODES: usize = 50_000;

#[derive(Clone, Debug, PartialEq)]
pub enum XmlNode {
    Element(XmlElement),
    Text(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct XmlElement {
    /// Qualified name as written (`svg:rect`).
    pub name: String,
    /// Attributes in document order, values with entities resolved.
    pub attrs: Vec<(String, String)>,
    pub children: Vec<XmlNode>,
}

impl XmlElement {
    /// Element name without a namespace prefix.
    pub fn local(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or(&self.name)
    }

    /// Attribute by exact qualified name.
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    /// Child elements, skipping text.
    pub fn elements(&self) -> impl Iterator<Item = &XmlElement> {
        self.children.iter().filter_map(|c| match c {
            XmlNode::Element(e) => Some(e),
            XmlNode::Text(_) => None,
        })
    }

    /// Concatenated text of the direct children (for `<style>`).
    pub fn text(&self) -> String {
        self.children
            .iter()
            .filter_map(|c| match c {
                XmlNode::Text(t) => Some(t.as_str()),
                XmlNode::Element(_) => None,
            })
            .collect()
    }
}

/// Parse a whole document and return its root element.
pub fn parse_xml(src: &str) -> Result<XmlElement, String> {
    let mut p = Parser {
        s: src.strip_prefix('\u{feff}').unwrap_or(src),
        i: 0,
        nodes: 0,
    };
    p.misc()?;
    if p.peek_str("<!DOCTYPE") {
        p.doctype()?;
        p.misc()?;
    }
    if !p.peek_str("<") {
        return Err(p.err("no root element"));
    }
    let root = p.element(0)?;
    p.misc()?;
    if p.i < p.s.len() {
        return Err(p.err("content after the root element"));
    }
    Ok(root)
}

struct Parser<'a> {
    s: &'a str,
    i: usize,
    nodes: usize,
}

fn is_name_start(c: char) -> bool {
    c.is_alphabetic() || c == '_' || c == ':'
}
fn is_name_char(c: char) -> bool {
    is_name_start(c) || c.is_ascii_digit() || c == '-' || c == '.' || c.is_alphanumeric()
}

impl<'a> Parser<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }
    fn peek_str(&self, t: &str) -> bool {
        self.rest().starts_with(t)
    }
    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }
    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        Some(c)
    }
    fn err(&self, msg: &str) -> String {
        let before = &self.s[..self.i.min(self.s.len())];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().map(|l| l.chars().count()).unwrap_or(0) + 1;
        format!("XML error at line {line}, column {col}: {msg}")
    }
    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(c) if c.is_whitespace()) {
            self.bump();
        }
    }
    fn skip_until(&mut self, end: &str, what: &str) -> Result<(), String> {
        match self.rest().find(end) {
            Some(k) => {
                self.i += k + end.len();
                Ok(())
            }
            None => Err(self.err(&format!("unterminated {what}"))),
        }
    }
    /// Whitespace, comments and processing instructions between top-level items.
    fn misc(&mut self) -> Result<(), String> {
        loop {
            self.skip_ws();
            if self.peek_str("<!--") {
                self.skip_until("-->", "comment")?;
            } else if self.peek_str("<?") {
                self.skip_until("?>", "processing instruction")?;
            } else {
                return Ok(());
            }
        }
    }
    fn doctype(&mut self) -> Result<(), String> {
        let start = self.i;
        let mut depth = 0i32;
        while let Some(c) = self.bump() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                '>' if depth <= 0 => {
                    let body = &self.s[start..self.i];
                    if body.contains('[') {
                        self.i = start;
                        return Err(self.err("DOCTYPE with an internal subset is not supported (no entity expansion)"));
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
        Err(self.err("unterminated DOCTYPE"))
    }
    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        match self.peek() {
            Some(c) if is_name_start(c) => {
                self.bump();
            }
            _ => return Err(self.err("expected a name")),
        }
        while matches!(self.peek(), Some(c) if is_name_char(c)) {
            self.bump();
        }
        Ok(self.s[start..self.i].to_string())
    }
    fn entity(&mut self) -> Result<char, String> {
        // At '&'.
        let semi = match self.rest().find(';') {
            Some(k) if k <= 12 => k,
            _ => return Err(self.err("unterminated entity reference")),
        };
        let body = &self.rest()[1..semi];
        let c = match body {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ if body.starts_with("#x") || body.starts_with("#X") => u32::from_str_radix(&body[2..], 16)
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| self.err(&format!("bad character reference &{body};")))?,
            _ if body.starts_with('#') => body[1..]
                .parse::<u32>()
                .ok()
                .and_then(char::from_u32)
                .ok_or_else(|| self.err(&format!("bad character reference &{body};")))?,
            _ => return Err(self.err(&format!("unknown entity &{body}; (only the XML built-ins are supported)"))),
        };
        self.i += semi + 1;
        Ok(c)
    }
    fn attr_value(&mut self) -> Result<String, String> {
        let q = match self.bump() {
            Some(c @ ('"' | '\'')) => c,
            _ => return Err(self.err("attribute value must be quoted")),
        };
        let mut out = String::new();
        loop {
            match self.peek() {
                None => return Err(self.err("unterminated attribute value")),
                Some(c) if c == q => {
                    self.bump();
                    return Ok(out);
                }
                Some('<') => return Err(self.err("'<' in attribute value")),
                Some('&') => out.push(self.entity()?),
                Some(c) => {
                    // XML attribute-value normalization: whitespace chars become spaces.
                    out.push(if c == '\t' || c == '\n' || c == '\r' { ' ' } else { c });
                    self.bump();
                }
            }
        }
    }
    fn element(&mut self, depth: usize) -> Result<XmlElement, String> {
        if depth >= MAX_DEPTH {
            return Err(self.err(&format!("elements nested deeper than {MAX_DEPTH}")));
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return Err(self.err(&format!("more than {MAX_NODES} elements")));
        }
        self.bump(); // '<'
        let name = self.name()?;
        let mut attrs = Vec::new();
        let mut seen = HashSet::new();
        loop {
            let had_ws = matches!(self.peek(), Some(c) if c.is_whitespace());
            self.skip_ws();
            if self.peek_str("/>") {
                self.i += 2;
                return Ok(XmlElement { name, attrs, children: Vec::new() });
            }
            if self.peek_str(">") {
                self.i += 1;
                break;
            }
            if !had_ws {
                return Err(self.err("expected whitespace, '>' or '/>'"));
            }
            let k = self.name()?;
            self.skip_ws();
            if self.bump() != Some('=') {
                return Err(self.err(&format!("attribute '{k}' has no value")));
            }
            self.skip_ws();
            let v = self.attr_value()?;
            if !seen.insert(k.clone()) {
                return Err(self.err(&format!("duplicate attribute '{k}'")));
            }
            attrs.push((k, v));
        }
        let mut children = Vec::new();
        let mut text = String::new();
        loop {
            if self.i >= self.s.len() {
                return Err(self.err(&format!("<{name}> is not closed")));
            }
            if self.peek_str("</") {
                self.i += 2;
                let end = self.name()?;
                self.skip_ws();
                if self.bump() != Some('>') {
                    return Err(self.err("expected '>'"));
                }
                if end != name {
                    return Err(self.err(&format!("</{end}> does not match <{name}>")));
                }
                if !text.is_empty() {
                    children.push(XmlNode::Text(text));
                }
                return Ok(XmlElement { name, attrs, children });
            } else if self.peek_str("<!--") {
                self.skip_until("-->", "comment")?;
            } else if self.peek_str("<![CDATA[") {
                self.i += 9;
                match self.rest().find("]]>") {
                    Some(k) => {
                        text.push_str(&self.rest()[..k]);
                        self.i += k + 3;
                    }
                    None => return Err(self.err("unterminated CDATA section")),
                }
            } else if self.peek_str("<?") {
                self.skip_until("?>", "processing instruction")?;
            } else if self.peek_str("<!") {
                return Err(self.err("unexpected markup declaration"));
            } else if self.peek_str("<") {
                if !text.is_empty() {
                    children.push(XmlNode::Text(std::mem::take(&mut text)));
                }
                children.push(XmlNode::Element(self.element(depth + 1)?));
            } else if self.peek_str("&") {
                text.push(self.entity()?);
            } else {
                let c = self.bump().unwrap_or(' ');
                text.push(c);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_elements_attributes_and_text() {
        let doc = parse_xml(
            "\u{feff}<?xml version=\"1.0\"?>\n<!-- c --><!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"x\">\n<svg:svg a='1' b=\"x &amp; &lt;y&gt; &#65;&#x42;\"><g/><style><![CDATA[.a{stroke:red}]]></style><!-- <line/> --></svg:svg>",
        )
        .unwrap();
        assert_eq!(doc.local(), "svg");
        assert_eq!(doc.attr("a"), Some("1"));
        assert_eq!(doc.attr("b"), Some("x & <y> AB"));
        let kids: Vec<_> = doc.elements().map(|e| e.local().to_string()).collect();
        assert_eq!(kids, ["g", "style"], "comment content is not an element");
        assert_eq!(doc.elements().nth(1).unwrap().text(), ".a{stroke:red}");
    }

    #[test]
    fn attribute_whitespace_is_normalized() {
        let doc = parse_xml("<svg d=\"M0\n0\tL1 1\"/>").unwrap();
        assert_eq!(doc.attr("d"), Some("M0 0 L1 1"));
    }

    #[test]
    fn refuses_malformed_documents() {
        for (src, needle) in [
            ("<svg><g></svg>", "does not match"),
            ("<svg>", "not closed"),
            ("<svg a=\"1\" a=\"2\"/>", "duplicate attribute"),
            ("<svg a=1/>", "quoted"),
            ("<svg a=\"&foo;\"/>", "unknown entity"),
            ("<!DOCTYPE svg [<!ENTITY a \"aaaa\">]><svg>&a;</svg>", "internal subset"),
            ("<svg/><g/>", "after the root"),
            ("", "no root"),
            ("<svg a=\"1\"b=\"2\"/>", "whitespace"),
            ("<svg><![CDATA[x</svg>", "CDATA"),
            ("<svg><!-- x</svg>", "comment"),
        ] {
            let e = parse_xml(src).unwrap_err();
            assert!(e.contains(needle), "{src:?}: {e}");
            assert!(e.starts_with("XML error at line "), "{e}");
        }
    }

    #[test]
    fn depth_and_size_limits() {
        let deep = "<g>".repeat(MAX_DEPTH + 1) + &"</g>".repeat(MAX_DEPTH + 1);
        assert!(parse_xml(&deep).unwrap_err().contains("nested deeper"));
        let wide = format!("<svg>{}</svg>", "<g/>".repeat(MAX_NODES));
        assert!(parse_xml(&wide).unwrap_err().contains("more than"));
    }

    #[test]
    fn error_names_line_and_column() {
        let e = parse_xml("<svg>\n  <g>\n</svg>").unwrap_err();
        assert!(e.starts_with("XML error at line 3"), "{e}");
    }

    #[test]
    fn never_panics_on_mutated_input() {
        // Deterministic mutation loop (no RNG dependency): every prefix and
        // every single-byte change of a representative document.
        let base = "<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 10 10\"><g transform=\"translate(1,1)\"><path d=\"M0 0 C1 1 2 2 3 3\" style=\"stroke:#f00\"/><![CDATA[x]]><!--c--></g>&amp;&#x41;</svg>";
        for end in 0..=base.len() {
            if base.is_char_boundary(end) {
                let _ = parse_xml(&base[..end]);
            }
        }
        let bytes = base.as_bytes();
        for i in 0..bytes.len() {
            for b in [b'<', b'>', b'&', b'"', b'/', b'!', b'?', b'[', b']', b' ', b'a', 0xC3] {
                let mut m = bytes.to_vec();
                m[i] = b;
                if let Ok(s) = std::str::from_utf8(&m) {
                    let _ = parse_xml(s);
                }
            }
        }
    }
}
