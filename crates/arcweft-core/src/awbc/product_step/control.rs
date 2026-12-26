use super::{AwbcProductStepExecutor, ProductStepError};
use crate::awbc::schema::AwbcTrapCode;
use crate::awbc::vm::VmObservation;
use crate::effect::{EffectControl, LineEffectRequest};
use crate::plan::FlowEvent;
use crate::step::RuntimeStepOutput;
use crate::value::RuntimeValue;

impl AwbcProductStepExecutor {
    /// Admit a terminating control failure while its producing instruction's
    /// original checkpoint still owns the bank, cursor, budget and arguments.
    pub(super) fn preflight_control_traps(
        &self,
        observations: &[VmObservation],
    ) -> Result<(), ProductStepError> {
        let trap = observations.iter().any(|observation| {
            let VmObservation::Effect { effect, args } = observation else {
                return false;
            };
            let super::MappedEffect::Line(effect) = self.program.map_product_effect(*effect, args)
            else {
                return false;
            };
            effect.failure_message().is_some()
        });
        if trap {
            self.program.preflight_fiber_unwinds(
                self.presentation.as_ref(),
                std::iter::once(&self.fiber),
            )?;
        }
        Ok(())
    }

    pub(super) fn apply_control_effects(
        &mut self,
        output: &mut RuntimeStepOutput,
        line_effects_before: usize,
    ) -> bool {
        let Some(effect) = output
            .effects
            .line
            .get(line_effects_before..)
            .into_iter()
            .flatten()
            .find_map(LineEffectRequest::control)
        else {
            return false;
        };
        match effect {
            EffectControl::Return(value) => {
                output.flow_events.push(FlowEvent::Return {
                    value: value.clone(),
                });
                if let Err(error) = self.fiber.mark_returned(Some(RuntimeValue::String(value))) {
                    self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
                }
            }
            EffectControl::Failed(message) => {
                self.fail_with_trap(AwbcTrapCode::ExplicitPanic, message, None, output);
            }
        }
        true
    }
}
