//! Minimal reader for Apple binary property lists (`bplist00`).
//!
//! `release-check` needs only a few top-level scalar keys from an archived
//! app's `Info.plist`. Archived bundles carry a binary plist, while test
//! fixtures may stay XML, so this module decodes the binary top-level
//! dictionary without external tools or new dependencies. Malformed or
//! unsupported input fails closed.

const HEADER: &[u8] = b"bplist00";
const TRAILER_LEN: usize = 32;

/// A scalar plist value relevant to the release gates.
#[derive(Debug, Clone)]
pub(super) enum PlistValue {
    String(String),
    Bool(bool),
    Other,
}

/// Reads one top-level dictionary value from a `bplist00` document.
pub(super) fn value(bytes: &[u8], key: &str) -> Result<Option<PlistValue>, String> {
    let reader = Reader::parse(bytes)?;
    reader.lookup(key)
}

struct Reader<'a> {
    bytes: &'a [u8],
    offset_int_size: usize,
    object_ref_size: usize,
    num_objects: usize,
    top_object: usize,
    offset_table_offset: usize,
}

impl<'a> Reader<'a> {
    fn parse(bytes: &'a [u8]) -> Result<Self, String> {
        if !bytes.starts_with(HEADER) {
            return Err("unsupported binary plist header (expected bplist00)".to_owned());
        }
        let minimum = HEADER.len() + TRAILER_LEN;
        if bytes.len() < minimum {
            return Err("truncated binary plist trailer".to_owned());
        }
        let trailer_start = bytes.len() - TRAILER_LEN;
        let trailer = bytes
            .get(trailer_start..)
            .ok_or_else(|| "truncated binary plist trailer".to_owned())?;
        let offset_int_size = trailer
            .get(6)
            .copied()
            .map(usize::from)
            .ok_or_else(|| "truncated binary plist trailer".to_owned())?;
        let object_ref_size = trailer
            .get(7)
            .copied()
            .map(usize::from)
            .ok_or_else(|| "truncated binary plist trailer".to_owned())?;
        if !(1..=8).contains(&offset_int_size) {
            return Err(format!(
                "invalid binary plist offset table entry size {offset_int_size}"
            ));
        }
        if !(1..=8).contains(&object_ref_size) {
            return Err(format!(
                "invalid binary plist object reference size {object_ref_size}"
            ));
        }
        let num_objects = read_u64(
            trailer
                .get(8..16)
                .ok_or_else(|| "truncated binary plist trailer".to_owned())?,
        )?;
        let top_object = read_u64(
            trailer
                .get(16..24)
                .ok_or_else(|| "truncated binary plist trailer".to_owned())?,
        )?;
        let offset_table_offset = read_u64(
            trailer
                .get(24..32)
                .ok_or_else(|| "truncated binary plist trailer".to_owned())?,
        )?;
        let table_length = num_objects
            .checked_mul(u64::try_from(offset_int_size).map_err(|_| {
                "binary plist offset table entry size does not fit in u64".to_owned()
            })?)
            .ok_or_else(|| "binary plist offset table length overflows".to_owned())?;
        let table_end = offset_table_offset
            .checked_add(table_length)
            .ok_or_else(|| "binary plist offset table end overflows".to_owned())?;
        if offset_table_offset
            < u64::try_from(HEADER.len())
                .map_err(|_| "binary plist header length does not fit in u64".to_owned())?
            || table_end
                > u64::try_from(trailer_start)
                    .map_err(|_| "binary plist trailer offset does not fit in u64".to_owned())?
        {
            return Err("binary plist offset table is outside the object area".to_owned());
        }
        let num_objects = usize::try_from(num_objects)
            .map_err(|_| "binary plist object count does not fit in usize".to_owned())?;
        if num_objects == 0 {
            return Err("binary plist has no objects".to_owned());
        }
        let top_object = usize::try_from(top_object)
            .map_err(|_| "binary plist top object index does not fit in usize".to_owned())?;
        if top_object >= num_objects {
            return Err("binary plist top object is outside the object table".to_owned());
        }
        Ok(Self {
            bytes,
            offset_int_size,
            object_ref_size,
            num_objects,
            top_object,
            offset_table_offset: usize::try_from(offset_table_offset)
                .map_err(|_| "binary plist offset table offset does not fit in usize".to_owned())?,
        })
    }

    fn lookup(&self, wanted: &str) -> Result<Option<PlistValue>, String> {
        let top_offset = self.object_offset(self.top_object)?;
        let (major, low, _) = self.read_marker(top_offset)?;
        if major != 0xD {
            return Err("top-level binary plist object is not a dictionary".to_owned());
        }
        let (count, keys_start) = self.decode_count(top_offset, low)?;
        let count = usize::try_from(count)
            .map_err(|_| "binary plist dictionary count does not fit in usize".to_owned())?;
        let refs = count
            .checked_mul(2)
            .and_then(|entries| entries.checked_mul(self.object_ref_size))
            .ok_or_else(|| "binary plist dictionary size overflows".to_owned())?;
        let refs_end = keys_start
            .checked_add(refs)
            .ok_or_else(|| "binary plist dictionary end overflows".to_owned())?;
        if refs_end > self.offset_table_offset {
            return Err("binary plist dictionary references exceed the object area".to_owned());
        }
        for index in 0..count {
            let key_ref_pos = keys_start
                .checked_add(
                    index
                        .checked_mul(self.object_ref_size)
                        .ok_or_else(|| "binary plist dictionary key offset overflows".to_owned())?,
                )
                .ok_or_else(|| "binary plist dictionary key offset overflows".to_owned())?;
            let key_ref = self.read_ref(key_ref_pos)?;
            let key_offset = self.object_offset(key_ref)?;
            let (key_major, key_low, _) = self.read_marker(key_offset)?;
            if !matches!(key_major, 0x5 | 0x6) {
                return Err("binary plist dictionary key is not a string".to_owned());
            }
            let key = self.decode_string(key_offset, key_major, key_low)?;
            if key == wanted {
                let value_index = count
                    .checked_add(index)
                    .ok_or_else(|| "binary plist dictionary value index overflows".to_owned())?;
                let value_ref_pos = keys_start
                    .checked_add(value_index.checked_mul(self.object_ref_size).ok_or_else(
                        || "binary plist dictionary value offset overflows".to_owned(),
                    )?)
                    .ok_or_else(|| "binary plist dictionary value offset overflows".to_owned())?;
                let value_ref = self.read_ref(value_ref_pos)?;
                return self.read_scalar(value_ref).map(Some);
            }
        }
        Ok(None)
    }

    fn read_scalar(&self, object_ref: usize) -> Result<PlistValue, String> {
        let offset = self.object_offset(object_ref)?;
        let (major, low, body) = self.read_marker(offset)?;
        match major {
            0x0 => match low {
                0x8 => Ok(PlistValue::Bool(false)),
                0x9 => Ok(PlistValue::Bool(true)),
                _ => Ok(PlistValue::Other),
            },
            0x1 => {
                if !matches!(low, 0..=3) {
                    return Err("unsupported binary plist integer width".to_owned());
                }
                let size = 1usize
                    .checked_shl(u32::from(low))
                    .ok_or_else(|| "binary plist integer width overflows".to_owned())?;
                let value = self.slice_at(body, size, "integer")?;
                let signed = match value {
                    [only] => i64::from(i8::from_be_bytes([*only])),
                    [high, low] => i64::from(i16::from_be_bytes([*high, *low])),
                    [byte0, byte1, byte2, byte3] => {
                        i64::from(i32::from_be_bytes([*byte0, *byte1, *byte2, *byte3]))
                    }
                    [byte0, byte1, byte2, byte3, byte4, byte5, byte6, byte7] => {
                        i64::from_be_bytes([
                            *byte0, *byte1, *byte2, *byte3, *byte4, *byte5, *byte6, *byte7,
                        ])
                    }
                    _ => return Err("unsupported binary plist integer width".to_owned()),
                };
                Ok(PlistValue::String(signed.to_string()))
            }
            0x5 | 0x6 => self
                .decode_string(offset, major, low)
                .map(PlistValue::String),
            _ => Ok(PlistValue::Other),
        }
    }

    fn decode_string(&self, marker_offset: usize, major: u8, low: u8) -> Result<String, String> {
        let (count, body) = self.decode_count(marker_offset, low)?;
        let count = usize::try_from(count)
            .map_err(|_| "binary plist string length does not fit in usize".to_owned())?;
        if major == 0x5 {
            let bytes = self.slice_at(body, count, "ASCII string")?;
            return std::str::from_utf8(bytes)
                .map(str::to_owned)
                .map_err(|error| format!("binary plist string is not UTF-8: {error}"));
        }
        let byte_count = count
            .checked_mul(2)
            .ok_or_else(|| "binary plist UTF-16 string length overflows".to_owned())?;
        let bytes = self.slice_at(body, byte_count, "UTF-16 string")?;
        let mut units = Vec::with_capacity(count);
        let (pairs, remainder) = bytes.as_chunks::<2>();
        if !remainder.is_empty() {
            return Err("truncated binary plist UTF-16 string".to_owned());
        }
        for [high, low] in pairs {
            units.push(u16::from_be_bytes([*high, *low]));
        }
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| "binary plist string has an unpaired UTF-16 surrogate".to_owned())
    }

    fn decode_count(&self, marker_offset: usize, low: u8) -> Result<(u64, usize), String> {
        if low != 0xF {
            return Ok((
                u64::from(low),
                marker_offset
                    .checked_add(1)
                    .ok_or_else(|| "binary plist object offset overflows".to_owned())?,
            ));
        }
        let int_offset = marker_offset
            .checked_add(1)
            .ok_or_else(|| "binary plist object offset overflows".to_owned())?;
        let (major, int_low, body) = self.read_marker(int_offset)?;
        if major != 0x1 || !matches!(int_low, 0..=3) {
            return Err("binary plist extended count is not an integer".to_owned());
        }
        let size = 1usize
            .checked_shl(u32::from(int_low))
            .ok_or_else(|| "binary plist extended count width overflows".to_owned())?;
        let bytes = self.slice_at(body, size, "extended count")?;
        let count = read_be_unsigned(bytes)?;
        Ok((
            count,
            body.checked_add(size)
                .ok_or_else(|| "binary plist extended count end overflows".to_owned())?,
        ))
    }

    fn slice_at(&self, start: usize, length: usize, what: &str) -> Result<&'a [u8], String> {
        let end = start
            .checked_add(length)
            .ok_or_else(|| format!("binary plist {what} end overflows"))?;
        if end > self.offset_table_offset {
            return Err(format!("binary plist {what} exceeds the object area"));
        }
        self.bytes
            .get(start..end)
            .ok_or_else(|| format!("truncated binary plist {what}"))
    }

    fn object_offset(&self, index: usize) -> Result<usize, String> {
        if index >= self.num_objects {
            return Err("binary plist object reference is outside the object table".to_owned());
        }
        let position = index
            .checked_mul(self.offset_int_size)
            .and_then(|offset| self.offset_table_offset.checked_add(offset))
            .ok_or_else(|| "binary plist offset table position overflows".to_owned())?;
        let bytes = self
            .bytes
            .get(
                position
                    ..position
                        .checked_add(self.offset_int_size)
                        .ok_or_else(|| "binary plist offset table entry overflows".to_owned())?,
            )
            .ok_or_else(|| "truncated binary plist offset table".to_owned())?;
        let offset = usize::try_from(read_be_unsigned(bytes)?)
            .map_err(|_| "binary plist object offset does not fit in usize".to_owned())?;
        if offset < HEADER.len() || offset >= self.offset_table_offset {
            return Err("binary plist object offset is outside the object area".to_owned());
        }
        Ok(offset)
    }

    fn read_ref(&self, position: usize) -> Result<usize, String> {
        let bytes = self.slice_at(position, self.object_ref_size, "object reference")?;
        let index = usize::try_from(read_be_unsigned(bytes)?)
            .map_err(|_| "binary plist object reference does not fit in usize".to_owned())?;
        if index >= self.num_objects {
            return Err("binary plist object reference is outside the object table".to_owned());
        }
        Ok(index)
    }

    fn read_marker(&self, offset: usize) -> Result<(u8, u8, usize), String> {
        if offset >= self.offset_table_offset {
            return Err("binary plist object marker is outside the object area".to_owned());
        }
        let byte = self
            .bytes
            .get(offset)
            .copied()
            .ok_or_else(|| "truncated binary plist object marker".to_owned())?;
        let body = offset
            .checked_add(1)
            .ok_or_else(|| "binary plist object marker offset overflows".to_owned())?;
        Ok((byte >> 4, byte & 0x0F, body))
    }
}

fn read_be_unsigned(bytes: &[u8]) -> Result<u64, String> {
    if bytes.is_empty() || bytes.len() > 8 {
        return Err("binary plist integer is outside 1..=8 bytes".to_owned());
    }
    let mut value = 0u64;
    for byte in bytes {
        value = (value << 8) | u64::from(*byte);
    }
    Ok(value)
}

fn read_u64(bytes: &[u8]) -> Result<u64, String> {
    if bytes.len() != 8 {
        return Err("binary plist trailer field is not 8 bytes".to_owned());
    }
    read_be_unsigned(bytes)
}
