//! One schema and decoder for the arguments accepted by the Agent Script runner.
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum ScriptRunArgumentError {
    #[error("arcweft.script.run requires a JSON object")]
    NotAnObject,
    #[error("unknown arcweft.script.run argument {0}")]
    Unknown(String),
    #[error("missing arcweft.script.run argument {}", .0.as_str())]
    Missing(AgentScriptRunArgument),
    #[error("invalid arcweft.script.run argument {}", .0.as_str())]
    Invalid(AgentScriptRunArgument),
    #[error("invalid {} binding {key}", .field.as_str())]
    Binding {
        field: AgentScriptRunArgument,
        key: String,
    },
    #[error("native_source and profile are mutually exclusive")]
    ConflictingLaunch,
    #[error("argument {} requires {}", field.as_str(), required.as_str())]
    Requires {
        field: AgentScriptRunArgument,
        required: AgentScriptRunArgument,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ScriptRunMode {
    OneOp,
    Drain,
    Game,
    Server,
}

impl ScriptRunMode {
    const VALUES: &'static [(&'static str, Self)] = &[
        ("one-op", Self::OneOp),
        ("drain", Self::Drain),
        ("game", Self::Game),
        ("server", Self::Server),
    ];
}

/// JSON scalars stay typed, including strings that look like booleans or integers.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScriptRunScalar {
    Bool(bool),
    Integer(i64),
    String(String),
}

pub type ScriptBindings = BTreeMap<String, ScriptRunScalar>;
type DecodeResult<T> = Result<T, ScriptRunArgumentError>;

// The field declaration fixes the spelling, Rust type, optionality and wire
// domain together. Descriptors never have to be parsed back to validate input.
struct Parameter<T> {
    schema: fn() -> Value,
    decode: fn(AgentScriptRunArgument, &Value) -> DecodeResult<T>,
}

impl<T> Parameter<T> {
    fn optional(
        &self,
        argument: AgentScriptRunArgument,
        object: &serde_json::Map<String, Value>,
    ) -> DecodeResult<Option<T>> {
        object
            .get(argument.as_str())
            .map(|value| (self.decode)(argument, value))
            .transpose()
    }
}

const TEXT: Parameter<String> = Parameter {
    schema: || json!({"type":"string","minLength":1}),
    decode: |field, value| {
        value
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or(ScriptRunArgumentError::Invalid(field))
    },
};
const ENTRY: Parameter<String> = Parameter {
    schema: || json!({"type":"string","pattern":"^entry\\..+"}),
    decode: |field, value| {
        value
            .as_str()
            .filter(|s| {
                s.strip_prefix("entry.")
                    .is_some_and(|body| !body.is_empty())
            })
            .map(str::to_owned)
            .ok_or(ScriptRunArgumentError::Invalid(field))
    },
};
const COUNT: Parameter<usize> = Parameter {
    schema: || json!({"type":"integer","minimum":1,"maximum":usize::MAX}),
    decode: |field, value| {
        value
            .as_u64()
            .filter(|&n| n != 0)
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(ScriptRunArgumentError::Invalid(field))
    },
};
const PIXELS: Parameter<u32> = Parameter {
    schema: || json!({"type":"integer","minimum":1,"maximum":u32::MAX}),
    decode: |field, value| {
        value
            .as_u64()
            .filter(|&n| n != 0)
            .and_then(|n| u32::try_from(n).ok())
            .ok_or(ScriptRunArgumentError::Invalid(field))
    },
};
const TIME: Parameter<f32> = Parameter {
    schema: || json!({"type":"number","minimum":0,"maximum":f32::MAX}),
    decode: |field, value| {
        let seconds = value
            .as_f64()
            .filter(|n| (0.0..=f64::from(f32::MAX)).contains(n))
            .ok_or(ScriptRunArgumentError::Invalid(field))?;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "the finite clock domain was bounded before conversion"
        )]
        let seconds = seconds as f32;
        Ok(seconds)
    },
};
const MODE: Parameter<ScriptRunMode> = Parameter {
    schema: || json!({"type":"string","enum":ScriptRunMode::VALUES.iter().map(|(key, _)| *key).collect::<Vec<_>>()}),
    decode: |field, value| {
        ScriptRunMode::VALUES
            .iter()
            .find_map(|&(key, mode)| (value.as_str() == Some(key)).then_some(mode))
            .ok_or(ScriptRunArgumentError::Invalid(field))
    },
};
const BINDINGS: Parameter<ScriptBindings> = Parameter {
    schema: || {
        json!({
            "type":"object",
            "propertyNames":{"minLength":1},
            "additionalProperties":{"oneOf":[
                {"type":"boolean"},{"type":"string"},{"type":"integer","minimum":i64::MIN,"maximum":i64::MAX}
            ]}
        })
    },
    decode: |field, value| {
        let map = value
            .as_object()
            .ok_or(ScriptRunArgumentError::Invalid(field))?;
        let mut bindings = BTreeMap::new();
        for (key, value) in map {
            let invalid = || ScriptRunArgumentError::Binding {
                field,
                key: key.clone(),
            };
            let name = if field == AgentScriptRunArgument::Signals {
                key.trim().trim_start_matches('@')
            } else {
                key.trim()
            };
            if name.is_empty() {
                return Err(invalid());
            }
            let scalar = match value {
                Value::Bool(value) => ScriptRunScalar::Bool(*value),
                Value::String(value) => ScriptRunScalar::String(value.clone()),
                Value::Number(value) => {
                    ScriptRunScalar::Integer(value.as_i64().ok_or_else(invalid)?)
                }
                _ => return Err(invalid()),
            };
            if bindings.insert(name.to_owned(), scalar).is_some() {
                return Err(invalid());
            }
        }
        Ok(bindings)
    },
};

macro_rules! script_run_fields {
    (@field $ty:ty, $default:expr) => { $ty };
    (@field $ty:ty) => { Option<$ty> };
    (@read $value:expr, $default:expr) => { match $value {Some(value) => value, None => $default} };
    (@read $value:expr) => { $value };
    ($( $key:ident => $name:ident : $ty:ty = $parameter:ident, $description:literal $(, $default:expr)?; )+) => {
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum AgentScriptRunArgument {
            Path, $( $key, )+
        }

        impl AgentScriptRunArgument {
            pub const ALL: &'static [Self] = &[Self::Path, $( Self::$key, )+];

            pub const fn as_str(self) -> &'static str {
                match self {
                    Self::Path => "path",
                    $( Self::$key => stringify!($name), )+
                }
            }

            pub fn parse(key: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|arg| arg.as_str() == key)
            }

            pub(super) fn schema(self) -> Value {
                match self {
                    Self::Path => {
                        let mut schema = (TEXT.schema)();
                        schema["description"] = json!("Agent source or controller bundle path.");
                        schema
                    },
                    $( Self::$key => {
                        let mut schema = ($parameter.schema)();
                        schema["description"] = json!($description);
                        $( schema["default"] = json!($default); )?
                        schema
                    }, )+
                }
            }
        }

        #[derive(Debug, PartialEq)]
        pub struct ScriptRunArguments {
            pub path: String,
            $( pub $name: script_run_fields!(@field $ty $(, $default)?), )+
        }

        impl TryFrom<&Value> for ScriptRunArguments {
            type Error = ScriptRunArgumentError;

            fn try_from(input: &Value) -> DecodeResult<Self> {
                use AgentScriptRunArgument as Field;
                let object = input.as_object().ok_or(Self::Error::NotAnObject)?;
                for key in object.keys() {
                    if Field::parse(key).is_none() {
                        return Err(Self::Error::Unknown(key.clone()));
                    }
                }
                let args = Self {
                    path: TEXT.optional(Field::Path, object)?.ok_or(Self::Error::Missing(Field::Path))?,
                    $( $name: script_run_fields!(@read $parameter.optional(Field::$key, object)? $(, $default)?), )+
                };
                if args.native_source.is_some() && args.profile.is_some() {
                    return Err(Self::Error::ConflictingLaunch);
                }
                if args.native_source.is_some() && args.entry.is_none() {
                    return Err(Self::Error::Missing(Field::Entry));
                }
                if args.entry.is_some() && args.native_source.is_none() {
                    return Err(Self::Error::Requires { field: Field::Entry, required: Field::NativeSource });
                }
                Ok(args)
            }
        }
    }
}

script_run_fields! {
    ControllerEntry => controller_entry: String = ENTRY, "Agent controller entry.", "entry.agent.main".to_owned();
    NativeSource => native_source: String = TEXT, "Source for a native session.";
    Manifest => manifest: String = TEXT, "Manifest path for a native profile.", "arcw.toml".to_owned();
    Profile => profile: String = TEXT, "Launch profile for a native session.";
    Entry => entry: String = ENTRY, "Exact native entry, required with native_source.";
    NativeSteps => native_steps: usize = COUNT, "Native step limit.", 8;
    NativeMode => native_mode: ScriptRunMode = MODE, "Native stepping mode.", ScriptRunMode::Drain;
    NativeMaxOps => native_max_ops: usize = COUNT, "Operations per native step.", 64;
    MaxSteps => max_steps: usize = COUNT, "Controller step limit.", 256;
    MaxOps => max_ops: usize = COUNT, "Operations per controller step.", 1024;
    ViewValues => view_values: ScriptBindings = BINDINGS, "View root values. Strings use the CLI runtime value syntax.";
    Signals => signals: ScriptBindings = BINDINGS, "CLI-session signals keyed by signal id.";
    State => state: ScriptBindings = BINDINGS, "Debug state keyed by dotted path.";
    TraceOut => trace_out: String = TEXT, "Trace output path.";
    BlobDir => blob_dir: String = TEXT, "Capture blob directory.";
    DebugDb => debug_db: String = TEXT, "Debug database path.";
    RunId => run_id: String = TEXT, "Run identity.", "run.cli".to_owned();
    ViewportWidth => viewport_width: u32 = PIXELS, "Viewport width in pixels.", 1280;
    ViewportHeight => viewport_height: u32 = PIXELS, "Viewport height in pixels.", 720;
    CaptureTime => capture_time: f32 = TIME, "Capture time in seconds.";
}

#[cfg(test)]
mod tests {
    use super::{
        AgentScriptRunArgument as Field, ScriptRunArgumentError as Error, ScriptRunArguments,
    };
    use serde_json::json;

    #[test]
    fn malformed_options_never_turn_into_defaults() {
        let parse = |value: &serde_json::Value| ScriptRunArguments::try_from(value);
        assert_eq!(parse(&json!([])), Err(Error::NotAnObject));
        assert_eq!(parse(&json!({})), Err(Error::Missing(Field::Path)));
        assert_eq!(
            parse(&json!({"path":"script", "extra":null})),
            Err(Error::Unknown("extra".to_owned()))
        );
        for &field in Field::ALL {
            let value = json!({"path":"script", (field.as_str()):null});
            assert_eq!(parse(&value), Err(Error::Invalid(field)));
        }
        for (field, value) in [
            (Field::MaxSteps, json!(0)),
            (Field::MaxOps, json!(-1)),
            (Field::NativeSteps, json!(2.25)),
            (Field::NativeMaxOps, json!("5")),
            (Field::ViewportWidth, json!(u64::from(u32::MAX) + 1)),
            (Field::ViewportHeight, json!(0)),
            (Field::CaptureTime, json!(-0.25)),
            (Field::CaptureTime, json!(f64::MAX)),
            (Field::NativeMode, json!("background")),
            (Field::ControllerEntry, json!("flow.main")),
            (Field::Entry, json!("entry.")),
            (Field::RunId, json!("")),
            (Field::Signals, json!(["list"])),
        ] {
            let value = json!({"path":"script", (field.as_str()):value});
            assert_eq!(parse(&value), Err(Error::Invalid(field)));
        }
        let valid = parse(&json!({
            "path":"script", "native_source":"story.arcw", "entry":"entry.main",
            "viewport_width":u32::MAX, "capture_time":0, "max_steps":1
        }))
        .unwrap();
        assert_eq!(valid.viewport_width, u32::MAX);
        assert_eq!(valid.capture_time, Some(0.0));
        assert_eq!(valid.max_steps, 1);
    }

    #[test]
    fn native_launch_and_scalar_maps_reject_ambiguous_inputs() {
        assert_eq!(
            ScriptRunArguments::try_from(&json!({"path":"script", "native_source":"story.arcw"})),
            Err(Error::Missing(Field::Entry)),
        );
        assert_eq!(
            ScriptRunArguments::try_from(&json!({
                "path":"script", "native_source":"story.arcw", "profile":"dev", "entry":"entry.main"
            })),
            Err(Error::ConflictingLaunch),
        );
        for field in [Field::ViewValues, Field::Signals, Field::State] {
            for bad in [json!({}), json!(null), json!(0.25), json!(u64::MAX)] {
                let input = json!({"path":"script", (field.as_str()):{"key": bad}});
                assert_eq!(
                    ScriptRunArguments::try_from(&input),
                    Err(Error::Binding {
                        field,
                        key: "key".into()
                    }),
                );
            }
        }
        assert!(matches!(
            ScriptRunArguments::try_from(&json!({
                "path":"script", "signals":{"@ready":true, "ready":false}
            })),
            Err(Error::Binding {
                field: Field::Signals,
                ..
            })
        ));
    }
}
