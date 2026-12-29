//! HTML → render-block transform.
//!
//! # Tokenizer, not DOM
//!
//! Drives `html5ever` **tokenizer** directly, never builds a tree. Safety
//! decision, not performance.
//!
//! `RcDom` is tree of `Rc`s; dropping is *recursive*: 10 000 nested `<div>`s
//! overflow stack in destructor, on cleanup path, hardest to attribute (§9.2).
//! Flat token stream → flat [`Document`]: nothing recursive to build *or* drop.
//!
//! # Allowlist by construction
//!
//! §9.2: allowlist, never blocklist. Recognised elements map to [`BlockKind`]
//! variants or inline styles; rest falls to `Disposition::Flatten` (drop tag,
//! keep text). No passthrough: unknown element renders as its text only.
//!
//! Small set `Skip`ped subtree-and-all (`<script>`, `<style>`, `<iframe>`,
//! ...): their *text* isn't content. Players (`<video>`, `<audio>`,
//! `<iframe>` of a known kind) leave a link to what they play.
//!
//! # Every loop bounded
//!
//! Input truncated before parsing, not after (§9.2). Depth, block count,
//! cumulative text, list indent, quote depth all capped; hitting one records a
//! [`Truncation`] so UI says article incomplete.

use html5ever::tokenizer::states::RawKind;
use html5ever::tokenizer::{
    BufferQueue, Tag, TagKind, Token, TokenSink, TokenSinkResult, Tokenizer, TokenizerOpts,
    TokenizerResult,
};
use tendril::StrTendril;
use url::Url;

use crate::content::block::{
    BlockKind, Document, MediaFetch, Medium, RenderBlock, Span, SpanStyle, TableCell, Truncation,
};
use crate::content::url::{MediaDecision, MediaPolicy, MediaUrl};

/// Resource caps for transform. Each exists because input is written by
/// strangers (§9).
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Applied to input string *before* tokenizing.
    pub max_input_bytes: usize,
    /// Max element nesting. Beyond it, start tags open no new structure;
    /// content flattens into enclosing block.
    pub max_depth: usize,
    /// Maximum blocks in the output document.
    pub max_blocks: usize,
    /// Maximum cumulative text bytes across all blocks.
    pub max_text_bytes: usize,
    /// Maximum `<blockquote>` nesting reflected in `quote_depth`.
    pub max_quote_depth: u8,
    /// Maximum list nesting reflected in `indent`.
    pub max_list_indent: u8,
    /// Max rows in one table.
    ///
    /// Table = SINGLE block, so `max_blocks` doesn't bound it: half a million
    /// empty `<td>`s built 80 MB reporting one block.
    pub max_table_rows: usize,
    /// Maximum cells in one table row.
    pub max_table_cells_per_row: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_input_bytes: 2 * 1024 * 1024,
            max_depth: 128,
            max_blocks: 4096,
            max_text_bytes: 1024 * 1024,
            max_quote_depth: 8,
            max_list_indent: 8,
            max_table_rows: 512,
            max_table_cells_per_row: 64,
        }
    }
}

/// Everything the transform needs besides the markup itself.
#[derive(Debug, Clone)]
pub struct TransformContext {
    /// The article's own URL, used to resolve relative `src`/`href`.
    pub base_url: Option<Url>,
    /// What to do about remote media (§9.3).
    pub media: MediaPolicy,
    /// The resource caps the transform enforces.
    pub limits: Limits,
}

impl TransformContext {
    /// Privacy-preserving default for an instance.
    #[must_use]
    pub fn new(instance: Url) -> Self {
        Self {
            base_url: None,
            media: MediaPolicy::default_for(instance),
            limits: Limits::default(),
        }
    }
}

/// Transform article HTML into flat block list.
///
/// **Infallible by design.** §9.5: malformed response = handled error, not
/// crash; honest handling of unparseable markup = empty or partial document,
/// not an `Err` someone unwraps. Unparsed parts absent; cuts recorded in
/// [`Document::truncated`].
#[must_use]
pub fn transform(html: &str, ctx: &TransformContext) -> Document {
    let (input, pre_truncated) = if html.len() > ctx.limits.max_input_bytes {
        (
            clamp_to_char_boundary(html, ctx.limits.max_input_bytes),
            Some(Truncation::InputTooLarge),
        )
    } else {
        (html, None)
    };

    drive(input, ctx, pre_truncated).finish()
}

fn drive(input: &str, ctx: &TransformContext, pre_truncated: Option<Truncation>) -> Builder {
    let mut builder = Builder::new(ctx.clone());
    builder.truncated = pre_truncated;

    let mut queue = BufferQueue::default();
    queue.push_back(StrTendril::from(input));

    let mut tok = Tokenizer::new(
        builder,
        TokenizerOpts {
            exact_errors: false,
            ..TokenizerOpts::default()
        },
    );

    let fed = tok.feed(&mut queue);
    debug_assert!(
        matches!(fed, TokenizerResult::Done),
        "the sink never asks for script handling"
    );
    tok.end();

    tok.sink
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Disposition {
    /// Drop the element and everything inside it.
    Skip,
    /// Drop tag, keep contents. Default for anything unrecognised.
    Flatten,
    /// Recognised structure.
    Block(BlockTag),
    /// Recognised inline styling.
    Inline(InlineTag),
    /// Recognised void element.
    Void(VoidTag),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BlockTag {
    Paragraph,
    Heading(u8),
    List { ordered: bool },
    ListItem,
    Quote,
    Pre,
    Table,
    TableRow,
    TableCell { header: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineTag {
    Bold,
    Italic,
    Code,
    Strike,
    Superscript,
    Subscript,
    Anchor,
    Quotation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VoidTag {
    Break,
    Rule,
    Image,
}

fn classify(name: &str) -> Disposition {
    match name {
        "script" | "style" | "noscript" | "iframe" | "object" | "embed" | "applet" | "svg"
        | "annotation" | "annotation-xml" | "template" | "form" | "button" | "input" | "select"
        | "option" | "textarea" | "canvas" | "map" | "area" | "audio" | "video" | "source"
        | "track" | "param" | "head" | "meta" | "link" | "title" | "base" => Disposition::Skip,

        "p" => Disposition::Block(BlockTag::Paragraph),
        "h1" => Disposition::Block(BlockTag::Heading(1)),
        "h2" => Disposition::Block(BlockTag::Heading(2)),
        "h3" => Disposition::Block(BlockTag::Heading(3)),
        "h4" => Disposition::Block(BlockTag::Heading(4)),
        "h5" => Disposition::Block(BlockTag::Heading(5)),
        "h6" => Disposition::Block(BlockTag::Heading(6)),
        "ul" | "menu" => Disposition::Block(BlockTag::List { ordered: false }),
        "ol" => Disposition::Block(BlockTag::List { ordered: true }),
        "li" => Disposition::Block(BlockTag::ListItem),
        "blockquote" => Disposition::Block(BlockTag::Quote),
        "pre" => Disposition::Block(BlockTag::Pre),
        "table" => Disposition::Block(BlockTag::Table),
        "tr" => Disposition::Block(BlockTag::TableRow),
        "td" => Disposition::Block(BlockTag::TableCell { header: false }),
        "th" => Disposition::Block(BlockTag::TableCell { header: true }),

        "div" | "section" | "article" | "aside" | "main" | "header" | "footer" | "nav"
        | "figure" | "figcaption" | "dl" | "dt" | "dd" | "address" | "fieldset" | "details"
        | "summary" | "hgroup" | "thead" | "tbody" | "tfoot" | "caption" | "colgroup" | "col" => {
            Disposition::Block(BlockTag::Paragraph)
        }

        "b" | "strong" => Disposition::Inline(InlineTag::Bold),
        "i" | "em" | "cite" | "dfn" | "var" => Disposition::Inline(InlineTag::Italic),
        "code" | "kbd" | "samp" | "tt" => Disposition::Inline(InlineTag::Code),
        "s" | "del" | "strike" => Disposition::Inline(InlineTag::Strike),
        "sup" => Disposition::Inline(InlineTag::Superscript),
        "sub" => Disposition::Inline(InlineTag::Subscript),
        "a" => Disposition::Inline(InlineTag::Anchor),
        "q" => Disposition::Inline(InlineTag::Quotation),

        "br" => Disposition::Void(VoidTag::Break),
        "hr" => Disposition::Void(VoidTag::Rule),
        "img" => Disposition::Void(VoidTag::Image),

        _ => Disposition::Flatten,
    }
}

#[derive(Debug)]
struct OpenElement {
    name: String,
    disposition: Disposition,
    saved_style: Option<SpanStyle>,
    #[allow(clippy::option_option)]
    saved_link: Option<Option<MediaUrl>>,
    children: usize,
    closes_bracket: bool,
}

#[derive(Debug, Clone, Copy)]
struct ListState {
    ordered: bool,
    counter: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pending {
    Paragraph,
    Heading(u8),
    ListItem {
        ordered: bool,
        number: Option<u32>,
        continued: bool,
        indent: u8,
    },
}

struct Builder {
    ctx: TransformContext,
    blocks: Vec<RenderBlock>,
    truncated: Option<Truncation>,

    open: Vec<OpenElement>,
    skip_from: Option<usize>,

    spans: Vec<Span>,
    style: SpanStyle,
    link: Option<MediaUrl>,
    pending: Pending,

    quote_depth: u8,
    lists: Vec<ListState>,

    pre_depth: u32,
    pre_text: String,
    pre_language: Option<String>,

    tables: Vec<TableBuild>,
    held_blocks: usize,

    awaits_source: Option<Medium>,

    formula: Option<Formula>,
    echo: Option<Echo>,

    text_bytes: usize,
    peak_open: usize,
    text_committed: usize,
}

#[derive(Debug, Default)]
struct Formula {
    glyphs: Vec<char>,
    maybe_pictures: Vec<char>,
    after_function_name: Option<SpanStyle>,
}

impl Formula {
    fn is_too_long(&self) -> bool {
        self.glyphs.len().saturating_add(self.maybe_pictures.len()) > LONGEST_ECHO
    }
}

#[derive(Debug)]
struct Echo {
    left: Vec<char>,
    maybe_pictures: Vec<char>,
    held: String,
}

const LONGEST_ECHO: usize = 1000;
const FUNCTION_APPLICATION: char = '\u{2061}';

fn is_bracket(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '[' | ']' | '{' | '}' | '|' | '\u{2016}' | '\u{2223}' | '\u{2225}' | '\u{2308}'
            ..='\u{230b}' | '\u{27e8}' | '\u{27e9}'
    )
}

fn is_overlay(c: char) -> bool {
    matches!(
        c,
        '\u{300}'..='\u{36f}'
            | '\u{20d0}'..='\u{20ff}'
            | '\u{239b}'..='\u{23b3}'
            | '\u{e000}'..='\u{f8ff}'
    )
}

fn is_invisible(c: char) -> bool {
    matches!(c, '\u{200b}'..='\u{200d}' | '\u{2060}'..='\u{2064}' | '\u{feff}')
}

#[derive(Debug)]
struct TableBuild {
    rows: Vec<Vec<CellBuild>>,
    current_row: Option<Vec<CellBuild>>,
    outer_lists: Vec<ListState>,
    outer_pending: Pending,
}

#[derive(Debug)]
struct CellBuild {
    header: bool,
    blocks: Vec<RenderBlock>,
}

impl TableBuild {
    fn is_layout(&self) -> bool {
        let one_filled = |row: &Vec<CellBuild>| {
            row.iter()
                .filter(|cell| !cell.blocks.is_empty())
                .nth(1)
                .is_none()
        };
        self.rows.iter().all(one_filled)
            || self
                .rows
                .iter()
                .flatten()
                .flat_map(|cell| &cell.blocks)
                .any(|block| !matches!(block.kind, BlockKind::Paragraph { .. }))
    }
}

fn held_blocks(row: &[CellBuild]) -> usize {
    row.iter().map(|cell| cell.blocks.len()).sum()
}

fn join_paragraphs(blocks: Vec<RenderBlock>) -> Vec<Span> {
    let mut joined: Vec<Span> = Vec::new();
    for block in blocks {
        if let BlockKind::Paragraph { spans } = block.kind {
            if !joined.is_empty() {
                joined.push(Span::plain(" "));
            }
            joined.extend(spans.into_iter().map(|span| Span {
                text: span.text.replace('\n', " "),
                ..span
            }));
        }
    }
    joined
}

impl Builder {
    fn new(ctx: TransformContext) -> Self {
        Self {
            ctx,
            blocks: Vec::new(),
            truncated: None,
            open: Vec::new(),
            skip_from: None,
            spans: Vec::new(),
            style: SpanStyle::default(),
            link: None,
            pending: Pending::Paragraph,
            quote_depth: 0,
            lists: Vec::new(),
            pre_depth: 0,
            pre_text: String::new(),
            pre_language: None,
            tables: Vec::new(),
            held_blocks: 0,
            awaits_source: None,
            formula: None,
            echo: None,
            text_bytes: 0,
            peak_open: 0,
            text_committed: 0,
        }
    }

    fn finish(mut self) -> Document {
        self.end_echo();
        self.flush();
        while !self.tables.is_empty() {
            self.close_table();
        }
        Document {
            blocks: self.blocks,
            truncated: self.truncated,
        }
    }

    fn at_capacity(&self) -> bool {
        self.blocks.len() >= self.ctx.limits.max_blocks
            || self.text_bytes >= self.ctx.limits.max_text_bytes
    }

    fn record_truncation(&mut self, why: Truncation) {
        if self.truncated.is_none() {
            self.truncated = Some(why);
        }
    }

    fn push_block(&mut self, kind: BlockKind) {
        if self.text_bytes >= self.ctx.limits.max_text_bytes {
            self.record_truncation(Truncation::TooMuchText);
            if self.text_bytes == self.text_committed {
                return;
            }
        }
        self.text_committed = self.text_bytes;
        self.place(RenderBlock::quoted(kind, self.quote_depth));
    }

    fn place(&mut self, block: RenderBlock) {
        let limits = self.ctx.limits;
        let held_cap = limits
            .max_table_rows
            .saturating_mul(limits.max_table_cells_per_row);
        let cell = self
            .tables
            .iter_mut()
            .rev()
            .find_map(|table| table.current_row.as_mut()?.last_mut());
        let (blocks, full) = if let Some(cell) = cell {
            let full = self.held_blocks >= held_cap;
            if !full {
                self.held_blocks = self.held_blocks.saturating_add(1);
            }
            (&mut cell.blocks, full)
        } else {
            let full = self.blocks.len() >= limits.max_blocks;
            (&mut self.blocks, full)
        };
        if full {
            self.record_truncation(Truncation::TooManyBlocks);
        } else {
            blocks.push(block);
        }
    }

    fn flush(&mut self) {
        let spans = std::mem::take(&mut self.spans);
        let spans = trim_spans(spans);
        if spans.is_empty() {
            return;
        }

        let kind = match self.pending {
            Pending::Paragraph => BlockKind::Paragraph { spans },
            Pending::Heading(level) => BlockKind::Heading { level, spans },
            Pending::ListItem {
                ordered,
                number,
                continued,
                indent,
            } => BlockKind::ListItem {
                ordered,
                number,
                continued,
                indent,
                spans,
            },
        };
        self.push_block(kind);
        self.pending = self.default_pending();
    }

    fn default_pending(&self) -> Pending {
        if self.lists.is_empty() {
            Pending::Paragraph
        } else {
            match self.lists.last() {
                Some(list) => Pending::ListItem {
                    ordered: list.ordered,
                    number: None,
                    continued: true,
                    indent: self.list_indent(),
                },
                None => Pending::Paragraph,
            }
        }
    }

    fn list_indent(&self) -> u8 {
        let depth = self.lists.len().saturating_sub(1);
        u8::try_from(depth)
            .unwrap_or(u8::MAX)
            .min(self.ctx.limits.max_list_indent)
    }

    fn push_text(&mut self, text: &str) {
        if self.skip_from.is_some() {
            return;
        }

        if self.pre_depth > 0 {
            let budget = self
                .ctx
                .limits
                .max_text_bytes
                .saturating_sub(self.text_bytes);
            if budget == 0 {
                self.record_truncation(Truncation::TooMuchText);
                return;
            }
            let taken = clamp_to_char_boundary(text, budget);
            self.pre_text.push_str(taken);
            self.text_bytes = self.text_bytes.saturating_add(taken.len());
            return;
        }

        let collapsed = collapse_whitespace(text);
        if collapsed.is_empty() {
            return;
        }
        let trailing_space = match self.spans.last() {
            Some(prev) => prev.text.ends_with([' ', '\n']),
            None => true,
        };
        let collapsed = if trailing_space && collapsed.starts_with(' ') {
            collapsed.trim_start().to_owned()
        } else {
            collapsed
        };
        if collapsed.is_empty() {
            return;
        }

        let budget = self
            .ctx
            .limits
            .max_text_bytes
            .saturating_sub(self.text_bytes);
        if budget == 0 {
            self.record_truncation(Truncation::TooMuchText);
            return;
        }
        let taken = clamp_to_char_boundary(&collapsed, budget).to_owned();
        self.text_bytes = self.text_bytes.saturating_add(taken.len());

        match self.spans.last_mut() {
            Some(prev) if prev.style == self.style && prev.link == self.link => {
                prev.text.push_str(&taken);
            }
            _ => self.spans.push(Span {
                text: taken,
                style: self.style,
                link: self.link.clone(),
            }),
        }
    }

    fn push_break(&mut self) {
        if self.pre_depth > 0 {
            self.pre_text.push('\n');
        } else if !self.spans.is_empty() {
            self.spans.push(Span {
                text: "\n".to_owned(),
                style: self.style,
                link: self.link.clone(),
            });
        }
    }

    fn text_token(&mut self, text: &str) {
        if self.skip_from.is_some() {
            return;
        }
        if self.formula.is_some() {
            self.formula_token(text);
            return;
        }
        let rest = self.without_echo(text);
        self.push_text(rest);
    }

    fn formula_token(&mut self, text: &str) {
        let Some(formula) = self.formula.as_mut() else {
            return;
        };
        let shown: String = text.chars().filter(|c| !is_invisible(*c)).collect();
        let (parent, token) = match self.open.as_slice() {
            [.., parent, token] => (parent.name.as_str(), token.name.as_str()),
            _ => ("", ""),
        };
        let shown = match token {
            "mtext" | "ms" => shown.as_str(),
            _ => shown.trim(),
        };
        let stretches = token == "mo" && matches!(parent, "mover" | "munder" | "munderover");
        for c in shown.chars() {
            if c.is_whitespace() || is_overlay(c) || formula.is_too_long() {
                continue;
            }
            if stretches || is_bracket(c) {
                formula.maybe_pictures.push(c);
            } else {
                formula.glyphs.push(c);
            }
        }

        let after_name = formula.after_function_name == Some(self.style);
        if text.contains(FUNCTION_APPLICATION) {
            formula.after_function_name = Some(self.style);
        } else if after_name && !shown.is_empty() {
            formula.after_function_name = None;
        }
        let is_name = token == "mi" && shown.chars().nth(1).is_some();
        let on_the_line = !self.style.superscript && !self.style.subscript;
        let runs_together = shown.starts_with(char::is_alphanumeric)
            && self.spans.last().is_some_and(|before| {
                before.text.ends_with(char::is_alphanumeric)
                    && (after_name || is_name && (on_the_line || before.style == self.style))
            });
        if runs_together {
            self.push_text(" ");
        }
        self.push_text(shown);
    }

    fn without_echo<'t>(&mut self, text: &'t str) -> &'t str {
        let Some(echo) = self.echo.as_mut() else {
            return text;
        };
        for (at, c) in text.char_indices() {
            let no_sign = is_invisible(c) || is_overlay(c);
            let in_formula = echo.left.iter().position(|&left| left == c);
            let maybe_picture = echo.maybe_pictures.iter().position(|&sign| sign == c);
            if let Some(known) = in_formula {
                echo.left.swap_remove(known);
            } else if let Some(known) = maybe_picture {
                echo.maybe_pictures.swap_remove(known);
            } else if echo.left.is_empty() && !no_sign {
                self.echo = None;
                return text.get(at..).unwrap_or_default();
            } else if !no_sign && (echo.held.is_empty() || !c.is_whitespace()) {
                self.end_echo();
                return text.get(at..).unwrap_or_default();
            }
            echo.held.push(c);
        }
        ""
    }

    fn end_echo(&mut self) {
        if let Some(echo) = self.echo.take() {
            if !echo.left.is_empty() {
                self.push_text(&echo.held);
            }
        }
    }

    fn formula_part(&mut self, name: &str) -> bool {
        let Some(parent) = self.open.last_mut() else {
            return false;
        };
        let nth = parent.children;
        parent.children = parent.children.saturating_add(1);
        match (parent.name.as_str(), nth) {
            ("msup" | "mover", 1) | ("msubsup" | "munderover", 2) => {
                self.style.superscript = true;
            }
            ("msub" | "munder" | "msubsup" | "munderover", 1) => self.style.subscript = true,
            ("mfrac", 1) => self.push_text("/"),
            ("mroot", 1) => {
                self.push_text(")");
                self.style.superscript = true;
                self.push_text("1/");
            }
            ("mtr", 1..) => self.push_text(" "),
            ("mtable", 1..) => self.push_break(),
            _ => {}
        }
        let bracket = match name {
            "msqrt" => {
                self.push_text("\u{221a}");
                true
            }
            "mroot" => {
                self.push_text("(");
                false
            }
            "mrow" => self.open.last().is_some_and(|parent| {
                parent.name == "mfrac" || parent.name == "mroot" && parent.children == 2
            }),
            _ => false,
        };
        if bracket {
            self.push_text("(");
        }
        bracket
    }

    fn close_row(&mut self) {
        let max_rows = self.ctx.limits.max_table_rows;
        let Some(table) = self.tables.last_mut() else {
            return;
        };
        let Some(row) = table.current_row.take().filter(|row| !row.is_empty()) else {
            return;
        };
        if table.rows.len() < max_rows {
            table.rows.push(row);
        } else {
            self.held_blocks = self.held_blocks.saturating_sub(held_blocks(&row));
            self.record_truncation(Truncation::TooManyBlocks);
        }
    }

    fn close_table(&mut self) {
        self.close_row();
        let Some(table) = self.tables.pop() else {
            return;
        };
        let held: usize = table.rows.iter().map(|row| held_blocks(row)).sum();
        self.held_blocks = self.held_blocks.saturating_sub(held);
        if table.is_layout() {
            for block in table
                .rows
                .into_iter()
                .flatten()
                .flat_map(|cell| cell.blocks)
            {
                self.place(block);
            }
        } else {
            let rows = table
                .rows
                .into_iter()
                .filter(|row| held_blocks(row) > 0)
                .map(|row| {
                    row.into_iter()
                        .map(|cell| TableCell {
                            spans: join_paragraphs(cell.blocks),
                            header: cell.header,
                        })
                        .collect()
                })
                .collect();
            self.place(RenderBlock::quoted(
                BlockKind::Table { rows },
                self.quote_depth,
            ));
        }
        self.lists = table.outer_lists;
        self.pending = table.outer_pending;
    }

    fn start_tag(&mut self, tag: &Tag) -> TokenSinkResult<()> {
        let name = tag.name.as_ref().to_ascii_lowercase();
        let disposition = classify(&name);
        let childless = is_void(&name) || tag.self_closing;
        if !matches!(disposition, Disposition::Flatten) {
            self.end_echo();
        }

        if self.skip_from.is_some() {
            if name == "source" {
                self.source_tag(tag);
            }
            if !childless && self.open.len() < self.ctx.limits.max_depth {
                self.peak_open = self.peak_open.max(self.open.len().saturating_add(1));
                self.open.push(OpenElement {
                    name,
                    disposition: Disposition::Skip,
                    saved_style: None,
                    saved_link: None,
                    children: 0,
                    closes_bracket: false,
                });
            }
            return TokenSinkResult::Continue;
        }

        if matches!(disposition, Disposition::Skip) {
            if self.formula.is_none() {
                self.flush();
            }
            self.player_tag(&name, tag);
            if childless {
                return TokenSinkResult::Continue;
            }
            self.skip_from = Some(self.open.len());
            let raw = raw_text_kind(&name);
            self.peak_open = self.peak_open.max(self.open.len().saturating_add(1));
            self.open.push(OpenElement {
                name,
                disposition: Disposition::Skip,
                saved_style: None,
                saved_link: None,
                children: 0,
                closes_bracket: false,
            });
            return raw;
        }

        if self.open.len() >= self.ctx.limits.max_depth {
            self.record_truncation(Truncation::TooDeep);
            return TokenSinkResult::Continue;
        }

        if let Disposition::Void(void) = disposition {
            self.void_element(void, tag);
            return TokenSinkResult::Continue;
        }

        let mut saved_style = None;
        let mut saved_link = None;
        let mut closes_bracket = false;
        if name == "math" && !childless {
            self.formula = Some(Formula::default());
        } else if self.formula.is_some() {
            saved_style = Some(self.style);
            closes_bracket = self.formula_part(if childless { "" } else { &name });
        }

        match disposition {
            Disposition::Skip | Disposition::Void(_) => unreachable_disposition(),
            Disposition::Flatten => {}
            Disposition::Inline(inline) => {
                saved_style = Some(self.style);
                match inline {
                    InlineTag::Bold => self.style.bold = true,
                    InlineTag::Italic => self.style.italic = true,
                    InlineTag::Code => self.style.code = true,
                    InlineTag::Strike => self.style.strike = true,
                    InlineTag::Superscript => self.style.superscript = true,
                    InlineTag::Subscript => self.style.subscript = true,
                    InlineTag::Anchor => {
                        saved_link = Some(self.link.clone());
                        self.link =
                            non_empty_attr(tag, "href").and_then(|href| self.resolve(&href));
                    }
                    InlineTag::Quotation => self.push_text("\u{201c}"),
                }
            }
            Disposition::Block(block) => self.start_block(block, tag),
        }

        if !childless {
            self.peak_open = self.peak_open.max(self.open.len().saturating_add(1));
            self.open.push(OpenElement {
                name,
                disposition,
                saved_style,
                saved_link,
                children: 0,
                closes_bracket,
            });
        } else if let Some(style) = saved_style {
            self.style = style;
            if let Some(link) = saved_link {
                self.link = link;
            }
        }

        TokenSinkResult::Continue
    }

    fn player_tag(&mut self, name: &str, tag: &Tag) {
        let src = non_empty_attr(tag, "src").and_then(|src| self.resolve(&src));
        self.awaits_source = None;
        let (src, medium) = match (name, src) {
            ("iframe", Some(src)) => {
                let page = src.watch_page();
                let Some(medium) = embedded_medium(&page) else {
                    return;
                };
                (page, medium)
            }
            ("video", Some(src)) => (src, Medium::Video),
            ("audio", Some(src)) => (src, Medium::Audio),
            ("video", None) => {
                self.awaits_source = Some(Medium::Video);
                return;
            }
            ("audio", None) => {
                self.awaits_source = Some(Medium::Audio);
                return;
            }
            _ => return,
        };
        self.push_block(BlockKind::Media {
            src,
            medium,
            size: 0,
        });
    }

    fn source_tag(&mut self, tag: &Tag) {
        let Some(medium) = self.awaits_source else {
            return;
        };
        if let Some(src) = non_empty_attr(tag, "src").and_then(|src| self.resolve(&src)) {
            self.awaits_source = None;
            self.push_block(BlockKind::Media {
                src,
                medium,
                size: 0,
            });
        }
    }

    fn start_block(&mut self, block: BlockTag, tag: &Tag) {
        match block {
            BlockTag::Paragraph => self.flush(),
            BlockTag::Heading(level) => {
                self.flush();
                self.pending = Pending::Heading(level);
            }
            BlockTag::List { ordered } => {
                self.flush();
                if self.lists.len() < usize::from(self.ctx.limits.max_list_indent) {
                    self.lists.push(ListState {
                        ordered,
                        counter: 0,
                    });
                }
            }
            BlockTag::ListItem => {
                self.flush();
                let indent = self.list_indent();
                let (ordered, number) = match self.lists.last_mut() {
                    Some(list) => {
                        list.counter = list.counter.saturating_add(1);
                        (list.ordered, list.ordered.then_some(list.counter))
                    }
                    None => (false, None),
                };
                self.pending = Pending::ListItem {
                    ordered,
                    number,
                    continued: false,
                    indent,
                };
            }
            BlockTag::Quote => {
                self.flush();
                self.quote_depth = self
                    .quote_depth
                    .saturating_add(1)
                    .min(self.ctx.limits.max_quote_depth);
            }
            BlockTag::Pre => {
                self.flush();
                self.pre_depth = self.pre_depth.saturating_add(1);
                if self.pre_depth == 1 {
                    self.pre_text.clear();
                    self.pre_language = class_language(tag);
                }
            }
            BlockTag::Table => {
                self.flush();
                let outer_lists = std::mem::take(&mut self.lists);
                let outer_pending = std::mem::replace(&mut self.pending, Pending::Paragraph);
                self.tables.push(TableBuild {
                    rows: Vec::new(),
                    current_row: None,
                    outer_lists,
                    outer_pending,
                });
            }
            BlockTag::TableRow => {
                self.flush();
                self.close_row();
                if let Some(table) = self.tables.last_mut() {
                    table.current_row = Some(Vec::new());
                }
            }
            BlockTag::TableCell { header } => {
                self.flush();
                let max_cells = self.ctx.limits.max_table_cells_per_row;
                if let Some(table) = self.tables.last_mut() {
                    let row = table.current_row.get_or_insert_with(Vec::new);
                    if row.len() < max_cells {
                        row.push(CellBuild {
                            header,
                            blocks: Vec::new(),
                        });
                    } else {
                        self.record_truncation(Truncation::TooManyBlocks);
                    }
                }
            }
        }
    }

    fn void_element(&mut self, void: VoidTag, tag: &Tag) {
        match void {
            VoidTag::Break => self.push_break(),
            VoidTag::Rule => {
                self.flush();
                self.push_block(BlockKind::Rule);
            }
            VoidTag::Image => {
                if is_inline_image(tag) {
                    self.push_text(&attr(tag, "alt").unwrap_or_default());
                    return;
                }
                let Some(src) = non_empty_attr(tag, "src").and_then(|s| self.resolve(&s)) else {
                    return;
                };
                let (src, fetch) = match self.ctx.media.decide(&src) {
                    MediaDecision::Fetch(src) => (src, MediaFetch::Allowed),
                    MediaDecision::NeedsConsent(src) => (src, MediaFetch::NeedsConsent),
                    MediaDecision::Drop => return,
                };
                self.flush();
                let alt = attr(tag, "alt").unwrap_or_default();
                let title = attr(tag, "title").filter(|t| !t.is_empty());
                self.push_block(BlockKind::Image {
                    src,
                    alt,
                    title,
                    fetch,
                    intrinsic: intrinsic_size(tag),
                    link: self.link.clone(),
                });
            }
        }
    }

    fn resolve(&self, raw: &str) -> Option<MediaUrl> {
        match &self.ctx.base_url {
            Some(base) => MediaUrl::parse_relative(raw, base),
            None => MediaUrl::parse(raw),
        }
    }

    fn end_tag(&mut self, tag: &Tag) {
        let name = tag.name.as_ref().to_ascii_lowercase();

        let Some(index) = self.open.iter().rposition(|el| el.name == name) else {
            return;
        };
        if !matches!(classify(&name), Disposition::Flatten) {
            self.end_echo();
        }

        while self.open.len() > index {
            let Some(element) = self.open.pop() else {
                break;
            };
            self.close_element(&element);
            if let Some(skip_from) = self.skip_from {
                if self.open.len() <= skip_from {
                    self.skip_from = None;
                }
            }
        }
    }

    fn close_element(&mut self, element: &OpenElement) {
        if self.skip_from.is_some() {
            return;
        }

        if element.closes_bracket {
            self.push_text(")");
        }
        if element.name == "math" {
            self.echo = self
                .formula
                .take()
                .filter(|formula| !formula.glyphs.is_empty() && !formula.is_too_long())
                .map(|formula| Echo {
                    left: formula.glyphs,
                    maybe_pictures: formula.maybe_pictures,
                    held: String::new(),
                });
        }
        if matches!(
            element.disposition,
            Disposition::Inline(InlineTag::Quotation)
        ) {
            self.push_text("\u{201d}");
        }
        if let Some(style) = element.saved_style {
            self.style = style;
        }
        if let Some(link) = &element.saved_link {
            self.link.clone_from(link);
        }

        match element.disposition {
            Disposition::Block(BlockTag::Paragraph | BlockTag::TableCell { .. }) => self.flush(),
            Disposition::Block(BlockTag::Heading(_) | BlockTag::ListItem) => {
                self.flush();
                self.pending = self.default_pending();
            }
            Disposition::Block(BlockTag::List { .. }) => {
                self.flush();
                self.lists.pop();
                self.pending = self.default_pending();
            }
            Disposition::Block(BlockTag::Quote) => {
                self.flush();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            Disposition::Block(BlockTag::Pre) => {
                self.pre_depth = self.pre_depth.saturating_sub(1);
                if self.pre_depth == 0 {
                    let text = std::mem::take(&mut self.pre_text);
                    let language = self.pre_language.take();
                    let trimmed = text.trim_matches('\n');
                    if !trimmed.is_empty() {
                        let owned = trimmed.to_owned();
                        self.push_block(BlockKind::Code {
                            language,
                            text: owned,
                        });
                    }
                    self.spans.clear();
                }
            }
            Disposition::Block(BlockTag::Table) => {
                self.flush();
                self.close_table();
            }
            Disposition::Block(BlockTag::TableRow) => {
                self.flush();
                self.close_row();
            }
            Disposition::Skip
            | Disposition::Flatten
            | Disposition::Inline(_)
            | Disposition::Void(_) => {}
        }
    }
}

impl TokenSink for Builder {
    type Handle = ();

    fn process_token(&mut self, token: Token, _line: u64) -> TokenSinkResult<()> {
        if self.at_capacity() && self.truncated.is_some() {
            return TokenSinkResult::Continue;
        }

        match token {
            Token::TagToken(tag) => match tag.kind {
                TagKind::StartTag => return self.start_tag(&tag),
                TagKind::EndTag => self.end_tag(&tag),
            },
            Token::CharacterTokens(text) => self.text_token(&text),
            Token::CommentToken(_)
            | Token::DoctypeToken(_)
            | Token::NullCharacterToken
            | Token::ParseError(_)
            | Token::EOFToken => {}
        }
        TokenSinkResult::Continue
    }
}

fn raw_text_kind(name: &str) -> TokenSinkResult<()> {
    match name {
        "script" => TokenSinkResult::RawData(RawKind::ScriptData),
        "style" | "textarea" | "title" => TokenSinkResult::RawData(RawKind::Rawtext),
        _ => TokenSinkResult::Continue,
    }
}

fn unreachable_disposition() {}

fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "br"
            | "col"
            | "embed"
            | "hr"
            | "img"
            | "input"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn embedded_medium(page: &MediaUrl) -> Option<Medium> {
    let site = page.site();
    let mut segments = page.as_url().path_segments().into_iter().flatten();
    let on = |hosts: &[&str]| {
        hosts.iter().any(|host| {
            site.strip_suffix(host)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
    };
    if on(&["spotify.com", "soundcloud.com", "bandcamp.com"]) {
        Some(Medium::Audio)
    } else if on(&[
        "youtube.com",
        "youtube-nocookie.com",
        "vimeo.com",
        "dailymotion.com",
        "twitch.tv",
        "bilibili.com",
        "framatube.org",
        "vk.com",
    ]) || segments.next() == Some("embed")
    {
        Some(Medium::Video)
    } else {
        None
    }
}

fn intrinsic_size(tag: &Tag) -> Option<(u32, u32)> {
    const MAX_DIMENSION: u32 = 20_000;
    let dimension = |name: &str| -> Option<u32> {
        attr(tag, name)?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|n| *n > 0 && *n <= MAX_DIMENSION)
    };
    Some((dimension("width")?, dimension("height")?))
}

fn is_inline_image(tag: &Tag) -> bool {
    const LARGEST_ICON: u32 = 32;
    const WORDPRESS_EMOJI: &str = "/images/core/emoji/";
    let emoji_path = attr(tag, "src").is_some_and(|src| src.contains(WORDPRESS_EMOJI));
    match intrinsic_size(tag) {
        Some((width, height)) => width.max(height) <= LARGEST_ICON,
        None => emoji_path || attr(tag, "alt").is_some_and(|alt| is_emoji(alt.trim())),
    }
}

fn is_emoji(text: &str) -> bool {
    !text.is_empty()
        && text.chars().all(|c| {
            matches!(c,
                '\u{1f000}'..='\u{1faff}'
                | '\u{2190}'..='\u{2bff}'
                | '\u{200d}'
                | '\u{fe0f}'
                | '\u{e0020}'..='\u{e007f}')
        })
}

fn attr(tag: &Tag, wanted: &str) -> Option<String> {
    tag.attrs
        .iter()
        .find(|a| a.name.local.as_ref().eq_ignore_ascii_case(wanted))
        .map(|a| a.value.to_string())
}

fn non_empty_attr(tag: &Tag, wanted: &str) -> Option<String> {
    attr(tag, wanted).filter(|v| !v.trim().is_empty())
}

fn class_language(tag: &Tag) -> Option<String> {
    let class = attr(tag, "class")?;
    class.split_whitespace().find_map(|c| {
        let c = c.to_ascii_lowercase();
        for prefix in ["language-", "lang-", "highlight-", "brush:"] {
            if let Some(rest) = c.strip_prefix(prefix) {
                if !rest.is_empty() {
                    return Some(rest.to_owned());
                }
            }
        }
        None
    })
}

fn collapse_whitespace(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_space = false;
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !in_space {
                out.push(' ');
                in_space = true;
            }
        } else {
            out.push(ch);
            in_space = false;
        }
    }
    out
}

fn clamp_to_char_boundary(text: &str, budget: usize) -> &str {
    if text.len() <= budget {
        return text;
    }
    let cut = (0..=budget)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    text.get(..cut).unwrap_or("")
}

fn trim_spans(mut spans: Vec<Span>) -> Vec<Span> {
    while let Some(first) = spans.first_mut() {
        let trimmed = first.text.trim_start();
        if trimmed.len() != first.text.len() {
            first.text = trimmed.to_owned();
        }
        if first.text.is_empty() {
            spans.remove(0);
        } else {
            break;
        }
    }
    while let Some(last) = spans.last_mut() {
        let trimmed = last.text.trim_end();
        if trimmed.len() != last.text.len() {
            last.text = trimmed.to_owned();
        }
        if last.text.is_empty() {
            spans.pop();
        } else {
            break;
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::url::UnproxiedMedia;

    fn instance() -> Url {
        Url::parse("https://miniflux.example/").unwrap()
    }

    fn lenient_ctx() -> TransformContext {
        TransformContext {
            base_url: Some(Url::parse("https://blog.example/post/").unwrap()),
            media: MediaPolicy::ProxyThroughInstance {
                instance: instance(),
                extra_trusted: Vec::new(),
                fallback: UnproxiedMedia::Allow,
            },
            limits: Limits::default(),
        }
    }

    fn strict_ctx() -> TransformContext {
        TransformContext {
            media: MediaPolicy::ProxyThroughInstance {
                instance: instance(),
                extra_trusted: Vec::new(),
                fallback: UnproxiedMedia::Strict,
            },
            base_url: Some(Url::parse("https://blog.example/post/").unwrap()),
            ..TransformContext::new(instance())
        }
    }

    fn text_of(doc: &Document) -> String {
        doc.blocks
            .iter()
            .map(RenderBlock::plain_text)
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn paragraphs_and_headings() {
        let doc = transform("<h2>Title</h2><p>Hello <b>world</b>.</p>", &lenient_ctx());
        assert_eq!(doc.blocks.len(), 2);
        assert!(matches!(
            doc.blocks.first().map(|b| &b.kind),
            Some(BlockKind::Heading { level: 2, .. })
        ));
        assert_eq!(text_of(&doc), "Title\nHello world.");
    }

    #[test]
    fn entities_are_decoded_once() {
        let doc = transform("<p>a &amp; b &lt;tag&gt; &#8212; end</p>", &lenient_ctx());
        assert_eq!(text_of(&doc), "a & b <tag> \u{2014} end");
    }

    #[test]
    fn inline_styles_nest_and_restore() {
        let doc = transform("<p>a<b>b<i>c</i>d</b>e</p>", &lenient_ctx());
        let BlockKind::Paragraph { spans } = doc.blocks.first().map(|b| &b.kind).unwrap() else {
            panic!("expected a paragraph")
        };
        let styled: Vec<_> = spans
            .iter()
            .map(|s| (s.text.as_str(), s.style.bold, s.style.italic))
            .collect();
        assert_eq!(
            styled,
            vec![
                ("a", false, false),
                ("b", true, false),
                ("c", true, true),
                ("d", true, false),
                ("e", false, false)
            ]
        );
    }

    #[test]
    fn lists_number_and_indent() {
        let doc = transform(
            "<ol><li>one</li><li>two<ul><li>inner</li></ul></li></ol>",
            &lenient_ctx(),
        );
        let items: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::ListItem {
                    ordered,
                    number,
                    indent,
                    spans,
                    ..
                } => Some((*ordered, *number, *indent, Span::render_plain_text(spans))),
                _ => None,
            })
            .collect();
        assert_eq!(items.first(), Some(&(true, Some(1), 0, "one".to_owned())));
        assert_eq!(items.get(1), Some(&(true, Some(2), 0, "two".to_owned())));
        assert_eq!(items.get(2), Some(&(false, None, 1, "inner".to_owned())));
    }

    #[test]
    fn a_numbered_item_with_a_paragraph_inside_keeps_its_number() {
        let doc = transform(
            "<ol>\n<li>\n<p>Open it.</p>\n</li>\n<li>\n<p>Close it.</p>\n</li>\n</ol>",
            &lenient_ctx(),
        );
        let numbers: Vec<_> = doc
            .blocks
            .iter()
            .map(|b| match &b.kind {
                BlockKind::ListItem { number, .. } => *number,
                other => panic!("expected a list item, got {other:?}"),
            })
            .collect();
        assert_eq!(numbers, vec![Some(1), Some(2)]);
    }

    #[test]
    fn a_paragraph_after_a_list_is_no_list_item() {
        for html in [
            "<ol><li><p>One.</p></li></ol><p>Done.</p>",
            "<ul><li>One.</li></ul>\n<p>Done.</p>",
            "<ol><li></ol><p>Done.</p>",
        ] {
            let doc = transform(html, &lenient_ctx());
            assert!(
                matches!(
                    doc.blocks.last().map(|b| &b.kind),
                    Some(BlockKind::Paragraph { .. })
                ),
                "{html}: {:?}",
                doc.blocks
            );
        }
    }

    #[test]
    fn an_empty_heading_or_item_leaves_nothing_to_the_text_after_it() {
        let doc = transform("<h2></h2>One.", &lenient_ctx());
        assert_eq!(doc.blocks.len(), 1);
        assert!(
            matches!(doc.blocks[0].kind, BlockKind::Paragraph { .. }),
            "{:?}",
            doc.blocks[0].kind
        );
        let doc = transform("<ol><li></li>Stray.</ol>", &lenient_ctx());
        assert_eq!(doc.blocks.len(), 1);
        assert!(
            matches!(doc.blocks[0].kind, BlockKind::ListItem { number: None, .. }),
            "{:?}",
            doc.blocks[0].kind
        );
    }

    #[test]
    fn text_right_after_a_list_is_a_paragraph_not_an_item() {
        let doc = transform("<ul><li>a</li></ul>That is all.", &lenient_ctx());
        assert_eq!(text_of(&doc), "a\nThat is all.");
        assert!(
            matches!(doc.blocks[1].kind, BlockKind::Paragraph { .. }),
            "{:?}",
            doc.blocks[1].kind
        );
    }

    #[test]
    fn a_line_after_a_br_starts_without_the_source_indentation() {
        let doc = transform("<p>Street 1<br>\n  00100 Helsinki</p>", &lenient_ctx());
        assert_eq!(text_of(&doc), "Street 1\n00100 Helsinki");
    }

    #[test]
    fn blockquote_depth_is_a_scalar_not_nesting() {
        let doc = transform(
            "<blockquote><p>a</p><blockquote><p>b</p></blockquote></blockquote>",
            &lenient_ctx(),
        );
        let depths: Vec<u8> = doc.blocks.iter().map(|b| b.quote_depth).collect();
        assert_eq!(depths, vec![1, 2]);
    }

    #[test]
    fn pre_preserves_whitespace_and_reads_language() {
        let doc = transform(
            "<pre class=\"language-rust\">fn main() {\n    let x = 1;\n}</pre>",
            &lenient_ctx(),
        );
        let Some(BlockKind::Code { language, text }) = doc.blocks.first().map(|b| b.kind.clone())
        else {
            panic!("expected a code block, got {:?}", doc.blocks)
        };
        assert_eq!(language.as_deref(), Some("rust"));
        assert_eq!(text, "fn main() {\n    let x = 1;\n}");
    }

    #[test]
    fn tables_become_rows_of_cells() {
        let doc = transform(
            "<table><tr><th>h1</th><th>h2</th></tr><tr><td>a</td><td>b</td></tr></table>",
            &lenient_ctx(),
        );
        let Some(BlockKind::Table { rows }) = doc.blocks.first().map(|b| b.kind.clone()) else {
            panic!("expected a table, got {:?}", doc.blocks)
        };
        assert_eq!(rows.len(), 2);
        assert!(rows.first().is_some_and(|r| r.iter().all(|c| c.header)));
        let body: Vec<String> = rows
            .get(1)
            .map(|r| {
                r.iter()
                    .map(|c| Span::render_plain_text(&c.spans))
                    .collect()
            })
            .unwrap_or_default();
        assert_eq!(body, vec!["a".to_owned(), "b".to_owned()]);
    }

    fn kinds(doc: &Document) -> Vec<&'static str> {
        doc.blocks
            .iter()
            .map(|b| match b.kind {
                BlockKind::Paragraph { .. } => "paragraph",
                BlockKind::Heading { .. } => "heading",
                BlockKind::ListItem { .. } => "item",
                BlockKind::Image { .. } => "image",
                BlockKind::Table { .. } => "table",
                _ => "other",
            })
            .collect()
    }

    fn cells(doc: &Document) -> Vec<Vec<String>> {
        doc.blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::Table { rows } => Some(rows),
                _ => None,
            })
            .flatten()
            .map(|row| {
                row.iter()
                    .map(|c| Span::render_plain_text(&c.spans))
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_layout_table_keeps_its_links_and_images() {
        let doc = transform(
            r#"<table><tr><td><p>Hello.</p><p>Read <a href="https://s.example/1">this</a>.</p><img src="https://s.example/a.png"></td></tr></table>"#,
            &lenient_ctx(),
        );
        assert_eq!(kinds(&doc), ["paragraph", "paragraph", "image"]);
        let BlockKind::Paragraph { spans } = &doc.blocks[1].kind else {
            panic!("unexpected first block: {doc:?}")
        };
        assert!(spans.iter().any(|s| s.link.is_some()), "{spans:?}");
    }

    #[test]
    fn empty_cells_around_the_text_still_make_a_layout_table() {
        let doc = transform(
            "<table><tr><td></td><td>Hello.</td><td> </td></tr></table>",
            &lenient_ctx(),
        );
        assert_eq!(kinds(&doc), ["paragraph"]);
    }

    #[test]
    fn a_table_with_headings_lists_or_images_in_its_cells_is_layout() {
        for (inside, kind) in [
            ("<h2>b</h2>", "heading"),
            ("<ul><li>b</li></ul>", "item"),
            (r#"<img src="https://s.example/b.png">"#, "image"),
        ] {
            let doc = transform(
                &format!("<table><tr><td>a</td><td>{inside}</td></tr></table>"),
                &lenient_ctx(),
            );
            assert_eq!(kinds(&doc), ["paragraph", kind]);
        }
    }

    #[test]
    fn a_data_table_inside_a_layout_table_stays_a_table_in_its_place() {
        let doc = transform(
            "<table><tr><td>before<table><caption>Times</caption>\
             <tr><td>a</td><td>1</td></tr><tr><td>b</td><td>2</td></tr></table>after</td></tr>\
             <tr><td>end</td></tr></table>",
            &lenient_ctx(),
        );
        assert_eq!(
            kinds(&doc),
            ["paragraph", "paragraph", "table", "paragraph", "paragraph"]
        );
        assert_eq!(cells(&doc), [["a", "1"], ["b", "2"]]);
        let plain: Vec<String> = doc.blocks.iter().map(RenderBlock::plain_text).collect();
        assert_eq!(plain, ["before", "Times", "a\t1\nb\t2\n", "after", "end"]);
    }

    #[test]
    fn a_data_table_keeps_links_and_the_space_between_paragraphs() {
        let doc = transform(
            r#"<table><tr><td><p>one</p><p>two<br>three</p></td><td><a href="https://s.example/1">four</a></td></tr><tr><td></td><td></td></tr></table>"#,
            &lenient_ctx(),
        );
        assert_eq!(cells(&doc), [["one two three", "four"]]);
        let BlockKind::Table { rows } = &doc.blocks[0].kind else {
            panic!("unexpected first block: {doc:?}")
        };
        assert!(rows[0][1].spans[0].link.is_some());
    }

    #[test]
    fn a_table_inside_a_list_item_is_not_made_of_list_items() {
        let doc = transform(
            "<ol><li><table><tr><td>a</td><td>1</td></tr></table>text</li>\
             <li>next</li></ol>",
            &lenient_ctx(),
        );
        assert_eq!(kinds(&doc), ["table", "item", "item"]);
        let numbers: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::ListItem { number, .. } => *number,
                _ => None,
            })
            .collect();
        assert_eq!(numbers, [1, 2]);
    }

    #[test]
    fn blocks_waiting_in_table_cells_are_capped() {
        let limits = Limits {
            max_table_rows: 2,
            max_table_cells_per_row: 3,
            ..Limits::default()
        };
        let ctx = TransformContext {
            limits,
            ..lenient_ctx()
        };
        let doc = transform(
            &format!("<table><tr><td>{}</td></tr></table>", "<hr>".repeat(50)),
            &ctx,
        );
        assert_eq!(doc.blocks.len(), 6);
        assert_eq!(doc.truncated, Some(Truncation::TooManyBlocks));

        let nested = format!(
            "{}<p>a</p><p>b</p>{}",
            "<table><tr><td>".repeat(20),
            "</td></tr></table>".repeat(20)
        );
        let doc = transform(&nested, &ctx);
        assert_eq!(text_of(&doc), "a\nb");
        assert_eq!(doc.truncated, None);

        let doc = transform(
            &format!(
                "<table>{}</table><table>{}</table>",
                "<tr><td>x</td></tr>".repeat(20),
                "<tr><td>x</td><td>y</td></tr>".repeat(20)
            ),
            &ctx,
        );
        assert_eq!(cells(&doc), [["x", "y"], ["x", "y"]]);
    }

    #[test]
    fn an_emoji_image_stays_in_its_sentence() {
        for (img, shown) in [
            (
                r#"<img src="https://s.w.org/images/core/emoji/15.0.3/72x72/1f389.png" alt="🎉" loading="lazy">"#,
                "🎉",
            ),
            (
                r#"<img src="https://s.w.org/images/core/emoji/15.0.3/72x72/31-20e3.png" alt="1️⃣">"#,
                "1️⃣",
            ),
            (
                r#"<img src="https://miniflux.example/proxy/c2ln/aHR0cHM=" alt="👩‍🚀">"#,
                "👩‍🚀",
            ),
            (
                r#"<img src="https://blog.example/heart.png" alt="❤️">"#,
                "❤️",
            ),
            (
                r#"<img src="https://forum.example/smile.png?v=12" alt=":smile:" width="20" height="20">"#,
                ":smile:",
            ),
        ] {
            let doc = transform(
                &format!("<p>We shipped it! {img} Read on.</p>"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), format!("We shipped it! {shown} Read on."));
            assert_eq!(kinds(&doc), ["paragraph"], "{img}");
        }
    }

    #[test]
    fn a_picture_is_not_taken_for_an_emoji() {
        for img in [
            r#"<img src="https://s.example/a.png" alt="A 🎉 party">"#,
            r#"<img src="https://s.example/a.png" alt="">"#,
            r#"<img src="https://s.example/a.png" alt="🎉" width="640" height="480">"#,
            r#"<img src="https://s.example/a.png" alt="line" width="600" height="20">"#,
            r#"<img src="https://s.example/a.png" alt="x" width="20">"#,
        ] {
            let doc = transform(&format!("<p>{img}</p>"), &lenient_ctx());
            assert_eq!(kinds(&doc), ["image"], "{img}");
        }
    }

    #[test]
    fn a_tiny_image_without_words_leaves_nothing() {
        let doc = transform(
            r#"<p>before<img src="https://s.example/t.gif" width="1" height="1"> after</p>"#,
            &lenient_ctx(),
        );
        assert_eq!(text_of(&doc), "before after");
        assert_eq!(kinds(&doc), ["paragraph"]);
    }

    #[test]
    fn a_formula_does_not_break_its_sentence_into_paragraphs() {
        let doc = transform(
            "<p>The mass <math><mi>m</mi></math> of a body</p>",
            &lenient_ctx(),
        );
        assert_eq!(doc.blocks.len(), 1, "{:?}", doc.blocks);
        assert_eq!(text_of(&doc), "The mass m of a body");
    }

    #[test]
    fn a_formula_shows_its_structure_and_not_its_source() {
        for (math, shown) in [
            (
                "<mfrac><mrow><mi>a</mi><mo>+</mo><mi>b</mi></mrow><mn>2</mn></mfrac>",
                "(a+b)/2",
            ),
            ("<msqrt><mn>2</mn></msqrt><mi>r</mi>", "\u{221a}(2)r"),
            ("<mroot><mi>x</mi><mn>3</mn></mroot>", "(x)1/3"),
            (
                "<mroot><mrow><mi>x</mi><mi>y</mi></mrow>\
                 <mrow><mi>n</mi><mo>+</mo><mn>1</mn></mrow></mroot>",
                "(xy)1/(n+1)",
            ),
            (
                "<mtable>\n <mtr>\n <mtd><mi>a</mi></mtd> <mtd><mi>b</mi></mtd></mtr>\
                 <mtr><mtd><mi>c</mi></mtd></mtr></mtable>",
                "a b\nc",
            ),
            ("<mi>x</mi><mtext> if </mtext><mi>y</mi>", "x if y"),
            (
                "<semantics><mrow><mi>\u{3b1}</mi></mrow>\
                 <annotation encoding=\"application/x-tex\">\\alpha</annotation></semantics>",
                "\u{3b1}",
            ),
        ] {
            let doc = transform(
                &format!("<p>So <math>{math}</math> holds.</p>"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), format!("So {shown} holds."));
        }
    }

    #[test]
    fn exponents_and_indices_of_a_formula_are_raised_and_lowered() {
        let doc = transform(
            "<math><msup><mi>a</mi><mn>1</mn></msup><msub><mi>b</mi><mn>2</mn></msub>\
             <msubsup><mi>c</mi><mn>3</mn><mn>4</mn></msubsup></math>",
            &lenient_ctx(),
        );
        let BlockKind::Paragraph { spans } = &doc.blocks[0].kind else {
            panic!("{:?}", doc.blocks)
        };
        let drawn: Vec<(&str, bool, bool)> = spans
            .iter()
            .map(|s| (s.text.as_str(), s.style.superscript, s.style.subscript))
            .collect();
        assert_eq!(
            drawn,
            [
                ("a", false, false),
                ("1", true, false),
                ("b", false, false),
                ("2", false, true),
                ("c", false, false),
                ("3", false, true),
                ("4", true, false),
            ]
        );
    }

    #[test]
    fn the_index_of_a_root_is_raised() {
        let doc = transform(
            "<math><mroot><mi>x</mi><mn>3</mn></mroot><mi>y</mi></math>",
            &lenient_ctx(),
        );
        let BlockKind::Paragraph { spans } = &doc.blocks[0].kind else {
            panic!("{:?}", doc.blocks)
        };
        let drawn: Vec<(&str, bool)> = spans
            .iter()
            .map(|s| (s.text.as_str(), s.style.superscript))
            .collect();
        assert_eq!(drawn, [("(x)", false), ("1/3", true), ("y", false)]);
    }

    #[test]
    fn function_names_stand_apart_from_their_neighbours() {
        const LOG: &str = "<mi>log</mi><mo>\u{2061}</mo>";
        for (math, shown) in [
            (format!("<mi>n</mi>{LOG}<mi>n</mi>"), "n log n"),
            (
                format!("{LOG}<mo>(</mo><mi>n</mi><mo>)</mo><mi>m</mi>"),
                "log(n)m",
            ),
            (
                format!("<msub><mrow>{LOG}</mrow><mn>2</mn></msub><mi>n</mi><mi>m</mi>"),
                "log2 nm",
            ),
            (format!("<msub><mi>x</mi><mrow>{LOG}</mrow></msub>"), "xlog"),
            (format!("<mn>1</mn><mo>+</mo>{LOG}<mi>n</mi>"), "1+log n"),
            (
                format!("<msup><mi>e</mi><mrow><mi>n</mi>{LOG}<mi>n</mi></mrow></msup>"),
                "en log n",
            ),
            (
                "<msup><mi>x</mi><mn>2</mn></msup><mi>max</mi>".to_owned(),
                "x2 max",
            ),
        ] {
            let doc = transform(&format!("<math>{math}</math>"), &lenient_ctx());
            assert_eq!(text_of(&doc), shown, "{math}");
        }
    }

    #[test]
    fn a_formula_with_signs_drawn_as_pictures_in_its_second_copy_shows_once() {
        const MATRIX: &str = "<mrow><mo>(</mo><mtable><mtr><mtd><mn>1</mn></mtd></mtr>\
            <mtr><mtd><mn>2</mn></mtd></mtr><mtr><mtd><mn>3</mn></mtd></mtr></mtable>\
            <mo>)</mo></mrow>";
        for (math, visual, shown) in [
            (
                "<mover><mi>x</mi><mo>\u{203e}</mo></mover>",
                "x",
                "x\u{203e}",
            ),
            ("<mover><mi>x</mi><mo>^</mo></mover>", "x^", "x^"),
            (
                "<munder><mi>x</mi><mo>\u{23df}</mo></munder><mi>y</mi>",
                "x\u{200b}y",
                "x\u{23df}y",
            ),
            (
                "<munderover><mo>\u{2192}</mo><mi>a</mi><mi>b</mi></munderover>",
                "ba",
                "\u{2192}ab",
            ),
            (
                "<mover><mi>v</mi><mo>\u{20d7}</mo></mover>",
                "v",
                "v\u{20d7}",
            ),
            (
                "<mi>a</mi><mo>=\u{338}</mo><mi>b</mi>",
                "a\u{e020}=b",
                "a=\u{338}b",
            ),
            (MATRIX, "\u{200b}123\u{200b}\u{200b}", "(1\n2\n3)"),
            (
                MATRIX,
                "\u{239d}\u{239c}\u{239b}\u{200b}123\u{200b}\u{23a0}\u{239f}\u{239e}\u{200b}",
                "(1\n2\n3)",
            ),
            (
                "<mo>(</mo><mfrac><mi>a</mi><mi>b</mi></mfrac><mo>)</mo>",
                "(ba\u{200b})",
                "(a/b)",
            ),
        ] {
            let doc = transform(
                &format!("<p>So <math>{math}</math>{visual} holds.</p>"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), format!("So {shown} holds."));
        }
    }

    #[test]
    fn a_formula_sent_twice_shows_once() {
        let math = "<math><semantics><mrow><mi>a</mi><mo>=</mo>\
                    <mfrac><mi>b</mi><mi>c</mi></mfrac></mrow>\
                    <annotation>a=\\frac{b}{c}</annotation></semantics></math>";
        for visual in [
            "a=cb\u{200b}",
            "<span aria-hidden=\"true\"><span>\u{200b}</span>a = <span>c</span><span>b</span></span>",
        ] {
            let doc = transform(&format!("<p>So {math}{visual} holds.</p>"), &lenient_ctx());
            assert_eq!(
                text_of(&doc).replace('\u{200b}', ""),
                "So a=b/c holds.",
                "{visual}"
            );
        }
        let doc = transform("<math><mi>x</mi></math>x", &lenient_ctx());
        assert_eq!(text_of(&doc), "x");
        let doc = transform(
            "<p>(<math><mo>(</mo><mi>x</mi><mo>)</mo></math>(x)) holds</p>",
            &lenient_ctx(),
        );
        assert_eq!(text_of(&doc), "((x)) holds");
    }

    #[test]
    fn a_formula_too_long_to_compare_keeps_its_second_copy() {
        for sign in ["a", "("] {
            let long = sign.repeat(LONGEST_ECHO * 2);
            let doc = transform(
                &format!("<math><mi>b</mi><mo>{long}</mo></math>b{long}"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), format!("b{long}b{long}"));
        }
    }

    #[test]
    fn text_that_only_begins_like_the_formula_before_it_stays_whole() {
        for (after, shown) in [
            ("ab is short", "abcab is short"),
            ("ab<b>c</b>", "abcabc"),
            ("abc)", "abc)"),
            ("ab", "abcab"),
            (" abc", "abc abc"),
        ] {
            let doc = transform(
                &format!("<p><math><mi>abc</mi></math>{after}</p>"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), shown);
        }
        for (after, shown) in [("ab", "f(ab)ab"), (") c", "f(ab)) c")] {
            let doc = transform(
                &format!("<math><mi>f</mi><mo>(</mo><mi>ab</mi><mo>)</mo></math>{after}"),
                &lenient_ctx(),
            );
            assert_eq!(text_of(&doc), shown);
        }
    }

    #[test]
    fn a_quotation_keeps_its_marks() {
        let doc = transform("<p>He said <q>go now</q>.</p>", &lenient_ctx());
        assert_eq!(text_of(&doc), "He said \u{201c}go now\u{201d}.");
    }

    fn media(html: &str) -> Vec<(String, Medium)> {
        transform(html, &lenient_ctx())
            .blocks
            .into_iter()
            .filter_map(|b| match b.kind {
                BlockKind::Media { src, medium, .. } => Some((src.to_string(), medium)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn embedded_media_leaves_one_link_to_itself() {
        for (html, src, medium) in [
            (
                r#"<iframe src="https://www.youtube-nocookie.com/embed/abc?rel=0"></iframe>"#,
                "https://www.youtube.com/watch?v=abc",
                Medium::Video,
            ),
            (
                r#"<iframe src="https://open.spotify.com/embed/episode/1"></iframe>"#,
                "https://open.spotify.com/embed/episode/1",
                Medium::Audio,
            ),
            (
                r#"<iframe src="https://invidious.example/embed/abc"></iframe>"#,
                "https://invidious.example/embed/abc",
                Medium::Video,
            ),
            (
                r#"<video controls><source src="data:video/mp4,x"><source src="/a.webm">
                   <source src="/a.mp4">No video support.</video>"#,
                "https://blog.example/a.webm",
                Medium::Video,
            ),
            (
                r#"<audio src="https://s.example/a.mp3" controls><source src="/b.ogg"></audio>"#,
                "https://s.example/a.mp3",
                Medium::Audio,
            ),
            (
                r#"<audio controls><source src="/b.ogg"></audio>"#,
                "https://blog.example/b.ogg",
                Medium::Audio,
            ),
        ] {
            assert_eq!(media(html), [(src.to_owned(), medium)], "{html}");
        }
    }

    #[test]
    fn media_without_an_address_and_sources_outside_a_player_leave_nothing() {
        for html in [
            r#"<iframe src="javascript:alert(1)"></iframe>"#,
            r#"<iframe src="https://notspotify.com/x"></iframe>"#,
            "<iframe></iframe><video></video>",
            r#"<video></video><picture><source src="https://s.example/a.webp"></picture>"#,
            r#"<video></video><svg><source src="https://s.example/a.mp4"></svg>"#,
        ] {
            assert_eq!(media(html), [], "{html}");
        }
    }

    #[test]
    fn embedded_media_stands_between_the_texts_around_it() {
        let doc = transform(
            r#"<p>Watch this:</p><video src="https://s.example/a.mp4">No support.</video><p>Bye.</p>"#,
            &lenient_ctx(),
        );
        assert_eq!(text_of(&doc), "Watch this:\nhttps://s.example/a.mp4\nBye.");
    }

    #[test]
    fn script_and_style_contents_never_appear() {
        let doc = transform(
            "<p>before</p><script>alert('pwned'); if (a<b) { evil() }</script>\
             <style>body{display:none}</style><p>after</p>",
            &lenient_ctx(),
        );
        let text = text_of(&doc);
        assert!(!text.contains("pwned"), "script body leaked: {text}");
        assert!(!text.contains("display:none"), "style body leaked: {text}");
        assert_eq!(text, "before\nafter");
    }

    #[test]
    fn a_less_than_inside_script_cannot_forge_a_tag() {
        let doc = transform("<script>if (a<b) {}</script><p>plain</p>", &lenient_ctx());
        let BlockKind::Paragraph { spans } = doc.blocks.first().map(|b| &b.kind).unwrap() else {
            panic!("expected a paragraph")
        };
        assert!(
            spans.iter().all(|s| !s.style.bold),
            "forged <b> applied styling"
        );
    }

    #[test]
    fn unknown_elements_flatten_to_their_text() {
        let doc = transform(
            "<p>a <blink>b</blink> <custom-elem>c</custom-elem> d</p>",
            &lenient_ctx(),
        );
        assert_eq!(text_of(&doc), "a b c d");
    }

    #[test]
    fn dangerous_link_schemes_render_as_plain_text() {
        for href in [
            "javascript:alert(1)",
            "data:text/html,<script>x</script>",
            "file:///etc/passwd",
        ] {
            let html = format!("<p><a href=\"{href}\">click me</a></p>");
            let doc = transform(&html, &lenient_ctx());
            let BlockKind::Paragraph { spans } = doc.blocks.first().map(|b| &b.kind).unwrap()
            else {
                panic!("expected a paragraph")
            };
            assert!(
                spans.iter().all(|s| s.link.is_none()),
                "{href} survived as a tappable link"
            );
            assert_eq!(Span::render_plain_text(spans), "click me");
        }
    }

    #[test]
    fn safe_links_survive_and_resolve_relatively() {
        let doc = transform("<p><a href=\"../x\">go</a></p>", &lenient_ctx());
        let BlockKind::Paragraph { spans } = doc.blocks.first().map(|b| &b.kind).unwrap() else {
            panic!("expected a paragraph")
        };
        assert_eq!(
            spans
                .first()
                .and_then(|s| s.link.as_ref())
                .map(MediaUrl::as_str),
            Some("https://blog.example/x")
        );
    }

    #[test]
    fn an_images_own_dimensions_are_carried_when_they_are_usable() {
        let intrinsic_of = |html: &str| -> Option<(u32, u32)> {
            transform(html, &lenient_ctx())
                .blocks
                .into_iter()
                .find_map(|b| match b.kind {
                    BlockKind::Image { intrinsic, .. } => Some(intrinsic),
                    _ => None,
                })
                .expect("an image block")
        };

        assert_eq!(
            intrinsic_of(r#"<img src="/a.png" width="800" height="600">"#),
            Some((800, 600))
        );

        for html in [
            r#"<img src="/a.png" width="800">"#,
            r#"<img src="/a.png" height="600">"#,
            r#"<img src="/a.png" width="100%" height="50%">"#,
            r#"<img src="/a.png" width="800px" height="600px">"#,
            r#"<img src="/a.png" width="0" height="600">"#,
            r#"<img src="/a.png" width="-800" height="600">"#,
            r#"<img src="/a.png" width="abc" height="600">"#,
            r#"<img src="/a.png">"#,
        ] {
            assert_eq!(intrinsic_of(html), None, "{html}");
        }

        assert_eq!(
            intrinsic_of(r#"<img src="/a.png" width="4294967295" height="4294967295">"#),
            None,
            "an enormous claim is no hint, not an enormous hint"
        );
        assert_eq!(
            intrinsic_of(r#"<img src="/a.png" width="99999999999999999999" height="1">"#),
            None,
            "and one that does not even fit in the type is not a panic"
        );
    }

    #[test]
    fn an_image_knows_the_link_it_sits_in() {
        let link_of = |html: &str| -> Option<String> {
            transform(html, &lenient_ctx())
                .blocks
                .into_iter()
                .find_map(|b| match b.kind {
                    BlockKind::Image { link, .. } => Some(link),
                    _ => None,
                })
                .expect("an image block")
                .map(|u| u.as_str().to_owned())
        };

        assert_eq!(
            link_of(r#"<p><a href="https://site.example/full"><img src="/a.png"></a></p>"#),
            Some("https://site.example/full".to_owned())
        );
        assert_eq!(
            link_of(r#"<a href="../big.png"><img src="/a.png"></a>"#),
            Some("https://blog.example/big.png".to_owned())
        );
        assert_eq!(link_of(r#"<p><img src="/a.png"></p>"#), None);
        assert_eq!(
            link_of(r#"<p><a href="https://site.example/">x</a> <img src="/a.png"></p>"#),
            None
        );
        assert_eq!(
            link_of(r#"<a href="javascript:alert(1)"><img src="/a.png"></a>"#),
            None
        );
    }

    #[test]
    fn data_uri_images_are_dropped() {
        let doc = transform(
            "<p><img src=\"data:image/svg+xml;base64,PHN2Zz48L3N2Zz4=\" alt=\"x\"></p>",
            &lenient_ctx(),
        );
        assert!(
            !doc.blocks
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Image { .. })),
            "a data: URI became an image"
        );
    }

    #[test]
    fn third_party_images_are_not_fetched_under_the_strict_policy() {
        let doc = transform(
            "<p><img src=\"https://tracker.example/pixel.gif\" alt=\"t\"></p>\
             <p><img src=\"https://miniflux.example/proxy/sig/abc\" alt=\"ok\"></p>",
            &strict_ctx(),
        );
        let srcs: Vec<String> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::Image { src, .. } => Some(src.as_str().to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(
            srcs,
            vec!["https://miniflux.example/proxy/sig/abc".to_owned()],
            "a third-party host would have been contacted from the phone"
        );
    }

    #[test]
    fn deeply_nested_markup_does_not_overflow_the_stack() {
        let depth = 50_000;
        let html = format!("{}deep{}", "<div>".repeat(depth), "</div>".repeat(depth));
        let doc = transform(&html, &lenient_ctx());
        assert!(
            text_of(&doc).contains("deep"),
            "content lost under deep nesting"
        );
        assert_eq!(
            doc.truncated,
            Some(Truncation::TooDeep),
            "50,000 levels must hit the depth cap and say so"
        );
    }

    #[test]
    fn deeply_nested_unclosed_markup_is_also_survivable() {
        let html = format!("{}tail", "<div><span><em>".repeat(20_000));
        let doc = transform(&html, &lenient_ctx());
        assert!(text_of(&doc).contains("tail"));
        assert_eq!(doc.truncated, Some(Truncation::TooDeep));
    }

    #[test]
    fn oversized_input_is_cut_before_parsing() {
        let ctx = TransformContext {
            limits: Limits {
                max_input_bytes: 1024,
                ..Limits::default()
            },
            ..lenient_ctx()
        };
        let html = format!("<p>{}</p>", "x".repeat(64 * 1024));
        let doc = transform(&html, &ctx);
        assert_eq!(doc.truncated, Some(Truncation::InputTooLarge));
        assert!(text_of(&doc).len() <= 1024);
    }

    #[test]
    fn block_count_is_capped_and_reported() {
        let ctx = TransformContext {
            limits: Limits {
                max_blocks: 10,
                ..Limits::default()
            },
            ..lenient_ctx()
        };
        let html = "<p>x</p>".repeat(500);
        let doc = transform(&html, &ctx);
        assert_eq!(doc.blocks.len(), 10);
        assert_eq!(
            doc.truncated,
            Some(Truncation::TooManyBlocks),
            "a silent truncation reads as 'this is the whole article' when it is not"
        );
    }

    #[test]
    fn one_oversized_paragraph_is_truncated_not_erased() {
        let ctx = TransformContext {
            limits: Limits {
                max_text_bytes: 512,
                ..Limits::default()
            },
            ..lenient_ctx()
        };
        let html = format!("<p>{}</p>", "abcd ".repeat(10_000));
        let doc = transform(&html, &ctx);

        assert_eq!(
            doc.blocks.len(),
            1,
            "the paragraph must survive, truncated: {doc:?}"
        );
        let text = text_of(&doc);
        assert!(text.starts_with("abcd"), "text was {text:?}");
        assert!(
            text.len() <= 600,
            "truncated text is {} bytes for a 512-byte budget",
            text.len()
        );
        assert_eq!(doc.truncated, Some(Truncation::TooMuchText));
    }

    #[test]
    fn text_volume_is_capped() {
        let ctx = TransformContext {
            limits: Limits {
                max_text_bytes: 512,
                ..Limits::default()
            },
            ..lenient_ctx()
        };
        let html = "<p>abcd abcd abcd abcd</p>".repeat(500);
        let doc = transform(&html, &ctx);
        let text = text_of(&doc);

        assert!(
            doc.truncated.is_some(),
            "silently dropping most of an article reads as 'this is all of it'"
        );
        assert!(
            !text.is_empty(),
            "the cap must truncate the article, not erase it"
        );
        assert!(
            text.len() <= 600,
            "text cap overshot: {} bytes for a 512-byte budget",
            text.len()
        );
        assert!(
            text.len() >= 256,
            "the transform kept only {} bytes of a 512-byte budget, so this fixture \
             is not actually exercising the cap",
            text.len()
        );
    }

    #[test]
    fn quote_and_list_depth_are_clamped() {
        let ctx = TransformContext {
            limits: Limits {
                max_quote_depth: 3,
                max_list_indent: 2,
                ..Limits::default()
            },
            ..lenient_ctx()
        };
        let html = format!(
            "{}<p>deep</p>{}",
            "<blockquote>".repeat(50),
            "</blockquote>".repeat(50)
        );
        let doc = transform(&html, &ctx);
        assert!(doc.blocks.iter().all(|b| b.quote_depth <= 3));

        let nested_lists = format!("{}<li>x</li>{}", "<ul>".repeat(50), "</ul>".repeat(50));
        let doc = transform(&nested_lists, &ctx);
        assert!(doc.blocks.iter().all(|b| match b.kind {
            BlockKind::ListItem { indent, .. } => indent <= 2,
            _ => true,
        }));
    }

    #[test]
    fn malformed_markup_does_not_panic() {
        let cases = [
            "",
            "<",
            "<<<<>>>>",
            "<p",
            "<p>unclosed",
            "</p></div></span>",
            "<p><b>bold <i>both</p></b></i>",
            "<table><td>orphan cell</td>",
            "<ul><li>a<li>b<li>c",
            "<img src=>",
            "<a href>text</a>",
            "<pre><code>x",
            "<!-- comment only -->",
            "<!DOCTYPE html>",
            "\u{0}\u{0}\u{0}",
            "<p>\u{fffd}</p>",
            "<h7>not a heading</h7>",
            "<blockquote>",
        ];
        for html in cases {
            let doc = transform(html, &lenient_ctx());
            let _ = doc.blocks.len();
        }
    }

    #[test]
    fn tables_are_bounded_like_everything_else() {
        let limits = Limits::default();

        let tall = format!(
            "<table>{}</table>",
            "<tr><td>x</td><td>y</td></tr>".repeat(50_000)
        );
        let doc = transform(&tall, &lenient_ctx());
        let Some(BlockKind::Table { rows }) = doc.blocks.first().map(|b| b.kind.clone()) else {
            panic!("expected a table")
        };
        assert_eq!(rows.len(), limits.max_table_rows);
        assert!(doc.truncated.is_some(), "a capped table must say so");

        let wide = format!("<table><tr>{}</tr></table>", "<td>y</td>".repeat(20_000));
        let doc = transform(&wide, &lenient_ctx());
        let Some(BlockKind::Table { rows }) = doc.blocks.first().map(|b| b.kind.clone()) else {
            panic!("expected a table")
        };
        assert_eq!(
            rows.first().map(Vec::len),
            Some(limits.max_table_cells_per_row),
            "cells per row must be capped"
        );
        assert!(doc.truncated.is_some());
    }

    #[test]
    fn a_childless_skip_element_does_not_truncate_the_article() {
        for tag in [
            "<meta>",
            "<link>",
            "<input>",
            "<area>",
            "<source>",
            "<track>",
            "<param>",
            "<embed>",
            "<base href=\"https://x.example/\">",
            "<svg/>",
            "<template/>",
        ] {
            let html = format!("<p>before</p>{tag}<p>after</p>");
            let doc = transform(&html, &lenient_ctx());
            assert_eq!(
                text_of(&doc),
                "before\nafter",
                "{tag} swallowed the rest of the document"
            );
        }
    }

    #[test]
    fn skipped_content_does_not_leak_past_the_depth_cap() {
        let depth = Limits::default().max_depth + 2;
        let html = format!(
            "{}<script>alert('pwned')</script><style>body{{display:none}}</style>{}",
            "<div>".repeat(depth),
            "</div>".repeat(depth)
        );
        let text = text_of(&transform(&html, &lenient_ctx()));
        assert!(
            !text.contains("pwned"),
            "script body leaked past the depth cap: {text:?}"
        );
        assert!(
            !text.contains("display:none"),
            "style body leaked: {text:?}"
        );
    }

    #[test]
    fn stray_end_tags_do_not_destroy_structure() {
        let doc = transform("<p>a</div> b</p>", &lenient_ctx());
        assert_eq!(text_of(&doc), "a b");
    }

    #[test]
    fn whitespace_between_tags_collapses() {
        let doc = transform("<p>a\n\n   \tb</p>", &lenient_ctx());
        assert_eq!(text_of(&doc), "a b");
    }
}

#[cfg(test)]
mod empty_attribute_tests {
    use super::tests_support::*;

    #[test]
    fn a_valueless_href_is_not_a_link_to_the_article_itself() {
        let doc = super::transform("<p><a href>text</a></p>", &ctx());
        let super::BlockKind::Paragraph { spans } = doc.blocks.first().map(|b| &b.kind).unwrap()
        else {
            panic!("expected a paragraph")
        };
        assert!(
            spans.iter().all(|s| s.link.is_none()),
            "an empty href resolved to the article's own URL"
        );
        assert_eq!(super::Span::render_plain_text(spans), "text");
    }

    #[test]
    fn a_valueless_src_is_not_an_image_of_the_article() {
        let doc = super::transform("<p><img src alt=\"x\"></p>", &ctx());
        assert!(!doc
            .blocks
            .iter()
            .any(|b| matches!(b.kind, super::BlockKind::Image { .. })));
    }
}

#[cfg(test)]
mod tests_support {
    use super::*;

    pub(super) fn ctx() -> TransformContext {
        TransformContext {
            base_url: Some(Url::parse("https://blog.example/post/").unwrap()),
            media: MediaPolicy::ProxyThroughInstance {
                instance: Url::parse("https://miniflux.example/").unwrap(),
                extra_trusted: Vec::new(),
                fallback: crate::content::url::UnproxiedMedia::Allow,
            },
            limits: Limits::default(),
        }
    }
}

#[cfg(test)]
mod resource_exhaustion_tests {
    use super::tests_support::ctx;
    use super::{Limits, TransformContext};

    #[test]
    fn the_depth_cap_holds_through_a_skipped_subtree() {
        let limits = Limits {
            max_depth: 8,
            ..Limits::default()
        };
        let context = TransformContext { limits, ..ctx() };
        let html = format!("<svg>{}", "<b>".repeat(5_000));

        let builder = super::drive(&html, &context, None);
        let peak = builder.peak_open;
        let doc = builder.finish();

        assert!(doc.blocks.is_empty(), "a skipped subtree emits nothing");
        assert!(
            peak <= limits.max_depth,
            "the open-element stack reached {peak}, past the cap of {}. \
             A skipped subtree must not be a way around the §9.2 depth cap: \
             that is a 5000-deep stack built from attacker-controlled bytes.",
            limits.max_depth
        );
    }
}
