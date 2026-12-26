//! Filter is a normal callback loop. It keeps source order and can shrink
//! fixed-size inputs, so a filter alone cannot select numeric map control.
use super::*;

callable_case!(
    selected_fields,
    r"
struct ChoiceRow { enabled: bool, score: i64 }
flow main() -> i64 {
    let choices: Vec<ChoiceRow> = [
        ChoiceRow { enabled = true, score = 40i64 },
        ChoiceRow { enabled = false, score = 77i64 },
        ChoiceRow { enabled = true, score = 2i64 }
    ]
    return choices.filter(_.enabled).map(_.score).sum()
}
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    nested_data_last_and_multiline_steps,
    r"
struct ChoiceRow { enabled: bool, score: i64 }
flow main() -> i64 {
    let rows: Vec<ChoiceRow> = [
        ChoiceRow { enabled = true, score = 21i64 },
        ChoiceRow { enabled = false, score = 99i64 }
    ]
    let direct = map(_.score)(filter(_.enabled)(rows))
    let selected = rows
        |> filter(_.enabled)
        |> map(_.score)
    return direct.sum() + selected.sum()
}
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    compared_argument_and_multiline_selection,
    r"
struct ChoiceRow { score: i64 }
fn limit() -> i64 { 10i64 }
fn both(left: bool, right: bool) -> bool { left && right }
flow main() -> i64 {
    let rows: Vec<ChoiceRow> = [
        ChoiceRow { score = 2i64 },
        ChoiceRow { score = 100i64 }
    ]
    let kept = rows
        .filter(|row| both(row.score < limit(), row.score > 0i64))
        .map(_.score)
    return 40i64 + kept.sum()
}
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    partial_and_pipe,
    r"
fn positive(x: i64) -> bool { x > 0i64 }
flow main() -> i64 {
    let values: Vec<i64> = [40i64, -1i64, 2i64]
    let select_positive: Vec<i64> -> Vec<i64> effects {} = filter(positive)
    let a = select_positive(values).sum()
    let b = filter(positive)(values).sum()
    let c = values |> filter(positive)
    return a + b - c.sum()
}
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    shortened_array,
    r"
fn selected(values: Array<i64, 4>, threshold: i64) -> Vec<i64> {
    values.filter(|item| item >= threshold)
}
flow main() -> i64 {
    let kept = selected([2i64, -1i64, 4i64, 0i64], 2i64)
    return kept[0usize] + 10i64 * kept[1usize]
}
",
    RuntimeValue::i64(42),
    "42"
);

callable_case!(
    no_items,
    r"
fn fail(x: i64) -> bool { 1i64 / x > 0i64 }
flow main() -> i64 {
    let items = Vec<i64>::with_capacity(0usize)
    let other: Vec<i64> = [1i64, 2i64]
    return items.filter(fail).sum() + other.filter(|n| n < 0i64).sum()
}
",
    RuntimeValue::i64(0),
    "0"
);

callable_case!(
    binary16_filter_preserves_bits,
    r"
flow main() -> bool {
    let values: Vec<f16> = [-0f16, 2f16, 1.5f16]
    let kept = values.filter(|x| x < 2f16)
    return kept.len() == 2usize && std.f16.to_bits(kept[0usize]) == 0x8000u16 && kept[1usize] == 1.5f16
}
",
    RuntimeValue::Bool(true),
    "true"
);

#[test]
fn a_predicate_must_return_bool_and_a_filter_cannot_promise_an_array_length() {
    for body in [
        "fn bad(xs: Vec<i64>) -> Vec<i64> { xs.filter(|x| x + 1i64) }",
        "fn bad(xs: Array<i64, 3>) -> Array<i64, 3> { xs.filter(|x| x > 0i64) }",
    ] {
        assert!(compile_source(body).is_err(), "{body}");
    }
}
