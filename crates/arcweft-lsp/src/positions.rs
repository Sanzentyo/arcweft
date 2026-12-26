use arcweft_verify_lsp::LspPositionMapper;
use lsp_types::{ClientCapabilities, Position, PositionEncodingKind, Range};
use std::sync::Arc;
use thiserror::Error;

/// LSP position encoding selected during initialize.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PositionEncoding {
    /// UTF-16 code units. This is the LSP default.
    #[default]
    Utf16,
    /// UTF-8 byte offsets.
    Utf8,
    /// UTF-32 scalar-value offsets.
    Utf32,
}

/// Source-aware line index for converting Arcweft byte spans to LSP ranges.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LineIndex {
    source: Arc<str>,
    starts: Arc<[usize]>,
    encoding: PositionEncoding,
}

/// Failure to convert an exact LSP position into a UTF-8 byte offset.
#[derive(Clone, Copy, Debug, Eq, Error, PartialEq)]
pub enum CheckedPositionError {
    /// The requested zero-based line does not exist in the snapshot.
    #[error("LSP line {line} is outside the document")]
    LineOutOfBounds { line: u32 },
    /// The requested character exceeds the selected line's authored content.
    #[error("LSP character {character} on line {line} is outside the line")]
    CharacterOutOfBounds { line: u32, character: u32 },
    /// A UTF-8 position points into, rather than between, Unicode scalars.
    #[error("UTF-8 character {character} on line {line} splits a Unicode scalar")]
    SplitUtf8Scalar { line: u32, character: u32 },
    /// A UTF-16 position points between the surrogate units of one scalar.
    #[error("UTF-16 character {character} on line {line} splits a Unicode scalar")]
    SplitUtf16Scalar { line: u32, character: u32 },
    /// Checked offset or code-unit arithmetic overflowed.
    #[error("LSP position arithmetic overflowed")]
    ArithmeticOverflow,
}

impl PositionEncoding {
    /// Selects the strongest encoding supported by both client and server.
    pub fn negotiate(client: &ClientCapabilities) -> Self {
        let encodings = client
            .general
            .as_ref()
            .and_then(|general| general.position_encodings.as_ref())
            .map(Vec::as_slice)
            .unwrap_or_default();
        if encodings
            .iter()
            .any(|encoding| encoding == &PositionEncodingKind::UTF8)
        {
            Self::Utf8
        } else if encodings
            .iter()
            .any(|encoding| encoding == &PositionEncodingKind::UTF32)
        {
            Self::Utf32
        } else {
            Self::Utf16
        }
    }

    /// LSP wire value for the selected encoding.
    pub const fn as_lsp_kind(self) -> PositionEncodingKind {
        match self {
            Self::Utf16 => PositionEncodingKind::UTF16,
            Self::Utf8 => PositionEncodingKind::UTF8,
            Self::Utf32 => PositionEncodingKind::UTF32,
        }
    }
}

impl LineIndex {
    /// Builds a line index for one source snapshot.
    pub fn new(source: impl Into<Arc<str>>, encoding: PositionEncoding) -> Self {
        let source = source.into();
        let starts = std::iter::once(0)
            .chain(
                source
                    .match_indices(['\r', '\n'])
                    .filter_map(|(index, ch)| {
                        let end = index + 1;
                        // A CRLF pair has exactly one line boundary, after the LF.
                        (ch == "\n" || source.as_bytes().get(end) != Some(&b'\n')).then_some(end)
                    }),
            )
            .collect();
        Self {
            source,
            starts,
            encoding,
        }
    }

    /// Original source text for this snapshot.
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Position encoding used by this line index.
    pub const fn position_encoding(&self) -> PositionEncoding {
        self.encoding
    }

    /// Converts a byte offset to an LSP position.
    pub fn position_from_byte_offset(&self, offset: usize) -> Position {
        let offset = self.source.floor_char_boundary(offset);
        let line = self.starts.partition_point(|start| *start <= offset);
        let line = line.saturating_sub(1);
        let line_start = self.starts[line];
        let content_end = self.authored_line_end(line, line_start);
        let character = self.character_units(line_start, offset.min(content_end));
        Position::new(saturating_u32(line), character)
    }

    /// Converts an LSP position to an exact UTF-8 byte offset without clamping.
    ///
    /// Positions use the encoding negotiated for this index. A position in the
    /// middle of a UTF-8 scalar or UTF-16 surrogate pair is rejected rather
    /// than moved to a nearby boundary.
    pub fn try_byte_offset_from_position(
        &self,
        position: Position,
    ) -> Result<usize, CheckedPositionError> {
        let line =
            usize::try_from(position.line).map_err(|_| CheckedPositionError::ArithmeticOverflow)?;
        let Some(&line_start) = self.starts.get(line) else {
            return Err(CheckedPositionError::LineOutOfBounds {
                line: position.line,
            });
        };
        let line_end = self.authored_line_end(line, line_start);
        let target = usize::try_from(position.character)
            .map_err(|_| CheckedPositionError::ArithmeticOverflow)?;

        match self.encoding {
            PositionEncoding::Utf8 => {
                let line_len = line_end
                    .checked_sub(line_start)
                    .ok_or(CheckedPositionError::ArithmeticOverflow)?;
                if target > line_len {
                    return Err(CheckedPositionError::CharacterOutOfBounds {
                        line: position.line,
                        character: position.character,
                    });
                }
                let offset = line_start
                    .checked_add(target)
                    .ok_or(CheckedPositionError::ArithmeticOverflow)?;
                if !self.source.is_char_boundary(offset) {
                    return Err(CheckedPositionError::SplitUtf8Scalar {
                        line: position.line,
                        character: position.character,
                    });
                }
                Ok(offset)
            }
            PositionEncoding::Utf16 | PositionEncoding::Utf32 => {
                let mut units = 0usize;
                for (relative_offset, scalar) in self.source[line_start..line_end].char_indices() {
                    if units == target {
                        return line_start
                            .checked_add(relative_offset)
                            .ok_or(CheckedPositionError::ArithmeticOverflow);
                    }
                    let width = if self.encoding == PositionEncoding::Utf16 {
                        scalar.len_utf16()
                    } else {
                        1
                    };
                    units = units
                        .checked_add(width)
                        .ok_or(CheckedPositionError::ArithmeticOverflow)?;
                    if target < units {
                        return Err(CheckedPositionError::SplitUtf16Scalar {
                            line: position.line,
                            character: position.character,
                        });
                    }
                }
                if units == target {
                    Ok(line_end)
                } else {
                    Err(CheckedPositionError::CharacterOutOfBounds {
                        line: position.line,
                        character: position.character,
                    })
                }
            }
        }
    }

    fn authored_line_end(&self, line: usize, line_start: usize) -> usize {
        let mut end = self
            .starts
            .get(line.saturating_add(1))
            .copied()
            .unwrap_or(self.source.len());
        if end > line_start && self.source.as_bytes().get(end - 1) == Some(&b'\n') {
            end -= 1;
        }
        if end > line_start && self.source.as_bytes().get(end - 1) == Some(&b'\r') {
            end -= 1;
        }
        end
    }

    fn character_units(&self, line_start: usize, offset: usize) -> u32 {
        let text = &self.source[line_start..offset];
        let units = match self.encoding {
            PositionEncoding::Utf8 => text.len(),
            PositionEncoding::Utf16 => text.encode_utf16().count(),
            PositionEncoding::Utf32 => text.chars().count(),
        };
        saturating_u32(units)
    }
}

impl LspPositionMapper for LineIndex {
    fn range_from_byte_span(&self, start: usize, end: usize) -> Range {
        Range {
            start: self.position_from_byte_offset(start),
            end: self.position_from_byte_offset(end),
        }
    }
}

fn saturating_u32(value: usize) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_multiline_utf16_ranges() {
        let index = LineIndex::new("a\n猫b\n", PositionEncoding::Utf16);

        let range = index.range_from_byte_span(2, 6);

        assert_eq!(range.start, Position::new(1, 0));
        assert_eq!(range.end, Position::new(1, 2));
    }

    #[test]
    fn maps_utf16_surrogate_pairs_as_two_code_units() {
        let index = LineIndex::new("a\n😀b\n", PositionEncoding::Utf16);

        assert_eq!(index.position_from_byte_offset(6), Position::new(1, 2));
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 2)),
            Ok(6)
        );
    }

    #[test]
    fn maps_utf8_positions_when_negotiated() {
        let index = LineIndex::new("a\n猫b\n", PositionEncoding::Utf8);

        assert_eq!(index.position_from_byte_offset(5), Position::new(1, 3));
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 3)),
            Ok(5)
        );
    }

    #[test]
    fn maps_utf32_positions_as_unicode_scalars() {
        let index = LineIndex::new("a\n😀猫b\n", PositionEncoding::Utf32);

        assert_eq!(index.position_from_byte_offset(6), Position::new(1, 1));
        assert_eq!(index.position_from_byte_offset(9), Position::new(1, 2));
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 2)),
            Ok(9)
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 4)),
            Err(CheckedPositionError::CharacterOutOfBounds {
                line: 1,
                character: 4,
            })
        );
    }

    #[test]
    fn checked_utf8_positions_preserve_exact_scalar_boundaries() {
        let index = LineIndex::new("a\n猫b\r\n", PositionEncoding::Utf8);

        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 3)),
            Ok(5)
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 1)),
            Err(CheckedPositionError::SplitUtf8Scalar {
                line: 1,
                character: 1,
            })
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 5)),
            Err(CheckedPositionError::CharacterOutOfBounds {
                line: 1,
                character: 5,
            })
        );
    }

    #[test]
    fn checked_utf16_positions_reject_split_surrogate_pairs() {
        let index = LineIndex::new("a\n😀b\n", PositionEncoding::Utf16);

        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 2)),
            Ok(6)
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(1, 1)),
            Err(CheckedPositionError::SplitUtf16Scalar {
                line: 1,
                character: 1,
            })
        );
    }

    #[test]
    fn all_line_endings_round_trip_in_negotiated_positions() {
        let text = "猫\r🪶\r\na\n\r";
        for (encoding, first, second) in [
            (PositionEncoding::Utf8, 3, 4),
            (PositionEncoding::Utf16, 1, 2),
            (PositionEncoding::Utf32, 1, 1),
        ] {
            let index = LineIndex::new(text, encoding);
            for (offset, line, character) in [
                (0, 0, 0),
                (3, 0, first),
                (4, 1, 0),
                (8, 1, second),
                (10, 2, 0),
                (11, 2, 1),
                (12, 3, 0),
                (13, 4, 0),
            ] {
                let position = Position::new(line, character);
                assert_eq!(index.position_from_byte_offset(offset), position);
                assert_eq!(index.try_byte_offset_from_position(position), Ok(offset));
            }
            assert_eq!(index.position_from_byte_offset(9), Position::new(1, second));
        }
    }

    #[test]
    fn checked_positions_reject_missing_lines_and_newline_units() {
        let index = LineIndex::new("value\r\n", PositionEncoding::Utf16);

        assert_eq!(
            index.try_byte_offset_from_position(Position::new(0, 5)),
            Ok(5)
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(0, 6)),
            Err(CheckedPositionError::CharacterOutOfBounds {
                line: 0,
                character: 6,
            })
        );
        assert_eq!(
            index.try_byte_offset_from_position(Position::new(2, 0)),
            Err(CheckedPositionError::LineOutOfBounds { line: 2 })
        );
    }
}
