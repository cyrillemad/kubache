//! Just enough of the Minecraft (1.21-style) wire format for the gate to read the pre-login
//! packets: Handshake ("Intention") and Login Hello, and to write a Login Disconnect.
//!
//! Frames are `VarInt length` + (`VarInt packet id` + body). No compression before login.

/// Largest frame (length field value) the gate accepts before the login is checked.
pub const MAX_FRAME: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum McError {
    #[error("frame too large")]
    TooLarge,
    #[error("malformed packet")]
    Malformed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intention {
    pub protocol: i32,
    pub host: String,
    pub port: u16,
    /// 1 status, 2 login, 3 transfer.
    pub intent: i32,
}

/// `Ok(None)` when `buf` ends inside the VarInt.
fn read_varint(buf: &[u8]) -> Result<Option<(i32, usize)>, McError> {
    let mut value: u32 = 0;
    for i in 0..5 {
        let Some(&b) = buf.get(i) else { return Ok(None) };
        value |= u32::from(b & 0x7F) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(Some((value as i32, i + 1)));
        }
    }
    Err(McError::Malformed)
}

pub fn write_varint(out: &mut Vec<u8>, value: i32) {
    let mut v = value as u32;
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

/// Splits one frame off the front of `buf`: `Some((bytes consumed, body))` where the body is
/// the packet id and payload. `Ok(None)` means more bytes are needed. A length above
/// [`MAX_FRAME`] (or zero, or negative) is an error as soon as the length is known.
pub fn read_frame(buf: &[u8]) -> Result<Option<(usize, Vec<u8>)>, McError> {
    let Some((len, n)) = read_varint(buf)? else { return Ok(None) };
    if len <= 0 {
        return Err(McError::Malformed);
    }
    let len = len as usize;
    if len > MAX_FRAME {
        return Err(McError::TooLarge);
    }
    if buf.len() < n + len {
        return Ok(None);
    }
    Ok(Some((n + len, buf[n..n + len].to_vec())))
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn varint(&mut self) -> Result<i32, McError> {
        let (v, n) = read_varint(&self.buf[self.pos..])?.ok_or(McError::Malformed)?;
        self.pos += n;
        Ok(v)
    }

    fn bytes(&mut self, n: usize) -> Result<&'a [u8], McError> {
        let end = self.pos.checked_add(n).ok_or(McError::Malformed)?;
        let s = self.buf.get(self.pos..end).ok_or(McError::Malformed)?;
        self.pos = end;
        Ok(s)
    }

    /// String with at most `max_chars` characters (UTF-8 up to 3 bytes each on the wire).
    fn string(&mut self, max_chars: usize) -> Result<String, McError> {
        let len = self.varint()?;
        if len < 0 || len as usize > max_chars * 3 {
            return Err(McError::Malformed);
        }
        let s = std::str::from_utf8(self.bytes(len as usize)?).map_err(|_| McError::Malformed)?;
        if s.chars().count() > max_chars {
            return Err(McError::Malformed);
        }
        Ok(s.to_string())
    }
}

/// Serverbound Handshake (packet id 0x00): protocol, host (<= 255), port, intent.
pub fn parse_intention(body: &[u8]) -> Result<Intention, McError> {
    let mut r = Reader { buf: body, pos: 0 };
    if r.varint()? != 0 {
        return Err(McError::Malformed);
    }
    let protocol = r.varint()?;
    let host = r.string(255)?;
    let port = u16::from_be_bytes(r.bytes(2)?.try_into().expect("two bytes"));
    let intent = r.varint()?;
    Ok(Intention { protocol, host, port, intent })
}

/// Serverbound Login Hello (packet id 0x00): name (<= 16) and a 16-byte UUID. Returns the name.
pub fn parse_login_hello(body: &[u8]) -> Result<String, McError> {
    let mut r = Reader { buf: body, pos: 0 };
    if r.varint()? != 0 {
        return Err(McError::Malformed);
    }
    let name = r.string(16)?;
    r.bytes(16)?;
    Ok(name)
}

/// Complete clientbound Login Disconnect frame (id 0x00, JSON text component).
pub fn login_disconnect(reason_text: &str) -> Vec<u8> {
    let json = serde_json::json!({ "text": reason_text }).to_string();
    let mut body = vec![0x00];
    write_varint(&mut body, json.len() as i32);
    body.extend(json.as_bytes());
    let mut frame = Vec::with_capacity(body.len() + 2);
    write_varint(&mut frame, body.len() as i32);
    frame.extend(body);
    frame
}
