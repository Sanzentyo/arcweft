/// Browser WebGPU limits captured without host paths.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserWebGpuLimits {
    pub max_storage_buffer_binding_size: u64,
    pub max_buffer_size: u64,
    pub max_compute_invocations_per_workgroup: u32,
    pub max_compute_workgroups_per_dimension: u32,
}

/// Capacity for prepared browser `f32` matrix multiplication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserMatmulCapacity {
    pub rows: usize,
    pub shared: usize,
    pub cols: usize,
}

impl BrowserMatmulCapacity {
    /// Whether a prepared allocation can hold both inputs and the output.
    pub const fn covers(self, required: Self) -> bool {
        self.shared >= required.shared && self.covers_output(required.rows, required.cols)
    }

    /// Whether the resident result fits when the inputs have already been uploaded.
    pub const fn covers_output(self, rows: usize, cols: usize) -> bool {
        self.rows >= rows && self.cols >= cols
    }

    pub(super) fn buffer_lengths(self) -> Option<[usize; 3]> {
        Some([
            self.rows.checked_mul(self.shared)?,
            self.shared.checked_mul(self.cols)?,
            self.rows.checked_mul(self.cols)?,
        ])
    }

    fn fits(self, limits: BrowserWebGpuLimits) -> bool {
        self.buffer_lengths()
            .is_some_and(|lengths| lengths.into_iter().all(|len| limits.fits_f32(len)))
    }
}

impl BrowserWebGpuLimits {
    fn fits_f32(self, len: usize) -> bool {
        checked_f32_bytes(len).is_some_and(|byte_len| {
            byte_len <= self.max_buffer_size && byte_len <= self.max_storage_buffer_binding_size
        })
    }
}

/// Browser-side math operation family used by the async WebGPU policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserWebGpuMathOp {
    MatmulF32,
    ElementwiseF32,
}

/// Runtime execution mode selected for a browser math operation.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserWebGpuMathMode {
    CpuWasm,
    WebGpuPreparedResidentPipelined,
    WebGpuPreparedCapacityResidentPipelined,
}

/// Reason recorded when browser-side Auto chooses a math execution mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserWebGpuMathAutoReason {
    MatmulPreparedResidentPipelined,
    MatmulPreparedCapacityResidentPipelined,
    MatmulCpuDefault,
    ElementwisePreparedResidentPipelined,
    ElementwiseCpuReadbackDominated,
    StorageLimit,
}

/// Selection returned by [`BrowserWebGpuMathAutoPolicy`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserWebGpuMathSelection {
    MatmulExact(BrowserMatmulCapacity),
    MatmulGrown(BrowserMatmulCapacity),
    MatmulCpu,
    ElementwiseResident,
    ElementwiseCpu,
    StorageLimit,
}

impl BrowserWebGpuMathSelection {
    pub const fn mode(self) -> BrowserWebGpuMathMode {
        match self {
            Self::MatmulExact(_) | Self::ElementwiseResident => {
                BrowserWebGpuMathMode::WebGpuPreparedResidentPipelined
            }
            Self::MatmulGrown(_) => BrowserWebGpuMathMode::WebGpuPreparedCapacityResidentPipelined,
            Self::MatmulCpu | Self::ElementwiseCpu | Self::StorageLimit => {
                BrowserWebGpuMathMode::CpuWasm
            }
        }
    }

    pub const fn reason(self) -> BrowserWebGpuMathAutoReason {
        match self {
            Self::MatmulExact(_) => BrowserWebGpuMathAutoReason::MatmulPreparedResidentPipelined,
            Self::MatmulGrown(_) => {
                BrowserWebGpuMathAutoReason::MatmulPreparedCapacityResidentPipelined
            }
            Self::MatmulCpu => BrowserWebGpuMathAutoReason::MatmulCpuDefault,
            Self::ElementwiseResident => {
                BrowserWebGpuMathAutoReason::ElementwisePreparedResidentPipelined
            }
            Self::ElementwiseCpu => BrowserWebGpuMathAutoReason::ElementwiseCpuReadbackDominated,
            Self::StorageLimit => BrowserWebGpuMathAutoReason::StorageLimit,
        }
    }

    pub const fn capacity(self) -> Option<BrowserMatmulCapacity> {
        match self {
            Self::MatmulExact(capacity) | Self::MatmulGrown(capacity) => Some(capacity),
            Self::MatmulCpu
            | Self::ElementwiseCpu
            | Self::ElementwiseResident
            | Self::StorageLimit => None,
        }
    }
}

/// Browser WebGPU Auto policy derived from path-free benchmark evidence.
///
/// Each minimum is inclusive. `None` disables that path even if the work count
/// saturates at `usize::MAX` on a 32-bit target.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BrowserWebGpuMathAutoPolicy {
    pub matmul_exact_min_elements: Option<usize>,
    pub matmul_capacity_min_elements: Option<usize>,
    pub elementwise_gpu_min_elements: Option<usize>,
    pub capacity_growth: BrowserWebGpuCapacityGrowth,
}

/// Capacity growth policy for prepared browser buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BrowserWebGpuCapacityGrowth {
    Exact,
    PowerOfTwo,
    Double,
}

impl Default for BrowserWebGpuMathAutoPolicy {
    fn default() -> Self {
        Self::conservative()
    }
}

impl BrowserWebGpuMathAutoPolicy {
    /// Conservative browser policy used by default Auto selection.
    ///
    /// This keeps elementwise work on CPU Wasm and selects exact prepared
    /// resident WebGPU only for matmul work large enough to have benchmark
    /// evidence independent of one local machine.
    pub const fn conservative() -> Self {
        Self {
            matmul_exact_min_elements: Some(128 * 128 * 128),
            matmul_capacity_min_elements: None,
            elementwise_gpu_min_elements: None,
            capacity_growth: BrowserWebGpuCapacityGrowth::Double,
        }
    }

    /// Explicit CPU policy for replay, diagnostics, and product profiles
    /// that must avoid browser GPU dispatch.
    pub const fn cpu_only() -> Self {
        Self {
            matmul_exact_min_elements: None,
            matmul_capacity_min_elements: None,
            elementwise_gpu_min_elements: None,
            capacity_growth: BrowserWebGpuCapacityGrowth::Exact,
        }
    }

    /// Explicit exact-resident WebGPU policy.
    ///
    /// This is intended for profile-controlled runs and harnesses. It does
    /// not bypass shape/limit validation; oversized work still selects CPU
    /// with a structured storage-limit reason.
    pub const fn explicit_webgpu_resident() -> Self {
        Self {
            matmul_exact_min_elements: Some(0),
            matmul_capacity_min_elements: None,
            elementwise_gpu_min_elements: Some(0),
            capacity_growth: BrowserWebGpuCapacityGrowth::Exact,
        }
    }

    /// Bench harness policy for probing overprovisioned resident matmul.
    ///
    /// This is not the default Auto policy. Use it to collect path-free
    /// evidence before changing a product or runtime profile.
    pub const fn harness_capacity_matmul(
        matmul_min_elements: usize,
        capacity_growth: BrowserWebGpuCapacityGrowth,
    ) -> Self {
        Self {
            matmul_exact_min_elements: None,
            matmul_capacity_min_elements: Some(matmul_min_elements),
            elementwise_gpu_min_elements: None,
            capacity_growth,
        }
    }

    #[must_use]
    pub const fn with_matmul_exact_min_elements(mut self, elements: usize) -> Self {
        self.matmul_exact_min_elements = Some(elements);
        self
    }

    #[must_use]
    pub const fn with_elementwise_gpu_min_elements(mut self, elements: usize) -> Self {
        self.elementwise_gpu_min_elements = Some(elements);
        self
    }

    #[must_use]
    pub const fn with_capacity_growth(mut self, growth: BrowserWebGpuCapacityGrowth) -> Self {
        self.capacity_growth = growth;
        self
    }

    pub fn select_matmul_f32(
        self,
        rows: usize,
        shared: usize,
        cols: usize,
        limits: BrowserWebGpuLimits,
    ) -> BrowserWebGpuMathSelection {
        let work = rows.saturating_mul(shared).saturating_mul(cols);
        if self
            .matmul_capacity_min_elements
            .is_some_and(|min| work >= min)
        {
            let capacity = BrowserMatmulCapacity {
                rows: self.capacity_growth.grow(rows),
                shared: self.capacity_growth.grow(shared),
                cols: self.capacity_growth.grow(cols),
            };
            return if capacity.fits(limits) {
                BrowserWebGpuMathSelection::MatmulGrown(capacity)
            } else {
                BrowserWebGpuMathSelection::StorageLimit
            };
        }
        if self
            .matmul_exact_min_elements
            .is_some_and(|min| work >= min)
        {
            let capacity = BrowserMatmulCapacity { rows, shared, cols };
            return if capacity.fits(limits) {
                BrowserWebGpuMathSelection::MatmulExact(capacity)
            } else {
                BrowserWebGpuMathSelection::StorageLimit
            };
        }
        BrowserWebGpuMathSelection::MatmulCpu
    }

    pub fn select_elementwise_f32(
        self,
        len: usize,
        limits: BrowserWebGpuLimits,
    ) -> BrowserWebGpuMathSelection {
        if self
            .elementwise_gpu_min_elements
            .is_none_or(|min| len < min)
        {
            BrowserWebGpuMathSelection::ElementwiseCpu
        } else if limits.fits_f32(len) {
            BrowserWebGpuMathSelection::ElementwiseResident
        } else {
            BrowserWebGpuMathSelection::StorageLimit
        }
    }
}

impl BrowserWebGpuCapacityGrowth {
    pub fn grow(self, value: usize) -> usize {
        match self {
            Self::Exact => value.max(1),
            Self::PowerOfTwo => value.checked_next_power_of_two().unwrap_or(value).max(1),
            Self::Double => value.saturating_mul(2).max(1),
        }
    }
}

pub(super) fn checked_f32_bytes(len: usize) -> Option<u64> {
    len.checked_mul(std::mem::size_of::<f32>())
        .and_then(|bytes| u64::try_from(bytes).ok())
}
