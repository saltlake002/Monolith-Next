// ---------------- Minimal Zero-Dependency JSON Parser ----------------

#[derive(Debug, Clone)]
pub(super) enum Json {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub(super) fn get(&self, key: &str) -> Option<&Json> {
        if let Json::Obj(entries) = self {
            entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
        } else {
            None
        }
    }
    pub(super) fn as_str(&self) -> Option<&str> {
        if let Json::Str(s) = self {
            Some(s.as_str())
        } else {
            None
        }
    }
    pub(super) fn as_f64(&self) -> Option<f64> {
        if let Json::Num(n) = self {
            Some(*n)
        } else {
            None
        }
    }
    pub(super) fn as_u64(&self) -> Option<u64> {
        self.as_f64()
            .filter(|n| n.is_finite() && *n >= 0.0)
            .map(|n| n as u64)
    }
    pub(super) fn as_arr(&self) -> Option<&[Json]> {
        if let Json::Arr(a) = self {
            Some(a.as_slice())
        } else {
            None
        }
    }
}

pub(super) struct JsonParser<'a> {
    b: &'a [u8],
    i: usize,
    strict: bool,
    depth: u8,
}

impl<'a> JsonParser<'a> {
    pub(super) fn parse(input: &'a str) -> Option<Json> {
        let mut p = Self {
            b: input.as_bytes(),
            i: 0,
            strict: false,
            depth: 0,
        };
        p.value()
    }

    // Webhooks carry exactly one JSON document. Keep the legacy cache reader permissive.
    pub(super) fn parse_complete(input: &'a str) -> Option<Json> {
        let mut p = Self {
            b: input.as_bytes(),
            i: 0,
            strict: true,
            depth: 0,
        };
        let value = p.value()?;
        p.skip_ws();
        (p.i == p.b.len()).then_some(value)
    }
    fn skip_ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\r' | b'\n') {
            self.i += 1;
        }
    }
    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.b.get(self.i).copied()
    }
    fn value(&mut self) -> Option<Json> {
        match self.peek()? {
            b'"' => self.string().map(Json::Str),
            c @ (b'{' | b'[') if self.strict => {
                if self.depth >= 32 {
                    return None;
                }
                self.depth += 1;
                let value = if c == b'{' {
                    self.object()
                } else {
                    self.array()
                };
                self.depth -= 1;
                value
            }
            b'{' => self.object(),
            b'[' => self.array(),
            b't' => self.lit(b"true").map(|_| Json::Bool),
            b'f' => self.lit(b"false").map(|_| Json::Bool),
            b'n' => self.lit(b"null").map(|_| Json::Null),
            b'-' | b'0'..=b'9' => self.number(),
            _ => None,
        }
    }
    fn lit(&mut self, expected: &[u8]) -> Option<()> {
        if self.b.get(self.i..self.i + expected.len()) == Some(expected) {
            self.i += expected.len();
            Some(())
        } else {
            None
        }
    }
    fn hex_unit(&mut self) -> Option<u16> {
        let bytes = self.b.get(self.i..self.i + 4)?;
        if self.strict && !bytes.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        self.i += 4;
        u16::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()
    }
    fn string(&mut self) -> Option<String> {
        if self.b.get(self.i) != Some(&b'"') {
            return None;
        }
        self.i += 1;
        let mut out = String::new();
        while self.i < self.b.len() {
            let c = self.b[self.i];
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    let esc = *self.b.get(self.i)?;
                    self.i += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\x08'),
                        b'f' => out.push('\x0c'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let code = self.hex_unit()?;
                            if let Some(ch) = char::from_u32(code.into()) {
                                out.push(ch);
                            } else if self.strict {
                                self.lit(br"\u")?;
                                let low = self.hex_unit()?;
                                out.push(char::decode_utf16([code, low]).next()?.ok()?);
                            }
                        }
                        _ if self.strict => return None,
                        _ => out.push(esc as char),
                    }
                }
                0..=31 if self.strict => return None,
                _ => {
                    // Preserve UTF-8 multi-byte slices directly
                    let start = self.i - 1;
                    if c < 0x80 {
                        out.push(c as char);
                    } else {
                        let width = if c & 0xE0 == 0xC0 {
                            2
                        } else if c & 0xF0 == 0xE0 {
                            3
                        } else {
                            4
                        };
                        let end = (start + width).min(self.b.len());
                        if let Ok(s) = std::str::from_utf8(&self.b[start..end]) {
                            out.push_str(s);
                        }
                        self.i = end;
                    }
                }
            }
        }
        None
    }
    fn number(&mut self) -> Option<Json> {
        let start = self.i;
        while self.i < self.b.len()
            && matches!(
                self.b[self.i],
                b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9'
            )
        {
            self.i += 1;
        }
        let s = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        if self.strict {
            let n = s.strip_prefix('-').unwrap_or(s);
            if !n.starts_with(|c: char| c.is_ascii_digit())
                || (n.starts_with('0') && n.as_bytes().get(1).is_some_and(u8::is_ascii_digit))
                || n.split_once('.')
                    .is_some_and(|(_, frac)| !frac.starts_with(|c: char| c.is_ascii_digit()))
            {
                return None;
            }
        }
        s.parse::<f64>().ok().map(Json::Num)
    }
    fn array(&mut self) -> Option<Json> {
        self.i += 1;
        let mut arr = Vec::new();
        if self.peek() == Some(b']') {
            self.i += 1;
            return Some(Json::Arr(arr));
        }
        loop {
            arr.push(self.value()?);
            match self.peek()? {
                b',' => self.i += 1,
                b']' => {
                    self.i += 1;
                    return Some(Json::Arr(arr));
                }
                _ => return None,
            }
        }
    }
    fn object(&mut self) -> Option<Json> {
        self.i += 1;
        let mut entries = Vec::new();
        let mut seen = std::collections::HashSet::new();
        if self.peek() == Some(b'}') {
            self.i += 1;
            return Some(Json::Obj(entries));
        }
        loop {
            self.skip_ws();
            let k = self.string()?;
            if self.strict && !seen.insert(k.clone()) {
                return None;
            }
            if self.peek() != Some(b':') {
                return None;
            }
            self.i += 1;
            let v = self.value()?;
            entries.push((k, v));
            match self.peek()? {
                b',' => self.i += 1,
                b'}' => {
                    self.i += 1;
                    return Some(Json::Obj(entries));
                }
                _ => return None,
            }
        }
    }
}
