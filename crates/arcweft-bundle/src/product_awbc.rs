//! AWBC-only product executable section model for AWFB products.
//!
//! This module is Sans I/O. It owns only typed data plus deterministic bytes over
//! `AwbcProgram::encode_canonical` / `AwbcProgram::decode_canonical`.

use crate::{BundleAwbcEncoding, BundleAwbcProgram, BundleCodecError};
use arcweft_core::awbc::codec::AwbcDecodeBudget;
use arcweft_core::awbc::schema::AwbcProgram;
use arcweft_core::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext};
use serde::{Serialize, Serializer};

impl BundleAwbcEncoding {
    pub(crate) const fn wire_name(self) -> &'static str {
        match self {
            Self::AwbcV1 => "awbc_v1",
        }
    }
}

impl TryFrom<String> for BundleAwbcEncoding {
    type Error = BundleCodecError;

    fn try_from(actual: String) -> Result<Self, Self::Error> {
        if actual == Self::AwbcV1.wire_name() {
            Ok(Self::AwbcV1)
        } else {
            Err(BundleCodecError::UnsupportedProductExecutablePayload { actual })
        }
    }
}

impl Serialize for BundleAwbcEncoding {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.wire_name())
    }
}

impl BundleAwbcProgram {
    pub fn new(program: AwbcProgram) -> Self {
        Self {
            encoding: BundleAwbcEncoding::AwbcV1,
            program: std::sync::Arc::new(program),
        }
    }

    pub fn program(&self) -> &AwbcProgram {
        &self.program
    }

    /// Retains the bundle's executable without cloning its program tables.
    pub fn program_lease(&self) -> std::sync::Arc<AwbcProgram> {
        std::sync::Arc::clone(&self.program)
    }

    /// Shares the exact immutable executable used by bundle codec admission.
    pub fn program_owner(&self) -> arcweft_core::task::RuntimeProgramOwner {
        arcweft_core::task::RuntimeProgramOwner::Awbc(self.program_lease())
    }

    pub fn encode_product_section(&self) -> Result<Vec<u8>, BundleCodecError> {
        match self.encoding {
            BundleAwbcEncoding::AwbcV1 => self.program.encode_canonical().map_err(Into::into),
        }
    }

    pub fn decode_product_section(bytes: &[u8]) -> Result<Self, BundleCodecError> {
        let program = AwbcProgram::decode_canonical(bytes, AwbcDecodeBudget::default())?;
        let executable = Self::new(program);
        executable.verify_product_executable()?;
        Ok(executable)
    }

    pub fn verify_product_executable(&self) -> Result<(), BundleCodecError> {
        self.program
            .verify(AwbcVerifyBudget::default(), AwbcVerifyContext::default())
            .map_err(Into::into)
    }
}
