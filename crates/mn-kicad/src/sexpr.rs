//! A small, forgiving S-expression parser for KiCad files.

use crate::Error;

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Atom(String),
    Str(String),
    List(Vec<Node>),
}

impl Node {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Node::Atom(s) | Node::Str(s) => Some(s),
            Node::List(_) => None,
        }
    }
    /// Children of a list; empty for atoms.
    pub fn list(&self) -> &[Node] {
        match self {
            Node::List(v) => v,
            _ => &[],
        }
    }
    /// First element of a list when it is an atom: `(at 1 2)` -> `at`.
    pub fn head(&self) -> Option<&str> {
        match self {
            Node::List(v) => match v.first() {
                Some(Node::Atom(s)) => Some(s),
                _ => None,
            },
            _ => None,
        }
    }
    /// First child list with the given head.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.list().iter().find(|n| n.head() == Some(name))
    }
    pub fn find_all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.list().iter().filter(move |n| n.head() == Some(name))
    }
    /// String/atom at position `i` of a list (0 is the head).
    pub fn str_at(&self, i: usize) -> Option<&str> {
        self.list().get(i).and_then(Node::as_str)
    }
    pub fn num_at(&self, i: usize) -> Option<f64> {
        self.str_at(i).and_then(|s| s.parse().ok())
    }
}

/// Deepest list nesting accepted.
pub const MAX_DEPTH: usize = 256;

pub fn parse(src: &str) -> Result<Node, Error> {
    let b = src.as_bytes();
    let mut i = 0;
    let mut stack: Vec<Vec<Node>> = Vec::new();
    let mut root: Option<Node> = None;
    while i < b.len() {
        match b[i] {
            c if c.is_ascii_whitespace() => i += 1,
            b'(' => {
                // Real KiCad files nest ~10-20 deep. Without a cap, a hostile
                // file 100k deep parses fine but overflows the stack when the
                // tree is dropped or walked recursively (found by fuzzing).
                if stack.len() >= MAX_DEPTH {
                    return Err(Error::Syntax(i, "nested too deeply"));
                }
                stack.push(Vec::new());
                i += 1;
            }
            b')' => {
                let done = Node::List(stack.pop().ok_or(Error::Syntax(i, "unbalanced ')'"))?);
                match stack.last_mut() {
                    Some(parent) => parent.push(done),
                    None => {
                        if root.is_none() {
                            root = Some(done);
                        }
                    }
                }
                i += 1;
            }
            b'"' => {
                let start = i;
                i += 1;
                let mut buf = Vec::new();
                loop {
                    let c = *b.get(i).ok_or(Error::Syntax(start, "unterminated string"))?;
                    i += 1;
                    match c {
                        b'"' => break,
                        b'\\' => {
                            let e = *b.get(i).ok_or(Error::Syntax(start, "unterminated string"))?;
                            i += 1;
                            buf.push(match e {
                                b'n' => b'\n',
                                b't' => b'\t',
                                b'r' => b'\r',
                                o => o,
                            });
                        }
                        c => buf.push(c),
                    }
                }
                let n = Node::Str(String::from_utf8_lossy(&buf).into_owned());
                stack.last_mut().ok_or(Error::Syntax(start, "text outside a list"))?.push(n);
            }
            _ => {
                let start = i;
                while i < b.len() && !b[i].is_ascii_whitespace() && !matches!(b[i], b'(' | b')' | b'"') {
                    i += 1;
                }
                let n = Node::Atom(String::from_utf8_lossy(&b[start..i]).into_owned());
                stack.last_mut().ok_or(Error::Syntax(start, "text outside a list"))?.push(n);
            }
        }
    }
    if !stack.is_empty() {
        return Err(Error::Syntax(b.len(), "unbalanced '('"));
    }
    root.ok_or(Error::Syntax(0, "empty file"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nested_lists_and_numbers() {
        let n = parse("(a (b 1 -2.5e1) (c))").unwrap();
        assert_eq!(n.head(), Some("a"));
        assert_eq!(n.find("b").unwrap().num_at(2), Some(-25.0));
        assert!(n.find("c").unwrap().list().len() == 1);
    }

    #[test]
    fn quoted_strings_with_escapes() {
        let n = parse(r#"(p "a \"q\" (not a list) \\ \n end" x)"#).unwrap();
        assert_eq!(n.str_at(1), Some("a \"q\" (not a list) \\ \n end"));
        assert_eq!(n.str_at(2), Some("x"));
    }

    #[test]
    fn unicode_and_empty_string() {
        let n = parse("(p \"Ω µF\" \"\")").unwrap();
        assert_eq!(n.str_at(1), Some("Ω µF"));
        assert_eq!(n.str_at(2), Some(""));
    }

    #[test]
    fn errors() {
        assert!(parse("(a (b)").is_err());
        assert!(parse("(a))").is_err());
        assert!(parse("(a \"x)").is_err());
        assert!(parse("   ").is_err());
    }

    #[test]
    fn find_all_filters_by_head() {
        let n = parse("(r (x 1) (y 2) (x 3))").unwrap();
        assert_eq!(n.find_all("x").count(), 2);
    }
}
