//! One presentation per suspension. Conditions are bool registers produced by
//! the ordinary Flow body and remain live while that body is suspended.

use super::{
    ActiveChoice, AwbcChoiceId, AwbcProductStepExecutor, AwbcResumePointId, ChoiceState, FlowEvent,
    ProductStepError, RuntimeStepInput, RuntimeStepOutput, RuntimeValue,
};
use crate::awbc::schema::{AwbcChoiceOption, AwbcProgram, AwbcRegisterId};
use crate::plan::ChoiceActivation;
use crate::runtime_id::RuntimeIdNamespace;
use arcweft_interaction_model::choice::ChoiceInstanceId;

pub(super) fn source_options(
    program: &AwbcProgram,
    choice: AwbcChoiceId,
) -> Option<&[AwbcChoiceOption]> {
    let range = program.choices.get(choice.index())?.options;
    program
        .choice_options
        .get(range.start as usize..range.checked_end()? as usize)
}

impl AwbcProductStepExecutor {
    /// Derive both the initial offer and the restored offer from checked code.
    /// Reading the retained registers cannot invoke the original expressions.
    pub(super) fn choice_from_frame(
        &self,
        choice: AwbcChoiceId,
        instance: ChoiceInstanceId,
    ) -> Result<ActiveChoice, ProductStepError> {
        let options = source_options(&self.program, choice)
            .ok_or_else(|| ProductStepError::Internal("invalid AWBC choice range".into()))?;
        let frame = self
            .fiber
            .active_frame()
            .map_err(|error| ProductStepError::Internal(error.to_string()))?;
        let availability = options
            .iter()
            .map(|option| {
                option
                    .conditions
                    .evaluate(|operand| match frame.register(*operand) {
                        Ok(RuntimeValue::Bool(value)) => Ok(*value),
                        _ => Err(ProductStepError::Type(
                            "choice condition needs an initialized bool".into(),
                        )),
                    })
            })
            .collect::<Result<_, _>>()?;
        let activation = ChoiceActivation {
            instance,
            availability,
        };
        if !activation.has_selection() {
            return Err(crate::value::AwbcRuntimeValueSnapshotError::NoSelectableOption.into());
        }
        let strings = &self.program.strings;
        let id = self.program.choices[choice.index()]
            .public_id
            .map(|id| strings[id.index()].clone());
        let offered = activation.presented(options, |option| {
            let id = arcweft_id::PublicId::try_new(strings[option.public_id.index()].clone())
                .map_err(|error| ProductStepError::Type(error.to_string()))?;
            Ok::<_, ProductStepError>((id, strings[option.label.index()].as_str()))
        })?;
        Ok(ActiveChoice {
            choice,
            activation,
            state: ChoiceState::observed(id, offered),
        })
    }

    pub(super) fn present_choice(&mut self, choice: AwbcChoiceId, output: &mut RuntimeStepOutput) {
        if let Some(active) = &self.active_choice {
            if active.choice != choice {
                self.fail_with_error(
                    ProductStepError::Internal("overlapping AWBC choices".into()),
                    output,
                );
            }
            return;
        }
        let offered = self
            .next_choice_instance
            .take_next(RuntimeIdNamespace::ChoiceInstance)
            .map_err(|error| ProductStepError::Internal(error.to_string()))
            .and_then(|instance| self.choice_from_frame(choice, ChoiceInstanceId::new(instance)));
        match offered {
            Ok(active) => {
                output.flow_events.push(FlowEvent::ChoicePresented {
                    id: active.state.id().map(str::to_owned),
                    options: active.state.options().to_vec(),
                });
                self.active_choice = Some(active);
            }
            Err(error) => self.fail_with_error(error, output),
        }
    }

    pub(super) fn resume_choice(
        &mut self,
        choice: AwbcChoiceId,
        destination: AwbcRegisterId,
        resume: AwbcResumePointId,
        input: &RuntimeStepInput,
        output: &mut RuntimeStepOutput,
    ) -> bool {
        let Some(active) = self
            .active_choice
            .as_ref()
            .filter(|active| active.choice == choice)
        else {
            self.fail_with_error(
                ProductStepError::Internal("choice lost its presentation".into()),
                output,
            );
            return false;
        };
        let position = match input.choice_position(&active.state) {
            Ok(Some(position)) => position,
            Ok(None) => return false,
            Err(diagnostic) => {
                output.diagnostics.push(diagnostic);
                return false;
            }
        };
        let instance = active.activation.instance;
        let id = active.state.id().map(str::to_owned);
        let selected = active.state.options()[position].id.as_str().to_owned();
        let ordinal = active
            .activation
            .source_position(position)
            .expect("admitted visible option");
        let option_index = self.program.choices[choice.index()].options.start
            + u32::try_from(ordinal).expect("verified table ordinal");
        let option = self.program.choice_options[option_index as usize].clone();
        let source = self.fiber.cursor;
        if let Err(error) = self.fiber.active_frame_mut().and_then(|frame| {
            frame.set_register(destination, RuntimeValue::String(selected.clone()))
        }) {
            self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
            return false;
        }
        output.flow_events.push(FlowEvent::ChoiceSelected {
            id,
            instance,
            option: selected,
        });
        for effect in option.effects {
            self.emit_effect(effect, &[], output);
        }
        if let Some(effect) = option.out_effect {
            self.emit_effect(effect, &[], output);
        }
        self.active_choice = None;
        if !self.resume_at(resume, output) {
            return false;
        }
        if let Some(target) = option.target {
            let prepared = match self
                .fiber
                .prepare_root_replacement(&self.program, target, &[])
            {
                Ok(prepared) => prepared,
                Err(error) => {
                    self.fail_with_error(ProductStepError::Internal(error.to_string()), output);
                    return false;
                }
            };
            self.fiber.stage_flow_transfer(
                prepared,
                Vec::new(),
                crate::awbc::fiber::FiberFlowTransferOrigin::Choice {
                    source,
                    option: option_index,
                },
            );
        }
        true
    }
}
