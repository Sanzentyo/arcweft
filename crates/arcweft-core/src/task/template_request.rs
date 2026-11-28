//! Request projection owned by the original Host task template.

use super::{
    AssetLoadKind, AudioDecodeRequest, FileReadBytesRequest, FileReadTextRequest,
    FileWriteBytesRequest, FileWriteTextRequest, HostCapabilityId, HostTaskRequest,
    HostTaskRequestKind, HostTaskRequestTemplate, HttpFetchRequest, HttpRespondRequest,
    ProcessRunRequest, RuntimeHostArgumentTemplate, RuntimeTaskProducerSourceError, ShaderRequest,
    SystemInfoKind, SystemInfoRequest, TtsRequest, WasmCallRequest,
};
use crate::value::{
    RuntimePayload, RuntimeRetainedValueAdmission, RuntimeValue, RuntimeVirtualPath,
    runtime_value_into_sequence_values,
};
use std::collections::VecDeque;

/// The complete operation selected by an original template before seal.
/// A custom capability is an explicit operation in its own right.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum HostTaskTemplateOperation<Capability = HostCapabilityId, Operation = String> {
    FileReadText,
    FileReadBytes,
    FileWriteText,
    FileWriteBytes,
    HttpFetch,
    HttpRespond,
    ProcessRun,
    AssetLoad(AssetLoadKind),
    ShaderCompile,
    AudioDecode,
    TtsSynthesis,
    WasmCall,
    SystemInfo(SystemInfoKind),
    Custom {
        capability: Capability,
        operation: Operation,
    },
}

type HostTaskOperationRef<'a> = HostTaskTemplateOperation<&'a HostCapabilityId, &'a str>;

impl HostTaskTemplateOperation {
    /// Namespace used for the executable capability check.
    #[must_use]
    pub fn capability(&self) -> &str {
        self.borrowed().host_call_parts().0
    }

    /// The adapter-facing call ID declared by the original operation.
    #[must_use]
    pub fn host_call_id(&self) -> String {
        self.borrowed().format_host_call_id()
    }

    fn borrowed(&self) -> HostTaskOperationRef<'_> {
        use HostTaskOperationRef as Borrowed;
        match self {
            Self::FileReadText => Borrowed::FileReadText,
            Self::FileReadBytes => Borrowed::FileReadBytes,
            Self::FileWriteText => Borrowed::FileWriteText,
            Self::FileWriteBytes => Borrowed::FileWriteBytes,
            Self::HttpFetch => Borrowed::HttpFetch,
            Self::HttpRespond => Borrowed::HttpRespond,
            Self::ProcessRun => Borrowed::ProcessRun,
            Self::AssetLoad(kind) => Borrowed::AssetLoad(*kind),
            Self::ShaderCompile => Borrowed::ShaderCompile,
            Self::AudioDecode => Borrowed::AudioDecode,
            Self::TtsSynthesis => Borrowed::TtsSynthesis,
            Self::WasmCall => Borrowed::WasmCall,
            Self::SystemInfo(kind) => Borrowed::SystemInfo(*kind),
            Self::Custom {
                capability,
                operation,
            } => Borrowed::Custom {
                capability,
                operation,
            },
        }
    }

    #[must_use]
    pub const fn kind(&self) -> HostTaskRequestKind {
        match self {
            Self::FileReadText => HostTaskRequestKind::FileReadText,
            Self::FileReadBytes => HostTaskRequestKind::FileReadBytes,
            Self::FileWriteText => HostTaskRequestKind::FileWriteText,
            Self::FileWriteBytes => HostTaskRequestKind::FileWriteBytes,
            Self::HttpFetch => HostTaskRequestKind::HttpFetch,
            Self::HttpRespond => HostTaskRequestKind::HttpRespond,
            Self::ProcessRun => HostTaskRequestKind::ProcessRun,
            Self::AssetLoad(_) => HostTaskRequestKind::AssetLoad,
            Self::ShaderCompile => HostTaskRequestKind::ShaderCompile,
            Self::AudioDecode => HostTaskRequestKind::AudioDecode,
            Self::TtsSynthesis => HostTaskRequestKind::TtsSynthesis,
            Self::WasmCall => HostTaskRequestKind::WasmCall,
            Self::SystemInfo(_) => HostTaskRequestKind::SystemInfo,
            Self::Custom { .. } => HostTaskRequestKind::Custom,
        }
    }

    pub(super) fn encode_control(&self, encoder: &mut super::semantic::TaskSemanticEncoder<'_>) {
        encoder.tag(self.kind().semantic_tag());
        match self {
            Self::AssetLoad(kind) => encoder.tag(kind.semantic_tag()),
            Self::SystemInfo(kind) => encoder.tag(kind.semantic_tag()),
            Self::Custom {
                capability,
                operation,
            } => {
                encoder.string(&capability.0);
                encoder.string(operation);
            }
            _ => {}
        }
    }
}

impl<'a> HostTaskOperationRef<'a> {
    fn format_host_call_id(self) -> String {
        let (capability, operation) = self.host_call_parts();
        format!("{capability}.{operation}")
    }

    fn host_call_parts(self) -> (&'a str, &'a str) {
        match self {
            Self::FileReadText => ("fs", "read_text"),
            Self::FileReadBytes => ("fs", "read_bytes"),
            Self::FileWriteText => ("fs", "write_text"),
            Self::FileWriteBytes => ("fs", "write_bytes"),
            Self::HttpFetch => ("http", "fetch"),
            Self::HttpRespond => ("http", "respond"),
            Self::ProcessRun => ("process", "run"),
            Self::AssetLoad(kind) => ("asset", kind.as_str()),
            Self::ShaderCompile => ("shader", "compile"),
            Self::AudioDecode => ("audio", "decode"),
            Self::TtsSynthesis => ("tts", "synthesize"),
            Self::WasmCall => ("wasm", "call"),
            Self::SystemInfo(kind) => ("system", kind.as_str()),
            Self::Custom {
                capability,
                operation,
            } => (&capability.0, operation),
        }
    }
}

impl HostTaskRequest {
    #[must_use]
    pub fn host_call_id(&self) -> String {
        self.descriptor_host_call_id()
    }
}

impl<P> HostTaskRequest<P> {
    pub(super) fn descriptor_host_call_id(&self) -> String {
        self.operation().format_host_call_id()
    }

    pub(crate) fn matches_template_operation(&self, operation: &HostTaskTemplateOperation) -> bool {
        !matches!(
            self,
            Self::Custom {
                manifest_contract: Some(_),
                ..
            }
        ) && self.operation() == operation.borrowed()
    }

    fn operation(&self) -> HostTaskOperationRef<'_> {
        use HostTaskOperationRef as Operation;
        match self {
            Self::FileReadText(_) => Operation::FileReadText,
            Self::FileReadBytes(_) => Operation::FileReadBytes,
            Self::FileWriteText(_) => Operation::FileWriteText,
            Self::FileWriteBytes(_) => Operation::FileWriteBytes,
            Self::HttpFetch(_) => Operation::HttpFetch,
            Self::HttpRespond(_) => Operation::HttpRespond,
            Self::ProcessRun(_) => Operation::ProcessRun,
            Self::AssetLoad(request) => Operation::AssetLoad(request.kind),
            Self::ShaderCompile(_) => Operation::ShaderCompile,
            Self::AudioDecode(_) => Operation::AudioDecode,
            Self::TtsSynthesis(_) => Operation::TtsSynthesis,
            Self::WasmCall(_) => Operation::WasmCall,
            Self::SystemInfo(request) => Operation::SystemInfo(request.kind),
            Self::Custom {
                capability,
                operation,
                ..
            } => Operation::Custom {
                capability,
                operation,
            },
        }
    }
}

impl HostTaskRequestTemplate {
    pub(crate) fn project_evaluated(
        &self,
        values: Vec<RuntimeValue>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<HostTaskRequest, RuntimeTaskProducerSourceError> {
        EvaluatedArguments::admit_and_group(&self.args, values, admission)?
            .project(&self.operation)
            .map_err(RuntimeTaskProducerSourceError::TemplateRequest)
    }
}

struct EvaluatedArguments {
    positional: VecDeque<RuntimeValue>,
    named: Vec<(String, RuntimeValue)>,
}

impl EvaluatedArguments {
    fn admit_and_group<Expression>(
        roles: &[RuntimeHostArgumentTemplate<Expression>],
        values: Vec<RuntimeValue>,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<Self, RuntimeTaskProducerSourceError> {
        use RuntimeTaskProducerSourceError::TemplateRequest;
        let mut positional_count = 0_usize;
        let mut named_count = 0;
        for (role, value) in roles.iter().zip(&values) {
            if role.name().is_some() {
                named_count += 1;
                continue;
            }
            let count = if role.is_spread() {
                match value {
                    RuntimeValue::Seq(items) => items.len(),
                    RuntimeValue::Tuple(items) => items.len(),
                    _ => {
                        return Err(TemplateRequest(
                            "task request spread requires a sequence".into(),
                        ));
                    }
                }
            } else {
                1
            };
            positional_count = positional_count.checked_add(count).ok_or_else(|| {
                TemplateRequest("expanded task request argument count overflows".into())
            })?;
        }
        admission.validate_metadata_collection(positional_count)?;
        admission.validate_metadata_collection(named_count)?;

        let mut positional = VecDeque::with_capacity(positional_count);
        let mut named = Vec::with_capacity(named_count);
        for (role, value) in roles.iter().zip(values) {
            if role.is_spread() {
                positional.extend(sequence(value).map_err(TemplateRequest)?);
            } else if let Some(name) = role.name() {
                named.push((name.to_owned(), value));
            } else {
                positional.push_back(value);
            }
        }
        Ok(Self { positional, named })
    }

    fn required(&mut self) -> Result<RuntimeValue, String> {
        self.positional
            .pop_front()
            .ok_or_else(|| "missing positional task request argument".into())
    }

    fn named(&mut self, name: &str) -> Option<RuntimeValue> {
        let index = self
            .named
            .iter()
            .position(|(candidate, _)| candidate == name)?;
        Some(self.named.remove(index).1)
    }

    fn named_string(&mut self, name: &str) -> Result<Option<String>, String> {
        self.named(name).map(string).transpose()
    }

    fn path(&mut self) -> Result<String, String> {
        RuntimeVirtualPath::try_from(&self.required()?)
            .map(|path| path.runtime_label())
            .map_err(|error| error.to_string())
    }

    fn project(mut self, operation: &HostTaskTemplateOperation) -> Result<HostTaskRequest, String> {
        use HostTaskTemplateOperation as Operation;
        let request = match operation {
            Operation::FileReadText => {
                HostTaskRequest::FileReadText(FileReadTextRequest { path: self.path()? })
            }
            Operation::FileReadBytes => {
                HostTaskRequest::FileReadBytes(FileReadBytesRequest { path: self.path()? })
            }
            Operation::FileWriteText => HostTaskRequest::FileWriteText(FileWriteTextRequest {
                path: self.path()?,
                text: string(self.required()?)?,
            }),
            Operation::FileWriteBytes => HostTaskRequest::FileWriteBytes(FileWriteBytesRequest {
                path: self.path()?,
                bytes: sequence(self.required()?)?
                    .into_iter()
                    .map(unsigned::<u8>)
                    .collect::<Result<_, _>>()?,
            }),
            Operation::HttpFetch => HostTaskRequest::HttpFetch(HttpFetchRequest {
                url: string(self.required()?)?,
                method: self.named_string("method")?.unwrap_or_else(|| "GET".into()),
                headers: self
                    .named("headers")
                    .map(pairs)
                    .transpose()?
                    .unwrap_or_default(),
                body: self.named("body").map(RuntimePayload::new),
            }),
            Operation::HttpRespond => HostTaskRequest::HttpRespond(HttpRespondRequest {
                request_id: string(self.required()?)?,
                status: self
                    .named("status")
                    .map(unsigned::<u16>)
                    .transpose()?
                    .unwrap_or(200),
                headers: self
                    .named("headers")
                    .map(pairs)
                    .transpose()?
                    .unwrap_or_default(),
                body: self.named("body").map(RuntimePayload::new),
            }),
            Operation::ProcessRun => HostTaskRequest::ProcessRun(ProcessRunRequest {
                program: string(self.required()?)?,
                args: self
                    .named("args")
                    .map(|value| sequence(value)?.into_iter().map(string).collect())
                    .transpose()?
                    .unwrap_or_default(),
                env: self
                    .named("env")
                    .map(pairs)
                    .transpose()?
                    .unwrap_or_default(),
            }),
            Operation::AssetLoad(kind) => {
                let RuntimeValue::EntityRef(reference) = self.required()? else {
                    return Err("asset request requires a catalog reference".into());
                };
                HostTaskRequest::AssetLoad(
                    kind.project_catalog_request(&reference)
                        .map_err(|error| error.to_string())?,
                )
            }
            Operation::ShaderCompile => HostTaskRequest::ShaderCompile(ShaderRequest {
                id: string(self.required()?)?,
                entry: self.named_string("entry")?,
            }),
            Operation::AudioDecode => HostTaskRequest::AudioDecode(AudioDecodeRequest {
                id: string(self.required()?)?,
            }),
            Operation::TtsSynthesis => HostTaskRequest::TtsSynthesis(TtsRequest {
                voice: self.named_string("voice")?,
                text: match self.named_string("text")? {
                    Some(text) => text,
                    None => string(self.required()?)?,
                },
            }),
            Operation::WasmCall => HostTaskRequest::WasmCall(WasmCallRequest {
                module: string(self.required()?)?,
                function: string(self.required()?)?,
                args: self.positional.drain(..).map(RuntimePayload::new).collect(),
            }),
            Operation::SystemInfo(kind) => {
                HostTaskRequest::SystemInfo(SystemInfoRequest { kind: *kind })
            }
            Operation::Custom {
                capability,
                operation,
            } => HostTaskRequest::custom_with_named_args(
                capability.0.clone(),
                operation.clone(),
                self.positional.drain(..).map(RuntimePayload::new),
                self.named
                    .drain(..)
                    .map(|(name, value)| (name, RuntimePayload::new(value))),
            ),
        };
        if !self.positional.is_empty() || !self.named.is_empty() {
            return Err("unexpected task request arguments for the selected operation".into());
        }
        Ok(request)
    }
}

fn sequence(value: RuntimeValue) -> Result<Vec<RuntimeValue>, String> {
    runtime_value_into_sequence_values(value)
        .map_err(|_| "task request argument requires a sequence".into())
}

fn string(value: RuntimeValue) -> Result<String, String> {
    match value {
        RuntimeValue::String(value) => Ok(value),
        _ => Err("task request argument requires a String".into()),
    }
}

fn unsigned<T: TryFrom<i64>>(value: RuntimeValue) -> Result<T, String> {
    let RuntimeValue::UInt(value) = value else {
        return Err("task request argument requires an unsigned integer".into());
    };
    value
        .try_into_i64()
        .and_then(|value| T::try_from(value).ok())
        .ok_or_else(|| "task request integer is outside the selected field range".into())
}

fn pairs(value: RuntimeValue) -> Result<Vec<(String, String)>, String> {
    sequence(value)?
        .into_iter()
        .map(|entry| {
            let RuntimeValue::Tuple(values) = entry else {
                return Err("task request field requires pairs of strings".into());
            };
            let [first, second] = values
                .try_into()
                .map_err(|_| "task request field requires pairs of strings")?;
            Ok((string(first)?, string(second)?))
        })
        .collect()
}

#[cfg(test)]
mod tests;
