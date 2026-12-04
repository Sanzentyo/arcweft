use super::{Command, fs, temp_arcw, workspace_path};

fn verify(path: &std::path::Path) -> (bool, serde_json::Value) {
    let output = Command::new(env!("CARGO_BIN_EXE_arcw"))
        .args(["verify", "--mode", "release", "--backend", "emit", "--json"])
        .arg(path)
        .output()
        .expect("run arcw verify");
    let report = serde_json::from_slice(&output.stdout).unwrap_or_else(|error| {
        panic!(
            "verification of {} returned {error}: {}\n{}",
            path.display(),
            String::from_utf8_lossy(&output.stderr),
            String::from_utf8_lossy(&output.stdout),
        );
    });
    (output.status.success(), report)
}

#[test]
fn release_verification_discharges_structural_proof_programs() {
    for (case, theorems) in [
        (
            "list",
            &[
                "append_nil",
                "append_assoc",
                "reverse_append",
                "reverse_reverse",
            ][..],
        ),
        ("tree", &["mirror_mirror"][..]),
        (
            "sort",
            &[
                "follows_insert",
                "insert_sorted",
                "sort_sorted",
                "insert_count",
                "sort_permutation",
            ][..],
        ),
        (
            "mini_compiler",
            &[
                "append_code_assoc",
                "compile_correct_suffix",
                "compile_correct",
            ][..],
        ),
    ] {
        let path = workspace_path(&format!("tests/fixtures/arcw/structural_proof/{case}.arcw"));
        let (success, report) = verify(&path);
        assert!(success, "{case}: {report:#}");
        assert_eq!(report["diagnostics"], serde_json::json!([]));
        assert_eq!(report["solver_checks"], serde_json::json!([]));
        let obligations = report["obligations"].as_array().expect("obligations");
        let proofs = report["proofs"].as_array().expect("proofs");
        assert_eq!(obligations.len(), theorems.len(), "{case}: {report:#}");
        assert_eq!(proofs.len(), theorems.len(), "{case}: {report:#}");
        for theorem in theorems {
            let proof = proofs
                .iter()
                .find(|row| row["id"] == *theorem)
                .expect(theorem);
            assert_eq!(proof["trust"]["kind"], "verified", "{case}.{theorem}");
            let obligation = obligations
                .iter()
                .find(|row| row["subject"] == *theorem)
                .expect(theorem);
            assert_eq!(
                obligation["discharge"]["kind"], "formal_proof",
                "{case}.{theorem}"
            );
            assert!(obligation["smt"].is_null(), "{case}.{theorem}");
        }
    }
}

#[test]
fn structural_proof_does_not_assume_the_unproved_constructor_case_or_a_partial_function() {
    let source = r"
enum Chain { Nil, Cons((i64, Chain)) }

fn append(xs: Chain, ys: Chain) -> Chain {
    match xs {
        .Nil => ys,
        .Cons((x, rest)) => .Cons((x, append(rest, ys))),
    }
}

fn repeat(xs: Chain) -> Chain {
    match xs {
        .Nil => .Nil,
        .Cons((_, _)) => repeat(xs),
    }
}

proof erase(xs: Chain)
ensures append(xs, .Nil) == .Nil
= ()

proof partial_is_total(xs: Chain)
ensures repeat(xs) == repeat(xs)
= ()
";
    let path = temp_arcw("structural-proof-unsound-conclusions", source);
    let (success, report) = verify(&path);
    fs::remove_file(path).expect("remove temporary source");
    assert!(!success, "{report:#}");
    let proofs = report["proofs"].as_array().expect("proofs");
    assert_eq!(proofs.len(), 2);
    for name in ["erase", "partial_is_total"] {
        let proof = proofs.iter().find(|row| row["id"] == name).expect(name);
        assert_eq!(proof["trust"]["kind"], "pending", "{name}: {report:#}");
    }
}

#[test]
fn structural_proof_checks_the_compiler_against_its_actual_instruction_semantics() {
    let fixture = workspace_path("tests/fixtures/arcw/structural_proof/mini_compiler.arcw");
    let original = fs::read_to_string(fixture).expect("read compiler fixture");
    let corrupted = original.replacen("left + right, rest", "left - right, rest", 1);
    assert_ne!(original, corrupted);
    let path = temp_arcw("structural-proof-subtracts-instead-of-adds", &corrupted);
    let (success, report) = verify(&path);
    fs::remove_file(path).expect("remove temporary source");
    assert!(!success, "{report:#}");
    let proofs = report["proofs"].as_array().expect("proofs");
    for name in ["compile_correct_suffix", "compile_correct"] {
        let proof = proofs.iter().find(|row| row["id"] == name).expect(name);
        assert_eq!(proof["trust"]["kind"], "pending", "{name}: {report:#}");
    }
    let associativity = proofs
        .iter()
        .find(|row| row["id"] == "append_code_assoc")
        .expect("append_code_assoc");
    assert_eq!(associativity["trust"]["kind"], "verified", "{report:#}");
}
