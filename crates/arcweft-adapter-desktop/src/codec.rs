use arcweft_adapter_context::manifest::AdapterManifest;
use arcweft_core::{
    pattern::{RuntimeCheckedType, RuntimeVariantIdentity},
    task::{BoundTaskOutcome, HostTaskRequest},
    value::{RuntimeValue, RuntimeVariantValue},
};
use arcweft_desktop_contract::{
    DesktopError, DesktopRequest, DesktopResponse, OwnedCursorRequest, OwnedWindowRequest,
    PhysicalPosition, PhysicalRect, PhysicalSize, WindowTarget,
};
use arcweft_host_adapter::{
    HostCallArgs, HostCallArgumentError, HostTaskCompletion, HostTaskMetrics, HostTaskOutcome,
};

use crate::manifest::{
    CURSOR_ICON, DESKTOP_CAPABILITIES_CALL, DesktopEnum, OwnedOperation, WINDOW_MODE,
};

#[derive(Debug, Eq, PartialEq, thiserror::Error)]
pub(crate) enum DesktopRequestError {
    #[error(transparent)]
    Argument(#[from] HostCallArgumentError),
    #[error("desktop host call {call} has no typed decoder")]
    NoDecoder { call: String },
    #[error("desktop request domain does not match host call {call}")]
    Domain { call: String },
    #[error("variant {case} does not belong to {expected}")]
    VariantOwner {
        expected: &'static str,
        case: String,
    },
    #[error("{owner}.{case} must not carry a payload")]
    UnexpectedPayload { owner: &'static str, case: String },
    #[error("unknown {owner} case #{ordinal} {case}")]
    UnknownCase {
        owner: &'static str,
        ordinal: u32,
        case: String,
    },
}

pub(crate) fn decode_request(
    request: &HostTaskRequest,
    manifest: &AdapterManifest,
) -> Result<DesktopRequest, DesktopRequestError> {
    let args = HostCallArgs::bind_required(request, manifest)?;
    let id = args.call().id();
    if id == DESKTOP_CAPABILITIES_CALL {
        return Ok(DesktopRequest::Capabilities);
    }
    let operation = OwnedOperation::lookup(id).ok_or_else(|| DesktopRequestError::NoDecoder {
        call: id.to_owned(),
    })?;
    let target = WindowTarget::PrimaryOwned;
    Ok(match operation {
        OwnedOperation::SetTitle => DesktopRequest::OwnedWindow(OwnedWindowRequest::SetTitle {
            target,
            title: args.string(0)?.to_owned(),
        }),
        OwnedOperation::SetBounds => DesktopRequest::OwnedWindow(OwnedWindowRequest::SetBounds {
            target,
            bounds: PhysicalRect {
                position: PhysicalPosition {
                    x: args.i32(0)?,
                    y: args.i32(1)?,
                },
                size: PhysicalSize {
                    width: args.u32(2)?,
                    height: args.u32(3)?,
                },
            },
        }),
        OwnedOperation::SetMode => DesktopRequest::OwnedWindow(OwnedWindowRequest::SetMode {
            target,
            mode: WINDOW_MODE.decode(args.variant(0)?)?,
        }),
        OwnedOperation::RequestFocus => {
            DesktopRequest::OwnedWindow(OwnedWindowRequest::RequestFocus { target })
        }
        OwnedOperation::RequestClose => {
            DesktopRequest::OwnedWindow(OwnedWindowRequest::RequestClose { target })
        }
        OwnedOperation::SetIcon => DesktopRequest::OwnedCursor(OwnedCursorRequest::SetIcon {
            target,
            icon: CURSOR_ICON.decode(args.variant(0)?)?,
        }),
        OwnedOperation::SetVisible => DesktopRequest::OwnedCursor(OwnedCursorRequest::SetVisible {
            target,
            visible: args.bool(0)?,
        }),
        OwnedOperation::SetPosition => {
            DesktopRequest::OwnedCursor(OwnedCursorRequest::SetPosition {
                target,
                position: PhysicalPosition {
                    x: args.i32(0)?,
                    y: args.i32(1)?,
                },
            })
        }
    })
}

impl<T: Copy> DesktopEnum<T> {
    fn decode(&self, value: &RuntimeVariantValue) -> Result<T, DesktopRequestError> {
        let semantic = self.semantic_type();
        if !matches!(value.owner(), RuntimeVariantIdentity::Nominal { nominal, semantic_identity, .. }
            if *semantic_identity == semantic &&
               *nominal == arcweft_core::entry::RuntimeNominalTypeId::from_checked_digest(*semantic.as_bytes()))
        {
            return Err(DesktopRequestError::VariantOwner {
                expected: self.name,
                case: value.name().to_owned(),
            });
        }
        if value.payload().is_some() {
            return Err(DesktopRequestError::UnexpectedPayload {
                owner: self.name,
                case: value.name().to_owned(),
            });
        }
        usize::try_from(value.ordinal())
            .ok()
            .and_then(|ordinal| self.cases.get(ordinal))
            .filter(|(name, _)| *name == value.name())
            .map(|(_, case)| *case)
            .ok_or_else(|| DesktopRequestError::UnknownCase {
                owner: self.name,
                ordinal: value.ordinal(),
                case: value.name().to_owned(),
            })
    }
}

pub(crate) fn outcome(
    request: &DesktopRequest,
    contract: &BoundTaskOutcome,
    result: Result<DesktopResponse, DesktopError>,
) -> HostTaskOutcome {
    match result {
        Ok(response) => {
            let metrics = metrics(request, &response);
            let completion = serde_json::to_string(&response)
                .map(RuntimeValue::String)
                .map_err(|error| format!("failed to encode desktop response: {error}"))
                .and_then(|value| {
                    contract
                        .try_result_ok(value)
                        .map_err(|error| error.to_string())
                })
                .map_or_else(HostTaskCompletion::Failed, HostTaskCompletion::Ready);
            HostTaskOutcome {
                completion,
                metrics,
            }
        }
        Err(error) => {
            let completion = (|| {
                let Some(RuntimeCheckedType::Opaque { owner }) = contract
                    .result_error_checked()
                    .map_err(|error| error.to_string())?
                else {
                    return Err("desktop task has no exact opaque domain-error contract".to_owned());
                };
                let encoded = serde_json::to_string(&error).map_err(|source| source.to_string())?;
                let error = owner
                    .try_wrap(RuntimeValue::String(encoded))
                    .map_err(|error| error.to_string())?;
                contract
                    .try_result_err(error)
                    .map_err(|error| error.to_string())
            })()
            .map_or_else(HostTaskCompletion::Failed, HostTaskCompletion::Ready);
            HostTaskOutcome {
                completion,
                metrics: HostTaskMetrics::default(),
            }
        }
    }
}

fn metrics(request: &DesktopRequest, response: &DesktopResponse) -> HostTaskMetrics {
    use arcweft_desktop_contract::{UserFileRequest, UserFileResponse};

    match (request, response) {
        (
            DesktopRequest::UserFile(UserFileRequest::ReadText { .. }),
            DesktopResponse::UserFile(UserFileResponse::Text(text)),
        ) => HostTaskMetrics {
            read_ops: 1,
            bytes_read: text.len(),
            ..HostTaskMetrics::default()
        },
        (
            DesktopRequest::UserFile(UserFileRequest::ReadBytes { .. }),
            DesktopResponse::UserFile(UserFileResponse::Bytes(bytes)),
        ) => HostTaskMetrics {
            read_ops: 1,
            bytes_read: bytes.len(),
            ..HostTaskMetrics::default()
        },
        (DesktopRequest::UserFile(UserFileRequest::WriteText { text, .. }), _) => HostTaskMetrics {
            write_ops: 1,
            bytes_written: text.len(),
            ..HostTaskMetrics::default()
        },
        (DesktopRequest::UserFile(UserFileRequest::WriteBytes { bytes, .. }), _) => {
            HostTaskMetrics {
                write_ops: 1,
                bytes_written: bytes.len(),
                ..HostTaskMetrics::default()
            }
        }
        _ => HostTaskMetrics::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        DESKTOP_CURSOR_ICON_TYPE, DESKTOP_WINDOW_MODE_TYPE,
        manifest::{desktop_files_read_manifest, desktop_owned_window_manifest, rust_type_path},
    };
    use arcweft_adapter_context::manifest::AdapterTypeKind;
    use arcweft_core::value::{RuntimeInt, RuntimePayload, RuntimeUInt};

    fn assert_enum_requests<T: Copy>(
        manifest: &AdapterManifest,
        owner: &DesktopEnum<T>,
        (domain, operation): (&str, &str),
        expected: impl Fn(T) -> DesktopRequest,
        (other_domain, other_operation, other_type): (&str, &str, &'static str),
    ) {
        for (ordinal, &(name, value)) in owner.cases.iter().enumerate() {
            let payload = variant_arg(manifest, owner, u32::try_from(ordinal).unwrap(), false);
            let valid = HostTaskRequest::custom(domain, operation, [payload.clone()]);
            assert_eq!(decode_request(&valid, manifest), Ok(expected(value)));
            let wrong = HostTaskRequest::custom(other_domain, other_operation, [payload]);
            assert_eq!(
                decode_request(&wrong, manifest),
                Err(DesktopRequestError::VariantOwner {
                    expected: other_type,
                    case: name.to_owned()
                })
            );
        }
    }

    #[test]
    fn desktop_enums_require_their_declared_owners_even_when_ordinals_overlap() {
        let manifest = desktop_owned_window_manifest();
        let window = "desktop.window.owned";
        let cursor = "desktop.cursor.owned";
        assert_enum_requests(
            &manifest,
            &WINDOW_MODE,
            (window, "set_mode"),
            |mode| {
                DesktopRequest::OwnedWindow(OwnedWindowRequest::SetMode {
                    target: WindowTarget::PrimaryOwned,
                    mode,
                })
            },
            (cursor, "set_icon", DESKTOP_CURSOR_ICON_TYPE),
        );
        assert_enum_requests(
            &manifest,
            &CURSOR_ICON,
            (cursor, "set_icon"),
            |icon| {
                DesktopRequest::OwnedCursor(OwnedCursorRequest::SetIcon {
                    target: WindowTarget::PrimaryOwned,
                    icon,
                })
            },
            (window, "set_mode", DESKTOP_WINDOW_MODE_TYPE),
        );
    }

    #[test]
    fn reordered_cases_do_not_change_the_registered_desktop_abi() {
        let manifest = desktop_owned_window_manifest();
        let mode = variant_arg(&manifest, &WINDOW_MODE, 1, true);
        let call = HostTaskRequest::custom("desktop.window.owned", "set_mode", [mode]);
        assert_eq!(
            decode_request(&call, &manifest),
            Err(DesktopRequestError::UnknownCase {
                owner: DESKTOP_WINDOW_MODE_TYPE,
                ordinal: 1,
                case: "Normal".to_owned()
            })
        );
    }

    #[test]
    fn set_bounds_uses_manifest_order_for_mixed_and_named_arguments() {
        let manifest = desktop_owned_window_manifest();
        let x = RuntimePayload::from(RuntimeValue::Int(RuntimeInt::I32(-21)));
        let y = RuntimePayload::from(RuntimeValue::Int(RuntimeInt::I32(42)));
        let width = RuntimePayload::from(RuntimeValue::UInt(RuntimeUInt::U32(800)));
        let height = RuntimePayload::from(RuntimeValue::UInt(RuntimeUInt::U32(600)));
        let fields = [("x", x), ("y", y), ("width", width), ("height", height)];
        for split in 0..=fields.len() {
            let (positional, named) = fields.split_at(split);
            let call = HostTaskRequest::custom_with_named_args(
                "desktop.window.owned",
                "set_bounds",
                positional.iter().map(|(_, value)| value.clone()),
                named
                    .iter()
                    .rev()
                    .map(|(name, value)| ((*name).to_owned(), value.clone())),
            );
            assert_eq!(
                decode_request(&call, &manifest),
                Ok(DesktopRequest::OwnedWindow(OwnedWindowRequest::SetBounds {
                    target: WindowTarget::PrimaryOwned,
                    bounds: PhysicalRect {
                        position: PhysicalPosition { x: -21, y: 42 },
                        size: PhysicalSize {
                            width: 800,
                            height: 600
                        },
                    },
                }))
            );
        }
        let mut values = fields.map(|(_, value)| value);
        values[2] = RuntimeValue::Int(RuntimeInt::I32(800)).into();
        let call = HostTaskRequest::custom("desktop.window.owned", "set_bounds", values);
        assert!(matches!(decode_request(&call, &manifest),
            Err(DesktopRequestError::Argument(HostCallArgumentError::Type { index: 2, expected, .. }))
                if *expected == AdapterTypeKind::U32));
    }

    #[test]
    fn desktop_rejects_extra_arguments_even_when_positional_count_is_correct() {
        let manifest = desktop_owned_window_manifest();
        let call = HostTaskRequest::custom_with_named_args(
            "desktop.window.owned",
            "set_title",
            [RuntimePayload::from("first")],
            [("title".to_owned(), RuntimePayload::from("second"))],
        );
        assert_eq!(
            decode_request(&call, &manifest),
            Err(DesktopRequestError::Argument(
                HostCallArgumentError::Duplicate { index: 0 }
            ))
        );
        let call = HostTaskRequest::custom_with_named_args(
            "desktop.window.owned",
            "request_focus",
            [],
            [("title".to_owned(), RuntimePayload::from("extra"))],
        );
        assert_eq!(
            decode_request(&call, &manifest),
            Err(DesktopRequestError::Argument(
                HostCallArgumentError::UnknownName {
                    name: "title".to_owned()
                }
            ))
        );
    }

    #[test]
    fn typed_owned_cursor_icon_rejects_string_payload() {
        let manifest = desktop_owned_window_manifest();
        let call = HostTaskRequest::custom(
            "desktop.cursor.owned",
            "set_icon",
            [RuntimePayload::from("pointer")],
        );
        assert!(matches!(decode_request(&call, &manifest),
            Err(DesktopRequestError::Argument(HostCallArgumentError::Type { index: 0, expected, .. }))
                if matches!(*expected, AdapterTypeKind::Nominal { .. })));
    }

    #[test]
    fn desktop_unimplemented_calls_cannot_inject_a_json_request() {
        let manifest = desktop_files_read_manifest();
        let request = HostTaskRequest::custom(
            "desktop.files.user",
            "read",
            [RuntimePayload::from(r#"{"operation":"read_text"}"#)],
        );
        assert_eq!(
            decode_request(&request, &manifest),
            Err(DesktopRequestError::Argument(
                HostCallArgumentError::ExtraPositional { index: 0 }
            ))
        );
        let empty = HostTaskRequest::custom("desktop.files.user", "read", []);
        assert_eq!(
            decode_request(&empty, &manifest),
            Err(DesktopRequestError::NoDecoder {
                call: crate::DESKTOP_FILES_READ_CALL.to_owned(),
            })
        );
    }

    fn variant_arg<T>(
        manifest: &AdapterManifest,
        owner: &DesktopEnum<T>,
        ordinal: u32,
        reorder: bool,
    ) -> RuntimePayload {
        use arcweft_core::entry::{
            RuntimeNominalDeclarationId, RuntimeNominalSchemaBody, RuntimeNominalSchemaCase,
            RuntimeNominalSchemaDefinition, RuntimeNominalSchemaGraph,
            RuntimeNominalSchemaIdentity, RuntimeNominalTypeId, RuntimeSchemaLimits,
        };
        let declaration = manifest
            .rust_types()
            .iter()
            .map(|ty| ty.decl())
            .find(|ty| ty.path == rust_type_path(owner.name))
            .expect("declared desktop enum");
        let arcweft_rust_abi::ArcweftRustTypeKind::Enum { variants } = &declaration.kind else {
            panic!("desktop type is an enum");
        };
        let mut variants = variants.clone();
        if reorder {
            variants.swap(0, 1);
        }
        let semantic = owner.semantic_type();
        let graph = RuntimeNominalSchemaGraph::try_new(
            vec![RuntimeNominalSchemaDefinition::new(
                RuntimeNominalDeclarationId::from_bytes(*semantic.as_bytes()),
                RuntimeNominalSchemaIdentity::new(
                    RuntimeNominalTypeId::from_checked_digest(*semantic.as_bytes()),
                    semantic,
                ),
                vec![],
                RuntimeNominalSchemaBody::Variant {
                    cases: variants
                        .iter()
                        .enumerate()
                        .map(|(ordinal, case)| {
                            RuntimeNominalSchemaCase::new(
                                u32::try_from(ordinal).unwrap(),
                                case.name.clone(),
                                None,
                            )
                        })
                        .collect(),
                },
            )],
            RuntimeSchemaLimits::engine_default(),
        )
        .unwrap();
        let value = graph
            .try_variant_value(
                semantic,
                ordinal,
                None,
                RuntimeSchemaLimits::engine_default(),
            )
            .unwrap();
        RuntimePayload(value)
    }
}
