/// Standard operations which visit each element in input order.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum TransformOperation {
    Map,
    Filter,
}

impl TransformOperation {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Map => "map",
            Self::Filter => "filter",
        }
    }
    pub(crate) const fn parameter_name(self) -> &'static str {
        match self {
            Self::Map => "mapping",
            Self::Filter => "predicate",
        }
    }
}

/// A closed receiver and operation pair shared by overload selection,
/// generic parameter issuance, effect checking and executable projection.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum StandardTransform {
    Vec(TransformOperation),
    Seq(TransformOperation),
    Array(TransformOperation),
    Slice(TransformOperation),
    OptionMap,
    ResultMap,
    NeedMap,
    ParserMap,
    StreamMap,
}

impl StandardTransform {
    pub const MAPS: [Self; 9] = [
        Self::Vec(TransformOperation::Map),
        Self::Seq(TransformOperation::Map),
        Self::Array(TransformOperation::Map),
        Self::Slice(TransformOperation::Map),
        Self::OptionMap,
        Self::ResultMap,
        Self::NeedMap,
        Self::ParserMap,
        Self::StreamMap,
    ];

    pub const FILTERS: [Self; 4] = [
        Self::Vec(TransformOperation::Filter),
        Self::Seq(TransformOperation::Filter),
        Self::Array(TransformOperation::Filter),
        Self::Slice(TransformOperation::Filter),
    ];

    pub const fn operation(self) -> TransformOperation {
        match self {
            Self::Vec(op) | Self::Seq(op) | Self::Slice(op) | Self::Array(op) => op,
            Self::OptionMap
            | Self::ResultMap
            | Self::NeedMap
            | Self::ParserMap
            | Self::StreamMap => TransformOperation::Map,
        }
    }

    /// Only eager transformations currently have executable producers.
    pub(crate) fn published() -> impl Iterator<Item = Self> {
        Self::MAPS
            .into_iter()
            .chain(Self::FILTERS)
            .filter(|family| family.callback_is_immediate())
    }

    pub(crate) const fn callback_is_immediate(self) -> bool {
        matches!(
            self,
            Self::Vec(_)
                | Self::Seq(_)
                | Self::Array(_)
                | Self::Slice(_)
                | Self::OptionMap
                | Self::ResultMap
        )
    }

    pub(crate) const fn generic_arity(self) -> (u16, u16) {
        let types = match self {
            Self::ResultMap | Self::ParserMap | Self::StreamMap => 3,
            _ => match self.operation() {
                TransformOperation::Map => 2,
                TransformOperation::Filter => 1,
            },
        };
        (types, if matches!(self, Self::Array(_)) { 1 } else { 0 })
    }

    pub(crate) const fn ordinal(self) -> u8 {
        match self {
            Self::Vec(_) => 0,
            Self::Seq(_) => 1,
            Self::Array(_) => 2,
            Self::Slice(_) => 3,
            Self::OptionMap => 4,
            Self::ResultMap => 5,
            Self::NeedMap => 6,
            Self::ParserMap => 7,
            Self::StreamMap => 8,
        }
    }

    pub(crate) const fn intrinsic_owner_tag(self) -> u8 {
        self.ordinal()
            + match self.operation() {
                TransformOperation::Map => 2,
                TransformOperation::Filter => 30,
            }
    }

    pub(crate) const fn intrinsic_owner_label(self) -> &'static str {
        match self {
            Self::Vec(TransformOperation::Map) => "language.standard-map.vec",
            Self::Seq(TransformOperation::Map) => "language.standard-map.seq",
            Self::Array(TransformOperation::Map) => "language.standard-map.array",
            Self::Slice(TransformOperation::Map) => "language.standard-map.slice",
            Self::OptionMap => "language.standard-map.option",
            Self::ResultMap => "language.standard-map.result",
            Self::NeedMap => "language.standard-map.need",
            Self::ParserMap => "language.standard-map.parser",
            Self::StreamMap => "language.standard-map.stream",
            Self::Vec(TransformOperation::Filter) => "language.standard-filter.vec",
            Self::Seq(TransformOperation::Filter) => "language.standard-filter.seq",
            Self::Array(TransformOperation::Filter) => "language.standard-filter.array",
            Self::Slice(TransformOperation::Filter) => "language.standard-filter.slice",
        }
    }
}
