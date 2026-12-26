use super::options::{CliRuntimePureWorkers, CliRuntimeStepMode};
use arcweft_core::math::{DenseMatrix, DenseTensor};
use arcweft_core::step::{RuntimeStepBudget, RuntimeStepMode, RuntimeStepOptions};
use arcweft_core::value::{
    FloatFormat, RuntimeBinding, RuntimeValue, parse_bf16, parse_f16, parse_f128,
};

pub(in crate::app) fn parse_runtime_binding_arg(value: &str) -> Result<RuntimeBinding, String> {
    let Some((name, raw)) = value.split_once('=') else {
        return Err("expected name=value".to_owned());
    };
    if name.is_empty() {
        return Err("binding name must not be empty".to_owned());
    }
    Ok(RuntimeBinding {
        name: name.to_owned(),
        value: parse_runtime_value(raw)?,
    })
}

pub(in crate::app) fn parse_runtime_value(raw: &str) -> Result<RuntimeValue, String> {
    let (header, body) = raw
        .split_once(':')
        .map_or((raw, None), |(head, rest)| (head, Some(rest)));
    if let Some((kind, width)) = FloatBinding::header(header) {
        if let Some(values) = body {
            return kind.parse(width, values);
        }
        if matches!(kind, FloatBinding::Matrix(_) | FloatBinding::Tensor(_)) {
            return Err(format!(
                "{header} requires a colon followed by its elements"
            ));
        }
    }

    match raw {
        "true" => Ok(RuntimeValue::Bool(true)),
        "false" => Ok(RuntimeValue::Bool(false)),
        "()" => Ok(RuntimeValue::Unit),
        value if value.starts_with('@') => Ok(RuntimeValue::String(value[1..].to_owned())),
        value => value
            .parse::<i64>()
            .map(RuntimeValue::i64)
            .or_else(|_| Ok(RuntimeValue::String(value.to_owned()))),
    }
}

#[derive(Clone, Copy)]
enum FloatBinding<'a> {
    Scalar,
    Sequence,
    Matrix(&'a str),
    Tensor(&'a str),
}

impl<'a> FloatBinding<'a> {
    fn header(header: &'a str) -> Option<(Self, FloatFormat)> {
        let (kind, tag) = match header.split_once('/') {
            None => (Self::Scalar, header),
            Some(("seq", tag)) => (Self::Sequence, tag),
            Some((kind, rest)) => {
                let (tag, shape) = rest.split_once('/')?;
                let binding = match kind {
                    "matrix" => Self::Matrix(shape),
                    "tensor" => Self::Tensor(shape),
                    _ => return None,
                };
                (binding, tag)
            }
        };
        Some((kind, FloatFormat::parse(tag)?))
    }

    fn parse(self, width: FloatFormat, raw: &str) -> Result<RuntimeValue, String> {
        macro_rules! decode {
            ($parse:expr, $scalar:ident, $seq:ident, $matrix:ident, $tensor:ident) => {{
                let element = |text: &str| {
                    ($parse)(text.trim()).ok_or_else(|| format!("expected {width}, got `{text}`"))
                };
                let values = || {
                    if raw.is_empty() {
                        Ok(Vec::new())
                    } else {
                        raw.split(',').map(element).collect::<Result<Vec<_>, _>>()
                    }
                };
                match self {
                    Self::Scalar => element(raw).map(RuntimeValue::$scalar),
                    Self::Sequence => values().map(arcweft_core::value::$seq),
                    Self::Matrix(shape) => {
                        let (rows, cols) = shape
                            .split_once('x')
                            .ok_or_else(|| format!("matrix/{width} shape must be <rows>x<cols>"))?;
                        let rows = parse_nonzero_usize(rows, "matrix rows")?;
                        let cols = parse_nonzero_usize(cols, "matrix cols")?;
                        DenseMatrix::new(rows, cols, values()?)
                            .map(RuntimeValue::$matrix)
                            .map_err(|e| e.to_string())
                    }
                    Self::Tensor(shape) => {
                        let dims = shape
                            .split('x')
                            .map(|n| parse_nonzero_usize(n, "tensor dimension"))
                            .collect::<Result<Vec<_>, _>>()?;
                        DenseTensor::new(dims, values()?)
                            .map(RuntimeValue::$tensor)
                            .map_err(|e| e.to_string())
                    }
                }
            }};
        }
        match width {
            FloatFormat::F16 => decode!(
                parse_f16,
                F16,
                runtime_sequence_dense_f16,
                matrix_f16,
                tensor_f16
            ),
            FloatFormat::BF16 => decode!(
                parse_bf16,
                BF16,
                runtime_sequence_dense_bf16,
                matrix_bf16,
                tensor_bf16
            ),
            FloatFormat::F128 => decode!(
                parse_f128,
                F128,
                runtime_sequence_dense_f128,
                matrix_f128,
                tensor_f128
            ),
            FloatFormat::F32 => decode!(
                |s: &str| s.parse::<f32>().ok(),
                F32,
                runtime_sequence_dense_f32,
                matrix_f32,
                tensor_f32
            ),
            FloatFormat::F64 => decode!(
                |s: &str| s.parse::<f64>().ok(),
                F64,
                runtime_sequence_dense_f64,
                matrix_f64,
                tensor_f64
            ),
        }
    }
}

fn parse_nonzero_usize(raw: &str, label: &str) -> Result<usize, String> {
    let value = raw
        .parse::<usize>()
        .map_err(|_| format!("{label} must be a positive integer, got `{raw}`"))?;
    if value == 0 {
        return Err(format!("{label} must be greater than zero"));
    }
    Ok(value)
}

pub(in crate::app) fn parse_runtime_pure_workers(
    raw: &str,
) -> Result<CliRuntimePureWorkers, String> {
    if raw == "auto" {
        return Ok(CliRuntimePureWorkers::Auto);
    }
    let value = raw.parse::<usize>().map_err(|_| {
        format!("pure worker count must be `auto` or a positive integer, got `{raw}`")
    })?;
    if value == 0 {
        return Err("pure worker count must be greater than zero".to_owned());
    }
    Ok(CliRuntimePureWorkers::Fixed(value))
}

pub(in crate::app) fn step_options(mode: CliRuntimeStepMode, max_ops: usize) -> RuntimeStepOptions {
    RuntimeStepOptions {
        mode: mode.into(),
        budget: RuntimeStepBudget { max_ops },
        ..RuntimeStepOptions::default()
    }
}

impl From<CliRuntimeStepMode> for RuntimeStepMode {
    fn from(value: CliRuntimeStepMode) -> Self {
        match value {
            CliRuntimeStepMode::OneOp => Self::OneOp,
            CliRuntimeStepMode::Drain => Self::Drain,
            CliRuntimeStepMode::Game => Self::Game,
            CliRuntimeStepMode::Server => Self::Server,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arcweft_core::value::{F16, RuntimeDenseNumericValue};

    #[test]
    fn explicit_bindings_keep_the_width_and_validate_shape() {
        let parse = |s| parse_runtime_value(s).unwrap();
        assert_eq!(parse("bf16:0.1").label(), "0.1");
        assert_eq!(
            parse("f128:1.0000000000000000000000000000000002").label(),
            "1.0000000000000000000000000000000002"
        );
        assert_eq!(parse("seq/f128:1e4000,2").label(), "seq/f128/2");
        assert_eq!(
            parse("tensor/bf16/1x2:0.125,0.5").label(),
            "tensor/bf16/[1, 2]"
        );
        assert_eq!(parse("f16:0.1").label(), "0.1");
        assert_eq!(parse("f32:0.25"), RuntimeValue::F32(0.25));
        assert_eq!(parse("f64:8"), RuntimeValue::F64(8.0));
        assert_eq!(parse("seq/f64:2,3").label(), "seq/f64/2");
        assert_eq!(parse("seq/f16:2,3").label(), "seq/f16/2");
        let RuntimeValue::DenseNumeric(RuntimeDenseNumericValue::MatrixF16(matrix)) =
            parse("matrix/f16/1x2: 1.0,-0.0")
        else {
            panic!("expected f16 matrix")
        };
        assert_eq!(matrix.values()[0], F16::ONE);
        assert_eq!(matrix.values()[1].to_bits(), 0x8000);
        assert_eq!(
            parse("tensor/f16/1x2:0.125,0.5").label(),
            "tensor/f16/[1, 2]"
        );
        assert_eq!(parse("@f16:1.0"), RuntimeValue::String("f16:1.0".into()));
        assert_eq!(parse("f16"), RuntimeValue::String("f16".into()));
        for bad in [
            "matrix/f16/2x2:1,2",
            "matrix/f16/1x2",
            "tensor/f16/1x0:0",
            "seq/bf16:1,4e38",
            "matrix/f128/1x1:2e4932",
            "seq/f16:1,65520",
            "f16:1.1.1",
        ] {
            assert!(parse_runtime_value(bad).is_err(), "{bad}");
        }
    }
}
