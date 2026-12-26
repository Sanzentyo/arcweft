//! Borrowed prefix framing. Operation fields, value roots and owned bodies
//! have independent exact extents; none can consume another row's bytes.

mod fields;

use super::{Counts, DOMAIN, Error};
use crate::entry::schema::value_encoding::ValueResourceAdmission;
use crate::task::semantic::TaskSemanticMeter;

pub(super) struct Row<'a> {
    pub tag: u8,
    pub metadata: &'a [u8],
    pub values: &'a [u8],
    pub bodies: &'a [u8],
    pub children: usize,
    pub prefix: super::Footprint,
    pub end: super::Footprint,
}

pub(super) type Cursor<'a> = super::super::SourceCursor<'a, Error>;
impl<'a> Cursor<'a> {
    pub(super) fn i32(&mut self) -> Result<i32, Error> {
        Ok(i32::from_le_bytes(self.fixed::<4>()?))
    }
    pub(super) fn text(&mut self) -> Result<&'a str, Error> {
        Ok(std::str::from_utf8(self.frame()?)?)
    }
    pub(super) fn flag(&mut self, kind: &'static str) -> Result<bool, Error> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            tag => Err(Error::Tag { kind, tag }),
        }
    }
    pub(super) fn positive(&mut self, kind: &'static str, maximum: usize) -> Result<u32, Error> {
        let actual = self.u32()?;
        if actual == 0 || actual as usize > maximum {
            return Err(Error::Reference {
                kind,
                actual,
                maximum,
            });
        }
        Ok(actual)
    }
    pub(super) fn zero_based(&mut self, kind: &'static str, maximum: usize) -> Result<u32, Error> {
        let actual = self.u32()?;
        if actual as usize >= maximum {
            return Err(Error::Reference {
                kind,
                actual,
                maximum,
            });
        }
        Ok(actual)
    }
    pub(super) fn header(&mut self) -> Result<(usize, usize), Error> {
        if self.raw(DOMAIN.len())? != DOMAIN {
            return Err(Error::Domain);
        }
        let actual = self.byte()?;
        if actual != 1 {
            return Err(Error::Version { actual });
        }
        Ok((self.u32()? as usize, self.u32()? as usize))
    }
    pub(super) fn operation(
        &mut self,
        counts: &mut Counts,
        resources: &ValueResourceAdmission,
        meter: &mut TaskSemanticMeter,
    ) -> Result<Row<'a>, Error> {
        let tag = self.byte()?;
        let metadata = self.frame()?;
        let value_count = self.u32()? as usize;
        counts.elements(value_count)?;
        let start = self.offset;
        for _ in 0..value_count {
            self.value()?;
        }
        let values = &self.bytes[start..self.offset];
        let body_count = self.u32()? as usize;
        counts.elements(body_count)?;
        counts.footprint.owned_bodies = counts
            .footprint
            .owned_bodies
            .checked_add(body_count)
            .ok_or(Error::Arithmetic)?;
        if matches!(tag, 29 | 42) {
            counts.footprint.lexical_scopes = counts
                .footprint
                .lexical_scopes
                .checked_add(1)
                .ok_or(Error::Arithmetic)?;
        }
        let bodies = self.raw(body_count.checked_mul(4).ok_or(Error::Arithmetic)?)?;
        let mut body_reader = Self::new(bodies);
        let mut children = 0usize;
        for _ in 0..body_count {
            let count = body_reader.u32()? as usize;
            counts.body(count)?;
            children = children.checked_add(count).ok_or(Error::Arithmetic)?;
        }
        let mut row = Row {
            tag,
            metadata,
            values,
            bodies,
            children,
            prefix: counts.footprint,
            end: counts.footprint,
        };
        fields::preflight(&row, counts, resources, meter)?;
        row.end = counts.footprint;
        Ok(row)
    }
    pub(super) fn value(&mut self) -> Result<(u8, &'a [u8]), Error> {
        let kind = self.byte()?;
        if kind > 1 {
            return Err(Error::Tag {
                kind: "value root",
                tag: kind,
            });
        }
        Ok((kind, self.frame()?))
    }
}
