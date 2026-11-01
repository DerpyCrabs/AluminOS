//! Fallible JSON strings, scalar objects and string arrays for the copied app's request boundary.
//! Native services never exchange JSON. No parser allocation is infallible.
use alloc::{string::String, vec::Vec};
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    Capacity,
    Invalid,
}
pub struct Output(pub Vec<u8>);
impl Output {
    pub fn new() -> Self {
        Self(Vec::new())
    }
    pub fn bytes(&mut self, value: &[u8]) -> Result<(), Error> {
        self.0
            .try_reserve(value.len())
            .map_err(|_| Error::Capacity)?;
        self.0.extend_from_slice(value);
        Ok(())
    }
    pub fn number(&mut self, mut value: u64) -> Result<(), Error> {
        let mut digits = [0; 20];
        let mut start = 20;
        loop {
            start -= 1;
            digits[start] = b'0' + (value % 10) as u8;
            value /= 10;
            if value == 0 {
                break;
            }
        }
        self.bytes(&digits[start..])
    }
    pub fn quote(&mut self, value: &str) -> Result<(), Error> {
        self.bytes(b"\"")?;
        for byte in value.bytes() {
            match byte {
                b'"' => self.bytes(b"\\\"")?,
                b'\\' => self.bytes(b"\\\\")?,
                0..=31 => {
                    let hex = b"0123456789abcdef";
                    self.bytes(&[
                        b'\\',
                        b'u',
                        b'0',
                        b'0',
                        hex[(byte >> 4) as usize],
                        hex[(byte & 15) as usize],
                    ])?;
                }
                _ => self.bytes(&[byte])?,
            }
        }
        self.bytes(b"\"")
    }
    pub fn hash(&mut self, value: [u8; 32]) -> Result<(), Error> {
        let hex = b"0123456789abcdef";
        for byte in value {
            self.bytes(&[hex[(byte >> 4) as usize], hex[(byte & 15) as usize]])?;
        }
        Ok(())
    }
}
pub enum Scalar {
    String(String),
    Strings(Vec<String>),
    Bool(bool),
    Null,
}
pub struct Object(Vec<(String, Scalar)>);
impl Object {
    pub fn parse(bytes: &[u8]) -> Result<Self, Error> {
        let mut parser = Parser { bytes, at: 0 };
        parser.space();
        parser.expect(b'{')?;
        let mut fields = Vec::new();
        parser.space();
        if !parser.eat(b'}') {
            loop {
                let key = parser.string()?;
                if fields.iter().any(|(name, _)| name == &key) {
                    return Err(Error::Invalid);
                }
                parser.space();
                parser.expect(b':')?;
                parser.space();
                let value = match parser.bytes.get(parser.at) {
                    Some(b'"') => Scalar::String(parser.string()?),
                    Some(b'[') => Scalar::Strings(parser.string_array()?),
                    Some(b't') => {
                        parser.literal(b"true")?;
                        Scalar::Bool(true)
                    }
                    Some(b'f') => {
                        parser.literal(b"false")?;
                        Scalar::Bool(false)
                    }
                    Some(b'n') => {
                        parser.literal(b"null")?;
                        Scalar::Null
                    }
                    _ => return Err(Error::Invalid),
                };
                fields.try_reserve(1).map_err(|_| Error::Capacity)?;
                fields.push((key, value));
                parser.space();
                if parser.eat(b'}') {
                    break;
                }
                parser.expect(b',')?;
                parser.space();
            }
        }
        parser.space();
        if parser.at != bytes.len() {
            return Err(Error::Invalid);
        }
        Ok(Self(fields))
    }
    pub fn get(&self, name: &str) -> Option<&Scalar> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value)
    }
    pub fn strings(&self,name:&str)->Result<&[String],Error>{match self.get(name){Some(Scalar::Strings(values))=>Ok(values),_=>Err(Error::Invalid)}}
    pub fn string(&self, name: &str) -> Result<&str, Error> {
        match self.get(name) {
            Some(Scalar::String(value)) => Ok(value),
            _ => Err(Error::Invalid),
        }
    }
}
struct Parser<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl Parser<'_> {
    fn space(&mut self) {
        while self
            .bytes
            .get(self.at)
            .is_some_and(|byte| matches!(byte, b' ' | b'\n' | b'\r' | b'\t'))
        {
            self.at += 1;
        }
    }
    fn eat(&mut self, byte: u8) -> bool {
        if self.bytes.get(self.at) == Some(&byte) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expect(&mut self, byte: u8) -> Result<(), Error> {
        if self.eat(byte) {
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    fn literal(&mut self, value: &[u8]) -> Result<(), Error> {
        if self.bytes[self.at..].starts_with(value) {
            self.at += value.len();
            Ok(())
        } else {
            Err(Error::Invalid)
        }
    }
    fn hex4(&mut self) -> Result<u32, Error> {
        let mut value = 0;
        for _ in 0..4 {
            let byte = *self.bytes.get(self.at).ok_or(Error::Invalid)?;
            self.at += 1;
            value = value * 16
                + match byte {
                    b'0'..=b'9' => u32::from(byte - b'0'),
                    b'a'..=b'f' => u32::from(byte - b'a' + 10),
                    b'A'..=b'F' => u32::from(byte - b'A' + 10),
                    _ => return Err(Error::Invalid),
                };
        }
        Ok(value)
    }
    fn string_array(&mut self)->Result<Vec<String>,Error>{
        self.expect(b'[')?;self.space();let mut values=Vec::new();
        if self.eat(b']'){return Ok(values);}
        loop{let value=self.string()?;values.try_reserve(1).map_err(|_|Error::Capacity)?;values.push(value);self.space();if self.eat(b']'){return Ok(values);}self.expect(b',')?;self.space();}
    }
    fn string(&mut self) -> Result<String, Error> {
        self.expect(b'"')?;
        let mut output = Output::new();
        loop {
            let byte = *self.bytes.get(self.at).ok_or(Error::Invalid)?;
            self.at += 1;
            match byte {
                b'"' => return String::from_utf8(output.0).map_err(|_| Error::Invalid),
                0..=31 => return Err(Error::Invalid),
                b'\\' => {
                    let escaped = *self.bytes.get(self.at).ok_or(Error::Invalid)?;
                    self.at += 1;
                    match escaped {
                        b'"' | b'\\' | b'/' => output.bytes(&[escaped])?,
                        b'b' => output.bytes(&[8])?,
                        b'f' => output.bytes(&[12])?,
                        b'n' => output.bytes(b"\n")?,
                        b'r' => output.bytes(b"\r")?,
                        b't' => output.bytes(b"\t")?,
                        b'u' => {
                            let mut code = self.hex4()?;
                            if (0xd800..=0xdbff).contains(&code) {
                                self.expect(b'\\')?;
                                self.expect(b'u')?;
                                let low = self.hex4()?;
                                if !(0xdc00..=0xdfff).contains(&low) {
                                    return Err(Error::Invalid);
                                }
                                code = 0x10000 + (code - 0xd800) * 1024 + low - 0xdc00;
                            }
                            let ch = char::from_u32(code).ok_or(Error::Invalid)?;
                            let mut buffer = [0; 4];
                            output.bytes(ch.encode_utf8(&mut buffer).as_bytes())?;
                        }
                        _ => return Err(Error::Invalid),
                    }
                }
                _ => output.bytes(&[byte])?,
            }
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn copied_job_string_arrays_preserve_unicode_escapes_and_reject_other_shapes(){
        let object=Object::parse(br#"{"paths":["a\\b","\u96ea/\ud83c\udf0d","quote\""],"entries":[],"conflict":"keepBoth"}"#).unwrap();
        let paths=object.strings("paths").unwrap();assert_eq!(paths.iter().map(String::as_str).collect::<Vec<_>>(),["a\\b","雪/🌍","quote\""]);assert!(object.strings("entries").unwrap().is_empty());
        for input in [br#"{"paths":[null]}"#.as_slice(),br#"{"paths":[true]}"#,br#"{"paths":[1]}"#,br#"{"paths":[[]]}"#,br#"{"paths":["x",]}"#,br#"{"paths":["\ud800"]}"#,br#"{"paths":["\udc00"]}"#,br#"{"paths":["x"]}extra"#]{assert!(Object::parse(input).is_err());}
    }
}
