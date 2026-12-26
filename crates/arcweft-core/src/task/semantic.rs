//! Checked version-one byte grammar for task semantic transcripts.
//!
//! The owner supplies closed tags and ordered fields. All intermediate/final
//! transcripts borrow one meter; the first error poisons the entire seal.

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TaskSemanticEncodingError {
    CountOverflow,
    StringLengthOverflow,
    ArithmeticOverflow,
    SemanticWork,
    TranscriptBytes,
    OwnerRejected,
}

pub(crate) struct TaskSemanticMeter {
    shared_work: Option<crate::entry::schema::value_budget::ValidationWork>,
    max_work: u64,
    max_bytes: u64,
    work: u64,
    bytes: u64,
    error: Option<TaskSemanticEncodingError>,
}

/// One source frame may span several counting writers. All nested writers
/// advance this same prefix, including when a child is counted before its
/// length field. Only the aggregate size decides how many blocks are paid.
pub(crate) struct TaskSourceFrame<'a> {
    meter: &'a mut TaskSemanticMeter,
    prefix: usize,
    passes: u64,
}

impl TaskSourceFrame<'_> {
    pub(crate) fn advance(&mut self, bytes: usize) -> Result<(), TaskSemanticEncodingError> {
        self.meter.status()?;
        let next = self.prefix.checked_add(bytes).ok_or_else(|| {
            self.meter
                .reject(TaskSemanticEncodingError::ArithmeticOverflow)
        })?;
        let blocks = TaskSemanticMeter::byte_work(next as u64)
            - TaskSemanticMeter::byte_work(self.prefix as u64);
        if blocks != 0 {
            let units = blocks.checked_mul(self.passes).ok_or_else(|| {
                self.meter
                    .reject(TaskSemanticEncodingError::ArithmeticOverflow)
            })?;
            self.meter.charge_work(units)?;
        }
        self.prefix = next;
        Ok(())
    }

    /// Visiting a structural node is independent of traversing its encoded bytes.
    pub(crate) fn visit_node(&mut self) -> Result<(), TaskSemanticEncodingError> {
        self.meter.charge_work(1)
    }

    pub(crate) fn reject_owner(&mut self) {
        self.meter.reject_owner();
    }
}

impl TaskSemanticMeter {
    pub(crate) const fn new(max_work: u64, max_bytes: u64) -> Self {
        Self {
            shared_work: None,
            max_work,
            max_bytes,
            work: 0,
            bytes: 0,
            error: None,
        }
    }

    /// Reuses the original retained group's work counter. Local Source limits
    /// can tighten that allowance but cannot refresh its consumed work.
    pub(crate) fn for_retained(
        work: crate::entry::schema::value_budget::ValidationWork,
        limits: crate::plan::RuntimeTaskPlanSealLimits,
    ) -> Self {
        let mut meter = Self::new(
            limits
                .max_semantic_work
                .min(work.limits().max_validation_work),
            limits
                .max_transcript_bytes
                .min(work.limits().max_encoded_bytes),
        );
        meter.shared_work = Some(work);
        meter
    }

    fn reject(&mut self, error: TaskSemanticEncodingError) -> TaskSemanticEncodingError {
        // A sibling may already have exhausted the retained group's allowance.
        let first = self.status().err().unwrap_or(error);
        self.error = Some(first);
        if let Some(work) = &self.shared_work {
            work.retain_failure(crate::entry::RuntimeSchemaError::TaskSemantic { cause: first });
        }
        first
    }

    pub(crate) fn reject_owner(&mut self) {
        self.reject(TaskSemanticEncodingError::OwnerRejected);
    }

    pub(crate) fn status(&self) -> Result<(), TaskSemanticEncodingError> {
        match self.error {
            Some(error) => Err(error),
            None => match self.shared_work.as_ref().and_then(|work| work.failure()) {
                Some(crate::entry::RuntimeSchemaError::TaskSemantic { cause }) => Err(cause),
                Some(crate::entry::RuntimeSchemaError::ValidationWork { .. }) => {
                    Err(TaskSemanticEncodingError::SemanticWork)
                }
                Some(_) => Err(TaskSemanticEncodingError::OwnerRejected),
                None => Ok(()),
            },
        }
    }

    /// A later owning boundary may tighten limits without resetting usage or
    /// clearing the first error. It cannot grant a fresh encoding budget.
    pub(crate) fn constrain(
        &mut self,
        max_work: u64,
        max_bytes: u64,
    ) -> Result<(), TaskSemanticEncodingError> {
        self.max_work = self.max_work.min(max_work);
        self.max_bytes = self.max_bytes.min(max_bytes);
        self.charge_work(0)?;
        self.preflight_bytes(0)
    }

    /// Preflight count arithmetic shares the first-error state with encoding.
    pub(crate) fn checked_count_sum(
        &mut self,
        left: usize,
        right: usize,
    ) -> Result<usize, TaskSemanticEncodingError> {
        self.status()?;
        let left = u32::try_from(left)
            .map_err(|_| self.reject(TaskSemanticEncodingError::ArithmeticOverflow))?;
        let right = u32::try_from(right)
            .map_err(|_| self.reject(TaskSemanticEncodingError::ArithmeticOverflow))?;
        left.checked_add(right)
            .map(|count| count as usize)
            .ok_or_else(|| self.reject(TaskSemanticEncodingError::ArithmeticOverflow))
    }

    pub(crate) fn checked_ordinal(
        &mut self,
        ordinal: usize,
    ) -> Result<u32, TaskSemanticEncodingError> {
        self.status()?;
        u32::try_from(ordinal)
            .map_err(|_| self.reject(TaskSemanticEncodingError::ArithmeticOverflow))
    }

    pub(crate) fn charge_work(&mut self, units: u64) -> Result<(), TaskSemanticEncodingError> {
        self.status()?;
        let Some(next) = self.work.checked_add(units) else {
            return Err(self.reject(TaskSemanticEncodingError::ArithmeticOverflow));
        };
        if next > self.max_work {
            return Err(self.reject(TaskSemanticEncodingError::SemanticWork));
        }
        if self
            .shared_work
            .as_mut()
            .is_some_and(|work| work.charge_atoms(units, 0).is_err())
        {
            return Err(self.reject(TaskSemanticEncodingError::SemanticWork));
        }
        self.work = next;
        Ok(())
    }

    const fn byte_work(bytes: u64) -> u64 {
        bytes.div_ceil(32)
    }

    pub(crate) const fn source_frame(&mut self, passes: u64) -> TaskSourceFrame<'_> {
        TaskSourceFrame {
            meter: self,
            prefix: 0,
            passes,
        }
    }

    /// One work unit per started 32-byte block per pass over a complete frame.
    /// Incremental writers borrow one shared frame via `source_frame`.
    /// Element visits, handle checks and transcript bytes have separate charges.
    pub(crate) fn charge_source_passes(
        &mut self,
        bytes: usize,
        passes: u64,
    ) -> Result<(), TaskSemanticEncodingError> {
        self.source_frame(passes).advance(bytes)
    }

    pub(crate) fn preflight_bytes(&mut self, bytes: u64) -> Result<(), TaskSemanticEncodingError> {
        self.checked_byte_total(bytes).map(|_| ())
    }

    fn checked_byte_total(&mut self, bytes: u64) -> Result<u64, TaskSemanticEncodingError> {
        self.status()?;
        let Some(next) = self.bytes.checked_add(bytes) else {
            return Err(self.reject(TaskSemanticEncodingError::ArithmeticOverflow));
        };
        if next > self.max_bytes {
            return Err(self.reject(TaskSemanticEncodingError::TranscriptBytes));
        }
        Ok(next)
    }

    fn charge_bytes(&mut self, bytes: usize) -> Result<(), TaskSemanticEncodingError> {
        let count = u64::try_from(bytes)
            .map_err(|_| self.reject(TaskSemanticEncodingError::ArithmeticOverflow))?;
        self.bytes = self.checked_byte_total(count)?;
        Ok(())
    }

    /// A capability finalizer reports the actual BLAKE3 byte count, never a
    /// caller-supplied cost. Opaque upper-layer bytes share this same meter;
    /// each started 32-byte chunk is semantic work without projecting fields.
    pub(crate) fn charge_authority_extension(
        &mut self,
        bytes: u64,
    ) -> Result<(), TaskSemanticEncodingError> {
        self.charge_work(Self::byte_work(bytes))?;
        self.bytes = self.checked_byte_total(bytes)?;
        Ok(())
    }

    #[cfg(test)]
    pub(crate) const fn totals(&self) -> (u64, u64) {
        (self.work, self.bytes)
    }
}

pub(crate) struct TaskSemanticEncoder<'a> {
    hasher: blake3::Hasher,
    meter: &'a mut TaskSemanticMeter,
}

impl<'a> TaskSemanticEncoder<'a> {
    pub(crate) fn lifetime_registry_key(&mut self, key: &arcweft_id::LifetimeRegistryKey) {
        self.string(key.scope().as_str());
        self.count(key.segments().len());
        for segment in key.segments() {
            self.enter_element();
            self.string(segment.as_str());
        }
    }

    pub(crate) fn encoded_bytes(&self) -> u64 {
        self.hasher.count()
    }
    pub(crate) fn new(domain: &'static [u8], meter: &'a mut TaskSemanticMeter) -> Self {
        let mut encoder = Self {
            hasher: blake3::Hasher::new(),
            meter,
        };
        encoder.write(domain);
        encoder
    }

    /// Domain owners charge entry into a source-ordered list separately from
    /// emission of that element's integer/tag/digest fields.
    pub(crate) fn enter_element(&mut self) {
        self.enter_role();
    }

    pub(crate) fn enter_role(&mut self) {
        let _ = self.meter.charge_work(1);
    }

    pub(crate) fn status(&self) -> Result<(), TaskSemanticEncodingError> {
        self.meter.status()
    }

    pub(crate) fn reject_owner(&mut self) {
        self.meter.reject_owner();
    }

    pub(crate) fn tag(&mut self, tag: u8) {
        self.atom(&[tag]);
    }

    pub(crate) fn identity_128(&mut self, identity: &[u8; 16]) {
        self.atom(identity);
    }

    pub(crate) fn scalar_u16(&mut self, value: u16) {
        self.atom(&value.to_le_bytes());
    }

    pub(crate) fn scalar_u64(&mut self, value: u64) {
        self.atom(&value.to_le_bytes());
    }

    pub(crate) fn scalar_u128(&mut self, value: u128) {
        self.atom(&value.to_le_bytes());
    }

    pub(crate) fn ordinal(&mut self, ordinal: u32) {
        self.atom(&ordinal.to_le_bytes());
    }

    pub(crate) fn digest(&mut self, digest: &[u8; 32]) {
        self.atom(digest);
    }

    pub(crate) fn count(&mut self, count: usize) {
        self.length(count, TaskSemanticEncodingError::CountOverflow);
    }

    pub(crate) fn string(&mut self, value: &str) {
        let Ok(length) = u32::try_from(value.len()) else {
            self.meter
                .reject(TaskSemanticEncodingError::StringLengthOverflow);
            return;
        };
        let chunks = TaskSemanticMeter::byte_work(u64::from(length));
        if self.meter.charge_work(1).is_err() || self.meter.charge_work(chunks).is_err() {
            return;
        }
        self.atom(&length.to_le_bytes());
        self.write(value.as_bytes());
    }

    pub(crate) fn nominal_declaration(
        &mut self,
        declaration: &crate::entry::RuntimeNominalDeclarationId,
    ) {
        self.digest(declaration.as_bytes());
        self.tag(u8::from(declaration.action().is_some()));
        if let Some(action) = declaration.action() {
            self.string(action.as_str());
        }
    }

    fn length(&mut self, value: usize, error: TaskSemanticEncodingError) {
        if self.status().is_err() {
            return;
        }
        match u32::try_from(value) {
            Ok(value) => self.atom(&value.to_le_bytes()),
            Err(_) => {
                self.meter.reject(error);
            }
        }
    }

    fn atom(&mut self, bytes: &[u8]) {
        if self.meter.charge_work(1).is_ok() {
            self.write(bytes);
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        if self.meter.charge_bytes(bytes.len()).is_ok() {
            self.hasher.update(bytes);
        }
    }

    /// Computes one owner child transcript using this pass's meter. The child
    /// has no fresh quota and cannot publish after a sticky failure.
    pub(crate) fn child_digest<E: From<TaskSemanticEncodingError>>(
        &mut self,
        domain: &'static [u8],
        write: impl FnOnce(&mut TaskSemanticEncoder<'_>) -> Result<(), E>,
    ) -> Result<blake3::Hash, E> {
        self.status()?;
        let mut child = TaskSemanticEncoder::new(domain, self.meter);
        child.status()?;
        write(&mut child).inspect_err(|_| child.reject_owner())?;
        child.finish().map_err(Into::into)
    }

    /// Completes an actual row owner while retaining this outer transcript.
    /// Both use the same sticky quota; the returned digest is written by the
    /// caller as a separate, fully charged atom, including on memo reuse.
    pub(crate) fn owner_child<E: From<TaskSemanticEncodingError>>(
        &mut self,
        complete: impl FnOnce(&mut TaskSemanticMeter) -> Result<blake3::Hash, E>,
    ) -> Result<blake3::Hash, E> {
        self.status()?;
        let digest = complete(self.meter).inspect_err(|_| self.meter.reject_owner())?;
        self.status()?;
        Ok(digest)
    }

    pub(crate) fn finish(self) -> Result<blake3::Hash, TaskSemanticEncodingError> {
        self.finish_hasher().map(|hasher| hasher.finalize())
    }

    /// Transfers the actual checked prefix without exposing a new budget.
    pub(crate) fn finish_hasher(self) -> Result<blake3::Hasher, TaskSemanticEncodingError> {
        self.status()?;
        Ok(self.hasher)
    }
}

// The canonical effect owner emits its ordered decision grammar through the
// same pass encoder used by type contracts and executable body metadata.
impl crate::effect_row::DecisionEncoding<crate::plan::RuntimeBoundEffectReference>
    for TaskSemanticEncoder<'_>
{
    type Error = TaskSemanticEncodingError;
    fn tag(&mut self, value: u8) -> Result<(), Self::Error> {
        Self::tag(self, value);
        self.status()
    }
    fn count(&mut self, value: usize) -> Result<(), Self::Error> {
        Self::count(self, value);
        self.status()
    }
    fn variable(
        &mut self,
        variable: &crate::plan::RuntimeBoundEffectReference,
    ) -> Result<(), Self::Error> {
        self.enter_element();
        self.status()?;
        self.ordinal(variable.depth());
        self.ordinal(variable.slot());
        self.status()
    }
}
impl crate::effect_row::MembershipEncoding<crate::plan::RuntimeBoundEffectReference>
    for TaskSemanticEncoder<'_>
{
    fn effect(&mut self, effect: &arcweft_id::EffectId) -> Result<(), Self::Error> {
        self.enter_element();
        self.status()?;
        self.string(effect.as_str());
        self.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_child_cannot_return_a_digest_after_ignored_meter_failure() {
        let mut meter = TaskSemanticMeter::new(0, 1000);
        let mut encoder = TaskSemanticEncoder::new(b"owner-child-test.v1\0", &mut meter);
        let result: Result<blake3::Hash, TaskSemanticEncodingError> =
            encoder.owner_child(|meter| {
                let _ = meter.charge_work(1);
                Ok(blake3::hash(b"not an issued proof"))
            });
        assert_eq!(result, Err(TaskSemanticEncodingError::SemanticWork));
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
    }

    fn meter() -> TaskSemanticMeter {
        TaskSemanticMeter::new(4_194_304, 67_108_864)
    }

    #[test]
    fn source_passes_charge_started_blocks_independently_of_write_boundaries() {
        for (len, blocks) in [(0, 0), (1, 1), (31, 1), (32, 1), (33, 2), (64, 2), (65, 3)] {
            let work = blocks * 3;
            let mut reader = TaskSemanticMeter::new(work, 0);
            reader.charge_source_passes(len, 3).unwrap();
            assert_eq!(reader.totals(), (work, 0));
            let mut writer = TaskSemanticMeter::new(work, 0);
            let mut frame = writer.source_frame(1);
            for _ in 0..len {
                frame.advance(1).unwrap();
            }
            writer.charge_source_passes(len, 2).unwrap();
            assert_eq!(writer.totals(), reader.totals());
            if len > 0 {
                let mut short = TaskSemanticMeter::new(work - 1, 0);
                assert_eq!(
                    short.charge_source_passes(len, 3),
                    Err(TaskSemanticEncodingError::SemanticWork)
                );
                assert_eq!(short.totals(), (0, 0));
                assert_eq!(
                    short.charge_source_passes(33, u64::MAX),
                    Err(TaskSemanticEncodingError::SemanticWork)
                );
            }
        }
    }

    #[test]
    fn nested_source_writers_share_partial_blocks_and_reject_overflow_before_advancing() {
        fn child(frame: &mut TaskSourceFrame<'_>) -> Result<(), TaskSemanticEncodingError> {
            frame.advance(2)?;
            frame.advance(1)
        }

        for (limit, expected) in [
            (6, Ok(())),
            (5, Err(TaskSemanticEncodingError::SemanticWork)),
        ] {
            let mut meter = TaskSemanticMeter::new(limit, 0);
            let mut frame = meter.source_frame(3);
            frame.advance(29).unwrap();
            child(&mut frame).unwrap();
            assert_eq!(frame.advance(1), expected);
            assert_eq!(frame.advance(0), expected);
            assert_eq!(meter.totals(), (if expected.is_ok() { 6 } else { 3 }, 0));
        }

        let mut meter = TaskSemanticMeter::new(u64::MAX, 0);
        let mut frame = meter.source_frame(1);
        frame.advance(1).unwrap();
        assert_eq!(
            frame.advance(usize::MAX),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(
            frame.advance(0),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(meter.totals(), (1, 0));
    }

    #[test]
    fn retained_source_writers_share_the_original_work_and_cannot_publish_after_sibling_failure() {
        use crate::entry::{RuntimeSchemaLimits, schema::value_budget::ValidationWork};
        use crate::plan::RuntimeTaskPlanSealLimits;

        let mut shared = ValidationWork::new(RuntimeSchemaLimits {
            max_validation_work: 8,
            ..RuntimeSchemaLimits::engine_default()
        });
        shared.charge_atoms(1, 0).unwrap();
        let retained = || {
            TaskSemanticMeter::for_retained(shared.clone(), RuntimeTaskPlanSealLimits::default())
        };
        let mut writer = retained();
        writer.charge_source_passes(33, 3).unwrap();
        let mut sibling = retained();
        let mut frame = sibling.source_frame(1);
        frame.advance(1).unwrap();
        assert_eq!(shared.consumed(), 8);
        let encoder = TaskSemanticEncoder::new(b"retained-source.v1\0", &mut writer);
        assert_eq!(
            frame.advance(32),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        writer.reject_owner();
        assert_eq!(
            writer.status(),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(
            retained().status(),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
    }

    #[test]
    fn source_pass_overflow_is_sticky_before_any_work_is_committed() {
        let mut meter = meter();
        assert_eq!(
            meter.charge_source_passes(33, u64::MAX),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(meter.totals(), (0, 0));
        assert_eq!(
            meter.charge_source_passes(0, 1),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
    }

    #[test]
    fn count_preflight_overflow_poison_and_existing_error_precedence() {
        let mut meter = meter();
        assert_eq!(meter.checked_count_sum(2, 3), Ok(5));
        assert_eq!(
            meter.checked_count_sum(usize::MAX, 1),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(
            TaskSemanticEncoder::new(b"later", &mut meter).finish(),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        let mut meter = TaskSemanticMeter::new(0, 100);
        assert_eq!(
            meter.charge_work(1),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(
            meter.checked_count_sum(usize::MAX, 1),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
    }

    #[test]
    fn tightening_a_parent_meter_preserves_usage_and_first_failure() {
        let mut meter = TaskSemanticMeter::new(10, 100);
        meter.charge_work(5).unwrap();
        assert_eq!(
            meter.constrain(4, 100),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(meter.totals(), (5, 0));
        assert_eq!(
            meter.constrain(100, 1_000),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(
            meter.charge_work(0),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
    }

    #[test]
    fn source_ordinal_is_one_little_endian_atom_with_exact_limits() {
        let mut meter = TaskSemanticMeter::new(1, 5);
        let mut encoder = TaskSemanticEncoder::new(b"d", &mut meter);
        encoder.ordinal(0x0403_0201);
        assert_eq!(encoder.finish().unwrap(), blake3::hash(&[b'd', 1, 2, 3, 4]));
        assert_eq!(meter.totals(), (1, 5));
        let mut short = TaskSemanticMeter::new(0, 5);
        let mut encoder = TaskSemanticEncoder::new(b"d", &mut short);
        encoder.ordinal(0);
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::SemanticWork)
        );
        assert_eq!(short.totals(), (0, 1));
    }

    #[test]
    fn semantic_string_lengths_count_utf8_bytes_with_u32_le() {
        let mut meter = meter();
        let mut encoder = TaskSemanticEncoder::new(b"task-test.v1\0", &mut meter);
        encoder.tag(7);
        encoder.string("é");
        encoder.count(1);
        encoder.digest(&[9; 32]);
        let mut expected = b"task-test.v1\0".to_vec();
        expected.push(7);
        expected.extend_from_slice(&2_u32.to_le_bytes());
        expected.extend_from_slice("é".as_bytes());
        expected.extend_from_slice(&1_u32.to_le_bytes());
        expected.extend_from_slice(&[9; 32]);
        assert_eq!(encoder.finish().unwrap(), blake3::hash(&expected));
    }

    #[test]
    fn invalid_count_prevents_digest_publication_after_later_writes() {
        if usize::BITS <= u32::BITS {
            return;
        }
        let mut meter = meter();
        let mut encoder = TaskSemanticEncoder::new(b"task-test.v1\0", &mut meter);
        encoder.count(usize::MAX);
        encoder.string("otherwise valid");
        encoder.digest(&[9; 32]);
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::CountOverflow)
        );
    }

    #[test]
    fn invalid_string_length_retains_the_first_error() {
        if usize::BITS <= u32::BITS {
            return;
        }
        let mut meter = meter();
        let mut encoder = TaskSemanticEncoder::new(b"task-test.v1\0", &mut meter);
        encoder.length(usize::MAX, TaskSemanticEncodingError::StringLengthOverflow);
        encoder.count(usize::MAX);
        encoder.tag(0);
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::StringLengthOverflow)
        );
    }

    #[test]
    fn exact_atom_work_and_domain_bytes_pass_at_limit_and_reject_the_next_atom() {
        for (work, bytes, expected) in [
            (2, 34, None),
            (1, 34, Some(TaskSemanticEncodingError::SemanticWork)),
            (2, 33, Some(TaskSemanticEncodingError::TranscriptBytes)),
        ] {
            let mut meter = TaskSemanticMeter::new(work, bytes);
            let mut encoder = TaskSemanticEncoder::new(b"d", &mut meter);
            encoder.tag(7);
            encoder.digest(&[9; 32]);
            match expected {
                None => {
                    let mut bytes = vec![b'd', 7];
                    bytes.extend_from_slice(&[9; 32]);
                    assert_eq!(encoder.finish().unwrap(), blake3::hash(&bytes));
                    assert_eq!(meter.totals(), (2, 34));
                }
                Some(error) => assert_eq!(encoder.finish(), Err(error)),
            }
        }
    }

    #[test]
    fn utf8_work_counts_string_entry_length_atom_and_rounded_byte_chunks() {
        for text in [
            "",
            "a",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "あああああああああああ",
        ] {
            let bytes = 1 + 4 + u64::try_from(text.len()).unwrap();
            let work = 2 + u64::try_from(text.len()).unwrap().div_ceil(32);
            let mut exact = TaskSemanticMeter::new(work, bytes);
            let mut encoder = TaskSemanticEncoder::new(b"d", &mut exact);
            encoder.string(text);
            let mut expected = vec![b'd'];
            expected.extend_from_slice(&u32::try_from(text.len()).unwrap().to_le_bytes());
            expected.extend_from_slice(text.as_bytes());
            assert_eq!(encoder.finish().unwrap(), blake3::hash(&expected));
            assert_eq!(exact.totals(), (work, bytes));
            let mut short = TaskSemanticMeter::new(work - 1, bytes);
            let mut encoder = TaskSemanticEncoder::new(b"d", &mut short);
            encoder.string(text);
            assert_eq!(
                encoder.finish(),
                Err(TaskSemanticEncodingError::SemanticWork)
            );
        }
    }

    #[test]
    fn intermediate_transcripts_share_cumulative_limits_and_the_first_error() {
        let mut meter = TaskSemanticMeter::new(2, 3);
        let mut first = TaskSemanticEncoder::new(b"d", &mut meter);
        first.tag(1);
        first.finish().unwrap();
        let mut second = TaskSemanticEncoder::new(b"d", &mut meter);
        second.tag(2);
        assert_eq!(
            second.finish(),
            Err(TaskSemanticEncodingError::TranscriptBytes)
        );
        let before = meter.totals();
        let mut third = TaskSemanticEncoder::new(b"later domain", &mut meter);
        third.tag(3); // would otherwise also exceed the work limit
        assert_eq!(
            third.finish(),
            Err(TaskSemanticEncodingError::TranscriptBytes)
        );
        assert_eq!(meter.totals(), before);
    }

    #[test]
    fn arithmetic_overflow_precedes_limit_errors_without_counter_mutation() {
        let mut work = TaskSemanticMeter::new(u64::MAX, u64::MAX);
        work.charge_work(u64::MAX).unwrap();
        assert_eq!(
            work.charge_work(1),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(work.totals(), (u64::MAX, 0));
        let mut bytes = TaskSemanticMeter::new(u64::MAX, u64::MAX);
        // Synthetic scalar state tests checked arithmetic without allocating
        // a u64::MAX-byte transcript.
        bytes.bytes = u64::MAX;
        assert_eq!(
            bytes.preflight_bytes(1),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(bytes.totals(), (0, u64::MAX));
    }

    #[test]
    fn count_conversion_precedes_atom_work_and_preserves_the_rejection() {
        if usize::BITS <= u32::BITS {
            return;
        }
        let mut meter = TaskSemanticMeter::new(0, 1);
        let mut encoder = TaskSemanticEncoder::new(b"d", &mut meter);
        encoder.count(usize::MAX);
        encoder.tag(0);
        assert_eq!(
            encoder.finish(),
            Err(TaskSemanticEncodingError::CountOverflow)
        );
        assert_eq!(meter.totals(), (0, 1));
    }

    #[test]
    fn child_digest_shares_budget_and_poison_with_its_parent() {
        let mut meter = TaskSemanticMeter::new(3, 38);
        let mut parent = TaskSemanticEncoder::new(b"p", &mut meter);
        let child = parent
            .child_digest(b"c", |child| {
                child.ordinal(7);
                Ok::<(), TaskSemanticEncodingError>(())
            })
            .unwrap();
        parent.digest(child.as_bytes());
        parent.tag(8);
        assert_eq!(
            parent.finish(),
            Err(TaskSemanticEncodingError::TranscriptBytes)
        );
        assert_eq!(meter.totals(), (3, 38));

        let mut meter = TaskSemanticMeter::new(10, 100);
        let mut parent = TaskSemanticEncoder::new(b"p", &mut meter);
        assert_eq!(
            parent.child_digest(b"c", |_| {
                Err::<(), _>(TaskSemanticEncodingError::OwnerRejected)
            }),
            Err(TaskSemanticEncodingError::OwnerRejected)
        );
        parent.tag(0);
        assert_eq!(
            parent.finish(),
            Err(TaskSemanticEncodingError::OwnerRejected)
        );
    }
    #[test]
    fn count_preflight_checks_the_u32_transcript_domain_before_limits() {
        let mut meter = meter();
        assert_eq!(
            meter.checked_count_sum(u32::MAX as usize, 0),
            Ok(u32::MAX as usize)
        );
        assert_eq!(
            meter.checked_count_sum(u32::MAX as usize, 1),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
        assert_eq!(
            TaskSemanticEncoder::new(b"later", &mut meter).finish(),
            Err(TaskSemanticEncodingError::ArithmeticOverflow)
        );
    }
}
