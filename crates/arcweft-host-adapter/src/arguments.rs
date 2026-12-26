//! Bind fixed host arguments to the actual ABI declaration before decoding values.
use arcweft_adapter_context::manifest::{
    AdapterHostCall, AdapterManifest, AdapterParameterPassing as Passing, AdapterParameterPresence,
    AdapterTypeKind,
};
use arcweft_core::task::HostTaskRequest;
use arcweft_core::value::{RuntimePayload, RuntimeValue, RuntimeVariantValue};
use thiserror::Error;

/// Resolved required parameters in declaration order, borrowing the original values.
#[derive(Debug)]
pub struct HostCallArgs<'a> {
    call: &'a AdapterHostCall,
    values: Vec<&'a RuntimeValue>,
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum HostCallArgumentError {
    #[error("expected a custom host request")]
    NotCustom,
    #[error("the adapter does not export host call `{call}`")]
    UnknownCall { call: String },
    #[error("host call `{call}` does not match the selected manifest contract")]
    Contract { call: String },
    #[error("host call `{call}` requires a single fixed group of required parameters")]
    UnsupportedSignature { call: String },
    #[error("unexpected positional host argument #{index}")]
    ExtraPositional { index: usize },
    #[error("unknown named host argument `{name}`")]
    UnknownName { name: String },
    #[error("host argument #{index} was supplied more than once")]
    Duplicate { index: usize },
    #[error("missing host argument #{index}")]
    Missing { index: usize },
    #[error("host argument #{index} requires {expected:?}, got {actual}")]
    Type {
        index: usize,
        expected: Box<AdapterTypeKind>,
        actual: &'static str,
    },
}

impl<'a> HostCallArgs<'a> {
    /// Resolve one fixed group. Rest and defaulted parameters require their own
    /// call semantics and cannot be silently treated as single required slots.
    pub fn bind_required(
        request: &'a HostTaskRequest,
        manifest: &'a AdapterManifest,
    ) -> Result<Self, HostCallArgumentError> {
        use HostCallArgumentError as Error;
        let HostTaskRequest::Custom {
            args,
            named_args,
            manifest_contract,
            ..
        } = request
        else {
            return Err(Error::NotCustom);
        };
        let id = request.host_call_id();
        let Some(call) = manifest.host_calls().iter().find(|call| call.id() == id) else {
            return Err(Error::UnknownCall { call: id });
        };
        if manifest_contract.is_some_and(|digest| digest != call.contract_digest()) {
            return Err(Error::Contract { call: id });
        }
        let [group] = call.signature().groups() else {
            return Err(Error::UnsupportedSignature { call: id });
        };
        let params = group.parameters();
        let mut slots = vec![None; params.len()];
        let mut positional = args.iter();
        for (param, slot) in params.iter().zip(&mut slots) {
            if param.presence() != AdapterParameterPresence::Required {
                return Err(Error::UnsupportedSignature { call: id });
            }
            match param.passing() {
                Passing::PositionalOnly | Passing::PositionalOrNamed => {
                    *slot = positional.next().map(RuntimePayload::value);
                }
                Passing::NamedOnly => {}
                Passing::RestNamed | Passing::RestPositional => {
                    return Err(Error::UnsupportedSignature { call: id });
                }
            }
        }
        if positional.len() != 0 {
            return Err(Error::ExtraPositional {
                index: args.len() - positional.len(),
            });
        }
        for argument in named_args {
            let Some(index) = params.iter().position(|param| {
                matches!(
                    param.passing(),
                    Passing::PositionalOrNamed | Passing::NamedOnly
                ) && param
                    .name()
                    .is_some_and(|name| name.as_str() == argument.name)
            }) else {
                return Err(Error::UnknownName {
                    name: argument.name.clone(),
                });
            };
            if slots[index].replace(argument.value.value()).is_some() {
                return Err(Error::Duplicate { index });
            }
        }
        let values = slots
            .into_iter()
            .enumerate()
            .map(|(index, value)| value.ok_or(Error::Missing { index }))
            .collect::<Result<_, _>>()?;
        Ok(Self { call, values })
    }

    #[must_use]
    pub const fn call(&self) -> &'a AdapterHostCall {
        self.call
    }

    #[must_use]
    pub fn as_slice(&self) -> &[&'a RuntimeValue] {
        &self.values
    }

    fn project<T>(
        &self,
        index: usize,
        extract: impl FnOnce(&'a RuntimeValue) -> Option<T>,
    ) -> Result<T, HostCallArgumentError> {
        let value = self
            .values
            .get(index)
            .copied()
            .ok_or(HostCallArgumentError::Missing { index })?;
        extract(value).ok_or_else(|| HostCallArgumentError::Type {
            index,
            expected: Box::new(
                self.call.signature().groups()[0].parameters()[index]
                    .ty()
                    .clone(),
            ),
            actual: value.type_name(),
        })
    }

    pub fn string(&self, index: usize) -> Result<&'a str, HostCallArgumentError> {
        self.project(index, |value| match value {
            RuntimeValue::String(s) => Some(s.as_str()),
            _ => None,
        })
    }

    pub fn bool(&self, index: usize) -> Result<bool, HostCallArgumentError> {
        self.project(index, |value| match value {
            RuntimeValue::Bool(value) => Some(*value),
            _ => None,
        })
    }

    pub fn i32(&self, index: usize) -> Result<i32, HostCallArgumentError> {
        self.project(index, |value| match value {
            RuntimeValue::Int(value) => value.exact_i32(),
            _ => None,
        })
    }

    pub fn u32(&self, index: usize) -> Result<u32, HostCallArgumentError> {
        self.project(index, |value| match value {
            RuntimeValue::UInt(value) => value.exact_u32(),
            _ => None,
        })
    }

    pub fn variant(&self, index: usize) -> Result<&'a RuntimeVariantValue, HostCallArgumentError> {
        self.project(index, |value| match value {
            RuntimeValue::Variant(variant) => Some(variant),
            _ => None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_adapter_context::standard;
    use arcweft_core::value::{RuntimeInt, RuntimePayload};

    #[test]
    fn malformed_cli_arguments_reject_before_decoding_or_issuing_an_operation() {
        use HostCallArgumentError as Error;
        let manifest = standard::native_cli_manifest();
        let input = |count: usize, names: &[&str]| {
            HostTaskRequest::custom_with_named_args(
                "cli",
                "exit",
                (0..count).map(|_| RuntimePayload::from(RuntimeValue::Int(RuntimeInt::i32(7)))),
                names.iter().map(|name| {
                    (
                        (*name).to_owned(),
                        RuntimePayload::from(RuntimeValue::Int(RuntimeInt::i32(7))),
                    )
                }),
            )
        };
        for (request, expected) in [
            (input(0, &[]), Error::Missing { index: 0 }),
            (input(2, &[]), Error::ExtraPositional { index: 1 }),
            (
                input(0, &["other"]),
                Error::UnknownName {
                    name: "other".to_owned(),
                },
            ),
            (input(1, &["code"]), Error::Duplicate { index: 0 }),
            (input(0, &["code", "code"]), Error::Duplicate { index: 0 }),
        ] {
            assert_eq!(
                HostCallArgs::bind_required(&request, &manifest).unwrap_err(),
                expected
            );
        }
        for request in [input(1, &[]), input(0, &["code"])] {
            assert_eq!(
                HostCallArgs::bind_required(&request, &manifest)
                    .unwrap()
                    .i32(0),
                Ok(7)
            );
        }
        let wide = HostTaskRequest::custom(
            "cli",
            "exit",
            [RuntimePayload::from(RuntimeValue::Int(RuntimeInt::i64(7)))],
        );
        assert!(
            matches!(HostCallArgs::bind_required(&wide, &manifest).unwrap().i32(0),
            Err(Error::Type { index: 0, expected, .. }) if *expected == AdapterTypeKind::I32)
        );
    }
}
