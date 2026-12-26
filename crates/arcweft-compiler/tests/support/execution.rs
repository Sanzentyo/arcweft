use arcweft_compiler::source::compile_source;
use arcweft_core::{engine::FlowExit, value::RuntimeValue};

#[path = "execution_driver.rs"]
pub(super) mod driver;

pub(super) fn assert_native_return(source: &str, expected: &str) {
    let compiled = compile_source(source).expect("callable program compiles");
    driver::assert_native_exit(&compiled, FlowExit::Return(expected.to_owned()));
}

pub(super) fn assert_awbc_return(source: &str, expected: RuntimeValue) {
    let compiled = compile_source(source).expect("callable program compiles");
    driver::assert_decoded_awbc_exit(&compiled, Some(expected));
}
