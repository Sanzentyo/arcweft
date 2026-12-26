use crate::ast::common::TextRange;
use crate::reference::{BorrowKind, RegionSyntax};
use crate::types::{
    LifetimeName, TypeRef, TypeRefComponentRole, TypeRefNodePath, TypeRefNodeStep,
    parse_attached_type_for_test,
};

#[test]
fn empty_generic_argument_list_is_a_typed_failure_instead_of_a_parser_panic() {
    let error =
        parse_attached_type_for_test("Bad<>").expect_err("empty generic receiver must be rejected");
    assert_eq!(error.code(), "syntax.type.invalid");
    assert_eq!(error.range(), Some(TextRange::new(4, 5)));
}

#[test]
fn function_components_follow_the_exact_return_boundary_through_grouping() {
    let grouped = "(A -> B)";
    let authored = parse_attached_type_for_test(grouped).expect("grouped function type");
    let root = TypeRefNodePath::root();
    assert_eq!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionArrow),
        Some(&TextRange::new(3, 5))
    );
    assert!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionOpen)
            .is_none()
    );

    let grouped_parameters = "((A, B) -> C)";
    let authored =
        parse_attached_type_for_test(grouped_parameters).expect("grouped parameter function type");
    assert_eq!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionOpen),
        Some(&TextRange::new(1, 2))
    );
    assert_eq!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionClose),
        Some(&TextRange::new(6, 7))
    );
    assert_eq!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionArrow),
        Some(&TextRange::new(8, 10))
    );

    let nested = "(A -> B) -> C";
    let authored = parse_attached_type_for_test(nested).expect("nested function type");
    let parameter = root.child(TypeRefNodeStep::FunctionParameter(0));
    assert_eq!(
        authored
            .source()
            .component_at(&root, TypeRefComponentRole::FunctionArrow),
        Some(&TextRange::new(9, 11))
    );
    assert_eq!(
        authored
            .source()
            .component_at(&parameter, TypeRefComponentRole::FunctionArrow),
        Some(&TextRange::new(3, 5))
    );
}

#[test]
fn nested_delimiters_belong_to_their_structural_node_even_when_grouped() {
    use TypeRefComponentRole as Role;
    let root = TypeRefNodePath::root();
    for (input, open, close, left, right) in [
        ("((A,B),C)", Role::TupleOpen, Role::TupleClose, 0, 8),
        ("(A, (B,C), D)", Role::TupleOpen, Role::TupleClose, 0, 12),
        ("((A,(B,C)))", Role::TupleOpen, Role::TupleClose, 1, 9),
        ("[[X]]", Role::SliceOpen, Role::SliceClose, 0, 4),
        ("([[X]])", Role::SliceOpen, Role::SliceClose, 1, 5),
    ] {
        let parsed = parse_attached_type_for_test(input).unwrap();
        let map = parsed.source();
        assert_eq!(
            map.component_at(&root, open),
            Some(&TextRange::new(left, left + 1))
        );
        assert_eq!(
            map.component_at(&root, close),
            Some(&TextRange::new(right, right + 1))
        );
        assert_eq!(
            map.component_at(&root, Role::Whole),
            Some(&TextRange::new(0, input.len()))
        );
        for (path, node) in map.nodes() {
            let components = map.components_at(path);
            assert!(components.iter().all(|component| component.owner() == path));
            assert!(
                components
                    .iter()
                    .any(|row| row.role() == Role::Whole && row.range() == node.whole())
            );
        }
        let missing = root.child(TypeRefNodeStep::TupleItem(7));
        assert!(map.components_at(&missing).is_empty());
    }
}

#[test]
fn type_roles_preserve_exact_tokens_through_groups_and_interleaved_arguments() {
    use crate::types::TypeRefAssociatedBindingPart as Binding;
    use TypeRefComponentRole as Role;
    let root = TypeRefNodePath::root();
    for (input, role, token) in [
        ("(Vec::<T>)", Role::GenericBase, "Vec"),
        ("(Vec <T>)", Role::GenericBase, "Vec"),
        ("(Never)", Role::NeverMarker, "Never"),
        ("(42)", Role::ConstInteger, "42"),
        (
            "((A,B) -> C) effects {io, clock}",
            Role::FunctionEffect { ordinal: 1 },
            "clock",
        ),
        (
            "Trait<A, Item = Vec<B>, C,>",
            Role::TraitArgument { ordinal: 1 },
            "C",
        ),
        (
            "Trait<A, Item = Vec<B>, C,>",
            Role::AssociatedBinding {
                ordinal: 0,
                part: Binding::Whole,
            },
            "Item = Vec<B>",
        ),
    ] {
        let parsed = parse_attached_type_for_test(input).unwrap();
        let range = parsed.source().component_at(&root, role).unwrap();
        assert_eq!(&input[range.start()..range.end()], token);
    }
}

#[test]
fn nested_constructors_do_not_capture_a_choice_or_reference_prefix() {
    let parsed = parse_attached_type_for_test("Vec<Outer<A | Inner<B>>>").unwrap();
    let argument = TypeRefNodeStep::GenericArgument(0);
    let nested = TypeRefNodePath::root().child(argument).child(argument);
    assert!(
        matches!(parsed.value_at(&nested), Some(TypeRef::Choice(alternatives)) if alternatives.len() == 2)
    );
    let parsed = parse_attached_type_for_test("Vec<&mut Inner<B>>").unwrap();
    assert!(
        matches!(parsed.value_at(&TypeRefNodePath::root().child(argument)), Some(TypeRef::Reference(reference)) if reference.kind().is_mutable())
    );
}

#[test]
fn reference_forms_preserve_kind_region_and_operator_ranges() {
    let fixtures = [
        ("&T", BorrowKind::Shared, None, None),
        (
            "&mut T",
            BorrowKind::Mutable,
            None,
            Some(TextRange::new(1, 4)),
        ),
        ("&'a T", BorrowKind::Shared, Some("a"), None),
        (
            "&'a mut T",
            BorrowKind::Mutable,
            Some("a"),
            Some(TextRange::new(4, 7)),
        ),
    ];
    for (source, kind, lifetime, mut_range) in fixtures {
        let TypeRef::Reference(reference) = parse_attached_type_for_test(source)
            .expect("reference parses")
            .into_value()
        else {
            panic!("expected reference type");
        };
        assert_eq!(reference.kind(), kind);
        assert_eq!(reference.amp_range(), TextRange::new(0, 1));
        assert_eq!(reference.mut_range(), mut_range);
        assert_eq!(reference.region().name().map(LifetimeName::name), lifetime);
        assert_eq!(reference.range(), TextRange::new(0, source.len()));
    }
}

#[test]
fn trivia_does_not_change_reference_mutability() {
    for source in ["& mut T", "&/* ownership */mut T", "&\nmut T"] {
        let TypeRef::Reference(reference) = parse_attached_type_for_test(source)
            .expect("reference parses")
            .into_value()
        else {
            panic!("expected reference type");
        };
        assert_eq!(reference.kind(), BorrowKind::Mutable);
    }
    let TypeRef::Reference(reference) = parse_attached_type_for_test("&mutable")
        .expect("reference parses")
        .into_value()
    else {
        panic!("expected reference type");
    };
    assert_eq!(reference.kind(), BorrowKind::Shared);
}

#[test]
fn nested_reference_ranges_use_original_type_offsets() {
    let TypeRef::Reference(outer) = parse_attached_type_for_test("  & &mut T  ")
        .expect("nested reference")
        .into_value()
    else {
        panic!("expected outer reference");
    };
    assert_eq!(outer.amp_range(), TextRange::new(2, 3));
    assert_eq!(outer.range(), TextRange::new(2, 10));

    let TypeRef::Reference(inner) = outer.referent() else {
        panic!("expected inner reference");
    };
    assert_eq!(inner.amp_range(), TextRange::new(4, 5));
    assert_eq!(inner.mut_range(), Some(TextRange::new(5, 8)));
    assert_eq!(inner.range(), TextRange::new(4, 10));
}

#[test]
fn references_inside_composite_types_keep_parent_offsets() {
    let TypeRef::Generic { args, .. } = parse_attached_type_for_test("Vec<&mut T>")
        .expect("generic")
        .into_value()
    else {
        panic!("expected generic");
    };
    let TypeRef::Reference(generic_reference) = &args[0] else {
        panic!("expected generic reference argument");
    };
    assert_eq!(generic_reference.amp_range(), TextRange::new(4, 5));
    assert_eq!(generic_reference.range(), TextRange::new(4, 10));

    let TypeRef::Tuple(items) = parse_attached_type_for_test("(&A, &mut B)")
        .expect("tuple")
        .into_value()
    else {
        panic!("expected tuple");
    };
    let TypeRef::Reference(first) = &items[0] else {
        panic!("expected first tuple reference");
    };
    let TypeRef::Reference(second) = &items[1] else {
        panic!("expected second tuple reference");
    };
    assert_eq!(first.range(), TextRange::new(1, 3));
    assert_eq!(second.range(), TextRange::new(5, 11));

    let TypeRef::Function {
        params,
        return_type,
        ..
    } = parse_attached_type_for_test("&A -> &mut B")
        .expect("function type")
        .into_value()
    else {
        panic!("expected function type");
    };
    let TypeRef::Reference(param) = &params[0] else {
        panic!("expected reference parameter");
    };
    let TypeRef::Reference(result) = return_type.as_ref() else {
        panic!("expected reference return");
    };
    assert_eq!(param.range(), TextRange::new(0, 2));
    assert_eq!(result.range(), TextRange::new(6, 12));
}

#[test]
fn invalid_region_order_and_missing_referent_are_typed() {
    let order = parse_attached_type_for_test("&mut 'a T").expect_err("invalid order must fail");
    assert_eq!(order.code(), "syntax.type.region_after_mut");
    assert_eq!(order.range(), Some(TextRange::new(5, 7)));

    for source in ["&", "&mut", "&'a"] {
        let error = parse_attached_type_for_test(source).expect_err("missing referent must fail");
        assert_eq!(error.code(), "syntax.type.reference_missing_referent");
        assert_eq!(
            error.range(),
            Some(TextRange::new(source.len(), source.len()))
        );
    }
}

#[test]
fn reference_prefix_binds_tighter_than_type_choice() {
    let TypeRef::Choice(alternatives) = parse_attached_type_for_test("&A | B")
        .expect("choice parses")
        .into_value()
    else {
        panic!("expected choice type");
    };
    assert!(matches!(alternatives[0], TypeRef::Reference(_)));
    assert!(matches!(alternatives[1], TypeRef::Path(_)));
}

#[test]
fn nominal_path_exposes_structural_heads_without_display_reconstruction() {
    for source in ["domain.Value", "Vec<I32>", "Iterator<Item = I32>"] {
        let authored = parse_attached_type_for_test(source).expect("nominal type parses");
        assert!(authored.value().nominal_path().is_some(), "{source}");
    }
    for source in ["!", "(A, B)", "A -> B", "&A", "[A]"] {
        let authored = parse_attached_type_for_test(source).expect("non-nominal type parses");
        assert!(authored.value().nominal_path().is_none(), "{source}");
    }
}

#[test]
fn named_reference_region_retains_exact_token() {
    let TypeRef::Reference(reference) = parse_attached_type_for_test("&'scene Value")
        .expect("named region parses")
        .into_value()
    else {
        panic!("expected reference type");
    };
    assert!(matches!(
        reference.region(),
        RegionSyntax::Named { range, .. } if *range == TextRange::new(1, 7)
    ));
}
