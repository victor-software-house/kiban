//! Small wire reader for streaming `index.scip` files.

use std::io::{ErrorKind, Read};

use kiban_core::error::KibanError;

const MAX_VARINT_BYTES: usize = 10;

/// Protobuf wire encoding tag (3 low bits of each field key).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum WireEncoding {
    /// Base-128 variable-length integer (`0`).
    Varint,
    /// 64-bit little-endian fixed value (`1`).
    Fixed64,
    /// Length-delimited payload (`2`).
    Bytes,
    /// 32-bit little-endian fixed value (`5`).
    Fixed32,
}

impl WireEncoding {
    fn from_u64(raw: u64) -> Result<Self, KibanError> {
        match raw {
            0 => Ok(Self::Varint),
            1 => Ok(Self::Fixed64),
            2 => Ok(Self::Bytes),
            5 => Ok(Self::Fixed32),
            other => Err(KibanError::parse(
                "SCIP protobuf",
                format!("unsupported wire encoding {other}"),
            )),
        }
    }
}

/// Streaming reader enforcing a hard byte cap across the full artifact.
pub(super) struct StreamCursor<'a> {
    reader: &'a mut dyn Read,
    max_bytes: u64,
    bytes_read: u64,
    artifact_label: &'a str,
}

impl<'a> StreamCursor<'a> {
    pub(super) fn new(reader: &'a mut dyn Read, max_bytes: u64, artifact_label: &'a str) -> Self {
        Self {
            reader,
            max_bytes,
            bytes_read: 0,
            artifact_label,
        }
    }

    pub(super) const fn bytes_read(&self) -> u64 {
        self.bytes_read
    }

    pub(super) fn read_tag(&mut self) -> Result<Option<(u32, WireEncoding)>, KibanError> {
        let Some(first) = self.read_optional_byte()? else {
            return Ok(None);
        };
        let key = self.finish_varint(first)?;
        decode_tag_key(key).map(Some)
    }

    pub(super) fn read_varint(&mut self) -> Result<u64, KibanError> {
        let first = self.read_byte()?;
        self.finish_varint(first)
    }

    pub(super) fn read_len_delimited_into(&mut self, buf: &mut Vec<u8>) -> Result<(), KibanError> {
        let len_u64 = self.read_varint()?;
        self.ensure_budget(len_u64)?;
        let len = usize::try_from(len_u64).map_err(|err| {
            KibanError::out_of_range(
                self.artifact_label,
                len_u64,
                format!("length exceeds addressable size ({err})"),
            )
        })?;
        buf.clear();
        buf.resize(len, 0);
        self.read_exact_checked(buf)
    }

    pub(super) fn skip_field(&mut self, wire: WireEncoding) -> Result<(), KibanError> {
        match wire {
            WireEncoding::Varint => {
                let _ = self.read_varint()?;
                Ok(())
            }
            WireEncoding::Fixed64 => self.skip_bytes(8),
            WireEncoding::Fixed32 => self.skip_bytes(4),
            WireEncoding::Bytes => {
                let len = self.read_varint()?;
                self.skip_bytes(len)
            }
        }
    }

    fn skip_bytes(&mut self, mut remaining: u64) -> Result<(), KibanError> {
        self.ensure_budget(remaining)?;
        let mut scratch = [0u8; 256];
        while remaining > 0 {
            let chunk = usize::try_from(remaining.min(256)).unwrap_or(256);
            if let Some(slice) = scratch.get_mut(..chunk) {
                self.read_exact_checked(slice)?;
            }
            remaining = remaining.saturating_sub(u64::try_from(chunk).unwrap_or(0));
        }
        Ok(())
    }

    fn finish_varint(&mut self, first: u8) -> Result<u64, KibanError> {
        let mut value = u64::from(first & 0x7f);
        if (first & 0x80) == 0 {
            return Ok(value);
        }
        let mut shift = 7u32;
        for _ in 1..MAX_VARINT_BYTES {
            let byte = self.read_byte()?;
            let part = u64::from(byte & 0x7f);
            match (shift == 63 && part > 1, (byte & 0x80) == 0) {
                (true, _) => {
                    return Err(KibanError::parse("SCIP protobuf", "64-bit varint overflow"));
                }
                (false, true) => return Ok(value | (part << shift)),
                (false, false) => {
                    value |= part << shift;
                    shift += 7;
                }
            }
        }
        Err(KibanError::parse(
            "SCIP protobuf",
            "unterminated varint exceeded 10 bytes",
        ))
    }

    fn read_optional_byte(&mut self) -> Result<Option<u8>, KibanError> {
        let mut byte = [0u8; 1];
        loop {
            match self.reader.read(&mut byte) {
                Ok(0) => return Ok(None),
                Ok(_) => {
                    self.advance_budget(1)?;
                    return Ok(Some(byte[0]));
                }
                Err(err) if err.kind() == ErrorKind::Interrupted => {}
                Err(err) => return Err(KibanError::io(self.artifact_label, err)),
            }
        }
    }

    fn read_byte(&mut self) -> Result<u8, KibanError> {
        self.read_optional_byte()?
            .ok_or_else(|| KibanError::parse("SCIP protobuf", "unexpected end of stream"))
    }

    fn read_exact_checked(&mut self, buf: &mut [u8]) -> Result<(), KibanError> {
        let len = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        self.advance_budget(len)?;
        self.reader.read_exact(buf).map_err(|err| {
            if err.kind() == ErrorKind::UnexpectedEof {
                KibanError::parse("SCIP protobuf", "truncated length-delimited payload")
            } else {
                KibanError::io(self.artifact_label, err)
            }
        })
    }

    fn ensure_budget(&self, extra: u64) -> Result<(), KibanError> {
        let projected = self.bytes_read.saturating_add(extra);
        if projected > self.max_bytes {
            return Err(KibanError::out_of_range(
                format!("artifact `{}` size", self.artifact_label),
                projected,
                format!("exceeds max_artifact_bytes cap ({})", self.max_bytes),
            ));
        }
        Ok(())
    }

    fn advance_budget(&mut self, extra: u64) -> Result<(), KibanError> {
        self.ensure_budget(extra)?;
        self.bytes_read = self.bytes_read.saturating_add(extra);
        Ok(())
    }
}

/// Zero-copy protobuf reader over an in-memory message slice.
pub(super) struct SliceCursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> SliceCursor<'a> {
    pub(super) const fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(super) const fn is_empty(&self) -> bool {
        self.pos >= self.buf.len()
    }

    pub(super) fn read_tag(&mut self) -> Result<Option<(u32, WireEncoding)>, KibanError> {
        if self.is_empty() {
            return Ok(None);
        }
        let key = self.read_varint()?;
        decode_tag_key(key).map(Some)
    }

    pub(super) fn read_varint(&mut self) -> Result<u64, KibanError> {
        let mut value = 0u64;
        let mut shift = 0u32;
        for _ in 0..MAX_VARINT_BYTES {
            let byte = self.read_byte()?;
            let part = u64::from(byte & 0x7f);
            match (shift == 63 && part > 1, (byte & 0x80) == 0) {
                (true, _) => {
                    return Err(KibanError::parse("SCIP protobuf", "64-bit varint overflow"));
                }
                (false, true) => return Ok(value | (part << shift)),
                (false, false) => {
                    value |= part << shift;
                    shift += 7;
                }
            }
        }
        Err(KibanError::parse(
            "SCIP protobuf",
            "unterminated varint exceeded 10 bytes",
        ))
    }

    pub(super) fn read_bytes(&mut self) -> Result<&'a [u8], KibanError> {
        let len_u64 = self.read_varint()?;
        let len = usize::try_from(len_u64)
            .map_err(|err| KibanError::parse("SCIP protobuf", format!("length overflow: {err}")))?;
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| KibanError::parse("SCIP protobuf", "slice offset overflow"))?;
        let slice = self
            .buf
            .get(self.pos..end)
            .ok_or_else(|| KibanError::parse("SCIP protobuf", "truncated message payload"))?;
        self.pos = end;
        Ok(slice)
    }

    pub(super) fn read_str(&mut self) -> Result<&'a str, KibanError> {
        let bytes = self.read_bytes()?;
        str::from_utf8(bytes).map_err(|err| KibanError::parse("SCIP protobuf UTF-8 string", err))
    }

    pub(super) fn skip_field(&mut self, wire: WireEncoding) -> Result<(), KibanError> {
        match wire {
            WireEncoding::Varint => {
                let _ = self.read_varint()?;
                Ok(())
            }
            WireEncoding::Fixed64 => self.skip_exact(8),
            WireEncoding::Fixed32 => self.skip_exact(4),
            WireEncoding::Bytes => {
                let _ = self.read_bytes()?;
                Ok(())
            }
        }
    }

    fn read_byte(&mut self) -> Result<u8, KibanError> {
        let byte = self
            .buf
            .get(self.pos)
            .copied()
            .ok_or_else(|| KibanError::parse("SCIP protobuf", "unexpected end of message"))?;
        self.pos += 1;
        Ok(byte)
    }

    fn skip_exact(&mut self, count: usize) -> Result<(), KibanError> {
        let end = self
            .pos
            .checked_add(count)
            .filter(|&end| end <= self.buf.len())
            .ok_or_else(|| KibanError::parse("SCIP protobuf", "truncated fixed-width field"))?;
        self.pos = end;
        Ok(())
    }
}

fn decode_tag_key(key: u64) -> Result<(u32, WireEncoding), KibanError> {
    let wire = WireEncoding::from_u64(key & 0x07)?;
    let field_num = u32::try_from(key >> 3).map_err(|err| {
        KibanError::parse("SCIP protobuf", format!("field number overflow: {err}"))
    })?;
    if field_num == 0 {
        return Err(KibanError::parse("SCIP protobuf", "zero field number"));
    }
    Ok((field_num, wire))
}
