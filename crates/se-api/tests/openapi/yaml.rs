//! A reader of the YAML that openapi.yaml is written in, without a YAML
//! crate: block mappings and sequences, flow mappings and sequences on
//! one line, plain and quoted scalars, and block scalars (`|`, `>`). It
//! panics, naming the line, on anything else, so that a construct it
//! does not know cannot pass unread.

/// A node of the document.
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// A mapping, its entries in order.
    Map(Vec<(String, Node)>),
    /// A sequence.
    Seq(Vec<Node>),
    /// A scalar, as text.
    Str(String),
}

impl Node {
    /// A mapping's value.
    pub fn get(&self, key: &str) -> Option<&Node> {
        self.entries()
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
    }

    /// The value at a path of keys.
    pub fn at(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |node, key| node.get(key))
    }

    /// A mapping's entries; none for another node.
    pub fn entries(&self) -> &[(String, Node)] {
        match self {
            Node::Map(entries) => entries,
            _ => &[],
        }
    }

    /// A sequence's items; none for another node.
    pub fn items(&self) -> &[Node] {
        match self {
            Node::Seq(items) => items,
            _ => &[],
        }
    }

    /// A scalar's text.
    pub fn text(&self) -> Option<&str> {
        match self {
            Node::Str(s) => Some(s),
            _ => None,
        }
    }
}

struct Line {
    no: usize,
    indent: usize,
    text: String,
}

/// Reads a document.
pub fn parse(source: &str) -> Node {
    let lines = source
        .lines()
        .enumerate()
        .filter_map(|(i, raw)| {
            let text = raw.trim_start_matches(' ');
            if text.trim().is_empty() || text.starts_with('#') {
                return None;
            }
            assert!(!text.starts_with('\t'), "line {}: a tab", i + 1);
            Some(Line {
                no: i + 1,
                indent: raw.len() - text.len(),
                text: text.trim_end().into(),
            })
        })
        .collect();
    let mut reader = Reader { lines, i: 0 };
    let node = reader.block();
    assert!(
        reader.i == reader.lines.len(),
        "line {}: not read",
        reader.lines[reader.i].no
    );
    node
}

struct Reader {
    lines: Vec<Line>,
    i: usize,
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// A block mapping's key and the rest of its line.
fn split_key(text: &str) -> Option<(String, &str)> {
    if text.starts_with('"') || text.starts_with('\'') {
        let mut flow = Flow { s: text, i: 0 };
        let key = flow.quoted();
        let rest = text[flow.i..].strip_prefix(':')?;
        return (rest.is_empty() || rest.starts_with(' ')).then_some((key, rest));
    }
    if let Some(at) = text.find(": ") {
        return Some((text[..at].into(), &text[at + 1..]));
    }
    text.strip_suffix(':').map(|key| (key.into(), ""))
}

impl Reader {
    fn block(&mut self) -> Node {
        let line = &self.lines[self.i];
        if is_item(&line.text) {
            self.seq(line.indent)
        } else {
            self.map(line.indent)
        }
    }

    fn map(&mut self, indent: usize) -> Node {
        let mut entries = Vec::new();
        while let Some(line) = self.lines.get(self.i) {
            if line.indent < indent || (line.indent == indent && is_item(&line.text)) {
                break;
            }
            assert!(
                line.indent == indent,
                "line {}: unexpected indentation",
                line.no
            );
            let no = line.no;
            let text = line.text.clone();
            let (key, rest) =
                split_key(&text).unwrap_or_else(|| panic!("line {no}: not a key: {text}"));
            assert!(
                entries.iter().all(|(k, _): &(String, Node)| *k != key),
                "line {no}: key {key} twice"
            );
            self.i += 1;
            let value = self.value(indent, rest.trim());
            entries.push((key, value));
        }
        Node::Map(entries)
    }

    fn value(&mut self, indent: usize, rest: &str) -> Node {
        if rest.is_empty() {
            return match self.lines.get(self.i) {
                Some(next) if next.indent > indent => self.block(),
                Some(next) if next.indent == indent && is_item(&next.text) => self.block(),
                _ => Node::Str(String::new()),
            };
        }
        if rest.starts_with('|') || rest.starts_with('>') {
            let mut text = Vec::new();
            let mut base = None;
            while let Some(line) = self.lines.get(self.i).filter(|l| l.indent > indent) {
                let base = *base.get_or_insert(line.indent);
                text.push(format!(
                    "{}{}",
                    " ".repeat(line.indent.saturating_sub(base)),
                    line.text
                ));
                self.i += 1;
            }
            return Node::Str(text.join("\n"));
        }
        if let Some(line) = self.lines.get(self.i) {
            assert!(line.indent <= indent, "line {}: a scalar goes on", line.no);
        }
        flow_value(rest)
    }

    fn seq(&mut self, indent: usize) -> Node {
        let mut items = Vec::new();
        while let Some(line) = self.lines.get(self.i) {
            if line.indent != indent || !is_item(&line.text) {
                assert!(
                    line.indent < indent,
                    "line {}: unexpected indentation",
                    line.no
                );
                break;
            }
            let item = line.text[1..].trim_start().to_owned();
            let starts_flow = item.starts_with(['{', '[', '"', '\'']);
            if item.is_empty() {
                self.i += 1;
                items.push(self.block());
            } else if !starts_flow && split_key(&item).is_some() {
                let item_indent = indent + line.text.len() - item.len();
                self.lines[self.i] = Line {
                    no: line.no,
                    indent: item_indent,
                    text: item,
                };
                items.push(self.map(item_indent));
            } else {
                self.i += 1;
                items.push(flow_value(&item));
            }
        }
        Node::Seq(items)
    }
}

/// A value on one line: a flow collection, a quoted scalar, or a plain
/// scalar (the rest of the line).
fn flow_value(text: &str) -> Node {
    if text.starts_with(['{', '[', '"', '\'']) {
        let mut flow = Flow { s: text, i: 0 };
        let node = flow.node();
        flow.ws();
        assert!(
            flow.i == text.len(),
            "left after a value: {}",
            &text[flow.i..]
        );
        node
    } else {
        Node::Str(text.into())
    }
}

struct Flow<'a> {
    s: &'a str,
    i: usize,
}

impl Flow<'_> {
    fn peek(&self) -> Option<char> {
        self.s[self.i..].chars().next()
    }

    fn ws(&mut self) {
        while self.peek() == Some(' ') {
            self.i += 1;
        }
    }

    fn eat(&mut self, c: char) {
        assert_eq!(self.peek(), Some(c), "in {}", self.s);
        self.i += c.len_utf8();
    }

    fn node(&mut self) -> Node {
        self.ws();
        match self.peek() {
            Some('{') => self.map(),
            Some('[') => self.seq(),
            Some('"' | '\'') => Node::Str(self.quoted()),
            _ => Node::Str(self.plain(false)),
        }
    }

    fn map(&mut self) -> Node {
        self.eat('{');
        let mut entries = Vec::new();
        loop {
            self.ws();
            if self.peek() == Some('}') {
                self.i += 1;
                return Node::Map(entries);
            }
            let key = match self.peek() {
                Some('"' | '\'') => self.quoted(),
                _ => self.plain(true),
            };
            self.ws();
            let value = if self.peek() == Some(':') {
                self.i += 1;
                self.node()
            } else {
                Node::Str(String::new())
            };
            entries.push((key, value));
            self.ws();
            match self.peek() {
                Some(',') => self.i += 1,
                Some('}') => {}
                _ => panic!("in {}: no , or }}", self.s),
            }
        }
    }

    fn seq(&mut self) -> Node {
        self.eat('[');
        let mut items = Vec::new();
        loop {
            self.ws();
            if self.peek() == Some(']') {
                self.i += 1;
                return Node::Seq(items);
            }
            items.push(self.node());
            self.ws();
            match self.peek() {
                Some(',') => self.i += 1,
                Some(']') => {}
                _ => panic!("in {}: no , or ]", self.s),
            }
        }
    }

    /// A plain scalar in a flow collection: up to `,`, `]` or `}`, and
    /// for a key up to `:` and a space.
    fn plain(&mut self, key: bool) -> String {
        let start = self.i;
        while let Some(c) = self.peek() {
            let rest = &self.s[self.i..];
            if matches!(c, ',' | ']' | '}') || (key && (rest.starts_with(": ") || rest == ":")) {
                break;
            }
            self.i += c.len_utf8();
        }
        self.s[start..self.i].trim().into()
    }

    fn quoted(&mut self) -> String {
        let quote = self.peek().unwrap();
        self.i += 1;
        let mut out = String::new();
        loop {
            let c = self
                .peek()
                .unwrap_or_else(|| panic!("in {}: no closing quote", self.s));
            self.i += c.len_utf8();
            if c == quote {
                if quote == '\'' && self.peek() == Some('\'') {
                    self.i += 1;
                    out.push('\'');
                    continue;
                }
                return out;
            }
            if c == '\\' && quote == '"' {
                let e = self.peek().unwrap();
                self.i += e.len_utf8();
                out.push(match e {
                    'n' => '\n',
                    't' => '\t',
                    e => e,
                });
            } else {
                out.push(c);
            }
        }
    }
}

#[test]
fn the_reader_reads_what_the_document_uses() {
    let doc = parse(
        "a: 1\nb:\n  - x\n  - { k: v, l: [1, \"2\"], m: it's, n }\n  - k: v\n    l: w\nc: |\n  t1\n    t2\n\"200\": { $ref: \"#/r\" }\nd:\n- y\n",
    );
    assert_eq!(doc.get("a").unwrap().text(), Some("1"));
    let b = doc.get("b").unwrap().items();
    assert_eq!(b[0].text(), Some("x"));
    assert_eq!(b[1].get("m").unwrap().text(), Some("it's"));
    assert_eq!(b[1].get("n").unwrap().text(), Some(""));
    assert_eq!(b[1].get("l").unwrap().items()[1].text(), Some("2"));
    assert_eq!(b[2].get("l").unwrap().text(), Some("w"));
    assert_eq!(doc.get("c").unwrap().text(), Some("t1\n  t2"));
    assert_eq!(doc.at(&["200", "$ref"]).unwrap().text(), Some("#/r"));
    assert_eq!(doc.get("d").unwrap().items()[0].text(), Some("y"));
}
