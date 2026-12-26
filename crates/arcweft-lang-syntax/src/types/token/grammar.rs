//! Type grammar and exact source roles recorded in the same token transaction.

use super::scan::{
    Delimiter, TypePart, first_top_level, index_u16, last_top_level, matching_close,
    require_nonempty, split_top_level, token_range,
};
use super::{TypeToken, TypeTokenKind};
use crate::ast::{common::TextRange, module_path::ModuleSegment};
use crate::reference::{BorrowKind, ReferenceType, RegionSyntax};
use crate::types::source::{ParsedTypePath, TypePathComponent};
use crate::types::{
    AssociatedTypeBinding, AuthoredTypeRef, TraitBound, TypeEffectRow, TypeParseError, TypePath,
    TypeRef, TypeRefAssociatedBindingPart, TypeRefComponentRole as Role, TypeRefComponentSource,
    TypeRefHeadKind, TypeRefHeadSource, TypeRefLexemeKind as Lexeme, TypeRefLexemeSource,
    TypeRefNodePath, TypeRefNodeSource, TypeRefNodeStep as Step, TypeRefRegionPart,
    parse_lifetime_name, validate_type_ref_limits,
};

#[cfg(test)]
#[path = "grammar_tests.rs"]
mod tests;

pub(super) fn parse_authored(tokens: &[TypeToken<'_>]) -> Result<AuthoredTypeRef, TypeParseError> {
    let mut parser = TypeParser {
        tokens,
        nodes: Vec::new(),
        lexemes: Vec::new(),
        components: Vec::new(),
    };
    let value = parser.parse_type(0, tokens.len(), &TypeRefNodePath::root())?;
    validate_type_ref_limits(&value)?;
    parser
        .lexemes
        .sort_by_key(|lexeme| (lexeme.range().start(), lexeme.range().end()));
    // A grouping parenthesis can widen the node after it has been parsed.
    // Only Whole follows that widening. Individual delimiters keep their tokens.
    parser
        .components
        .extend(parser.nodes.iter().map(|(path, source)| {
            TypeRefComponentSource::new(path.clone(), Role::Whole, *source.whole())
        }));
    AuthoredTypeRef::try_new(value, parser.nodes, parser.lexemes, parser.components).map_err(
        |error| {
            TypeParseError::new_owned(format!("invalid parser-owned type source map: {error:?}"))
        },
    )
}

struct TypeParser<'tokens, 'source> {
    tokens: &'tokens [TypeToken<'source>],
    nodes: Vec<(TypeRefNodePath, TypeRefNodeSource<TextRange>)>,
    lexemes: Vec<TypeRefLexemeSource<TextRange>>,
    components: Vec<TypeRefComponentSource<TextRange>>,
}

#[derive(Clone, Copy)]
enum TypeList {
    Parameters,
    Tuple,
    Choice,
}

impl TypeParser<'_, '_> {
    fn component(&mut self, path: &TypeRefNodePath, role: Role, range: TextRange) {
        self.components
            .push(TypeRefComponentSource::new(path.clone(), role, range));
    }

    fn lexeme(&mut self, path: &TypeRefNodePath, kind: Lexeme, token: usize) {
        self.lexemes.push(TypeRefLexemeSource::new(
            path.clone(),
            kind,
            self.tokens[token].range,
        ));
    }

    // Children finish before their parent, including iterative generic layers.
    fn node(
        &mut self,
        path: &TypeRefNodePath,
        whole: TextRange,
        head: Option<TypeRefHeadSource<TextRange>>,
    ) {
        self.nodes
            .push((path.clone(), TypeRefNodeSource::new(whole, head)));
    }

    fn widen(&mut self, path: &TypeRefNodePath, whole: TextRange) -> Result<(), TypeParseError> {
        let Some((_, node)) = self.nodes.last_mut().filter(|(owner, _)| owner == path) else {
            return Err(TypeParseError::new("parsed wrapper has no structural root"));
        };
        node.replace_whole(whole);
        Ok(())
    }

    fn path(
        &mut self,
        start: usize,
        end: usize,
        owner: &TypeRefNodePath,
        kind: TypeRefHeadKind,
    ) -> Result<(TypePath, TypeRefHeadSource<TextRange>), TypeParseError> {
        let ParsedTypePath {
            value,
            head,
            lexemes,
        } = parse_path(self.tokens, start, end, owner, kind)?;
        for lexeme in &lexemes {
            let role = match *lexeme.kind() {
                Lexeme::PathRoot => Role::PathRoot,
                Lexeme::PathSegment { ordinal } => Role::PathSegment {
                    ordinal: u32::from(ordinal),
                },
                _ => continue,
            };
            self.component(owner, role, *lexeme.range());
        }
        self.lexemes.extend(lexemes);
        Ok((value, head))
    }

    fn parse_type(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<TypeRef, TypeParseError> {
        let tokens = self.tokens;
        let whole = token_range(tokens, start, end)?;
        let (function_end, effects) = self.split_effect_row(start, end, path)?;
        if let Some(arrow) = first_top_level(tokens, start, function_end, |kind| {
            matches!(kind, TypeTokenKind::ThinArrow)
        }) {
            let params = self.parse_function_parameters(start, arrow, path)?;
            if arrow + 1 == function_end {
                return Err(TypeParseError::new("expected return type after `->`"));
            }
            let return_type =
                self.parse_type(arrow + 1, function_end, &path.child(Step::FunctionReturn))?;
            self.component(path, Role::FunctionArrow, tokens[arrow].range);
            self.component(
                path,
                Role::FunctionReturn,
                token_range(tokens, arrow + 1, function_end)?,
            );
            self.node(path, whole, None);
            return Ok(TypeRef::Function {
                params,
                return_type: Box::new(return_type),
                effects,
            });
        }
        let mut parsed = self.parse_choice(start, function_end, path)?;
        if let Some(row) = effects {
            let TypeRef::Function { effects, .. } = &mut parsed else {
                return Err(TypeParseError::new(
                    "effect row can only annotate a function type",
                ));
            };
            if effects.is_some() {
                return Err(TypeParseError::new(
                    "function type cannot declare multiple effect rows",
                ));
            }
            *effects = Some(row);
            self.widen(path, whole)?;
        }
        Ok(parsed)
    }

    fn parse_function_parameters(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<Vec<TypeRef>, TypeParseError> {
        let tokens = self.tokens;
        let whole = token_range(tokens, start, end)?;
        if matching_close(tokens, start, end, Delimiter::Paren) != Some(end - 1) {
            let param = self.parse_choice(start, end, &path.child(Step::FunctionParameter(0)))?;
            self.component(path, Role::FunctionParameter { ordinal: 0 }, whole);
            return Ok(vec![param]);
        }
        self.component(path, Role::FunctionOpen, tokens[start].range);
        self.component(path, Role::FunctionClose, tokens[end - 1].range);
        let parts = split_top_level(tokens, start + 1, end - 1, |kind| {
            matches!(kind, TypeTokenKind::Comma)
        });
        let params = self.parse_list(TypeList::Parameters, parts, path)?;
        if matches!(params.as_slice(), [TypeRef::Tuple(_)]) {
            return Err(TypeParseError::new(
                "function parameter group cannot contain an anonymous tuple type; use `(A, B) -> C` for one call group",
            ));
        }
        Ok(params)
    }

    fn parse_choice(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<TypeRef, TypeParseError> {
        let parts = split_top_level(self.tokens, start, end, |kind| {
            matches!(kind, TypeTokenKind::Pipe)
        });
        if parts.len() == 1 {
            return self.parse_atom(start, end, path);
        }
        let values = self.parse_list(TypeList::Choice, parts, path)?;
        self.node(path, token_range(self.tokens, start, end)?, None);
        Ok(TypeRef::Choice(values))
    }

    fn parse_list(
        &mut self,
        family: TypeList,
        parts: Vec<TypePart>,
        path: &TypeRefNodePath,
    ) -> Result<Vec<TypeRef>, TypeParseError> {
        parts
            .into_iter()
            .enumerate()
            .map(|(index, part)| {
                let range = token_range(self.tokens, part.start, part.end)?;
                let index = index_u16(index, path)?;
                let ordinal = u32::from(index);
                let (step, role) = match family {
                    TypeList::Parameters => (
                        Step::FunctionParameter(index),
                        Role::FunctionParameter { ordinal },
                    ),
                    TypeList::Tuple => (Step::TupleItem(index), Role::TupleElement { ordinal }),
                    TypeList::Choice => (
                        Step::ChoiceAlternative(index),
                        Role::ChoiceAlternative { ordinal },
                    ),
                };
                self.component(path, role, range);
                if let Some(separator) = part.separator {
                    let ordinal = ordinal - 1;
                    let role = match family {
                        TypeList::Parameters => Role::FunctionSeparator { ordinal },
                        TypeList::Tuple => Role::TupleSeparator { ordinal },
                        TypeList::Choice => Role::ChoiceSeparator { ordinal },
                    };
                    self.component(path, role, self.tokens[separator].range);
                }
                let child = path.child(step);
                match family {
                    TypeList::Choice => self.parse_atom(part.start, part.end, &child),
                    TypeList::Parameters | TypeList::Tuple => {
                        self.parse_type(part.start, part.end, &child)
                    }
                }
            })
            .collect()
    }

    fn parse_atom(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<TypeRef, TypeParseError> {
        let tokens = self.tokens;
        let whole = token_range(tokens, start, end)?;
        if matching_close(tokens, start, end, Delimiter::Paren) == Some(end - 1) {
            let parts = split_top_level(tokens, start + 1, end - 1, |kind| {
                matches!(kind, TypeTokenKind::Comma)
            });
            if parts.len() == 1 {
                let value = self.parse_type(start + 1, end - 1, path)?;
                self.widen(path, whole)?;
                return Ok(value);
            }
            self.component(path, Role::TupleOpen, tokens[start].range);
            self.component(path, Role::TupleClose, tokens[end - 1].range);
            let values = self.parse_list(TypeList::Tuple, parts, path)?;
            self.node(path, whole, None);
            return Ok(TypeRef::Tuple(values));
        }
        if end == start + 1 {
            match tokens[start].kind {
                TypeTokenKind::Integer(raw) => {
                    let value = raw
                        .parse::<usize>()
                        .map_err(|_| TypeParseError::new("invalid const integer type"))?;
                    self.component(path, Role::ConstInteger, whole);
                    self.node(
                        path,
                        whole,
                        Some(TypeRefHeadSource::new(TypeRefHeadKind::ConstInt, whole)),
                    );
                    return Ok(TypeRef::ConstInt(value));
                }
                TypeTokenKind::Bang | TypeTokenKind::Identifier("Never") => {
                    self.component(path, Role::NeverMarker, whole);
                    self.node(
                        path,
                        whole,
                        Some(TypeRefHeadSource::new(TypeRefHeadKind::Never, whole)),
                    );
                    return Ok(TypeRef::Never);
                }
                _ => {}
            }
        }
        if matches!(tokens[start].kind, TypeTokenKind::Ampersand) {
            return self.parse_reference(start, end, path);
        }
        if matching_close(tokens, start, end, Delimiter::Bracket) == Some(end - 1) {
            let item = self.parse_type(start + 1, end - 1, &path.child(Step::SliceItem))?;
            self.component(path, Role::SliceOpen, tokens[start].range);
            self.component(path, Role::SliceClose, tokens[end - 1].range);
            self.component(
                path,
                Role::SliceElement,
                token_range(tokens, start + 1, end - 1)?,
            );
            self.node(path, whole, None);
            return Ok(TypeRef::Slice(Box::new(item)));
        }
        if let Some(separator) = last_top_level(tokens, start, end, |kind| {
            matches!(kind, TypeTokenKind::PathSeparator)
        }) && separator + 2 == end
            && let TypeTokenKind::Identifier(name) = tokens[separator + 1].kind
        {
            let subject =
                self.parse_type(start, separator, &path.child(Step::ProjectionSubject))?;
            let assoc = ModuleSegment::new(name.to_owned()).map_err(|error| {
                TypeParseError::new_owned(format!("invalid associated type name `{name}`: {error}"))
            })?;
            let name_range = tokens[separator + 1].range;
            self.component(
                path,
                Role::ProjectionSubject,
                token_range(tokens, start, separator)?,
            );
            self.component(path, Role::ProjectionSeparator, tokens[separator].range);
            self.component(path, Role::ProjectionName, name_range);
            self.node(
                path,
                whole,
                Some(TypeRefHeadSource::with_terminal(
                    TypeRefHeadKind::ProjectionMember,
                    name_range,
                    name_range,
                )),
            );
            return Ok(TypeRef::Projection {
                subject: Box::new(subject),
                assoc,
            });
        }
        if let Some(open) = first_top_level(tokens, start, end, |kind| {
            matches!(kind, TypeTokenKind::OpenAngle)
        }) {
            return self.parse_generic(start, end, open, path);
        }
        let (value, head) = self.path(start, end, path, TypeRefHeadKind::Path)?;
        self.node(path, whole, Some(head));
        Ok(TypeRef::Path(value))
    }

    fn parse_reference(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<TypeRef, TypeParseError> {
        let tokens = self.tokens;
        let amp = tokens[start].range;
        self.component(path, Role::ReferenceAmpersand, amp);
        let mut cursor = start + 1;
        let region = if cursor < end
            && let TypeTokenKind::Lifetime(lifetime) = tokens[cursor].kind
        {
            let range = tokens[cursor].range;
            cursor += 1;
            let name_start = range.start() + 1;
            self.component(path, Role::Region(TypeRefRegionPart::Whole), range);
            self.component(
                path,
                Role::Region(TypeRefRegionPart::NamedApostrophe),
                TextRange::new(range.start(), name_start),
            );
            self.component(
                path,
                Role::Region(TypeRefRegionPart::NamedName),
                TextRange::new(name_start, range.end()),
            );
            RegionSyntax::Named {
                name: parse_lifetime_name(lifetime, range),
                range,
            }
        } else {
            let anchor = TextRange::new(amp.end(), amp.end());
            self.component(
                path,
                Role::Region(TypeRefRegionPart::ElisionInsertion),
                anchor,
            );
            RegionSyntax::Elided { anchor }
        };
        let (kind, mut_range) =
            if cursor < end && matches!(tokens[cursor].kind, TypeTokenKind::Identifier("mut")) {
                let range = tokens[cursor].range;
                cursor += 1;
                self.component(path, Role::ReferenceMutKeyword, range);
                (BorrowKind::Mutable, Some(range))
            } else {
                (BorrowKind::Shared, None)
            };
        if kind.is_mutable()
            && cursor < end
            && matches!(tokens[cursor].kind, TypeTokenKind::Lifetime(_))
        {
            return Err(TypeParseError::at(
                "syntax.type.region_after_mut",
                "a reference lifetime must appear before `mut`",
                tokens[cursor].range,
            ));
        }
        if cursor == end {
            let insertion = tokens[end - 1].range.end();
            return Err(TypeParseError::at(
                "syntax.type.reference_missing_referent",
                "reference type requires a referent",
                TextRange::new(insertion, insertion),
            ));
        }
        let referent = self.parse_type(cursor, end, &path.child(Step::ReferenceReferent))?;
        let whole = token_range(tokens, start, end)?;
        self.component(
            path,
            Role::ReferenceReferent,
            token_range(tokens, cursor, end)?,
        );
        self.node(path, whole, None);
        Ok(TypeRef::Reference(ReferenceType::new(
            kind,
            region,
            Box::new(referent),
            amp,
            mut_range,
            whole,
        )))
    }

    fn split_effect_row(
        &mut self,
        start: usize,
        end: usize,
        path: &TypeRefNodePath,
    ) -> Result<(usize, Option<TypeEffectRow>), TypeParseError> {
        let tokens = self.tokens;
        let Some(effects) = first_top_level(tokens, start, end, |kind| {
            matches!(kind, TypeTokenKind::Identifier("effects"))
        }) else {
            return Ok((end, None));
        };
        let open = effects + 1;
        if open >= end || !matches!(tokens[open].kind, TypeTokenKind::OpenBrace) {
            return Ok((end, None));
        }
        let Some(close) = matching_close(tokens, open, end, Delimiter::Brace) else {
            return Err(TypeParseError::new(
                "expected `{ ... }` after function type `effects`",
            ));
        };
        if close + 1 != end {
            return Err(TypeParseError::new(
                "unexpected tokens after function type effect row",
            ));
        }
        self.component(path, Role::FunctionEffectOpen, tokens[open].range);
        self.component(path, Role::FunctionEffectClose, tokens[close].range);
        let mut labels = Vec::new();
        for part in split_top_level(tokens, open + 1, close, |kind| {
            matches!(kind, TypeTokenKind::Comma)
        }) {
            if part.start == part.end {
                continue;
            }
            let ordinal = u32::try_from(labels.len())
                .map_err(|_| TypeParseError::resource_limit("type effect ordinal overflow"))?;
            self.component(
                path,
                Role::FunctionEffect { ordinal },
                token_range(tokens, part.start, part.end)?,
            );
            labels.push(token_label(tokens, part.start, part.end)?);
        }
        Ok((effects, Some(TypeEffectRow::new(labels))))
    }

    // Peel chains such as Vec<Option<T>> iteratively. Each layer records
    // exactly the same path, argument and delimiter roles as a wider group.
    fn parse_generic(
        &mut self,
        mut start: usize,
        mut end: usize,
        mut open: usize,
        path: &TypeRefNodePath,
    ) -> Result<TypeRef, TypeParseError> {
        let tokens = self.tokens;
        let mut owner = path.clone();
        let mut parents = Vec::new();
        let mut value = loop {
            let Some(close) = matching_close(tokens, open, end, Delimiter::Angle) else {
                return Err(TypeParseError::at(
                    "syntax.type.invalid",
                    "unclosed generic argument list",
                    tokens[open].range,
                ));
            };
            if close + 1 != end {
                return Err(TypeParseError::new(
                    "unexpected tokens after generic argument list",
                ));
            }
            let group = GenericGroup::parse(tokens, open, close)?;
            let turbofish =
                open > start && matches!(tokens[open - 1].kind, TypeTokenKind::PathSeparator);
            let base_end = open - usize::from(turbofish);
            let head_kind = if group.is_trait {
                TypeRefHeadKind::Trait
            } else {
                TypeRefHeadKind::Constructor
            };
            let (base, head) = self.path(start, base_end, &owner, head_kind)?;
            if turbofish {
                self.lexeme(&owner, Lexeme::TurbofishSeparator, base_end);
            }
            self.generic_boundaries(&owner, &group, *head.range(), open, close)?;
            let whole = token_range(tokens, start, end)?;
            if let [argument] = group.arguments.as_slice()
                && argument.equals.is_none()
                && let Some(inner_open) = argument.nested_open(tokens)
            {
                self.component(
                    &owner,
                    Role::GenericArgument { ordinal: 0 },
                    token_range(tokens, argument.part.start, argument.part.end)?,
                );
                let next = owner.child(Step::GenericArgument(0));
                parents.push((owner, whole, head, base));
                owner = next;
                start = argument.part.start;
                end = argument.part.end;
                open = inner_open;
                continue;
            }
            let value = self.generic_arguments(&owner, base, group)?;
            self.node(&owner, whole, Some(head));
            break value;
        };
        for (path, whole, head, base) in parents.into_iter().rev() {
            self.node(&path, whole, Some(head));
            value = TypeRef::Generic {
                base,
                args: vec![value],
            };
        }
        Ok(value)
    }

    fn generic_boundaries(
        &mut self,
        owner: &TypeRefNodePath,
        group: &GenericGroup,
        base: TextRange,
        open: usize,
        close: usize,
    ) -> Result<(), TypeParseError> {
        let (base_role, open_role, close_role) = if group.is_trait {
            (Role::TraitBase, Role::TraitOpen, Role::TraitClose)
        } else {
            (Role::GenericBase, Role::GenericOpen, Role::GenericClose)
        };
        self.component(owner, base_role, base);
        self.component(owner, open_role, self.tokens[open].range);
        self.component(owner, close_role, self.tokens[close].range);
        self.lexeme(owner, Lexeme::OpenAngle, open);
        self.lexeme(owner, Lexeme::CloseAngle, close);
        let separators = group
            .arguments
            .iter()
            .filter_map(|arg| arg.part.separator)
            .chain(group.trailing);
        for (index, token) in separators.enumerate() {
            let before = index_u16(index + 1, owner)?;
            let ordinal = u32::from(before) - 1;
            let lexeme = if group.trailing == Some(token) {
                Lexeme::TrailingArgumentSeparator
            } else {
                Lexeme::ArgumentSeparator { before }
            };
            self.lexeme(owner, lexeme, token);
            let role = if group.is_trait {
                Role::TraitSeparator { ordinal }
            } else {
                Role::GenericSeparator { ordinal }
            };
            self.component(owner, role, self.tokens[token].range);
        }
        Ok(())
    }

    fn generic_arguments(
        &mut self,
        owner: &TypeRefNodePath,
        base: TypePath,
        group: GenericGroup,
    ) -> Result<TypeRef, TypeParseError> {
        let mut args = Vec::new();
        let mut associated = Vec::new();
        for argument in group.arguments {
            if let Some(equals) = argument.equals {
                let index = index_u16(associated.len(), owner)?;
                associated.push(self.associated_binding(owner, argument.part, equals, index)?);
            } else {
                let part = argument.part;
                let range = token_range(self.tokens, part.start, part.end)?;
                let index = index_u16(args.len(), owner)?;
                let ordinal = u32::from(index);
                let (step, role) = if group.is_trait {
                    (Step::TraitArgument(index), Role::TraitArgument { ordinal })
                } else {
                    (
                        Step::GenericArgument(index),
                        Role::GenericArgument { ordinal },
                    )
                };
                self.component(owner, role, range);
                args.push(self.parse_type(part.start, part.end, &owner.child(step))?);
            }
        }
        Ok(if group.is_trait {
            TypeRef::TraitBound(TraitBound {
                path: base,
                args,
                associated,
            })
        } else {
            TypeRef::Generic { base, args }
        })
    }

    fn associated_binding(
        &mut self,
        owner: &TypeRefNodePath,
        part: TypePart,
        equals: usize,
        index: u16,
    ) -> Result<AssociatedTypeBinding, TypeParseError> {
        let tokens = self.tokens;
        let name = tokens[part.start];
        let TypeTokenKind::Identifier(name_text) = name.kind else {
            return Err(TypeParseError::new(
                "expected associated type name before `=`",
            ));
        };
        if equals != part.start + 1 {
            return Err(TypeParseError::new(
                "expected associated type name before `=`",
            ));
        }
        let value_range = token_range(tokens, equals + 1, part.end)?;
        let value = self.parse_type(
            equals + 1,
            part.end,
            &owner.child(Step::AssociatedBinding(index)),
        )?;
        for (part, range) in [
            (
                TypeRefAssociatedBindingPart::Whole,
                token_range(tokens, part.start, part.end)?,
            ),
            (TypeRefAssociatedBindingPart::Name, name.range),
            (TypeRefAssociatedBindingPart::Equals, tokens[equals].range),
            (TypeRefAssociatedBindingPart::Value, value_range),
        ] {
            self.component(
                owner,
                Role::AssociatedBinding {
                    ordinal: u32::from(index),
                    part,
                },
                range,
            );
        }
        let name = ModuleSegment::new(name_text.to_owned()).map_err(|error| {
            TypeParseError::new_owned(format!(
                "invalid associated type name `{name_text}`: {error}"
            ))
        })?;
        Ok(AssociatedTypeBinding { name, value })
    }
}

struct GenericGroup {
    is_trait: bool,
    arguments: Vec<GenericArgument>,
    trailing: Option<usize>,
}

struct GenericArgument {
    part: TypePart,
    equals: Option<usize>,
}

impl GenericGroup {
    fn parse(tokens: &[TypeToken<'_>], open: usize, close: usize) -> Result<Self, TypeParseError> {
        if open + 1 == close {
            return Err(TypeParseError::at(
                "syntax.type.invalid",
                "generic argument list requires at least one type",
                tokens[close].range,
            ));
        }
        let mut parts = split_top_level(tokens, open + 1, close, |kind| {
            matches!(kind, TypeTokenKind::Comma)
        });
        let trailing = if parts.last().is_some_and(|part| part.start == part.end) {
            parts.pop().and_then(|part| part.separator)
        } else {
            None
        };
        let arguments = parts
            .into_iter()
            .map(|part| GenericArgument {
                part,
                equals: first_top_level(tokens, part.start, part.end, |kind| {
                    matches!(kind, TypeTokenKind::Equals)
                }),
            })
            .collect::<Vec<_>>();
        let is_trait = arguments.iter().any(|argument| argument.equals.is_some());
        Ok(Self {
            is_trait,
            arguments,
            trailing,
        })
    }
}

impl GenericArgument {
    // Leave a reference, projection, choice or function containing a generic
    // to the corresponding production. Only a complete path application can
    // continue an iterative constructor chain.
    fn nested_open(&self, tokens: &[TypeToken<'_>]) -> Option<usize> {
        let TypePart { start, end, .. } = self.part;
        for index in start..end {
            match tokens[index].kind {
                TypeTokenKind::Identifier(_)
                | TypeTokenKind::Dot
                | TypeTokenKind::PathSeparator => {}
                TypeTokenKind::OpenAngle => {
                    return (matching_close(tokens, index, end, Delimiter::Angle) == Some(end - 1))
                        .then_some(index);
                }
                _ => return None,
            }
        }
        None
    }
}

fn parse_path(
    tokens: &[TypeToken<'_>],
    start: usize,
    end: usize,
    owner: &TypeRefNodePath,
    head_kind: TypeRefHeadKind,
) -> Result<ParsedTypePath, TypeParseError> {
    require_nonempty(tokens, start, end)?;
    let mut components = Vec::new();
    let mut separators = Vec::new();
    let mut cursor = start;
    loop {
        let TypeTokenKind::Identifier(spelling) = tokens[cursor].kind else {
            return Err(TypeParseError::at(
                "syntax.type.invalid",
                "expected identifier in type path",
                tokens[cursor].range,
            ));
        };
        if spelling == "_" {
            return Err(TypeParseError::at(
                "syntax.type.infer_unsupported",
                "inferred type syntax is not part of the final semantic type vocabulary",
                tokens[cursor].range,
            ));
        }
        components.push(TypePathComponent {
            spelling,
            range: tokens[cursor].range,
        });
        cursor += 1;
        if cursor == end {
            break;
        }
        if !matches!(
            tokens[cursor].kind,
            TypeTokenKind::Dot | TypeTokenKind::PathSeparator
        ) {
            return Err(TypeParseError::at(
                "syntax.type.invalid",
                "unexpected token in type path",
                tokens[cursor].range,
            ));
        }
        separators.push(tokens[cursor].range);
        cursor += 1;
        if cursor == end {
            return Err(TypeParseError::new("type path cannot end with a separator"));
        }
    }
    TypePath::from_token_parts(&components, &separators, owner, head_kind)
        .map_err(|error| TypeParseError::new_owned(format!("invalid type path: {error}")))
}

fn token_label(
    tokens: &[TypeToken<'_>],
    start: usize,
    end: usize,
) -> Result<String, TypeParseError> {
    let mut label = String::new();
    for token in &tokens[start..end] {
        match token.kind {
            TypeTokenKind::Identifier(value)
            | TypeTokenKind::Lifetime(value)
            | TypeTokenKind::Integer(value) => label.push_str(value),
            TypeTokenKind::Bang => label.push('!'),
            TypeTokenKind::Ampersand => label.push('&'),
            TypeTokenKind::OpenParen => label.push('('),
            TypeTokenKind::CloseParen => label.push(')'),
            TypeTokenKind::OpenBracket => label.push('['),
            TypeTokenKind::CloseBracket => label.push(']'),
            TypeTokenKind::OpenAngle => label.push('<'),
            TypeTokenKind::CloseAngle => label.push('>'),
            TypeTokenKind::Dot => label.push('.'),
            TypeTokenKind::PathSeparator => label.push_str("::"),
            TypeTokenKind::Colon => label.push(':'),
            TypeTokenKind::Equals => label.push('='),
            TypeTokenKind::Pipe => label.push('|'),
            TypeTokenKind::ThinArrow => label.push_str("->"),
            _ => {
                return Err(TypeParseError::at(
                    "syntax.type.invalid",
                    "invalid effect label token",
                    token.range,
                ));
            }
        }
    }
    Ok(label)
}
