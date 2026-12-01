use arcweft_id::PublicId;
use arcweft_lang_hir::identity::ExprId;
use arcweft_lang_hir::stmt::{HirTrigger, HirUnsafeAuditIdentity};

fn any<T>() -> T {
    panic!("fixture must not run")
}

fn untyped_identity_inputs() {
    let _ = HirTrigger::Mark(any::<String>());
    let _ = HirTrigger::Mark(any::<PublicId>());
    let _ = HirTrigger::Mark(any::<ExprId>());
    let _ = HirUnsafeAuditIdentity::Accepted(any::<String>());
    let _ = HirUnsafeAuditIdentity::Accepted(any::<PublicId>());
    let _ = HirUnsafeAuditIdentity::Accepted(any::<ExprId>());
}

fn main() {}
