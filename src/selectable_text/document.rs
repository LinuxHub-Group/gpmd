//! Document-order byte positions. No layout, glyphs, render cache, or viewport needed.

use super::clamp_to_char_boundary;
use crate::render::{
    selectable_block_index, selectable_text_id, table_cell_id, table_column_count,
};
use mdview::markdown::{format_inline_math, Block, Document, TableBlock, TextSpan};
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Position {
    pub id: u64,
    pub byte: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub anchor: Position,
    pub head: Position,
}

impl Selection {
    pub fn ordered(self) -> Self {
        Self {
            anchor: self.anchor.min(self.head),
            head: self.anchor.max(self.head),
        }
    }

    /// Intersect the selection with one painted run, in constant time even for a
    /// selection spanning thousands of virtual list items.
    pub fn range_for(self, id: u64, len: usize) -> Option<Range<usize>> {
        let ordered = self.ordered();
        if !(ordered.anchor.id..=ordered.head.id).contains(&id) {
            return None;
        }
        let range = ordered.local_range(id, len);
        (!range.is_empty()).then_some(range)
    }

    fn local_range(self, id: u64, len: usize) -> Range<usize> {
        let start = if id == self.anchor.id {
            self.anchor.byte.min(len)
        } else {
            0
        };
        let end = if id == self.head.id {
            self.head.byte.min(len)
        } else {
            len
        };
        start..end
    }

    fn append(self, output: &mut String, id: u64, text: &str) {
        append_range(output, text, self.local_range(id, text.len()));
    }

    /// Endpoints count formatted UTF-8 bytes, never the length of the clipboard
    /// representation. Only partially selected formulas copy as Unicode text.
    fn append_spans(self, output: &mut String, id: u64, spans: &[TextSpan]) {
        let mut range = self.local_range(id, usize::MAX);
        for span in spans {
            if range.is_empty() {
                break;
            }
            // No need to format formulas in the fully selected middle of a
            // document, or anywhere beyond the last endpoint.
            if range.start == 0 && range.end == usize::MAX {
                append_span(output, span);
                continue;
            }
            let formatted;
            let text = if span.math {
                formatted = format_inline_math(&span.text);
                formatted.as_str()
            } else {
                span.text.as_ref()
            };
            if range.start == 0 && range.end >= text.len() {
                append_span(output, span);
            } else if range.start < text.len() {
                append_range(output, text, range.clone());
            }
            range.start = range.start.saturating_sub(text.len());
            if range.end != usize::MAX {
                range.end = range.end.saturating_sub(text.len());
            }
        }
    }

    fn append_table(self, output: &mut String, ix: usize, table: &TableBlock) {
        let width = table_column_count(table);
        let rows = std::iter::once(&table.headers).chain(&table.rows);
        let mut previous_row = None;
        for (row, cells) in rows.enumerate() {
            if row == 0 && cells.is_empty() {
                continue;
            }
            for col in 0..width {
                let id = table_cell_id(ix, row, col, width);
                if !(self.anchor.id..=self.head.id).contains(&id) {
                    continue;
                }
                // Empty cells (including ragged padding) still occupy a TSV field.
                if let Some(previous) = previous_row {
                    output.push(if row == previous { '\t' } else { '\n' });
                }
                previous_row = Some(row);
                if let Some(spans) = cells.get(col) {
                    self.append_spans(output, id, spans);
                }
            }
        }
    }

    pub fn copy(self, doc: &Document) -> Option<String> {
        if self.anchor == self.head {
            return None;
        }
        let ordered = self.ordered();
        let first = selectable_block_index(ordered.anchor.id);
        let last = selectable_block_index(ordered.head.id);
        let mut output = String::new();
        let mut previous = None;
        for (offset, block) in doc.blocks.get(first..=last)?.iter().enumerate() {
            if matches!(block, Block::Image(_) | Block::ThematicBreak) {
                continue;
            }
            if let Some(prev) = previous {
                output.push_str(separator(prev, block));
            }
            previous = Some(block);
            let ix = first + offset;
            let id = selectable_text_id(ix, 0);
            match block {
                Block::Heading { spans, .. }
                | Block::Paragraph { spans }
                | Block::BlockQuote { spans, .. }
                | Block::ListItem { spans, .. } => ordered.append_spans(&mut output, id, spans),
                // `full_code` would duplicate all subsequent chunks. Use the exact
                // displayed slice, never the copy button, syntax runs or line numbers.
                Block::CodeBlock(code) => {
                    ordered.append(&mut output, id, &code.code);
                    // A final empty line exactly on a split has no following chunk.
                    // Restore its LF only when the selection continues past the fence.
                    if ix < last && code.chunk.is_last() && code.line_count < code.total_line_count
                    {
                        let lines: usize = doc.blocks[..=ix]
                            .iter()
                            .rev()
                            .map_while(|block| match block {
                                Block::CodeBlock(part) if part.group_id == code.group_id => {
                                    Some(part.line_count)
                                }
                                _ => None,
                            })
                            .sum();
                        if lines < code.total_line_count {
                            output.push('\n');
                        }
                    }
                }
                Block::Math { source } | Block::Mermaid { source } => {
                    ordered.append(&mut output, id, source)
                }
                Block::Table(table) => ordered.append_table(&mut output, ix, table),
                Block::Image(_) | Block::ThematicBreak => unreachable!(),
            }
        }
        (!output.is_empty()).then_some(output)
    }
}

fn append_range(output: &mut String, text: &str, range: Range<usize>) {
    let start = clamp_to_char_boundary(text, range.start);
    let end = clamp_to_char_boundary(text, range.end);
    output.push_str(&text[start..end]);
}

fn append_span(output: &mut String, span: &TextSpan) {
    if span.math {
        output.push('$');
        output.push_str(&span.text);
        output.push('$');
    } else {
        output.push_str(&span.text);
    }
}

fn separator(previous: &Block, current: &Block) -> &'static str {
    match (previous, current) {
        // The parser removes exactly one LF at each code split. An additional
        // trailing LF in the preceding chunk is a real blank line; never trim it.
        (Block::CodeBlock(a), Block::CodeBlock(b)) if a.group_id == b.group_id => "\n",
        (Block::Table(a), Block::Table(b)) if a.group_id == b.group_id => "\n",
        (Block::ListItem { .. }, Block::ListItem { .. }) => "\n",
        _ => "\n\n",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mdview::markdown::{parse, MAX_CODE_LINES_PER_BLOCK, MAX_TABLE_ROWS_PER_BLOCK};

    fn at(block: usize, byte: usize) -> Position {
        Position {
            id: selectable_text_id(block, 0),
            byte,
        }
    }

    #[test]
    fn reverse_drag_includes_offscreen_prose_and_partial_cells() {
        let doc = parse("# A标题\n\nHi **🦀** [link](https://example.org)\n\n- first\n- second\n\n| a | b | c |\n|---|---|---|\n| x | | 中文 |\n");
        let end = Position {
            id: table_cell_id(4, 1, 2, 3),
            byte: 4,
        };
        let selection = Selection {
            anchor: end,
            head: at(0, 1),
        };
        assert_eq!(
            selection.copy(&doc).as_deref(),
            Some("标题\n\nHi 🦀 link\n\nfirst\nsecond\n\na\tb\tc\nx\t\t中")
        );
        assert_eq!(selection.copy(&doc), selection.ordered().copy(&doc));
        assert_eq!(selection.range_for(at(0, 0).id, 7), Some(1..7));
        assert_eq!(selection.range_for(at(2, 0).id, 5), Some(0..5));
        assert_eq!(selection.range_for(at(5, 0).id, 6), None);
    }

    #[test]
    fn math_copy_uses_formatted_offsets_but_preserves_complete_source() {
        let doc = parse(r"前 $\sqrt{\pi}$ and $x^2$ 尾");
        let copy = |start, end| {
            Selection {
                anchor: at(0, end),
                head: at(0, start),
            }
            .copy(&doc)
        };
        let first = "前 ".len();
        let second = "前 √π and ".len();
        assert_eq!(
            copy(first, first + "√π".len()).as_deref(),
            Some(r"$\sqrt{\pi}$")
        );
        assert_eq!(
            copy(first + "√".len(), second + 1).as_deref(),
            Some("π and x")
        );
        assert_eq!(copy(second, second + "x²".len()).as_deref(), Some("$x^2$"));
        assert_eq!(
            copy(first, "前 √π and x² 尾".len()).as_deref(),
            Some(r"$\sqrt{\pi}$ and $x^2$ 尾")
        );
    }

    #[test]
    fn formula_endpoints_and_intermediate_cells_copy_source_in_document_order() {
        let doc = parse("Start $x^2$\n\nText $y_1$\n\n|A|B|\n|---|---|\n|$x^3$|值 $\\pi$ end|\n");
        let selection = Selection {
            anchor: Position {
                id: table_cell_id(2, 1, 1, 2),
                byte: "值 π".len(),
            },
            head: at(0, "Start ".len()),
        };
        assert_eq!(
            selection.copy(&doc).as_deref(),
            Some("$x^2$\n\nText $y_1$\n\nA\tB\n$x^3$\t值 $\\pi$")
        );
        assert_eq!(selection.ordered().copy(&doc), selection.copy(&doc));
    }

    #[test]
    fn preserves_code_blank_lines_tabs_and_distinct_fences() {
        let mut code = "    a  \n".repeat(MAX_CODE_LINES_PER_BLOCK - 1);
        code.push_str("\n\t中  \n");
        code.push_str(&"  b\n".repeat(MAX_CODE_LINES_PER_BLOCK));
        code.push_str("last");
        let doc = parse(&format!("```c\n{code}\n```\n\n```c\n  next\n```"));
        let selection = Selection {
            anchor: at(0, 2),
            head: at(3, 4),
        };
        assert_eq!(
            selection.copy(&doc),
            Some(format!("{}\n\n  ne", &code[2..]))
        );
        let boundary = Selection {
            anchor: at(1, 0),
            head: at(0, usize::MAX),
        };
        assert_eq!(boundary.copy(&doc).as_deref(), Some("\n"));
    }

    #[test]
    fn final_blank_code_line_exactly_at_split_is_not_lost() {
        let code = "\tfoo\n".repeat(2 * MAX_CODE_LINES_PER_BLOCK);
        let doc = parse(&format!("```c\n{code}\n```\n\nafter"));
        let selection = Selection {
            anchor: at(0, 0),
            head: at(2, 5),
        };
        assert_eq!(selection.copy(&doc), Some(format!("{code}\n\nafter")));
    }

    #[test]
    fn same_cell_and_separator_only_selections_keep_utf8_boundaries() {
        let doc = parse("| a | b |\n|---|---|\n| 中🦀 | next |\n");
        let anchor = Position {
            id: table_cell_id(0, 1, 0, 2),
            byte: 7,
        };
        let mut selection = Selection {
            anchor,
            head: anchor,
        };
        assert_eq!(selection.copy(&doc), None);
        selection.head.byte = 3;
        assert_eq!(selection.copy(&doc).as_deref(), Some("🦀"));
        selection.head = Position {
            id: table_cell_id(0, 1, 1, 2),
            byte: 0,
        };
        assert_eq!(selection.copy(&doc).as_deref(), Some("\t"));
    }

    #[test]
    fn table_continuations_reserve_header_ids_but_do_not_repeat_headers() {
        let mut markdown = String::from("|A|B|\n|---|---|\n");
        let mut expected = String::from("A\tB");
        for i in 0..=MAX_TABLE_ROWS_PER_BLOCK * 2 {
            markdown.push_str(&format!("|{i}|xyz|\n"));
            expected.push_str(&format!("\n{i}\txyz"));
        }
        let end = Position {
            id: table_cell_id(2, 1, 1, 2),
            byte: 2,
        };
        let mut selection = Selection {
            anchor: at(0, 0),
            head: end,
        };
        expected.pop();
        assert_eq!(selection.copy(&parse(&markdown)), Some(expected));
        selection.anchor = Position {
            id: table_cell_id(1, MAX_TABLE_ROWS_PER_BLOCK, 1, 2),
            byte: 1,
        };
        assert_eq!(
            selection.copy(&parse(&markdown)),
            Some(format!("yz\n{}\txy", MAX_TABLE_ROWS_PER_BLOCK * 2))
        );
    }
}
