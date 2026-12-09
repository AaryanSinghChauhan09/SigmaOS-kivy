//! Kivy `.kv` language model: rule parser and widget tree.
//!
//! Faithful to the KV language: `<ClassName>:` widget rules with
//! optional `@Base` dynamic-class syntax, `#:import`/`#:set`
//! directives, indented `key: value` properties, nested widget
//! declarations, `id:` bindings, and `canvas:` instruction blocks
//! (`Color:`, `Rectangle:`, `Line:`, … with `pos:`/`size:` bindings).
#![forbid(unsafe_code)]
use std::collections::BTreeMap;

/// A KV directive (`#:import` / `#:set`).
#[derive(Debug, Clone, PartialEq)]
pub enum Directive {
    /// `#:import modulename member` or `#:import modulename`.
    Import {
        module: String,
        member: Option<String>,
    },
    /// `#:set name value`.
    Set { name: String, value: String },
}

/// A widget rule header `<Name>` or `<Name@Base>`.
#[derive(Debug, Clone, PartialEq)]
pub struct RuleHeader {
    /// Widget class name (e.g. "Button", "MyWidget").
    pub class: String,
    /// Base class for dynamic `<MyWidget@BoxLayout>` syntax.
    pub base: Option<String>,
}

/// A canvas instruction inside `canvas:` block.
#[derive(Debug, Clone, PartialEq)]
pub struct Instruction {
    /// Instruction name (Color, Rectangle, Line, Ellipse, …).
    pub name: String,
    /// Instruction properties (pos, size, rgba, points…).
    pub props: BTreeMap<String, String>,
}

/// A node in the widget tree.
#[derive(Debug, Clone)]
pub struct KvNode {
    /// Widget class.
    pub class: String,
    /// `id:` value if declared.
    pub id: Option<String>,
    /// Properties (`key: value` text, unquoted values keep quotes).
    pub props: BTreeMap<String, String>,
    /// Nested widget children.
    pub children: Vec<KvNode>,
    /// Canvas instructions (empty if no canvas block).
    pub canvas: Vec<Instruction>,
    /// Line number for diagnostics.
    pub line: usize,
}

/// A top-level rule `<Class>:`.
#[derive(Debug, Clone)]
pub struct Rule {
    /// Rule header.
    pub header: RuleHeader,
    /// Root node of the rule body.
    pub root: KvNode,
}

/// Whole parsed KV document.
#[derive(Debug, Clone, Default)]
pub struct KvDoc {
    /// Directives in order.
    pub directives: Vec<Directive>,
    /// Rules in order.
    pub rules: Vec<Rule>,
}

// ---------- parser ----------

struct Line {
    indent: usize,
    text: String,
    num: usize,
}

fn logical_lines(text: &str) -> Vec<Line> {
    // KV uses Python-like indentation; no line continuation in KV
    // itself but strings may contain ':' — we treat each physical line.
    text.lines()
        .enumerate()
        .map(|(i, raw)| {
            let indent = raw.len() - raw.trim_start().len();
            Line {
                indent,
                text: raw.trim().to_string(),
                num: i + 1,
            }
        })
        .filter(|l| !l.text.is_empty() && !l.text.starts_with('#') || l.text.starts_with("#:"))
        .collect()
}

/// Parse a KV document.
pub fn parse(text: &str) -> Result<KvDoc, String> {
    let lines = logical_lines(text);
    let mut doc = KvDoc::default();
    let mut i = 0;
    while i < lines.len() {
        let l = &lines[i];
        if let Some(rest) = l.text.strip_prefix("#:") {
            // directive
            let mut parts = rest.trim().splitn(2, char::is_whitespace);
            let kw = parts.next().unwrap_or("");
            let arg = parts.next().unwrap_or("").trim();
            match kw {
                "import" => {
                    let mut ap = arg.split_whitespace();
                    let module = ap.next().unwrap_or("").to_string();
                    let member = ap.next().map(str::to_string);
                    doc.directives.push(Directive::Import { module, member });
                }
                "set" => {
                    if let Some(eq) = arg.find(char::is_whitespace) {
                        doc.directives.push(Directive::Set {
                            name: arg[..eq].to_string(),
                            value: arg[eq + 1..].trim().to_string(),
                        });
                    }
                }
                _ => return Err(format!("line {}: unknown directive #:{}", l.num, kw)),
            }
            i += 1;
            continue;
        }
        // rule header <Class>: or <Class@Base>:
        if l.text.starts_with('<') {
            if let Some(end) = l.text.find('>') {
                let inner = &l.text[1..end];
                let (class, base) = match inner.split_once('@') {
                    Some((c, b)) => (c.to_string(), Some(b.to_string())),
                    None => (inner.to_string(), None),
                };
                // body starts at next line with deeper indent
                let mut i2 = i + 1;
                let mut root = KvNode {
                    class: class.clone(),
                    id: None,
                    props: BTreeMap::new(),
                    children: Vec::new(),
                    canvas: Vec::new(),
                    line: l.num,
                };
                if i2 < lines.len() && lines[i2].indent > l.indent {
                    let bindent = lines[i2].indent;
                    parse_body(&lines, &mut i2, bindent, &mut root)?;
                }
                doc.rules.push(Rule {
                    header: RuleHeader { class, base },
                    root,
                });
                i = i2;
                continue;
            }
        }
        return Err(format!(
            "line {}: expected rule or directive, got {:?}",
            l.num, l.text
        ));
    }
    Ok(doc)
}

/// Parse a block of lines at `indent` or deeper into a KvNode.
/// `first_line` is the index of the first body line.
/// Returns (node, next_unconsumed_index).
/// Fill `node` with the body lines at `indent`: properties, child
/// widgets (recursive), and `canvas:` instruction blocks.
fn parse_body(
    lines: &[Line],
    i: &mut usize,
    indent: usize,
    node: &mut KvNode,
) -> Result<(), String> {
    while *i < lines.len() {
        let l = &lines[*i];
        if l.indent < indent {
            return Ok(());
        }
        if l.indent > indent {
            return Err(format!("line {}: unexpected indent", l.num));
        }
        let text = l.text.as_str();
        if text == "canvas:" {
            *i += 1;
            parse_canvas(lines, i, indent, node)?;
            continue;
        }
        if is_widget_header(text) {
            let name = text.trim_end_matches(':').trim().to_string();
            *i += 1;
            let mut child = KvNode {
                class: name,
                id: None,
                props: BTreeMap::new(),
                children: Vec::new(),
                canvas: Vec::new(),
                line: l.num,
            };
            // body of the child: deeper-indented lines, if any
            if *i < lines.len() && lines[*i].indent > indent {
                let cindent = lines[*i].indent;
                parse_body(lines, i, cindent, &mut child)?;
            }
            node.children.push(child);
            continue;
        }
        if let Some((k, v)) = split_prop(text) {
            if k == "id" {
                node.id = Some(unquote(&v));
            } else {
                node.props.insert(k, v);
            }
            *i += 1;
            continue;
        }
        return Err(format!("line {}: cannot parse {:?}", l.num, text));
    }
    Ok(())
}

/// Parse a `canvas:` block: instruction headers `Name:` at `parent_indent`'s
/// child level, each followed by deeper-indented `key: value` props.
fn parse_canvas(
    lines: &[Line],
    i: &mut usize,
    parent_indent: usize,
    node: &mut KvNode,
) -> Result<(), String> {
    // instruction lines sit one level deeper than `canvas:`
    let Some(first) = lines.get(*i) else {
        return Ok(());
    };
    if first.indent <= parent_indent {
        return Ok(());
    }
    let indent = first.indent;
    while *i < lines.len() {
        let l = &lines[*i];
        if l.indent < indent {
            return Ok(());
        }
        if l.indent > indent {
            return Err(format!("line {}: unexpected indent in canvas", l.num));
        }
        let text = l.text.as_str();
        if is_widget_header(text) {
            let name = text.trim_end_matches(':').trim().to_string();
            *i += 1;
            let mut instr = Instruction {
                name,
                props: BTreeMap::new(),
            };
            // props at deeper indent
            while *i < lines.len() && lines[*i].indent > indent {
                let pl = &lines[*i];
                if let Some((k, v)) = split_prop(&pl.text) {
                    instr.props.insert(k, v);
                }
                *i += 1;
            }
            node.canvas.push(instr);
            continue;
        }
        return Err(format!(
            "line {}: cannot parse canvas line {:?}",
            l.num, text
        ));
    }
    Ok(())
}

/// Is this line a widget/instruction header (`Name:` with nothing
/// after the colon)?
fn is_widget_header(text: &str) -> bool {
    if let Some(colon) = text.find(':') {
        text[colon + 1..].trim().is_empty()
            && !text[..colon].contains(char::is_whitespace)
            && !text.starts_with("#")
    } else {
        false
    }
}

/// Split `key: value` — value may itself contain ':'.
fn split_prop(text: &str) -> Option<(String, String)> {
    let colon = text.find(':')?;
    let key = text[..colon].trim();
    if key.is_empty() || key.contains(char::is_whitespace) {
        return None;
    }
    Some((key.to_string(), text[colon + 1..].trim().to_string()))
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    if s.len() >= 2
        && ((s.starts_with('\'') && s.ends_with('\'') && !s[1..s.len() - 1].contains('\''))
            || (s.starts_with('"') && s.ends_with('"')))
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

// ---------- queries ----------

impl KvNode {
    /// Find descendant widget by id.
    pub fn find_by_id(&self, id: &str) -> Option<&KvNode> {
        if self.id.as_deref() == Some(id) {
            return Some(self);
        }
        self.children.iter().find_map(|c| c.find_by_id(id))
    }

    /// All descendants of a class.
    pub fn find_by_class<'a>(&'a self, class: &'a str, out: &mut Vec<&'a KvNode>) {
        if self.class == class {
            out.push(self);
        }
        for c in &self.children {
            c.find_by_class(class, out);
        }
    }
}

/// Evaluate `#:set` substitutions on a value (`{name}` → value? KV
/// uses `$name`? Actually `#:set` defines a Python variable usable as
/// bare identifier in expressions — we just expose the table).
pub fn sets(doc: &KvDoc) -> BTreeMap<String, String> {
    doc.directives
        .iter()
        .filter_map(|d| match d {
            Directive::Set { name, value } => Some((name.clone(), value.clone())),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KV: &str = r#"#:import math sqrt
#:set dp 10

<MyWidget@BoxLayout>:
    orientation: 'vertical'
    spacing: dp
    Button:
        id: ok_btn
        text: 'OK'
        on_press: app.cb()
    canvas:
        Color:
            rgba: 1, 0, 0, 1
        Rectangle:
            pos: self.pos
            size: self.size
"#;

    #[test]
    fn parses_rules_and_directives() {
        let doc = parse(KV).unwrap();
        assert_eq!(doc.directives.len(), 2);
        assert!(
            matches!(&doc.directives[0], Directive::Import { module, member } if module == "math" && member.as_deref() == Some("sqrt"))
        );
        assert_eq!(doc.rules.len(), 1);
        let r = &doc.rules[0];
        assert_eq!(r.header.class, "MyWidget");
        assert_eq!(r.header.base.as_deref(), Some("BoxLayout"));
        assert_eq!(r.root.props["orientation"], "'vertical'");
        assert_eq!(r.root.props["spacing"], "dp");
    }

    #[test]
    fn widget_tree_and_ids() {
        let doc = parse(KV).unwrap();
        let root = &doc.rules[0].root;
        assert_eq!(root.children.len(), 1);
        let btn = &root.children[0];
        assert_eq!(btn.class, "Button");
        assert_eq!(btn.id.as_deref(), Some("ok_btn"));
        assert_eq!(btn.props["on_press"], "app.cb()");
        assert_eq!(root.find_by_id("ok_btn").unwrap().class, "Button");
    }

    #[test]
    fn canvas_instructions() {
        let doc = parse(KV).unwrap();
        let canvas = &doc.rules[0].root.canvas;
        assert_eq!(canvas.len(), 2);
        assert_eq!(canvas[0].name, "Color");
        assert_eq!(canvas[0].props["rgba"], "1, 0, 0, 1");
        assert_eq!(canvas[1].name, "Rectangle");
        assert_eq!(canvas[1].props["pos"], "self.pos");
    }

    #[test]
    fn sets_table() {
        let doc = parse(KV).unwrap();
        let s = sets(&doc);
        assert_eq!(s["dp"], "10");
    }

    #[test]
    fn nested_widgets() {
        let kv = "<Root>:\n    BoxLayout:\n        orientation: 'horizontal'\n        Label:\n            text: 'hi'\n";
        let doc = parse(kv).unwrap();
        let root = &doc.rules[0].root;
        assert_eq!(root.children[0].class, "BoxLayout");
        assert_eq!(root.children[0].children[0].class, "Label");
        assert_eq!(root.children[0].children[0].props["text"], "'hi'");
    }
}
