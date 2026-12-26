//! The semantic type transcript shared by checked types, source producers, and AWBC.
use super::RuntimeSemanticTypeId;

/// A type header is a single little-endian u16. Keep all producers in this
/// enum so Rust rejects duplicate discriminants at compile time. Compound
/// checked projections can have a different payload grammar from source types.
/// Primitive producers use the same checked transcript everywhere.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum RuntimeSemanticTypeTag {
    Never = 0,
    Unit = 1,
    Bool = 2,
    Signed = 3,
    Unsigned = 4,
    Float = 5,
    String = 7,
    Char = 8,
    Duration = 9,
    Progress = 10,
    EntityReference = 11,
    Bytes = 12,
    CheckedSequence = 13,
    CheckedTuple = 14,
    CheckedChoice = 15,
    CheckedNominal = 16,
    CheckedOpaque = 17,
    CheckedVariant = 18,
    CheckedResult = 0x0113,
    CheckedOption = 0x0114,
    CheckedAgent = 0x0115,
    CheckedAgentValue = 0x0116,
    CheckedRecord = 0x0117,
    CheckedArray = 0x0118,
    CheckedMap = 0x0119,
    CheckedColor = 0x011a,
    CheckedExecutableRef = 0x011b,
    CheckedPresentationResource = 0x011c,
    CheckedDenseNumeric = 0x011e,
    TextCluster = 19,
    Range = 21,
    IteratorState = 22,
    DisplayContext = 23,
    DebugStatePath = 24,
    ObservationFieldPath = 25,
    Ref = 26,
    Probe = 27,
    Predicate = 28,
    Observation = 29,
    ObservedObject = 30,
    AgentBBox = 31,
    ActionName = 32,
    ActionTarget = 33,
    ActionResult = 34,
    AgentValue = 35,
    DataFormat = 36,
    DataShape = 37,
    AgentEntityMetadata = 38,
    AgentSourceAnchor = 39,
    AgentProjectGraphNeighborhood = 40,
    AgentProjectGraphSymbol = 41,
    AgentProjectGraphEdge = 42,
    CaptureTarget = 43,
    CaptureRef = 44,
    AgentResource = 45,
    AgentResourceBody = 46,
    RagContextPack = 47,
    Vec = 48,
    Array = 49,
    Slice = 50,
    Seq = 51,
    Map = 52,
    BorrowRef = 53,
    Need = 54,
    Stream = 55,
    Parser = 56,
    Result = 57,
    Option = 58,
    Handle = 59,
    ThreadHandle = 60,
    Shared = 61,
    Function = 62,
    GenericParam = 63,
    ProjectNominal = 64,
    AcceptedNominal = 65,
    OpenNominal = 66,
    Error = 67,
    Projection = 68,
    CharacterDialogue = 69,
    DialogueLine = 70,
    CharacterPatch = 71,
    FocusPatch = 72,
    CharacterNominal = 73,
    Named = 74,
    Tuple = 75,
    Choice = 76,
    AgentBuiltin = 79,
    ViewValue = 80,
    StageApi = 82,
    LineContext = 83,
    StageActorHandle = 84,
    CueHandle = 85,
    VoiceHandle = 86,
    VariantPayload = 87,
    StatementIngress = 88,
    CompileTimeCallable = 89,
    MetaType = 90,
    CompileTimeScalar = 91,
    CompileTimeEnum = 92,
    CompileTimeFx = 93,
    FixedVector = 94,
    GenericFunction = 95,
    GenericScope = 96,
    EffectPredicate = 97,
    PresentationResource = 101,
    SlotRef = 102,
    Traversal = 103,
    CompileTimeStyle = 104,
    DataValue = 105,
    DataError = 106,
    DataErrorKind = 107,
    DataPath = 108,
    DataPathSegment = 109,
    DataMapKind = 110,
    DisplayError = 190,
    AwbcDynamic = 0xff00,
    AwbcRecord = 0xff20,
}

/// Canonical semantic-type identity encoder shared by semantic producers.
///
/// The domain is fixed at version 1. Producers own their typed fragments while
/// this lower-layer encoder owns the common byte grammar and digest algorithm.
pub struct RuntimeSemanticTypeIdentityEncoder(blake3::Hasher);

impl RuntimeSemanticTypeIdentityEncoder {
    #[must_use]
    pub fn new() -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft.semantic-type.identity.v1\0");
        Self(hasher)
    }

    pub fn write_tag(&mut self, value: RuntimeSemanticTypeTag) {
        self.write_u16(value as u16);
    }

    pub fn write_u8(&mut self, value: u8) {
        self.0.update(&[value]);
    }

    pub fn write_u16(&mut self, value: u16) {
        self.0.update(&value.to_le_bytes());
    }

    pub fn write_u32(&mut self, value: u32) {
        self.0.update(&value.to_le_bytes());
    }

    pub fn write_u64(&mut self, value: u64) {
        self.0.update(&value.to_le_bytes());
    }

    /// Writes a sequence length in the canonical `u32` representation.
    ///
    /// # Panics
    ///
    /// Panics when `value` exceeds the semantic identity grammar's `u32`
    /// sequence-length bound.
    pub fn write_len(&mut self, value: usize) {
        self.write_u32(
            u32::try_from(value).expect("accepted semantic sequences fit the u32 contract"),
        );
    }

    pub fn write_str(&mut self, value: &str) {
        self.write_len(value.len());
        self.write_bytes(value.as_bytes());
    }

    /// Writes the header of an accepted standard nominal in the implicit
    /// root with a single path segment. Type arguments follow this header.
    pub fn write_standard_nominal(&mut self, name: &str, arguments: usize) {
        self.write_tag(RuntimeSemanticTypeTag::AcceptedNominal);
        self.write_u8(0); // Standard owner
        self.write_u8(0); // Implicit root
        self.write_len(1);
        self.write_str(name);
        self.write_len(arguments);
    }

    /// Writes a Rust package nominal at the implicit root. The caller supplies
    /// the mounted source path, independent of the Rust module's display name.
    pub fn write_rust_nominal<'a>(
        &mut self,
        package: &str,
        path: impl ExactSizeIterator<Item = &'a str>,
        arguments: usize,
    ) {
        self.write_tag(RuntimeSemanticTypeTag::AcceptedNominal);
        self.write_u8(2); // Rust package owner
        self.write_str(package);
        self.write_u8(0); // Implicit root
        self.write_len(path.len());
        for segment in path {
            self.write_str(segment);
        }
        self.write_len(arguments);
    }

    pub fn write_bytes(&mut self, value: &[u8]) {
        self.0.update(value);
    }

    #[must_use]
    pub fn finish(self) -> RuntimeSemanticTypeId {
        RuntimeSemanticTypeId::from_bytes(*self.0.finalize().as_bytes())
    }
}

impl Default for RuntimeSemanticTypeIdentityEncoder {
    fn default() -> Self {
        Self::new()
    }
}
