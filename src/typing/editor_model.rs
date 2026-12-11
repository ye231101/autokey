//! A model of the window AutoKey types into, for tests: a plain text field, or a code editor
//! that – like Sublime Text and VS Code – indents new lines, closes brackets, quotes and tags,
//! suggests words and re-indents closing brackets by itself. Replaying a plan in it shows what
//! would end up in that editor.
//!
//! The behaviours follow the editors' own rules where they matter here: Sublime Text's default
//! key bindings ("Add Line in Braces", closing `</` tags, stepping over any closing bracket),
//! VS Code's TypeScript language configuration (a closing bracket is re-indented like the
//! nearest line above that opens or closes a block) and its smart Home and Tab keys.

use super::planner::{Action, Plan};

/// What the editor does by itself.
#[derive(Clone, Copy, Debug)]
pub struct Behavior {
    pub name: &'static str,
    /// Enter keeps the indentation of the line.
    pub keep_indent: bool,
    /// One step of indentation, added by Enter after an opening bracket ("" = never). Tab types
    /// it (a tab when empty).
    pub indent_step: &'static str,
    /// Bracket pairs that Enter splits onto three lines when the cursor is between them, the
    /// closing bracket on a line of its own.
    pub split_pairs: &'static str,
    /// Typing an opening bracket or quote adds the closing one after the cursor.
    pub auto_close: bool,
    /// Typing a closing character steps over the same character after the cursor: any such
    /// character (Sublime Text), or only one the editor added while the cursor stayed (VS Code).
    pub step_over_any: bool,
    /// Brackets and quotes typed over a selection wrap it.
    pub surround: bool,
    /// While a word is typed a list of suggestions is open, and Enter or Tab picks one instead
    /// of breaking the line (in the worst case changing nothing else). Deleting a selection
    /// right after a word opens the list again, as in VS Code.
    pub suggestions: bool,
    /// Typing `/**` adds ` */`, and Enter in such a comment starts the new line with ` * `.
    pub doc_comments: bool,
    /// A closing bracket typed first on a line gets the indentation VS Code gives it, in steps
    /// of this many columns (0 = never).
    pub reindent_closers: usize,
    /// The same for the `>` of a closing tag first on a line, by VS Code's rules for HTML.
    pub reindent_closing_tags: bool,
    /// Tab on a blank line jumps to the indentation the editor finds right, and Tab with whole
    /// lines selected indents them.
    pub smart_tab: bool,
    /// Typing `/` after `<` completes the closing tag.
    pub close_tag_on_slash: bool,
    /// Typing the `>` of an opening tag adds its closing tag after the cursor.
    pub close_tag_on_gt: bool,
}

impl Behavior {
    /// A plain text field, such as Notepad.
    pub const TEXT_FIELD: Self = Self {
        name: "text field",
        keep_indent: false,
        indent_step: "",
        split_pairs: "",
        auto_close: false,
        step_over_any: false,
        surround: false,
        suggestions: false,
        doc_comments: false,
        reindent_closers: 0,
        reindent_closing_tags: false,
        smart_tab: false,
        close_tag_on_slash: false,
        close_tag_on_gt: false,
    };

    /// Sublime Text editing plain text, as in the report that led to code editor mode.
    pub const SUBLIME_TEXT_PLAIN: Self = Self {
        name: "Sublime Text, plain text",
        keep_indent: true,
        split_pairs: "{}",
        auto_close: true,
        step_over_any: true,
        surround: true,
        ..Self::TEXT_FIELD
    };

    /// Sublime Text editing TypeScript with JSX: indents with tabs, suggests words, completes
    /// closing tags.
    pub const SUBLIME_TEXT_TSX: Self = Self {
        name: "Sublime Text, TSX",
        indent_step: "\t",
        split_pairs: "{}[]()",
        suggestions: true,
        doc_comments: true,
        smart_tab: true,
        close_tag_on_slash: true,
        ..Self::SUBLIME_TEXT_PLAIN
    };

    /// VS Code editing TypeScript with JSX, indenting by 4 spaces: code indented by 2 spaces
    /// gets some closing brackets re-indented.
    pub const VS_CODE_TSX: Self = Self {
        name: "VS Code, TSX",
        keep_indent: true,
        indent_step: "    ",
        split_pairs: "{}[]()",
        auto_close: true,
        step_over_any: false,
        surround: true,
        suggestions: true,
        doc_comments: true,
        reindent_closers: 4,
        reindent_closing_tags: false,
        smart_tab: true,
        close_tag_on_slash: false,
        close_tag_on_gt: true,
    };

    /// VS Code editing HTML, which also completes closing tags on `</` and re-indents lines that
    /// start with one: HTML indented by 2 spaces gets `</body>` moved to the start of the line.
    pub const VS_CODE_HTML: Self =
        Self { name: "VS Code, HTML", close_tag_on_slash: true, reindent_closing_tags: true, ..Self::VS_CODE_TSX };

    /// VS Code indenting with tabs, as for Go.
    pub const VS_CODE_TABS: Self = Self { name: "VS Code, tabs", indent_step: "\t", ..Self::VS_CODE_TSX };
}

/// What ends up in an editor with `behavior` when `plan` is typed into it.
pub fn replay(plan: &Plan, behavior: Behavior) -> String {
    let mut editor = Editor::new(behavior);
    for step in &plan.steps {
        editor.press(step.action);
    }
    editor.text()
}

/// (line, column)
type Pos = (usize, usize);

pub struct Editor {
    behavior: Behavior,
    /// The text, line by line. A character is marked while the editor treats it as one it added
    /// itself, which typing the same character steps over.
    lines: Vec<Vec<(char, bool)>>,
    /// The selection reaches from `anchor` to the cursor.
    cursor: Pos,
    anchor: Pos,
    /// A list of suggestions is open.
    suggesting: bool,
}

impl Editor {
    pub fn new(behavior: Behavior) -> Self {
        Self { behavior, lines: vec![Vec::new()], cursor: (0, 0), anchor: (0, 0), suggesting: false }
    }

    pub fn text(&self) -> String {
        (0..self.lines.len()).map(|l| self.line(l)).collect::<Vec<_>>().join("\n")
    }

    pub fn press(&mut self, action: Action) {
        match action {
            Action::Char(c) => self.type_char(c),
            Action::Enter => self.enter(),
            Action::Tab => self.tab(),
            Action::Backspace => self.backspace(),
            Action::Left => self.arrow(false),
            Action::Right => self.arrow(true),
            Action::SelectToLineStart => self.select_to_line_start(),
            Action::SelectToLineEnd => {
                self.cursor.1 = self.lines[self.cursor.0].len();
                self.suggesting = false;
            }
        }
    }

    fn line(&self, l: usize) -> String {
        self.lines[l].iter().map(|&(c, _)| c).collect()
    }

    fn text_before_cursor(&self) -> String {
        let (l, col) = self.cursor;
        self.lines[l][..col].iter().map(|&(c, _)| c).collect()
    }

    /// The whole text up to the cursor, all lines above included.
    fn text_up_to_cursor(&self) -> String {
        let lines: String = (0..self.cursor.0).map(|l| self.line(l) + "\n").collect();
        lines + &self.text_before_cursor()
    }

    fn char_before_cursor(&self) -> Option<char> {
        let (l, col) = self.cursor;
        col.checked_sub(1).map(|k| self.lines[l][k].0)
    }

    fn has_selection(&self) -> bool {
        self.cursor != self.anchor
    }

    fn selection(&self) -> (Pos, Pos) {
        (self.cursor.min(self.anchor), self.cursor.max(self.anchor))
    }

    fn move_to(&mut self, pos: Pos) {
        self.cursor = pos;
        self.anchor = pos;
    }

    fn delete_selection(&mut self) {
        let (start, end) = self.selection();
        if start.0 == end.0 {
            self.lines[start.0].drain(start.1..end.1);
        } else {
            let tail = self.lines[end.0].split_off(end.1);
            self.lines[start.0].truncate(start.1);
            self.lines[start.0].extend(tail);
            self.lines.drain(start.0 + 1..=end.0);
        }
        self.move_to(start);
    }

    /// Inserts `text` (without line breaks) at the cursor, and moves the cursor past it unless
    /// the text goes after the cursor.
    fn insert(&mut self, text: &str, added: bool, after_cursor: bool) {
        let (l, col) = self.cursor;
        self.lines[l].splice(col..col, text.chars().map(|c| (c, added)));
        if !after_cursor {
            self.move_to((l, col + text.chars().count()));
        }
    }

    /// VS Code stops treating the characters it added as its own once the cursor leaves them.
    fn forget_added(&mut self) {
        for cell in self.lines.iter_mut().flatten() {
            cell.1 = false;
        }
    }

    fn type_char(&mut self, c: char) {
        let b = self.behavior;
        let replacing = self.has_selection();
        if replacing
            && b.surround
            && let Some(close) = wrapping(c)
        {
            let (start, end) = self.selection();
            self.lines[end.0].insert(end.1, (close, false));
            self.lines[start.0].insert(start.1, (c, false));
            self.move_to((end.0, end.1 + 1 + usize::from(start.0 == end.0)));
            return;
        }
        self.delete_selection();
        self.suggesting = b.suggestions && is_word(c);
        let (l, col) = self.cursor;
        let next = self.lines[l].get(col).copied();
        let steps_over = next.is_some_and(|(n, added)| n == c && (b.step_over_any || added));
        if !replacing && matches!(c, ')' | ']' | '}' | '"' | '\'' | '`') && steps_over {
            self.lines[l][col].1 = false;
            self.move_to((l, col + 1));
            return;
        }
        if b.close_tag_on_slash && c == '/' && self.char_before_cursor() == Some('<') {
            let completion = self.open_tag().map_or_else(|| "/".to_owned(), |name| format!("/{name}>"));
            self.insert(&completion, false, false);
            return;
        }
        let prev = self.char_before_cursor();
        self.insert(&c.to_string(), false, false);
        if b.auto_close
            && !replacing
            && let Some(close) = closing(c)
            && closes_between(c, prev, next.map(|(n, _)| n))
        {
            self.insert(&close.to_string(), true, true);
        }
        if b.doc_comments && c == '*' && self.text_before_cursor().ends_with("/**") {
            self.insert(" */", false, true);
        }
        if b.close_tag_on_gt
            && c == '>'
            && let Some(name) = self.tag_just_opened()
        {
            self.insert(&format!("</{name}>"), false, true);
        }
        if (b.reindent_closers > 0 && matches!(c, '}' | ']' | ')')) || (b.reindent_closing_tags && c == '>') {
            self.reindent_on_type();
        }
    }

    fn enter(&mut self) {
        let b = self.behavior;
        if self.suggesting {
            // Enter picks the suggestion instead of breaking the line.
            self.suggesting = false;
            return;
        }
        self.delete_selection();
        self.forget_added();
        let (l, col) = self.cursor;
        let rest = self.lines[l].split_off(col);
        let before = self.line(l);
        let after: String = rest.iter().map(|&(c, _)| c).collect();
        let indent = if b.keep_indent { leading_whitespace(&before) } else { String::new() };
        let opener = before.trim_end().chars().last().filter(|c| matches!(c, '{' | '[' | '('));
        let mut new_indent = indent.clone();
        if opener.is_some() {
            new_indent.push_str(b.indent_step);
        }
        let comment = before.trim_start();
        if b.doc_comments && !comment.contains("*/") {
            if comment.starts_with("/**") {
                new_indent.push_str(" * ");
            } else if comment == "*" || comment.starts_with("* ") {
                new_indent.push_str("* ");
            }
        }
        let split = opener
            .and_then(closing)
            .is_some_and(|close| b.split_pairs.contains(close) && after.trim_start().starts_with(close));
        let mut new_line: Vec<(char, bool)> = new_indent.chars().map(|c| (c, false)).collect();
        let cursor = (l + 1, new_line.len());
        if split {
            let closing_line = format!("{indent}{}", after.trim_start());
            self.lines.insert(l + 1, new_line);
            self.lines.insert(l + 2, closing_line.chars().map(|c| (c, false)).collect());
        } else {
            new_line.extend(rest);
            self.lines.insert(l + 1, new_line);
        }
        self.move_to(cursor);
    }

    fn tab(&mut self) {
        let b = self.behavior;
        if self.suggesting {
            // Tab picks the suggestion.
            self.suggesting = false;
            return;
        }
        let step = if b.indent_step.is_empty() { "\t" } else { b.indent_step };
        if self.has_selection() {
            let (start, end) = self.selection();
            let whole_lines = start.0 != end.0 || (start.1 == 0 && end.1 == self.lines[end.0].len());
            if b.smart_tab && whole_lines {
                for line in &mut self.lines[start.0..=end.0] {
                    line.splice(0..0, step.chars().map(|c| (c, false)));
                }
                let n = step.chars().count();
                self.cursor.1 += n;
                self.anchor.1 += n;
                return;
            }
            self.delete_selection();
        } else if b.smart_tab && self.line(self.cursor.0).trim().is_empty() {
            let l = self.cursor.0;
            let good = Some(self.good_indent(l)).filter(|g| !g.is_empty()).unwrap_or_else(|| step.to_owned());
            if !self.line(l).starts_with(&good) {
                self.lines[l] = good.chars().map(|c| (c, false)).collect();
                self.move_to((l, self.lines[l].len()));
                return;
            }
        }
        self.insert(step, false, false);
    }

    fn backspace(&mut self) {
        let b = self.behavior;
        if self.has_selection() {
            self.delete_selection();
            self.suggesting = b.suggestions && self.char_before_cursor().is_some_and(is_word);
            return;
        }
        let (l, col) = self.cursor;
        if col == 0 {
            if l > 0 {
                let line = self.lines.remove(l);
                let len = self.lines[l - 1].len();
                self.lines[l - 1].extend(line);
                self.move_to((l - 1, len));
            }
            self.suggesting = false;
            return;
        }
        let prev = self.lines[l][col - 1].0;
        // Deleting an opening bracket or quote also deletes the closing one the editor added.
        let pair =
            self.lines[l].get(col).is_some_and(|&(n, added)| closing(prev) == Some(n) && (b.step_over_any || added));
        if b.auto_close && pair {
            self.lines[l].remove(col);
        }
        self.lines[l].remove(col - 1);
        self.move_to((l, col - 1));
        self.suggesting = self.suggesting && self.char_before_cursor().is_some_and(is_word);
    }

    fn arrow(&mut self, right: bool) {
        let (l, col) = self.cursor;
        let pos = if self.has_selection() {
            let (start, end) = self.selection();
            if right { end } else { start }
        } else if right {
            if col < self.lines[l].len() {
                (l, col + 1)
            } else if l + 1 < self.lines.len() {
                (l + 1, 0)
            } else {
                (l, col)
            }
        } else if col > 0 {
            (l, col - 1)
        } else if l > 0 {
            (l - 1, self.lines[l - 1].len())
        } else {
            (l, col)
        };
        self.move_to(pos);
        self.suggesting = false;
        self.forget_added();
    }

    /// Shift+Home: to the first character after the indentation, or from there to the start of
    /// the line (VS Code's rule; a blank line counts as having no indentation).
    fn select_to_line_start(&mut self) {
        let (l, col) = self.cursor;
        let first = self.lines[l].iter().position(|&(c, _)| !c.is_whitespace()).unwrap_or(0);
        self.cursor.1 = if col == first { 0 } else { first };
        self.suggesting = false;
    }

    /// VS Code re-indents a line the moment the character just typed makes it start with a
    /// closing bracket (or closing tag): it then matches the language's "decrease indent" rule.
    fn reindent_on_type(&mut self) {
        let (l, col) = self.cursor;
        let line = self.line(l);
        let without: String = line.chars().enumerate().filter(|&(k, _)| k != col - 1).map(|(_, c)| c).collect();
        if self.decreases(&without) || !self.decreases(&line) {
            return;
        }
        let indent = self.closer_indent(l);
        let old = leading_whitespace(&line).chars().count();
        self.lines[l].splice(..old, indent.chars().map(|c| (c, false)));
        self.move_to((l, col - old + indent.chars().count()));
    }

    /// The language's rule for a line that indents the next one.
    fn increases(&self, line: &str) -> bool {
        opens_block(line) || (self.behavior.reindent_closing_tags && opens_element(line))
    }

    /// The language's rule for a line that is indented one step less.
    fn decreases(&self, line: &str) -> bool {
        starts_with_closing_bracket(line) || (self.behavior.reindent_closing_tags && starts_with_closing_tag(line))
    }

    /// The indentation VS Code gives a line that starts with a closing bracket or tag: that of
    /// the nearest line above which opens a block, or one step less than the nearest one which
    /// closes a block, whichever comes first – not necessarily the matching bracket's line.
    fn closer_indent(&self, l: usize) -> String {
        for k in (0..l).rev() {
            let text = self.line(k);
            if self.increases(&text) {
                return leading_whitespace(&text);
            }
            if self.decreases(&text) {
                let b = self.behavior;
                return outdent(&leading_whitespace(&text), b.reindent_closers, b.indent_step);
            }
        }
        String::new()
    }

    /// VS Code's indentation for a blank line: that of the line above, one step more after a
    /// line that opens a block.
    fn good_indent(&self, l: usize) -> String {
        let Some(above) = (0..l).rev().map(|k| self.line(k)).find(|text| !text.trim().is_empty()) else {
            return String::new();
        };
        let mut indent = leading_whitespace(&above);
        if opens_block(&above) {
            indent.push_str(self.behavior.indent_step);
        }
        indent
    }

    /// The innermost element that is open before the cursor ("" for a fragment `<>`).
    fn open_tag(&self) -> Option<String> {
        let (l, col) = self.cursor;
        let mut text: Vec<char> = Vec::new();
        for line in &self.lines[..l] {
            text.extend(line.iter().map(|&(c, _)| c));
            text.push('\n');
        }
        text.extend(self.lines[l][..col].iter().map(|&(c, _)| c));
        let mut open: Vec<String> = Vec::new();
        let mut i = 0;
        while i < text.len() {
            let closing = text.get(i + 1) == Some(&'/');
            let start = i + 1 + usize::from(closing);
            let name: String = text[start.min(text.len())..].iter().take_while(|&&c| is_tag_name(c)).collect();
            let is_tag = text[i] == '<' && (closing || !name.is_empty() || text.get(start) == Some(&'>'));
            let end = text[start.min(text.len())..].iter().position(|&c| c == '>').map(|p| start + p);
            match end {
                Some(end) if is_tag => {
                    if closing {
                        if let Some(k) = open.iter().rposition(|n| *n == name) {
                            open.truncate(k);
                        }
                    } else if text[end - 1] != '/' {
                        open.push(name);
                    }
                    i = end + 1;
                }
                _ => i += 1,
            }
        }
        open.pop()
    }

    /// The name of the element whose opening tag the `>` just typed ends ("" for `<>`).
    fn tag_just_opened(&self) -> Option<String> {
        let before: Vec<char> = self.text_before_cursor().chars().collect();
        let gt = before.len() - 1;
        if gt > 0 && before[gt - 1] == '=' {
            return None; // an arrow function's "=>"
        }
        let lt = before[..gt].iter().rposition(|&c| c == '<')?;
        let inner = &before[lt + 1..gt];
        match inner.first() {
            None => Some(String::new()),
            Some(first) if first.is_alphabetic() && inner.last() != Some(&'/') && !inner.contains(&'>') => {
                Some(inner.iter().take_while(|&&c| is_tag_name(c)).collect())
            }
            _ => None,
        }
    }
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn is_tag_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '-' | '.' | ':' | '_')
}

fn closing(c: char) -> Option<char> {
    match c {
        '(' => Some(')'),
        '[' => Some(']'),
        '{' => Some('}'),
        '"' | '\'' | '`' => Some(c),
        _ => None,
    }
}

/// The closing character an editor wraps a selection with when `c` is typed over it.
fn wrapping(c: char) -> Option<char> {
    closing(c).or((c == '<').then_some('>'))
}

/// Whether an editor closes the bracket or quote `c` typed between `prev` and `next`: only in
/// front of a space, the end of the line or a closing character, and a quote not right after a
/// word or the same quote.
fn closes_between(c: char, prev: Option<char>, next: Option<char>) -> bool {
    let free = next
        .is_none_or(|n| n.is_whitespace() || matches!(n, ')' | ']' | '}' | ';' | ':' | '.' | ',' | '=' | '>' | '`'));
    let quote = matches!(c, '"' | '\'' | '`');
    free && !(quote && prev.is_some_and(|p| is_word(p) || p == c))
}

fn leading_whitespace(line: &str) -> String {
    line.chars().take_while(|&c| c == ' ' || c == '\t').collect()
}

/// VS Code's TypeScript rule for a line that indents the next one: it ends inside a bracket.
fn opens_block(line: &str) -> bool {
    [('{', '}'), ('(', ')'), ('[', ']')]
        .iter()
        .any(|&(open, close)| line.rfind(open).is_some_and(|i| !line[i..].contains(close)))
}

/// VS Code's TypeScript rule for a line that is indented one step less.
fn starts_with_closing_bracket(line: &str) -> bool {
    line.trim_start().starts_with(['}', ']', ')'])
}

/// VS Code's HTML rule for a line that indents the next one: it opens an element that it does
/// not close again – not a void element such as `<br>` (nor `<html>`), nor a self-closing one.
fn opens_element(line: &str) -> bool {
    const UNINDENTED: [&str; 17] = [
        "area", "base", "br", "col", "frame", "hr", "html", "img", "input", "keygen", "link", "menuitem", "meta",
        "param", "source", "track", "wbr",
    ];
    line.match_indices('<').any(|(i, _)| {
        let rest = &line[i + 1..];
        let name: String = rest.chars().take_while(|&c| c.is_ascii_alphanumeric() || "-_.".contains(c)).collect();
        let after_name = &rest[name.len()..];
        if name.is_empty() || UNINDENTED.contains(&name.as_str()) || !after_name.starts_with([' ', '\t', '>']) {
            return false;
        }
        after_name
            .find('>')
            .is_some_and(|gt| !after_name[..gt].ends_with('/') && !after_name[gt + 1..].contains(&format!("</{name}>")))
    })
}

/// VS Code's HTML rule for a line that is indented one step less: it starts with a closing tag
/// (other than `</html>`).
fn starts_with_closing_tag(line: &str) -> bool {
    line.trim_start().strip_prefix("</").is_some_and(|rest| {
        let name_len = rest.chars().take_while(|&c| c.is_ascii_alphanumeric() || "-_.".contains(c)).count();
        name_len > 0 && !rest.starts_with("html") && rest[name_len..].contains('>')
    })
}

/// `indent` one step less, in steps of `size` columns.
fn outdent(indent: &str, size: usize, step: &str) -> String {
    let width: usize = indent.chars().map(|c| if c == '\t' { size } else { 1 }).sum();
    let target = width.saturating_sub(1) / size * size;
    if step == "\t" { "\t".repeat(target / size) } else { " ".repeat(target) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::typing::planner::{CodeEditor, PlanOptions, build_plan, normalize};
    use crate::typing::profile::TypingProfile;
    use crate::typing::rng::Rng;

    /// The code from the report: TypeScript with JSX, indented by 2 spaces.
    const TSX: &str = r#"const inlineLink =
  "font-semibold text-foreground underline decoration-line underline-offset-4 transition-colors hover:text-accent-ink";

const faqs: { question: string; answer: ReactNode }[] = [
  {
    question: "Who can apply?",
    answer:
      "Our open roles are for candidates based in the United States only. We can't consider applications from outside the US.",
  },
  {
    question: "How do I apply?",
    answer: (
      <>
        <Link href={careerHref()} className={inlineLink}>
          Start an application
        </Link>
        , choose a role, and enter your name and email.
      </>
    ),
  },
  {
    question: "What happens after I apply?",
    answer:
      "You go straight into a private chat with our hiring team, where you can ask questions and share your résumé. If your experience matches the role, we'll set up a short intro call.",
  },
];"#;

    /// Doc comments, nested brackets, template strings, a blank line and a final line break.
    const JAVASCRIPT: &str = r#"/**
 * Adds two numbers.
 * @param {number} a
 */
export function add(a, b) {
  return a + b;
}

const items = list.map((item) => ({
  id: item.id,
  label: `${item.name} (${item.count})`,
  tags: [
    "new",
    ["nested", { deep: [1, 2] }],
  ],
}));
"#;

    const PYTHON: &str = r#"def greet(names):
    """Say hello to everyone."""
    for name in names:
        if name:
            print(f"Hello, {name}!")
        else:
            print('Hello, stranger!')

    return {
        "count": len(names),
    }"#;

    const HTML: &str = r#"<!DOCTYPE html>
<html>
  <body>
    <ul class="list">
      <li><a href="/">Home</a></li>
      <li>About</li>
    </ul>
  </body>
</html>"#;

    const GO: &str = "func main() {\n\tfor i := 0; i < 3; i++ {\n\t\tfmt.Println(\"tick\", i)\n\t}\n}\n";

    /// Editors indenting with spaces, and editors indenting with tabs (where typing a tab can
    /// give a tab).
    const SPACES: [Behavior; 5] = [
        Behavior::TEXT_FIELD,
        Behavior::SUBLIME_TEXT_PLAIN,
        Behavior::SUBLIME_TEXT_TSX,
        Behavior::VS_CODE_TSX,
        Behavior::VS_CODE_HTML,
    ];
    const TABS: [Behavior; 4] =
        [Behavior::TEXT_FIELD, Behavior::SUBLIME_TEXT_PLAIN, Behavior::SUBLIME_TEXT_TSX, Behavior::VS_CODE_TABS];

    fn robotic() -> TypingProfile {
        TypingProfile { humanize: false, wpm: 150.0, ..TypingProfile::default() }
    }

    /// Uneven typing with lots of typos, all of them corrected.
    fn sloppy() -> TypingProfile {
        TypingProfile {
            humanize: true,
            wpm: 90.0,
            variation: 0.8,
            typo_rate: 0.12,
            correct_typos: true,
            pauses: 1.0,
            rhythm: 1.0,
        }
    }

    fn mode(code_editor: CodeEditor) -> PlanOptions {
        PlanOptions { code_editor }
    }

    /// Types `text` in exact code editor mode into each of `editors`.
    fn assert_types_exactly(text: &str, editors: &[Behavior]) {
        let expected: String = normalize(text).into_iter().collect();
        for &editor in editors {
            let plan = build_plan(text, &robotic(), mode(CodeEditor::Exact), &mut Rng::seeded(0));
            assert_eq!(replay(&plan, editor), expected, "{}, robotic", editor.name);
            for seed in 0..40 {
                let plan = build_plan(text, &sloppy(), mode(CodeEditor::Exact), &mut Rng::seeded(seed));
                assert_eq!(replay(&plan, editor), expected, "{}, seed {seed}", editor.name);
            }
        }
    }

    #[test]
    fn the_reported_code_comes_out_exactly() {
        assert_types_exactly(TSX, &SPACES);
    }

    #[test]
    fn javascript_comes_out_exactly() {
        assert_types_exactly(JAVASCRIPT, &SPACES);
    }

    #[test]
    fn python_comes_out_exactly() {
        assert_types_exactly(PYTHON, &SPACES);
    }

    #[test]
    fn html_comes_out_exactly() {
        assert_types_exactly(HTML, &SPACES);
    }

    #[test]
    fn code_indented_with_tabs_comes_out_exactly() {
        assert_types_exactly(GO, &TABS);
    }

    /// What a viewer sees in exact mode. Whenever the editor redraws – after each burst of keys
    /// – the text up to the cursor is just the code typed so far: no placeholder, no selection,
    /// no indentation still to be typed or fixed. (Typing as it is shows the same.)
    #[test]
    fn exact_mode_shows_nothing_but_the_typing() {
        let steady = TypingProfile { typo_rate: 0.0, ..sloppy() };
        let cases: [(&str, &[Behavior]); 5] =
            [(TSX, &SPACES), (JAVASCRIPT, &SPACES), (PYTHON, &SPACES), (HTML, &SPACES), (GO, &TABS)];
        for (text, editors) in cases {
            let source = normalize(text);
            for &behavior in editors {
                for (profile, seed) in [(&robotic(), 0), (&steady, 1), (&steady, 2)] {
                    let plan = build_plan(text, profile, mode(CodeEditor::Exact), &mut Rng::seeded(seed));
                    let mut editor = Editor::new(behavior);
                    for (k, step) in plan.steps.iter().enumerate() {
                        editor.press(step.action);
                        if plan.steps.get(k + 1).is_some_and(|next| next.chained) {
                            continue; // the burst goes on, and the editor only shows its outcome
                        }
                        let context = format!("{}, seed {seed}, step {k}", behavior.name);
                        assert!(!editor.has_selection(), "{context}: something is selected");
                        let typed: String = source[..step.progress as usize].iter().collect();
                        assert_eq!(editor.text_up_to_cursor(), typed, "{context}");
                    }
                }
            }
        }
    }

    /// Exact mode's editing keys never go out on their own and take no time. The keystrokes a
    /// viewer can tell apart are one per character of the code, except for the indentation that
    /// comes with each line break.
    #[test]
    fn editing_keys_go_out_in_bursts_with_typing_keys() {
        let editing =
            |a| matches!(a, Action::Left | Action::Right | Action::SelectToLineStart | Action::SelectToLineEnd);
        let is_indent = |c: char| c == ' ' || c == '\t';
        for text in [TSX, JAVASCRIPT, PYTHON, HTML, GO] {
            let plan = build_plan(text, &robotic(), mode(CodeEditor::Exact), &mut Rng::seeded(0));
            for (k, step) in plan.steps.iter().enumerate() {
                assert!(step.chained || !editing(step.action), "step {k} goes out on its own: {:?}", step.action);
                if step.chained {
                    assert!(step.delay == 0.0 && step.hold == 0.0 && plan.steps[k - 1].hold == 0.0, "step {k}");
                }
            }
            let source = normalize(text);
            let indent_after_line_breaks = (0..source.len())
                .filter(|&i| {
                    is_indent(source[i])
                        && source[..i]
                            .iter()
                            .rposition(|&c| c == '\n')
                            .is_some_and(|n| source[n + 1..i].iter().all(|&c| is_indent(c)))
                })
                .count();
            let separate = plan.steps.iter().filter(|s| !s.chained).count();
            assert_eq!(separate, source.len() - indent_after_line_breaks);
        }
    }

    #[test]
    fn uncorrected_typos_stay_but_editors_add_nothing() {
        let profile = TypingProfile { correct_typos: false, ..sloppy() };
        for text in [TSX, HTML] {
            for seed in 0..20 {
                let plan = build_plan(text, &profile, mode(CodeEditor::Exact), &mut Rng::seeded(seed));
                // In a plain text field everything typed stays before the cursor, typos too.
                let mut field = Editor::new(Behavior::TEXT_FIELD);
                for (k, step) in plan.steps.iter().enumerate() {
                    field.press(step.action);
                    if !plan.steps.get(k + 1).is_some_and(|next| next.chained) {
                        assert!(!field.has_selection(), "seed {seed}, step {k}: something is selected");
                        assert_eq!(field.text_up_to_cursor(), field.text(), "seed {seed}, step {k}");
                    }
                }
                let typed = field.text();
                assert_ne!(typed, text, "seed {seed} made no typos");
                for editor in SPACES {
                    assert_eq!(replay(&plan, editor), typed, "{}, seed {seed}", editor.name);
                }
            }
        }
    }

    #[test]
    fn typing_code_as_it_is_garbles_it_in_code_editors() {
        // As reported: Sublime Text kept the brackets it had closed by itself (the last line
        // ended up as "}]") and indented lines its own way.
        let plan = build_plan(TSX, &robotic(), mode(CodeEditor::SkipIndentation), &mut Rng::seeded(0));
        let typed = replay(&plan, Behavior::SUBLIME_TEXT_PLAIN);
        assert!(typed.ends_with("}]"), "{typed}");
        for code_editor in [CodeEditor::Off, CodeEditor::SkipIndentation] {
            let plan = build_plan(TSX, &robotic(), mode(code_editor), &mut Rng::seeded(0));
            for editor in [Behavior::SUBLIME_TEXT_PLAIN, Behavior::SUBLIME_TEXT_TSX, Behavior::VS_CODE_TSX] {
                assert_ne!(replay(&plan, editor), TSX, "{}, {code_editor:?}", editor.name);
            }
        }
    }

    #[test]
    fn closing_brackets_are_reindented_like_vs_code_does() {
        let mut editor = Editor::new(Behavior::VS_CODE_TSX);
        editor.lines = ["const faqs = [", "  {", "    answer: (", "      <></>", "    ),", ""]
            .iter()
            .map(|line| line.chars().map(|c| (c, false)).collect())
            .collect();
        editor.move_to((5, 0));
        editor.press(Action::Char('}'));
        // Below a line that closes a block VS Code goes one step (4 columns) back from it, which
        // misses the "{" indented by 2.
        assert_eq!(editor.line(5), "}");
        editor.lines[5].clear();
        editor.lines[4] = "      1".chars().map(|c| (c, false)).collect();
        editor.move_to((5, 0));
        editor.press(Action::Char(')'));
        // Otherwise it lines up with the nearest line above that opens a block.
        assert_eq!(editor.line(5), "    )");
    }

    #[test]
    fn closing_tags_are_reindented_like_vs_code_does_in_html() {
        let mut editor = Editor::new(Behavior::VS_CODE_HTML);
        let lines = ["<html>", "  <body>", "    <ul>", "      <li>About</li>", "    </ul", ""];
        editor.lines = lines.iter().map(|line| line.chars().map(|c| (c, false)).collect()).collect();
        editor.move_to((4, 8));
        editor.press(Action::Char('>'));
        // It lines up with the nearest line above that opens an element...
        assert_eq!(editor.line(4), "    </ul>");
        editor.lines[5] = "  </body".chars().map(|c| (c, false)).collect();
        editor.move_to((5, 8));
        editor.press(Action::Char('>'));
        // ...or goes one step (4 columns) back from the nearest one that closes one.
        assert_eq!(editor.line(5), "</body>");
        assert_eq!(editor.cursor, (5, 7));
    }
}
