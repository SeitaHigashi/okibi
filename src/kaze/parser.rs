use crate::kaze::lexer::{lex, Tok, Token};

#[derive(Debug, Clone)]
pub struct ParseError {
    pub line: u32,
    pub col: u32,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ProgramAst {
    pub consts: Vec<ConstDef>,
    pub funcs: Vec<FnDef>,
}

#[derive(Debug, Clone)]
pub struct ConstDef {
    pub name: String,
    pub expr: Expr,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct FnDef {
    pub name: String,
    pub params: Vec<String>,
    pub body: Vec<Stmt>,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct Loc {
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub kind: ExprKind,
    pub loc: Loc,
}

#[derive(Debug, Clone)]
pub enum ExprKind {
    Num(f32),
    Str(String),
    Var(String),
    Unary(UnOp, Box<Expr>),
    Binary(BinOp, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnOp {
    Neg,
    Not,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Debug, Clone)]
pub enum Stmt {
    Let { name: String, mutable: bool, init: Expr, loc: Loc },
    Assign { name: String, expr: Expr, loc: Loc },
    If { cond: Expr, then_body: Vec<Stmt>, else_body: Option<Vec<Stmt>>, loc: Loc },
    While { cond: Expr, body: Vec<Stmt>, loc: Loc },
    For { var: String, start: Expr, end: Expr, body: Vec<Stmt>, loc: Loc },
    Break(Loc),
    Continue(Loc),
    Return(Option<Expr>, Loc),
    Expr(Expr),
}

pub struct Parser {
    toks: Vec<Token>,
    pos: usize,
}

impl Parser {
    pub fn new(toks: Vec<Token>) -> Parser {
        Parser { toks, pos: 0 }
    }

    fn cur(&self) -> &Token {
        &self.toks[self.pos.min(self.toks.len() - 1)]
    }

    fn peek(&self, n: usize) -> &Token {
        &self.toks[(self.pos + n).min(self.toks.len() - 1)]
    }

    fn bump(&mut self) -> Token {
        let t = self.cur().clone();
        if self.pos + 1 < self.toks.len() {
            self.pos += 1;
        }
        t
    }

    fn is_ident(&self, s: &str) -> bool {
        matches!(&self.cur().tok, Tok::Ident(x) if x == s)
    }

    fn is_eof(&self) -> bool {
        matches!(self.cur().tok, Tok::Eof)
    }

    fn locate(&self) -> Loc {
        Loc { line: self.cur().line, col: self.cur().col }
    }

    fn err<T>(&self, msg: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError { line: self.cur().line, col: self.cur().col, message: msg.into() })
    }

    fn err_at<T>(&self, loc: Loc, msg: impl Into<String>) -> Result<T, ParseError> {
        Err(ParseError { line: loc.line, col: loc.col, message: msg.into() })
    }

    fn expect(&mut self, tok: Tok, what: &str) -> Result<Token, ParseError> {
        if self.cur().tok == tok {
            Ok(self.bump())
        } else {
            self.err(format!("expected {what}"))
        }
    }

    fn expect_ident(&mut self, what: &str) -> Result<(String, Loc), ParseError> {
        let loc = self.locate();
        match self.cur().tok.clone() {
            Tok::Ident(s) => {
                self.bump();
                Ok((s, loc))
            }
            _ => self.err(format!("expected {what}")),
        }
    }

    fn skip_semi(&mut self) {
        while matches!(self.cur().tok, Tok::Semi) {
            self.bump();
        }
    }

    pub fn parse_program(mut self) -> Result<ProgramAst, ParseError> {
        let mut consts = Vec::new();
        let mut funcs = Vec::new();
        self.skip_semi();
        while !self.is_eof() {
            if self.is_ident("const") {
                let loc = self.locate();
                self.bump();
                let (name, _) = self.expect_ident("constant name")?;
                self.expect(Tok::Eq, "'='")?;
                let expr = self.parse_expr()?;
                self.skip_semi();
                consts.push(ConstDef { name, expr, line: loc.line, col: loc.col });
            } else if self.is_ident("fn") {
                let loc = self.locate();
                self.bump();
                let (name, _) = self.expect_ident("function name")?;
                self.expect(Tok::LParen, "'('")?;
                let mut params = Vec::new();
                if !matches!(self.cur().tok, Tok::RParen) {
                    loop {
                        let (p, _) = self.expect_ident("parameter name")?;
                        params.push(p);
                        if matches!(self.cur().tok, Tok::Comma) {
                            self.bump();
                            if matches!(self.cur().tok, Tok::RParen) {
                                break;
                            }
                        } else {
                            break;
                        }
                    }
                }
                self.expect(Tok::RParen, "')'")?;
                let body = self.parse_block()?;
                self.skip_semi();
                funcs.push(FnDef { name, params, body, line: loc.line, col: loc.col });
            } else {
                return self.err("expected 'const' or 'fn' at top level");
            }
        }
        Ok(ProgramAst { consts, funcs })
    }

    fn parse_block(&mut self) -> Result<Vec<Stmt>, ParseError> {
        self.expect(Tok::LBrace, "'{'")?;
        let mut stmts = Vec::new();
        loop {
            self.skip_semi();
            if matches!(self.cur().tok, Tok::RBrace) {
                self.bump();
                break;
            }
            if self.is_eof() {
                return self.err("unexpected end of file, expected '}'");
            }
            stmts.push(self.parse_stmt()?);
        }
        Ok(stmts)
    }

    fn parse_stmt(&mut self) -> Result<Stmt, ParseError> {
        let loc = self.locate();
        if self.is_ident("let") || self.is_ident("var") {
            let mutable = self.is_ident("var");
            self.bump();
            let (name, _) = self.expect_ident("variable name")?;
            self.expect(Tok::Eq, "'='")?;
            let init = self.parse_expr()?;
            self.skip_semi();
            return Ok(Stmt::Let { name, mutable, init, loc });
        }
        if self.is_ident("if") {
            self.bump();
            let cond = self.parse_expr()?;
            let then_body = self.parse_block()?;
            let else_body = if self.is_ident("else") {
                self.bump();
                if self.is_ident("if") {
                    let inner = self.parse_stmt()?;
                    Some(vec![inner])
                } else {
                    Some(self.parse_block()?)
                }
            } else {
                None
            };
            return Ok(Stmt::If { cond, then_body, else_body, loc });
        }
        if self.is_ident("while") {
            self.bump();
            let cond = self.parse_expr()?;
            let body = self.parse_block()?;
            return Ok(Stmt::While { cond, body, loc });
        }
        if self.is_ident("for") {
            self.bump();
            let (var, _) = self.expect_ident("loop variable")?;
            if !self.is_ident("in") {
                return self.err("expected 'in'");
            }
            self.bump();
            let start = self.parse_expr()?;
            self.expect(Tok::DotDot, "'..'")?;
            let end = self.parse_expr()?;
            let body = self.parse_block()?;
            return Ok(Stmt::For { var, start, end, body, loc });
        }
        if self.is_ident("break") {
            self.bump();
            self.skip_semi();
            return Ok(Stmt::Break(loc));
        }
        if self.is_ident("continue") {
            self.bump();
            self.skip_semi();
            return Ok(Stmt::Continue(loc));
        }
        if self.is_ident("return") {
            self.bump();
            let value = if matches!(self.cur().tok, Tok::RBrace | Tok::Semi | Tok::Eof) {
                None
            } else {
                Some(self.parse_expr()?)
            };
            self.skip_semi();
            return Ok(Stmt::Return(value, loc));
        }
        if matches!(self.cur().tok, Tok::Ident(_)) && self.peek(1).tok == Tok::Eq {
            let (name, _) = self.expect_ident("variable name")?;
            self.bump(); // '='
            let expr = self.parse_expr()?;
            self.skip_semi();
            return Ok(Stmt::Assign { name, expr, loc });
        }
        let expr = self.parse_expr()?;
        self.skip_semi();
        Ok(Stmt::Expr(expr))
    }

    fn parse_expr(&mut self) -> Result<Expr, ParseError> {
        self.parse_or()
    }

    fn parse_or(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_and()?;
        while matches!(self.cur().tok, Tok::OrOr) {
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_and()?;
            lhs = Expr { kind: ExprKind::Binary(BinOp::Or, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_and(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_equality()?;
        while matches!(self.cur().tok, Tok::AndAnd) {
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_equality()?;
            lhs = Expr { kind: ExprKind::Binary(BinOp::And, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_equality(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_comparison()?;
        loop {
            let op = match self.cur().tok {
                Tok::EqEq => BinOp::Eq,
                Tok::NotEq => BinOp::Ne,
                _ => break,
            };
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_comparison()?;
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_comparison(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_additive()?;
        loop {
            let op = match self.cur().tok {
                Tok::Lt => BinOp::Lt,
                Tok::Le => BinOp::Le,
                Tok::Gt => BinOp::Gt,
                Tok::Ge => BinOp::Ge,
                _ => break,
            };
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_additive()?;
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_additive(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_multiplicative()?;
        loop {
            let op = match self.cur().tok {
                Tok::Plus => BinOp::Add,
                Tok::Minus => BinOp::Sub,
                _ => break,
            };
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_multiplicative()?;
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_multiplicative(&mut self) -> Result<Expr, ParseError> {
        let mut lhs = self.parse_unary()?;
        loop {
            let op = match self.cur().tok {
                Tok::Star => BinOp::Mul,
                Tok::Slash => BinOp::Div,
                Tok::Percent => BinOp::Mod,
                _ => break,
            };
            let loc = self.locate();
            self.bump();
            let rhs = self.parse_unary()?;
            lhs = Expr { kind: ExprKind::Binary(op, Box::new(lhs), Box::new(rhs)), loc };
        }
        Ok(lhs)
    }

    fn parse_unary(&mut self) -> Result<Expr, ParseError> {
        let loc = self.locate();
        match self.cur().tok {
            Tok::Minus => {
                self.bump();
                let e = self.parse_unary()?;
                Ok(Expr { kind: ExprKind::Unary(UnOp::Neg, Box::new(e)), loc })
            }
            Tok::Bang => {
                self.bump();
                let e = self.parse_unary()?;
                Ok(Expr { kind: ExprKind::Unary(UnOp::Not, Box::new(e)), loc })
            }
            Tok::Plus => {
                self.bump();
                self.parse_unary()
            }
            _ => self.parse_primary(),
        }
    }

    fn parse_primary(&mut self) -> Result<Expr, ParseError> {
        let loc = self.locate();
        match self.cur().tok.clone() {
            Tok::Num(v) => {
                self.bump();
                Ok(Expr { kind: ExprKind::Num(v), loc })
            }
            Tok::Str(s) => {
                self.bump();
                Ok(Expr { kind: ExprKind::Str(s), loc })
            }
            Tok::LParen => {
                self.bump();
                let e = self.parse_expr()?;
                self.expect(Tok::RParen, "')'")?;
                Ok(e)
            }
            Tok::Ident(name) => {
                self.bump();
                if matches!(self.cur().tok, Tok::LParen) {
                    self.bump();
                    let mut args = Vec::new();
                    if !matches!(self.cur().tok, Tok::RParen) {
                        loop {
                            args.push(self.parse_expr()?);
                            if matches!(self.cur().tok, Tok::Comma) {
                                self.bump();
                                if matches!(self.cur().tok, Tok::RParen) {
                                    break;
                                }
                            } else {
                                break;
                            }
                        }
                    }
                    self.expect(Tok::RParen, "')'")?;
                    Ok(Expr { kind: ExprKind::Call(name, args), loc })
                } else {
                    Ok(Expr { kind: ExprKind::Var(name), loc })
                }
            }
            _ => self.err_at(loc, "expected expression"),
        }
    }
}

pub fn parse(src: &str) -> Result<ProgramAst, ParseError> {
    let toks = lex(src).map_err(|(line, col, message)| ParseError { line, col, message })?;
    Parser::new(toks).parse_program()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_full_program() {
        let ast = parse(
            r#"
const N = 3 * 2
fn frame(t, w, h) {
    let a = 1
    var b = 2
    b = b + a
    if b > 2 && t < 10 {
        for y in 0..h {
            for x in 0..w {
                if x % 2 == 0 {
                    continue
                } else {
                    break
                }
            }
        }
    } else if b == 2 {
        while false { }
    } else {
        return b
    }
    return 0
}
"#,
        );
        // 'false' is not a keyword in the grammar; it parses as a variable and fails later at compile time.
        assert!(ast.is_ok());
        assert_eq!(ast.unwrap().funcs.len(), 1);
    }

    #[test]
    fn parse_errors_have_locations() {
        let e = parse("fn f( { }").unwrap_err();
        assert_eq!(e.line, 1);
        assert!(e.col >= 1);
        let e = parse("fn f() { let x = }").unwrap_err();
        assert_eq!(e.line, 1);
        assert_eq!(e.col, 18);
    }
}
