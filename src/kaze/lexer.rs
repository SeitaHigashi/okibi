#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    Num(f32),
    Ident(String),
    Str(String),
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    LParen,
    RParen,
    LBrace,
    RBrace,
    Comma,
    Semi,
    Eq,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    AndAnd,
    OrOr,
    Bang,
    DotDot,
    Eof,
}

#[derive(Debug, Clone)]
pub struct Token {
    pub tok: Tok,
    pub line: u32,
    pub col: u32,
}

pub struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: u32,
    col: u32,
}

impl<'a> Lexer<'a> {
    pub fn new(src: &'a str) -> Lexer<'a> {
        Lexer { src: src.as_bytes(), pos: 0, line: 1, col: 1 }
    }

    fn peek(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn peek_at(&self, n: usize) -> Option<u8> {
        self.src.get(self.pos + n).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
            self.col = 1;
        } else {
            self.col += 1;
        }
        Some(b)
    }

    fn err<T>(&self, line: u32, col: u32, msg: impl Into<String>) -> Result<T, (u32, u32, String)> {
        Err((line, col, msg.into()))
    }

    pub fn lex(mut self) -> Result<Vec<Token>, (u32, u32, String)> {
        let mut out = Vec::new();
        loop {
            // Whitespace and comments.
            loop {
                match self.peek() {
                    Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') => {
                        self.bump();
                    }
                    Some(b'/') if self.peek_at(1) == Some(b'/') => {
                        while let Some(b) = self.peek() {
                            if b == b'\n' {
                                break;
                            }
                            self.bump();
                        }
                    }
                    _ => break,
                }
            }
            let (line, col) = (self.line, self.col);
            let Some(c) = self.peek() else {
                out.push(Token { tok: Tok::Eof, line, col });
                return Ok(out);
            };
            let tok = match c {
                b'+' => {
                    self.bump();
                    Tok::Plus
                }
                b'-' => {
                    self.bump();
                    Tok::Minus
                }
                b'*' => {
                    self.bump();
                    Tok::Star
                }
                b'/' => {
                    self.bump();
                    Tok::Slash
                }
                b'%' => {
                    self.bump();
                    Tok::Percent
                }
                b'(' => {
                    self.bump();
                    Tok::LParen
                }
                b')' => {
                    self.bump();
                    Tok::RParen
                }
                b'{' => {
                    self.bump();
                    Tok::LBrace
                }
                b'}' => {
                    self.bump();
                    Tok::RBrace
                }
                b',' => {
                    self.bump();
                    Tok::Comma
                }
                b';' => {
                    self.bump();
                    Tok::Semi
                }
                b'.' => {
                    if self.peek_at(1) == Some(b'.') {
                        self.bump();
                        self.bump();
                        Tok::DotDot
                    } else if self.peek_at(1).is_some_and(|b| b.is_ascii_digit()) {
                        self.lex_number(line, col)?
                    } else {
                        return self.err(line, col, "unexpected '.'");
                    }
                }
                b'"' => self.lex_string(line, col)?,
                b'=' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        Tok::EqEq
                    } else {
                        Tok::Eq
                    }
                }
                b'!' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        Tok::NotEq
                    } else {
                        Tok::Bang
                    }
                }
                b'<' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        Tok::Le
                    } else {
                        Tok::Lt
                    }
                }
                b'>' => {
                    self.bump();
                    if self.peek() == Some(b'=') {
                        self.bump();
                        Tok::Ge
                    } else {
                        Tok::Gt
                    }
                }
                b'&' => {
                    self.bump();
                    if self.peek() == Some(b'&') {
                        self.bump();
                        Tok::AndAnd
                    } else {
                        return self.err(line, col, "expected '&&'");
                    }
                }
                b'|' => {
                    self.bump();
                    if self.peek() == Some(b'|') {
                        self.bump();
                        Tok::OrOr
                    } else {
                        return self.err(line, col, "expected '||'");
                    }
                }
                b'0'..=b'9' => self.lex_number(line, col)?,
                b'a'..=b'z' | b'A'..=b'Z' | b'_' => {
                    let start = self.pos;
                    while let Some(b) = self.peek() {
                        if b.is_ascii_alphanumeric() || b == b'_' {
                            self.bump();
                        } else {
                            break;
                        }
                    }
                    let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap().to_string();
                    Tok::Ident(s)
                }
                other => return self.err(line, col, format!("unexpected character '{}'", other as char)),
            };
            out.push(Token { tok, line, col });
        }
    }

    fn lex_number(&mut self, line: u32, col: u32) -> Result<Tok, (u32, u32, String)> {
        let start = self.pos;
        while self.peek().is_some_and(|b| b.is_ascii_digit()) {
            self.bump();
        }
        if self.peek() == Some(b'.')
            && self.peek_at(1) != Some(b'.')
            && self.peek_at(1).is_some_and(|b| b.is_ascii_digit())
        {
            self.bump();
            while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                self.bump();
            }
        }
        if matches!(self.peek(), Some(b'e') | Some(b'E')) {
            let save = (self.pos, self.line, self.col);
            self.bump();
            if matches!(self.peek(), Some(b'+') | Some(b'-')) {
                self.bump();
            }
            if self.peek().is_some_and(|b| b.is_ascii_digit()) {
                while self.peek().is_some_and(|b| b.is_ascii_digit()) {
                    self.bump();
                }
            } else {
                self.pos = save.0;
                self.line = save.1;
                self.col = save.2;
            }
        }
        let s = std::str::from_utf8(&self.src[start..self.pos]).unwrap();
        match s.parse::<f32>() {
            Ok(v) if v.is_finite() => Ok(Tok::Num(v)),
            _ => self.err(line, col, format!("invalid number '{s}'")),
        }
    }

    fn lex_string(&mut self, line: u32, col: u32) -> Result<Tok, (u32, u32, String)> {
        self.bump(); // opening quote
        let mut s = String::new();
        loop {
            match self.bump() {
                None => return self.err(line, col, "unterminated string"),
                Some(b'"') => break,
                Some(b'\n') => return self.err(line, col, "newline in string"),
                Some(b'\\') => match self.bump() {
                    Some(b'"') => s.push('"'),
                    Some(b'\\') => s.push('\\'),
                    Some(b'n') => s.push('\n'),
                    Some(b't') => s.push('\t'),
                    _ => return self.err(line, col, "invalid escape in string"),
                },
                Some(b) => s.push(b as char),
            }
        }
        Ok(Tok::Str(s))
    }
}

pub fn lex(src: &str) -> Result<Vec<Token>, (u32, u32, String)> {
    Lexer::new(src).lex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lex_basic() {
        let toks = lex("let x = 1.5 + 2 // hi\n y..z").unwrap();
        assert_eq!(toks[0].tok, Tok::Ident("let".into()));
        assert_eq!(toks[1].tok, Tok::Ident("x".into()));
        assert_eq!(toks[2].tok, Tok::Eq);
        assert_eq!(toks[3].tok, Tok::Num(1.5));
        assert_eq!(toks[4].tok, Tok::Plus);
        assert_eq!(toks[5].tok, Tok::Num(2.0));
        assert_eq!(toks[6].tok, Tok::Ident("y".into()));
        assert_eq!(toks[6].line, 2);
        assert_eq!(toks[7].tok, Tok::DotDot);
    }

    #[test]
    fn lex_comments_and_strings() {
        let toks = lex("tex(\"glow\") // \"not a string\"\n").unwrap();
        assert_eq!(toks[0].tok, Tok::Ident("tex".into()));
        assert_eq!(toks[1].tok, Tok::LParen);
        assert_eq!(toks[2].tok, Tok::Str("glow".into()));
        assert_eq!(toks[3].tok, Tok::RParen);
        assert_eq!(toks[4].tok, Tok::Eof);
        assert_eq!(toks[4].line, 2);
    }

    #[test]
    fn lex_errors_with_position() {
        let e = lex("let x = @").unwrap_err();
        assert_eq!((e.0, e.1), (1, 9));
    }
}
