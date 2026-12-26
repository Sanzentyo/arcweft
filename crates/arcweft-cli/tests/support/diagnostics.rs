//! Assertions over the public project diagnostic report.

use serde_json::Value;
use std::process::Output;

pub(crate) fn rejection(output: &Output, stage: &str, code: &str) -> Value {
    assert_eq!(output.status.code(), Some(1), "{output:?}");
    let report: Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", String::from_utf8_lossy(&output.stderr)));
    assert_eq!(report["version"], 1);
    assert_eq!(report["status"], "denied", "{report}");
    let mut matching = report["diagnostics"]
        .as_array()
        .expect("project diagnostics")
        .iter()
        .filter(|row| row["diagnostic"]["code"] == code);
    let row = matching
        .next()
        .unwrap_or_else(|| panic!("missing {code}: {report}"));
    assert!(matching.next().is_none(), "duplicate {code}: {report}");
    assert_eq!(row["stage"], stage, "{row}");
    let diagnostic = &row["diagnostic"];
    assert_eq!(diagnostic["severity"], "error", "{row}");
    diagnostic.clone()
}

pub(crate) fn excerpt<'s>(source: &'s str, span: &Value) -> &'s str {
    &source[range(span)]
}

pub(crate) fn range(span: &Value) -> std::ops::Range<usize> {
    let offset = |key: &str| usize::try_from(span[key].as_u64().unwrap()).unwrap();
    offset("start")..offset("end")
}
