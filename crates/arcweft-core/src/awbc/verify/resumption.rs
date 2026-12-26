//! A reusable resume proof belongs to one immutable executable instance.
//! Public bare-program validation runs the same verifier for the selected
//! function. Neither serialized frames nor a digest can supply the proof.

use super::{
    AwbcProgram, AwbcVerifyBudget, AwbcVerifyContext, AwbcVerifyError, CopyProof,
    RetainedScopeContour, code, structure,
};
use crate::awbc::{
    fiber::{FiberCursor, FiberScope},
    schema::AwbcFrameLayout,
};
use std::{borrow::Cow, sync::Arc};

pub(crate) struct VerifiedResumption {
    program: Arc<AwbcProgram>,
    functions: Vec<code::FunctionResume>,
}

impl VerifiedResumption {
    pub(crate) fn admit(
        program: Arc<AwbcProgram>,
        budget: AwbcVerifyBudget,
        context: AwbcVerifyContext<'_>,
    ) -> Result<Self, AwbcVerifyError> {
        let mut functions = Vec::new();
        structure::verify_program(&program, budget, context, Some(&mut functions))?;
        Ok(Self { program, functions })
    }

    pub(crate) fn program(&self) -> &Arc<AwbcProgram> {
        &self.program
    }
}

impl std::fmt::Debug for VerifiedResumption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VerifiedResumption")
            .field("functions", &self.functions.len())
            .finish_non_exhaustive()
    }
}

impl PartialEq for VerifiedResumption {
    fn eq(&self, other: &Self) -> bool {
        // Successful verification is deterministic for a given executable.
        self.program == other.program
    }
}

/// Read-only verification context for a live or inert frame group.
#[derive(Clone, Copy)]
pub(crate) struct ResumeValidation<'a> {
    program: &'a AwbcProgram,
    functions: Option<&'a [code::FunctionResume]>,
}

impl AwbcProgram {
    pub(in crate::awbc) fn resume_validation(&self) -> ResumeValidation<'_> {
        ResumeValidation {
            program: self,
            functions: None,
        }
    }
}

impl<'a> ResumeValidation<'a> {
    pub(crate) fn for_owner(
        program: &'a Arc<AwbcProgram>,
        proof: Option<&'a VerifiedResumption>,
    ) -> Self {
        Self {
            program,
            functions: proof
                .filter(|proof| Arc::ptr_eq(program, proof.program()))
                .map(|proof| proof.functions.as_slice()),
        }
    }

    pub(in crate::awbc) const fn program(self) -> &'a AwbcProgram {
        self.program
    }

    fn layout(self, cursor: FiberCursor) -> Result<&'a AwbcFrameLayout, AwbcVerifyError> {
        let invalid = || AwbcVerifyError::InvalidInvariant {
            at: "frame resume coordinate".to_owned(),
            message: "frame resume coordinate has a foreign function or block".to_owned(),
        };
        let block = self
            .program
            .blocks
            .get(cursor.block.index())
            .ok_or_else(invalid)?;
        if block.owner != cursor.function {
            return Err(invalid());
        }
        if cursor.instruction_offset > block.instructions.len {
            return Err(AwbcVerifyError::InvalidInvariant {
                at: "frame resume coordinate".to_owned(),
                message: "frame resume offset is outside the selected block".to_owned(),
            });
        }
        self.program
            .functions
            .get(cursor.function.index())
            .and_then(|function| {
                self.program
                    .frame_layouts
                    .get(function.frame_layout.index())
            })
            .ok_or_else(invalid)
    }

    fn requirements(
        self,
        cursor: FiberCursor,
    ) -> Result<Cow<'a, code::FunctionResume>, AwbcVerifyError> {
        let index = cursor.function.index();
        if let Some(functions) = self.functions {
            return Ok(Cow::Borrowed(&functions[index]));
        }
        let verifier = structure::prepare_verifier(
            self.program,
            AwbcVerifyBudget::default(),
            AwbcVerifyContext {
                require_entrypoint: false,
                supported_feature_bits: self.program.header.feature_bits,
                ..AwbcVerifyContext::default()
            },
        )?;
        code::standalone_resume_requirements(&verifier, index).map(Cow::Owned)
    }

    pub(in crate::awbc) fn verify_scope_stacks<'s, V: 's, G: 's>(
        self,
        stacks: impl IntoIterator<Item = (FiberCursor, &'s [FiberScope<V, G>])>,
    ) -> Result<(), AwbcVerifyError> {
        self.verify_retained_scope_stacks(stacks, RetainedScopeContour::Executing)
    }

    pub(in crate::awbc) fn verify_retained_scope_stacks<'s, V: 's, G: 's>(
        self,
        stacks: impl IntoIterator<Item = (FiberCursor, &'s [FiberScope<V, G>])>,
        contour: RetainedScopeContour,
    ) -> Result<(), AwbcVerifyError> {
        let mut previous: Option<(
            crate::awbc::schema::AwbcFunctionId,
            Cow<'a, code::FunctionResume>,
        )> = None;
        for (cursor, scopes) in stacks {
            let layout = self.layout(cursor)?;
            if scopes.is_empty() && layout.scopes.is_empty() {
                continue;
            }
            let requirements = match &mut previous {
                Some((function, facts)) if *function == cursor.function => facts,
                slot => &mut slot.insert((cursor.function, self.requirements(cursor)?)).1,
            };
            if !requirements.matches_scopes(cursor, layout, scopes, contour) {
                return Err(AwbcVerifyError::InvalidInvariant {
                    at: "saved scope stack".to_owned(),
                    message: "saved lexical scopes do not match the selected resume coordinate"
                        .to_owned(),
                });
            }
        }
        Ok(())
    }

    pub(in crate::awbc) fn copy_proofs_at(
        self,
        cursor: FiberCursor,
    ) -> Result<RegisterChecks<'a>, AwbcVerifyError> {
        let layout = self.layout(cursor)?;
        // Static Copy slots already receive their full guarantee from type
        // admission. A verified function has already made this distinction.
        if self.functions.is_none()
            && layout
                .slots
                .iter()
                .all(|slot| self.program.runtime_type_permits_copy(slot.ty))
        {
            return Ok(RegisterChecks::static_only());
        }
        Ok(RegisterChecks(Some((cursor, self.requirements(cursor)?))))
    }
}

pub(in crate::awbc) struct RegisterChecks<'a>(Option<(FiberCursor, Cow<'a, code::FunctionResume>)>);

impl RegisterChecks<'_> {
    pub(in crate::awbc) const fn static_only() -> Self {
        Self(None)
    }

    pub(in crate::awbc) fn get(&self, slot: usize) -> Option<&CopyProof> {
        let (cursor, facts) = self.0.as_ref()?;
        facts.copy_at(*cursor, slot)
    }
}
