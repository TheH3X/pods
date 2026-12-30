//! Changes values in a YAML document and leaves the rest of its text, such as comments, as it is.

use std::ops::Range;

use anyhow::Context;
use anyhow::Result;
use anyhow::bail;
use anyhow::ensure;
use saphyr_parser::Event;
use saphyr_parser::Parser;
use saphyr_parser::ScalarStyle;
use serde_yaml::Mapping;
use serde_yaml::Value;

const UNEXPECTED_END: &str = "Unexpected end of the file";

/// Turns `old` into `new` in the document.
///
/// Both are mappings that only need to have the keys of interest. Anything that is the same in both
/// isn't touched. The caller should check the result, because an edit within a YAML anchor also
/// affects the places where it is used.
pub fn edit(text: &str, old: &Mapping, new: &Mapping) -> Result<String> {
    if old == new {
        return Ok(text.to_owned());
    }

    let windows = text.contains("\r\n");
    let text = text.replace("\r\n", "\n");

    let mut editor = Editor {
        text: &text,
        edits: Vec::new(),
    };
    match parse(&text)? {
        Some(root) => ensure!(
            editor.mapping(&root, old, new).is_some(),
            "The file has a structure that can't be edited"
        ),
        None => {
            let separator = if text.is_empty() || text.ends_with('\n') {
                ""
            } else {
                "\n"
            };
            let content = render(&Value::Mapping(new.clone()));
            editor.replace(text.len()..text.len(), format!("{separator}{content}"));
        }
    }

    let text = editor.finish();
    Ok(if windows {
        text.replace('\n', "\r\n")
    } else {
        text
    })
}

/// Sets a top-level key to a string. A new key becomes the first one.
pub fn set_top_level(text: &str, key: &str, value: &str) -> Result<String> {
    let root = parse(text)?.context("The file is empty")?;
    let entries = root.block_entries().context("The file isn't a mapping")?;

    let mut editor = Editor {
        text,
        edits: Vec::new(),
    };
    let string = |text: &str| Value::String(text.to_owned());
    match entries.iter().find(|(name, _)| name.text == key) {
        Some((name, node)) => editor.replace_value(name, node, &string(value))?,
        None => {
            let start = entries.first().context("The file is empty")?.0.range.start;
            let line = entry_lines(&string(key), &string(value), 0);
            editor.replace(start..start, format!("{line}\n"));
        }
    }
    Ok(editor.finish())
}

/// Gives a key of a nested mapping another name.
pub fn rename_key(text: &str, parent: &str, old: &str, new: &str) -> Result<String> {
    let root = parse(text)?.context("The file is empty")?;
    let find = |node: &Node, key: &str| -> Option<(Node, Node)> {
        let entries = node.entries()?;
        entries.iter().find(|(name, _)| name.text == key).cloned()
    };
    let (key, _) = find(&root, parent)
        .and_then(|(_, parent)| find(&parent, old))
        .with_context(|| format!("“{old}” not found"))?;

    let mut editor = Editor {
        text,
        edits: Vec::new(),
    };
    editor.replace(key.range, scalar(&Value::String(new.to_owned())));
    Ok(editor.finish())
}

/// Formats a value as a YAML document in block style.
pub fn render(value: &Value) -> String {
    format!(
        "{}\n",
        block_lines(value, 0).unwrap_or_else(|| scalar(value))
    )
}

#[derive(Debug, Clone)]
struct Node {
    /// Everything from the first to the last character that isn't a space or a comment.
    range: Range<usize>,
    /// The text of a scalar.
    text: String,
    kind: Kind,
}

#[derive(Debug, Clone)]
enum Kind {
    Scalar,
    Alias,
    Sequence {
        flow: bool,
        items: Vec<Node>,
    },
    Mapping {
        flow: bool,
        entries: Vec<(Node, Node)>,
    },
}

impl Node {
    fn entries(&self) -> Option<&[(Node, Node)]> {
        match &self.kind {
            Kind::Mapping { entries, .. } => Some(entries),
            _ => None,
        }
    }

    fn block_entries(&self) -> Option<&[(Node, Node)]> {
        match &self.kind {
            Kind::Mapping {
                flow: false,
                entries,
            } => Some(entries),
            _ => None,
        }
    }

    fn is_flow(&self) -> bool {
        matches!(
            self.kind,
            Kind::Mapping { flow: true, .. } | Kind::Sequence { flow: true, .. }
        )
    }

    fn is_empty(&self) -> bool {
        match &self.kind {
            Kind::Sequence { items, .. } => items.is_empty(),
            Kind::Mapping { entries, .. } => entries.is_empty(),
            _ => false,
        }
    }

    fn is_block(&self) -> bool {
        matches!(
            self.kind,
            Kind::Mapping { flow: false, .. } | Kind::Sequence { flow: false, .. }
        )
    }
}

/// Parses the only document in the text. There is no node if it is empty.
fn parse(text: &str) -> Result<Option<Node>> {
    // The parser counts characters.
    let offsets: Vec<usize> = text
        .char_indices()
        .map(|(offset, _)| offset)
        .chain([text.len()])
        .collect();
    let offset = |index: usize| offsets[index.min(offsets.len() - 1)];

    let mut events = Vec::new();
    for event in Parser::new_from_str(text) {
        let (event, span) = event?;
        let range = offset(span.start.index())..offset(span.end.index());
        match event {
            Event::StreamStart | Event::StreamEnd | Event::DocumentEnd | Event::Nothing => {}
            Event::DocumentStart(_) => {
                ensure!(events.is_empty(), "The file has several YAML documents")
            }
            event => events.push((event, range)),
        }
    }

    let mut events = events.into_iter();
    let root = match events.next() {
        Some(first) => Some(node(text, first, &mut events)?),
        None => None,
    };
    Ok(root.filter(|root| !root.range.is_empty()))
}

fn node<'a>(
    text: &str,
    (event, range): (Event<'a>, Range<usize>),
    events: &mut impl Iterator<Item = (Event<'a>, Range<usize>)>,
) -> Result<Node> {
    Ok(match event {
        Event::Alias(_) => Node {
            range,
            text: String::new(),
            kind: Kind::Alias,
        },
        Event::Scalar(value, style, ..) => {
            let source = &text[range.clone()];
            let len = match style {
                ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => quoted_len(source),
                _ => source.trim_end().len(),
            };
            Node {
                range: range.start..range.start + len,
                text: value.into_owned(),
                kind: Kind::Scalar,
            }
        }
        Event::SequenceStart(..) => {
            let mut items = Vec::new();
            let end = loop {
                match events.next().context(UNEXPECTED_END)? {
                    (Event::SequenceEnd, end) => break end,
                    item => items.push(node(text, item, events)?),
                }
            };
            let flow = !end.is_empty();
            let last = items.last().map_or(range.start, |item| item.range.end);
            Node {
                range: range.start..if flow { end.end } else { last },
                text: String::new(),
                kind: Kind::Sequence { flow, items },
            }
        }
        Event::MappingStart(..) => {
            let mut entries: Vec<(Node, Node)> = Vec::new();
            let end = loop {
                match events.next().context(UNEXPECTED_END)? {
                    (Event::MappingEnd, end) => break end,
                    key => {
                        let key = node(text, key, events)?;
                        let value = events.next().context(UNEXPECTED_END)?;
                        let mut value = node(text, value, events)?;
                        if value.range.is_empty() {
                            // The position that is reported for a missing value isn't reliable.
                            let colon = colon(text, &key).unwrap_or(key.range.end);
                            value.range = colon..colon;
                        }
                        entries.push((key, value));
                    }
                }
            };
            let flow = !end.is_empty();
            let last = entries.last().map_or(range.start, |(_, v)| v.range.end);
            Node {
                range: range.start..if flow { end.end } else { last },
                text: String::new(),
                kind: Kind::Mapping { flow, entries },
            }
        }
        event => bail!("Unexpected {event:?}"),
    })
}

/// The length of a quoted scalar, which may start with an anchor or a tag.
fn quoted_len(source: &str) -> usize {
    let Some(start) = source.find(['"', '\'']) else {
        return source.len();
    };
    let quote = source.as_bytes()[start];
    let bytes = source.as_bytes();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' if quote == b'"' => i += 1,
            b'\'' if quote == b'\'' && bytes.get(i + 1) == Some(&b'\'') => i += 1,
            byte if byte == quote => return i + 1,
            _ => {}
        }
        i += 1;
    }
    source.len()
}

/// The position behind the colon that follows a key.
fn colon(text: &str, key: &Node) -> Option<usize> {
    let rest = &text[key.range.end..];
    let spaces = rest.len() - rest.trim_start_matches(' ').len();
    rest[spaces..]
        .starts_with(':')
        .then_some(key.range.end + spaces + 1)
}

struct Editor<'a> {
    text: &'a str,
    /// Edits of ranges that don't overlap.
    edits: Vec<(Range<usize>, String)>,
}

// The methods that return an option make no edits if they return `None`, which means that the node
// has to be replaced as a whole.
impl Editor<'_> {
    fn finish(mut self) -> String {
        // The sort is stable, so insertions at the same position stay in order.
        self.edits
            .sort_by_key(|(range, _)| (range.start, range.end));

        let mut result = String::new();
        let mut position = 0;
        for (range, replacement) in self.edits {
            result.push_str(&self.text[position..range.start]);
            result.push_str(&replacement);
            position = range.end;
        }
        result.push_str(&self.text[position..]);
        result
    }

    fn replace(&mut self, range: Range<usize>, replacement: String) {
        self.edits.push((range, replacement));
    }

    fn line_start(&self, position: usize) -> usize {
        self.text[..position].rfind('\n').map_or(0, |i| i + 1)
    }

    /// The end of the line, without the line break.
    fn line_end(&self, position: usize) -> usize {
        self.text[position..]
            .find('\n')
            .map_or(self.text.len(), |i| position + i)
    }

    /// The indentation if there is nothing else in front of the position.
    fn indentation(&self, position: usize) -> Option<usize> {
        let before = &self.text[self.line_start(position)..position];
        before
            .bytes()
            .all(|byte| byte == b' ')
            .then_some(before.len())
    }

    /// The number of characters in front of the position.
    fn column(&self, position: usize) -> usize {
        self.text[self.line_start(position)..position]
            .chars()
            .count()
    }

    fn delete_lines(&mut self, range: Range<usize>) {
        let start = self.line_start(range.start);
        let end = (self.line_end(range.end) + 1).min(self.text.len());
        self.replace(start..end, String::new());
    }

    fn insert_lines_after(&mut self, position: usize, lines: String) {
        let end = self.line_end(position);
        self.replace(end..end, format!("\n{lines}"));
    }

    /// Runs the edits of `f`, or undoes them if it returns `None`.
    fn attempt(&mut self, f: impl FnOnce(&mut Self) -> Option<()>) -> Option<()> {
        let len = self.edits.len();
        let result = f(self);
        if result.is_none() {
            self.edits.truncate(len);
        }
        result
    }

    /// Edits the parts of a node that differ.
    fn parts(&mut self, node: &Node, old: &Value, new: &Value) -> Option<()> {
        match (old, new) {
            (Value::Mapping(old), Value::Mapping(new)) => match &node.kind {
                Kind::Sequence { .. } => self.sequence(node, &assignments(old), &assignments(new)),
                _ => self.mapping(node, old, new),
            },
            (Value::Sequence(old), Value::Sequence(new)) => self.sequence(node, old, new),
            _ => None,
        }
    }

    fn mapping(&mut self, node: &Node, old: &Mapping, new: &Mapping) -> Option<()> {
        let entries = node.block_entries()?;
        self.attempt(|this| {
            let mut deleted = Vec::new();

            for (key, old_value) in old {
                let new_value = new.get(key);
                if new_value == Some(old_value) {
                    continue;
                }
                let name = scalar_text(key)?;
                let index = entries.iter().position(|(key, _)| key.text == name)?;
                let (key_node, value_node) = &entries[index];

                match new_value {
                    Some(new_value) => {
                        if this.parts(value_node, old_value, new_value).is_none() {
                            // A sequence in the file may be a mapping here.
                            let new_value = match (&value_node.kind, old_value, new_value) {
                                (Kind::Sequence { .. }, Value::Mapping(_), Value::Mapping(new)) => {
                                    Value::Sequence(assignments(new))
                                }
                                _ => new_value.clone(),
                            };
                            this.replace_value(key_node, value_node, &new_value).ok()?;
                        }
                    }
                    None => {
                        this.indentation(key_node.range.start)?;
                        this.delete_lines(key_node.range.start..value_node.range.end);
                        deleted.push(index);
                    }
                }
            }

            let added: Vec<_> = new
                .iter()
                .filter(|(key, _)| !old.contains_key(key))
                .collect();
            if !added.is_empty() || deleted.len() == entries.len() {
                let last = (0..entries.len()).rfind(|index| !deleted.contains(index))?;
                let (key, value) = &entries[last];
                let indent = this.column(entries[0].0.range.start);
                // Keep to the style if there are blank lines between the entries.
                let blank = last > 0
                    && this.text[entries[last - 1].1.range.end..key.range.start].contains("\n\n");

                for (key, new_value) in added {
                    if entries
                        .iter()
                        .any(|(k, _)| Some(&k.text) == scalar_text(key).as_ref())
                    {
                        return None;
                    }
                    let lines = entry_lines(key, new_value, indent);
                    let separator = if blank { "\n" } else { "" };
                    this.insert_lines_after(value.range.end, format!("{separator}{lines}"));
                }
            }
            Some(())
        })
    }

    /// Replaces the value of a mapping entry.
    fn replace_value(&mut self, key: &Node, node: &Node, value: &Value) -> Result<()> {
        let is_collection = block_lines(value, 0).is_some();
        // There is only one way to write an empty collection, so it doesn't tell the style.
        let is_flow = node.is_flow() && !(node.is_empty() && is_collection);

        if is_flow || (matches!(node.kind, Kind::Scalar) && !is_collection) {
            let text = if is_flow {
                flow(value)?
            } else if self.text[node.range.clone()].starts_with('"') {
                quoted(value)
            } else {
                scalar(value)
            };
            let space = if node.range.is_empty() { " " } else { "" };
            self.replace(node.range.clone(), format!("{space}{text}"));
            return Ok(());
        }

        let colon = colon(self.text, key).context("The key has an unusual notation")?;
        let column = self.column(key.range.start);

        if node.is_block()
            && is_collection
            && let Some(indent) = self.indentation(node.range.start)
            && (indent > column || matches!(value, Value::Sequence(_)))
        {
            // Keep the line of the key, which may have a comment.
            let lines = block_lines(value, indent).unwrap_or_default();
            let end = self.line_end(node.range.end);
            self.replace(self.line_start(node.range.start)..end, lines);
            return Ok(());
        }

        let text = match block_lines(value, column + 2) {
            Some(lines) => format!("\n{lines}"),
            None => format!(" {}", scalar(value)),
        };
        // An empty value ends right after the colon, maybe followed by a comment.
        let end = if node.range.is_empty() && is_collection {
            let line_end = self.line_end(colon);
            self.replace(line_end..line_end, text);
            return Ok(());
        } else if node.is_block() {
            self.line_end(node.range.end)
        } else {
            node.range.end
        };
        self.replace(colon..end, text);
        Ok(())
    }

    fn sequence(&mut self, node: &Node, old: &[Value], new: &[Value]) -> Option<()> {
        let Kind::Sequence { flow: false, items } = &node.kind else {
            return None;
        };
        if items.len() != old.len() || new.is_empty() {
            return None;
        }
        let dashes = items
            .iter()
            .map(|item| {
                let before = self.text[..item.range.start].trim_end();
                before.ends_with('-').then(|| before.len() - 1)
            })
            .collect::<Option<Vec<_>>>()?;
        let indent = self.indentation(*dashes.first()?)?;

        self.attempt(|this| {
            let (mut old_start, mut new_start) = (0, 0);

            for (old_end, new_end) in common(old, new).into_iter().chain([(old.len(), new.len())]) {
                let paired = (old_end - old_start).min(new_end - new_start);

                for i in 0..paired {
                    let (item, old, new) = (
                        &items[old_start + i],
                        &old[old_start + i],
                        &new[new_start + i],
                    );
                    if this.parts(item, old, new).is_some() {
                        continue;
                    }
                    let is_scalar = |value| block_lines(value, 0).is_none();
                    if matches!(item.kind, Kind::Scalar) && is_scalar(new) {
                        let quote = this.text[item.range.clone()].starts_with('"');
                        let text = if quote { quoted(new) } else { scalar(new) };
                        this.replace(item.range.clone(), text);
                    } else {
                        let lines = item_lines(new, indent);
                        this.replace(
                            this.line_start(dashes[old_start + i])..item.range.end,
                            lines,
                        );
                    }
                }

                for i in old_start + paired..old_end {
                    this.delete_lines(dashes[i]..items[i].range.end.max(dashes[i]));
                }

                for value in &new[new_start + paired..new_end] {
                    let lines = item_lines(value, indent);
                    // All items in front are still there if there are more new than old ones.
                    match old_end.checked_sub(1) {
                        Some(previous) => {
                            this.insert_lines_after(items[previous].range.end, lines);
                        }
                        None => {
                            let start = this.line_start(dashes[0]);
                            this.replace(start..start, format!("{lines}\n"));
                        }
                    }
                }

                (old_start, new_start) = (old_end + 1, new_end + 1);
            }
            Some(())
        })
    }
}

/// The indices of a longest common subsequence.
fn common(old: &[Value], new: &[Value]) -> Vec<(usize, usize)> {
    let mut lengths = vec![vec![0; new.len() + 1]; old.len() + 1];
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            lengths[i][j] = if old[i] == new[j] {
                lengths[i + 1][j + 1] + 1
            } else {
                lengths[i + 1][j].max(lengths[i][j + 1])
            };
        }
    }

    let (mut i, mut j) = (0, 0);
    let mut pairs = Vec::new();
    while i < old.len() && j < new.len() {
        if old[i] == new[j] {
            pairs.push((i, j));
            i += 1;
            j += 1;
        } else if lengths[i + 1][j] >= lengths[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    pairs
}

/// A mapping in the `KEY=value` list notation that Compose allows for `environment` and `labels`.
fn assignments(mapping: &Mapping) -> Vec<Value> {
    mapping
        .iter()
        .map(|(key, value)| {
            let key = scalar_text(key).unwrap_or_default();
            Value::String(match scalar_text(value) {
                Some(value) => format!("{key}={value}"),
                None => key,
            })
        })
        .collect()
}

/// The text of a scalar other than null.
fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(value) => Some(value.clone()),
        Value::Bool(value) => Some(value.to_string()),
        Value::Number(value) => Some(value.to_string()),
        _ => None,
    }
}

/// Formats a mapping or a sequence as lines without a final line break, or returns `None` for
/// anything that fits behind a key.
fn block_lines(value: &Value, indent: usize) -> Option<String> {
    let lines: Vec<_> = match value {
        Value::Mapping(mapping) if !mapping.is_empty() => mapping
            .iter()
            .map(|(key, value)| entry_lines(key, value, indent))
            .collect(),
        Value::Sequence(items) if !items.is_empty() => {
            items.iter().map(|item| item_lines(item, indent)).collect()
        }
        _ => return None,
    };
    Some(lines.join("\n"))
}

fn entry_lines(key: &Value, value: &Value, indent: usize) -> String {
    let key = scalar(key);
    match (block_lines(value, indent + 2), value) {
        (Some(lines), _) => format!("{:indent$}{key}:\n{lines}", ""),
        (None, Value::Null) => format!("{:indent$}{key}:", ""),
        (None, _) => format!("{:indent$}{key}: {}", "", scalar(value)),
    }
}

fn item_lines(value: &Value, indent: usize) -> String {
    let content = block_lines(value, indent + 2)
        .map_or_else(|| scalar(value), |lines| lines.trim_start().to_owned());
    format!("{:indent$}- {content}", "")
}

/// Formats a value for a single line.
fn scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Mapping(_) => "{}".to_owned(),
        Value::Sequence(_) => "[]".to_owned(),
        Value::String(text) => {
            let plain = serde_yaml::to_string(value).unwrap_or_default();
            // Older YAML versions read `22:22` as a number and `yes` as a boolean.
            let ambiguous = text.starts_with(|c: char| c.is_ascii_digit())
                || ["y", "n", "yes", "no", "on", "off"].contains(&text.to_lowercase().as_str());
            if plain.trim_end() == text && !ambiguous {
                text.clone()
            } else {
                quoted(value)
            }
        }
        value => scalar_text(value).unwrap_or_default(),
    }
}

/// Like `scalar`, but puts strings in quotes.
fn quoted(value: &Value) -> String {
    match value {
        // JSON strings are valid in YAML.
        Value::String(text) => serde_json::Value::from(text.as_str()).to_string(),
        value => scalar(value),
    }
}

fn flow(value: &Value) -> Result<String> {
    Ok(serde_json::to_string(value)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    const YAML: &str = r#"# The é stack
services:
  # The web server
  web: # really
    image: "nginx:1" # pinned
    ports: # public
      - 80:80 # http
      # Encrypted
      - "443:443" # https
      - target: 53 # dns
        protocol: udp
    environment:
      - TZ=Europe/Berlin # home
      - EMPTY
    command: |
      a
      b

    # Traefik finds the service with these
    labels:
      traefik.enable: "true" # on
      other: x
    networks: [front, back]
    build:

  # The database
  db:
    image: postgres # latest

volumes: # all
  data:
# The end
"#;

    fn mapping(yaml: &str) -> Mapping {
        serde_yaml::from_str(yaml).unwrap()
    }

    /// Edits the web service. `old` and `new` only have the keys that change.
    fn edit_web(old: &str, new: &str) -> String {
        let service = |yaml| mapping(&format!("services: {{ web: {yaml} }}"));
        let text = edit(YAML, &service(old), &service(new)).unwrap();
        serde_yaml::from_str::<Value>(&text).unwrap();
        text
    }

    #[track_caller]
    fn assert_edit(old: &str, new: &str, from: &str, to: &str) {
        assert!(YAML.contains(from));
        assert_eq!(edit_web(old, new), YAML.replacen(from, to, 1));
    }

    #[test]
    fn test_scalars() {
        assert_edit(
            "{ image: 'nginx:1' }",
            "{ image: 'nginx:2' }",
            "\"nginx:1\" #",
            "\"nginx:2\" #",
        );
        assert_edit(
            "{ command: \"a\\nb\\n\" }",
            "{ command: 'yes' }",
            "|\n      a\n      b\n",
            "\"yes\"\n",
        );
        assert_edit("{ build: null }", "{ build: . }", "build:", "build: .");
        assert_edit(
            "{ build: null }",
            "{ build: { context: a } }",
            "build:",
            "build:\n      context: a",
        );
    }

    #[test]
    fn test_sequences() {
        let old = "{ ports: ['80:80', '443:443', { target: 53, protocol: udp }] }";
        assert_edit(
            old,
            "{ ports: ['81:80', '443:443', { target: 54, protocol: udp }, '9:9'] }",
            r#"- 80:80 # http
      # Encrypted
      - "443:443" # https
      - target: 53 # dns
        protocol: udp"#,
            r#"- "81:80" # http
      # Encrypted
      - "443:443" # https
      - target: 54 # dns
        protocol: udp
      - "9:9""#,
        );
        assert_edit(
            old,
            "{ ports: ['1:1', '80:80', { target: 53, protocol: udp }] }",
            "      - 80:80 # http\n      # Encrypted\n      - \"443:443\" # https\n",
            "      - \"1:1\"\n      - 80:80 # http\n      # Encrypted\n",
        );
        assert_edit(
            "{ networks: [front, back] }",
            "{ networks: [front] }",
            "[front, back]",
            "[\"front\"]",
        );
    }

    #[test]
    fn test_mappings() {
        // A mapping that is a list in the file.
        assert_edit(
            "{ environment: { TZ: Europe/Berlin, EMPTY: null } }",
            "{ environment: { TZ: UTC, EMPTY: null, A: 1 } }",
            "TZ=Europe/Berlin # home\n      - EMPTY\n",
            "TZ=UTC # home\n      - EMPTY\n      - A=1\n",
        );
        assert_edit(
            "{ labels: { traefik.enable: 'true', other: x } }",
            "{ labels: { traefik.enable: 'false', rule: 'Host(`a`)' } }",
            "\"true\" # on\n      other: x\n",
            "\"false\" # on\n      rule: Host(`a`)\n",
        );
        assert_edit(
            "{ labels: { traefik.enable: 'true', other: x } }",
            "{}",
            "    labels:\n      traefik.enable: \"true\" # on\n      other: x\n",
            "",
        );
        assert_edit(
            "{}",
            "{ restart: always, dns: [a] }",
            "    build:\n",
            "    build:\n    restart: always\n    dns:\n      - a\n",
        );
    }

    #[test]
    fn test_services() {
        let old = mapping("services: { web: 1, db: 2 }");

        let text = edit(YAML, &old, &mapping("services: { db: 2 }")).unwrap();
        assert!(text.starts_with(
            "# The é stack\nservices:\n  # The web server\n\n  # The database\n  db:\n"
        ));

        let new = mapping("services: { web: 1, db: 2, new: { image: a } }");
        assert_eq!(
            edit(YAML, &old, &new).unwrap(),
            YAML.replace(
                "postgres # latest\n",
                "postgres # latest\n\n  new:\n    image: a\n"
            )
        );

        let text = edit(YAML, &old, &mapping("services: {}")).unwrap();
        assert!(text.contains("services: {}\n\nvolumes: # all\n"));
    }

    #[test]
    fn test_whole_file() {
        let new = mapping("{ include: [a], services: {} }");
        assert_eq!(
            edit("", &Mapping::new(), &new).unwrap(),
            "include:\n  - a\nservices: {}\n"
        );
        assert_eq!(
            edit("a: 1\r\nb: 2", &mapping("a: 1"), &mapping("{ a: 2, c: x }")).unwrap(),
            "a: 2\r\nb: 2\r\nc: x"
        );
        assert!(edit("a: 1\n---\na: 2\n", &mapping("a: 1"), &mapping("a: 2")).is_err());
        assert!(edit("[a]", &Mapping::new(), &mapping("a: 2")).is_err());
    }

    #[test]
    fn test_keys() {
        assert_eq!(
            set_top_level("# A\nservices: {}\n", "name", "x").unwrap(),
            "# A\nname: x\nservices: {}\n"
        );
        assert_eq!(
            set_top_level("services: {}\nname: a # b\n", "name", "x").unwrap(),
            "services: {}\nname: x # b\n"
        );
        assert_eq!(
            rename_key(YAML, "services", "web", "www").unwrap(),
            YAML.replace("  web: #", "  www: #")
        );
        assert!(rename_key(YAML, "services", "nope", "www").is_err());
    }
}
