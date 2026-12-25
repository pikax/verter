//! Between UTF-8 byte offsets and the UTF-16 offsets TypeScript counts in.

use std::ops::Range;

use verter_span::Utf16LineIndex;

use crate::model::ByteRange;

/// Converts offsets of one text, a virtual document or an original file,
/// between UTF-8 bytes and UTF-16 code units.
///
/// Every conversion is exact. An offset past the end of the text, or inside a
/// character, names no position and has no counterpart.
///
/// ```
/// use verter_embed::Utf16Offsets;
///
/// let offsets = Utf16Offsets::new("🎉 hi");
/// assert_eq!(offsets.to_utf16(5), Some(3));
/// assert_eq!(offsets.to_byte(3), Some(5));
/// assert_eq!(offsets.to_byte(1), None);
/// ```
#[derive(Debug, Clone)]
pub struct Utf16Offsets {
    index: Utf16LineIndex,
}

impl Utf16Offsets {
    pub fn new(text: &str) -> Self {
        Self {
            index: Utf16LineIndex::new(text),
        }
    }

    /// The UTF-16 offset of the byte offset `byte`.
    pub fn to_utf16(&self, byte: usize) -> Option<usize> {
        Some(self.index.utf16_for_byte(byte)? as usize)
    }

    /// The byte offset of the UTF-16 offset `utf16`.
    pub fn to_byte(&self, utf16: usize) -> Option<usize> {
        let units = u32::try_from(utf16).ok()?;
        // The index answers an offset it does not have with a neighbour.
        let byte = self.index.byte_for_utf16(units).ok()?;
        (self.index.utf16_for_byte(byte) == Some(units)).then_some(byte)
    }

    /// The UTF-16 range of a byte range.
    pub fn range_to_utf16(&self, range: ByteRange) -> Option<Range<usize>> {
        Some(self.to_utf16(range.start)?..self.to_utf16(range.end)?)
    }

    /// The byte range of a UTF-16 range.
    pub fn range_to_bytes(&self, range: Range<usize>) -> Option<ByteRange> {
        Some(ByteRange::new(
            self.to_byte(range.start)?,
            self.to_byte(range.end)?,
        ))
    }
}
