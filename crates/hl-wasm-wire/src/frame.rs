use hl_types::{ClientOrderId, InstrumentId, Px, Qty, Side, Timestamp};

use crate::{MAX_FRAME, Parameters, WireError};

const SIZE: WireError = WireError("frame exceeds byte limit");
const SHORT: WireError = WireError("truncated frame");

pub(super) struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    pub fn new(input: &'a [u8]) -> Result<Self, WireError> {
        if input.len() > MAX_FRAME {
            return Err(SIZE);
        }
        Ok(Self(input))
    }

    pub fn finish<T>(self, value: T) -> Result<T, WireError> {
        if self.0.is_empty() {
            Ok(value)
        } else {
            Err(WireError("trailing frame bytes"))
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], WireError> {
        let (field, rest) = self.0.split_at_checked(len).ok_or(SHORT)?;
        self.0 = rest;
        Ok(field)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], WireError> {
        let (field, rest) = self.0.split_first_chunk::<N>().ok_or(SHORT)?;
        self.0 = rest;
        Ok(*field)
    }

    pub fn byte(&mut self) -> Result<u8, WireError> {
        Ok(self.array::<1>()?[0])
    }
    pub fn u32(&mut self) -> Result<u32, WireError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    pub fn u64(&mut self) -> Result<u64, WireError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    pub fn i64(&mut self) -> Result<i64, WireError> {
        Ok(i64::from_le_bytes(self.array()?))
    }
    pub fn timestamp(&mut self) -> Result<Timestamp, WireError> {
        Ok(Timestamp::from_nanos(self.i64()?))
    }
    pub fn instrument(&mut self) -> Result<InstrumentId, WireError> {
        Ok(InstrumentId::new(self.u32()?))
    }
    pub fn cloid(&mut self) -> Result<ClientOrderId, WireError> {
        Ok(ClientOrderId::from_u128(u128::from_le_bytes(self.array()?)))
    }
    pub fn px(&mut self) -> Result<Px, WireError> {
        Ok(Px::from_e8(self.i64()?))
    }
    pub fn qty(&mut self) -> Result<Qty, WireError> {
        Ok(Qty::from_e8(self.i64()?))
    }
    pub fn boolean(&mut self) -> Result<bool, WireError> {
        match self.byte()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(WireError("invalid boolean or option tag")),
        }
    }
    pub fn side(&mut self) -> Result<Side, WireError> {
        match self.byte()? {
            0 => Ok(Side::Buy),
            1 => Ok(Side::Sell),
            _ => Err(WireError("invalid side")),
        }
    }

    pub fn count(&mut self, min_width: usize) -> Result<usize, WireError> {
        let count = self.u32()? as usize;
        if count > self.0.len() / min_width {
            return Err(WireError("count exceeds remaining bytes"));
        }
        Ok(count)
    }

    pub fn list<T>(
        &mut self,
        min_width: usize,
        mut read: impl FnMut(&mut Self) -> Result<T, WireError>,
    ) -> Result<Vec<T>, WireError> {
        let count = self.count(min_width)?;
        let mut result = Vec::with_capacity(count);
        for _ in 0..count {
            result.push(read(self)?);
        }
        Ok(result)
    }

    pub fn string(&mut self) -> Result<String, WireError> {
        let len = self.u32()? as usize;
        std::str::from_utf8(self.take(len)?)
            .map(str::to_owned)
            .map_err(|_| WireError("invalid UTF-8"))
    }
    pub fn pairs(&mut self) -> Result<Parameters, WireError> {
        self.list(8, |r| Ok((r.string()?, r.string()?)))
    }
}

pub(super) struct Writer<'a> {
    out: &'a mut Vec<u8>,
    overflow: bool,
}

impl<'a> Writer<'a> {
    pub fn new(out: &'a mut Vec<u8>) -> Self {
        out.clear();
        Self {
            out,
            overflow: false,
        }
    }
    pub fn finish(self) -> Result<(), WireError> {
        if self.overflow { Err(SIZE) } else { Ok(()) }
    }
    pub fn bytes(&mut self, field: &[u8]) {
        if field.len() <= MAX_FRAME - self.out.len() {
            self.out.extend_from_slice(field);
        } else {
            self.overflow = true;
        }
    }
    pub fn byte(&mut self, n: u8) {
        self.bytes(&[n]);
    }
    pub fn u32(&mut self, n: u32) {
        self.bytes(&n.to_le_bytes());
    }
    pub fn u64(&mut self, n: u64) {
        self.bytes(&n.to_le_bytes());
    }
    pub fn i64(&mut self, n: i64) {
        self.bytes(&n.to_le_bytes());
    }
    pub fn instrument(&mut self, n: InstrumentId) {
        self.u32(n.get());
    }
    pub fn timestamp(&mut self, n: Timestamp) {
        self.i64(n.as_nanos());
    }
    pub fn cloid(&mut self, id: ClientOrderId) {
        self.bytes(&id.as_u128().to_le_bytes());
    }
    pub fn px(&mut self, px: Px) {
        self.i64(px.as_e8());
    }
    pub fn qty(&mut self, qty: Qty) {
        self.i64(qty.as_e8());
    }
    pub fn side(&mut self, side: Side) {
        self.byte(match side {
            Side::Buy => 0,
            Side::Sell => 1,
        });
    }
    pub fn count(&mut self, count: usize, min_width: usize) -> Result<(), WireError> {
        self.u32(u32::try_from(count).map_err(|_| SIZE)?);
        if count > (MAX_FRAME - self.out.len()) / min_width {
            return Err(SIZE);
        }
        Ok(())
    }
    pub fn string(&mut self, s: &str) -> Result<(), WireError> {
        self.count(s.len(), 1)?;
        self.bytes(s.as_bytes());
        Ok(())
    }
    pub fn pairs(&mut self, pairs: &[(String, String)]) -> Result<(), WireError> {
        self.count(pairs.len(), 8)?;
        for (k, v) in pairs {
            self.string(k)?;
            self.string(v)?;
        }
        Ok(())
    }
}
