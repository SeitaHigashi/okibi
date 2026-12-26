use std::collections::HashMap;

use crate::kaze::batch;
use crate::kaze::builtins::Builtin;
use crate::kaze::parser::{parse, BinOp, Expr, ExprKind, FnDef, Loc, ParseError, ProgramAst, Stmt, UnOp};
use crate::kaze::{Function, Instr, KazeError, Op, Program};

const MAX_FUNCS: usize = 64;
const MAX_LOCALS: usize = 64;
const MAX_DEPTH: usize = 32;

#[derive(Debug)]
struct CErr {
    line: u32,
    col: u32,
    message: String,
}

fn err<T>(loc: Loc, msg: impl Into<String>) -> Result<T, CErr> {
    Err(CErr { line: loc.line, col: loc.col, message: msg.into() })
}

fn from_parse(e: ParseError) -> CErr {
    CErr { line: e.line, col: e.col, message: e.message }
}

fn const_eval(e: &Expr, env: &HashMap<String, f32>) -> Result<f32, CErr> {
    match &e.kind {
        ExprKind::Num(v) => Ok(*v),
        ExprKind::Str(_) => err(e.loc, "strings are not allowed in constant expressions"),
        ExprKind::Var(name) => env.get(name).copied().ok_or_else(|| CErr {
            line: e.loc.line,
            col: e.loc.col,
            message: format!("undefined constant '{name}'"),
        }),
        ExprKind::Unary(op, a) => {
            let v = const_eval(a, env)?;
            Ok(match op {
                UnOp::Neg => -v,
                UnOp::Not => {
                    if v == 0.0 {
                        1.0
                    } else {
                        0.0
                    }
                }
            })
        }
        ExprKind::Binary(op, a, b) => {
            if *op == BinOp::And {
                let av = const_eval(a, env)?;
                if av == 0.0 {
                    return Ok(0.0);
                }
                let bv = const_eval(b, env)?;
                return Ok(if bv != 0.0 { 1.0 } else { 0.0 });
            }
            if *op == BinOp::Or {
                let av = const_eval(a, env)?;
                if av != 0.0 {
                    return Ok(1.0);
                }
                let bv = const_eval(b, env)?;
                return Ok(if bv != 0.0 { 1.0 } else { 0.0 });
            }
            let av = const_eval(a, env)?;
            let bv = const_eval(b, env)?;
            Ok(match op {
                BinOp::Add => av + bv,
                BinOp::Sub => av - bv,
                BinOp::Mul => av * bv,
                BinOp::Div => av / bv,
                BinOp::Mod => crate::kaze::builtins::floor_mod(av, bv),
                BinOp::Eq => bool_f(av == bv),
                BinOp::Ne => bool_f(av != bv),
                BinOp::Lt => bool_f(av < bv),
                BinOp::Le => bool_f(av <= bv),
                BinOp::Gt => bool_f(av > bv),
                BinOp::Ge => bool_f(av >= bv),
                BinOp::And | BinOp::Or => unreachable!(),
            })
        }
        ExprKind::Call(name, args) => {
            let Some(b) = Builtin::from_name(name) else {
                return err(e.loc, format!("unknown function '{name}' in constant expression"));
            };
            if !b.is_pure() {
                return err(e.loc, format!("function '{name}' is not allowed in a constant expression"));
            }
            if args.len() != b.arity() {
                return err(e.loc, format!("'{name}' takes {} arguments, got {}", b.arity(), args.len()));
            }
            let mut vals = Vec::with_capacity(args.len());
            for a in args {
                vals.push(const_eval(a, env)?);
            }
            Ok(crate::kaze::builtins::eval_pure(b, &vals))
        }
    }
}

fn bool_f(b: bool) -> f32 {
    if b {
        1.0
    } else {
        0.0
    }
}

pub fn compile(
    source: &str,
    file: &str,
    texture_names: &[String],
    param_names: &[String],
) -> Result<Program, KazeError> {
    let ast = parse(source).map_err(|e| to_kaze(file, from_parse(e)))?;
    let ctx = Ctx { texture_names, param_names };
    let prog = compile_ast(ast, &ctx).map_err(|e| to_kaze(file, e))?;
    Ok(Program { file: file.to_string(), functions: prog.functions, entry: prog.entry })
}

fn to_kaze(file: &str, e: CErr) -> KazeError {
    KazeError { file: file.to_string(), line: e.line, col: e.col, message: e.message }
}

struct Ctx<'a> {
    texture_names: &'a [String],
    param_names: &'a [String],
}

struct Compiled {
    functions: Vec<Function>,
    entry: usize,
}

fn compile_ast(ast: ProgramAst, ctx: &Ctx) -> Result<Compiled, CErr> {
    let ProgramAst { consts, mut funcs } = ast;
    for f in funcs.iter_mut() {
        let mut mutated = std::collections::HashSet::new();
        collect_mutated_stmts(&f.body, &mut mutated);
        optimize_block(&mut f.body, &mutated);
    }
    // Constants.
    let mut consts_env: HashMap<String, f32> = HashMap::new();
    for c in &consts {
        let loc = Loc { line: c.line, col: c.col };
        if consts_env.contains_key(&c.name) {
            return err(loc, format!("duplicate constant '{}'", c.name));
        }
        let v = const_eval(&c.expr, &consts_env)?;
        consts_env.insert(c.name.clone(), v);
    }
    // Functions: names and indices.
    if funcs.len() > MAX_FUNCS {
        return err(Loc { line: 1, col: 1 }, format!("too many functions (max {MAX_FUNCS})"));
    }
    let mut fn_indices: HashMap<String, usize> = HashMap::new();
    for (i, f) in funcs.iter().enumerate() {
        let loc = Loc { line: f.line, col: f.col };
        if Builtin::from_name(&f.name).is_some()
            || matches!(f.name.as_str(), "tex_r" | "tex_g" | "tex_b" | "tex_a" | "tex_w" | "tex_h" | "param")
        {
            return err(loc, format!("cannot define function '{}': name is a builtin", f.name));
        }
        if consts_env.contains_key(&f.name) {
            return err(loc, format!("'{}' is already a constant", f.name));
        }
        if fn_indices.insert(f.name.clone(), i).is_some() {
            return err(loc, format!("duplicate function '{}'", f.name));
        }
        if f.params.len() > MAX_LOCALS {
            return err(loc, format!("function '{}' has too many parameters", f.name));
        }
        let mut seen = std::collections::HashSet::new();
        for p in &f.params {
            if !seen.insert(p.clone()) {
                return err(loc, format!("duplicate parameter '{p}' in '{}'", f.name));
            }
        }
    }
    let some_entry = fn_indices.get("frame").copied();
    let Some(entry) = some_entry else {
        return err(Loc { line: 1, col: 1 }, "missing entry function 'frame(t, w, h)'");
    };
    if funcs[entry].params.len() != 3 {
        let loc = Loc { line: funcs[entry].line, col: funcs[entry].col };
        return err(loc, "'frame' must take exactly 3 parameters (t, w, h)");
    }
    // Recursion detection and depth limit.
    let mut graph: Vec<Vec<(usize, Loc)>> = vec![Vec::new(); funcs.len()];
    for (i, f) in funcs.iter().enumerate() {
        let mut calls = Vec::new();
        for s in &f.body {
            collect_stmt_calls(s, &fn_indices, &mut calls);
        }
        graph[i] = calls;
    }
    let mut state = vec![0u8; funcs.len()];
    let mut depth_memo = vec![0usize; funcs.len()];
    for i in 0..funcs.len() {
        let d = check_recursion(i, &funcs, &graph, &mut state, &mut depth_memo)?;
        if d > MAX_DEPTH {
            let loc = Loc { line: funcs[i].line, col: funcs[i].col };
            return err(loc, format!("call depth exceeds {MAX_DEPTH}"));
        }
    }
    // Compile each function.
    let arities: Vec<usize> = funcs.iter().map(|f| f.params.len()).collect();
    let mut functions = Vec::with_capacity(funcs.len());
    for f in &funcs {
        let code = compile_function(f, &fn_indices, &arities, &consts_env, ctx)?;
        functions.push(code);
    }
    Ok(Compiled { functions, entry })
}

fn collect_expr_calls(e: &Expr, fn_indices: &HashMap<String, usize>, out: &mut Vec<(usize, Loc)>) {
    match &e.kind {
        ExprKind::Num(_) | ExprKind::Str(_) | ExprKind::Var(_) => {}
        ExprKind::Unary(_, a) => collect_expr_calls(a, fn_indices, out),
        ExprKind::Binary(_, a, b) => {
            collect_expr_calls(a, fn_indices, out);
            collect_expr_calls(b, fn_indices, out);
        }
        ExprKind::Call(name, args) => {
            if let Some(&idx) = fn_indices.get(name) {
                out.push((idx, e.loc));
            }
            for a in args {
                collect_expr_calls(a, fn_indices, out);
            }
        }
    }
}

fn collect_stmt_calls(s: &Stmt, fn_indices: &HashMap<String, usize>, out: &mut Vec<(usize, Loc)>) {
    match s {
        Stmt::Let { init, .. } => collect_expr_calls(init, fn_indices, out),
        Stmt::Assign { expr, .. } => collect_expr_calls(expr, fn_indices, out),
        Stmt::If { cond, then_body, else_body, .. } => {
            collect_expr_calls(cond, fn_indices, out);
            for s in then_body {
                collect_stmt_calls(s, fn_indices, out);
            }
            if let Some(b) = else_body {
                for s in b {
                    collect_stmt_calls(s, fn_indices, out);
                }
            }
        }
        Stmt::While { cond, body, .. } => {
            collect_expr_calls(cond, fn_indices, out);
            for s in body {
                collect_stmt_calls(s, fn_indices, out);
            }
        }
        Stmt::For { start, end, body, .. } => {
            collect_expr_calls(start, fn_indices, out);
            collect_expr_calls(end, fn_indices, out);
            for s in body {
                collect_stmt_calls(s, fn_indices, out);
            }
        }
        Stmt::Break(_) | Stmt::Continue(_) => {}
        Stmt::Return(e, _) => {
            if let Some(e) = e {
                collect_expr_calls(e, fn_indices, out);
            }
        }
        Stmt::Expr(e) => collect_expr_calls(e, fn_indices, out),
    }
}

fn check_recursion(
    i: usize,
    funcs: &[FnDef],
    graph: &[Vec<(usize, Loc)>],
    state: &mut [u8],
    memo: &mut [usize],
) -> Result<usize, CErr> {
    if state[i] == 1 {
        let loc = Loc { line: funcs[i].line, col: funcs[i].col };
        return err(loc, format!("recursive call involving '{}' is not allowed", funcs[i].name));
    }
    if state[i] == 2 {
        return Ok(memo[i]);
    }
    state[i] = 1;
    let mut best = 1usize;
    for &(callee, loc) in &graph[i] {
        if state[callee] == 1 {
            return err(loc, format!("recursive call to '{}' is not allowed", funcs[callee].name));
        }
        let d = check_recursion(callee, funcs, graph, state, memo)?;
        best = best.max(1 + d);
    }
    state[i] = 2;
    memo[i] = best;
    Ok(best)
}

#[derive(Clone, Copy)]
struct Local {
    slot: usize,
    mutable: bool,
}

struct LoopCtx {
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
}

struct FnCompiler<'a> {
    code: Vec<Instr>,
    scopes: Vec<HashMap<String, Local>>,
    next_slot: usize,
    loops: Vec<LoopCtx>,
    fn_indices: &'a HashMap<String, usize>,
    consts: &'a HashMap<String, f32>,
    ctx: &'a Ctx<'a>,
    fn_name: &'a str,
    fn_arities: &'a [usize],
}

fn compile_function(
    f: &FnDef,
    fn_indices: &HashMap<String, usize>,
    fn_arities: &[usize],
    consts: &HashMap<String, f32>,
    ctx: &Ctx,
) -> Result<Function, CErr> {
    let mut c = FnCompiler {
        code: Vec::new(),
        scopes: Vec::new(),
        next_slot: 0,
        loops: Vec::new(),
        fn_indices,
        consts,
        ctx,
        fn_name: &f.name,
        fn_arities,
    };
    let mut scope = HashMap::new();
    for p in &f.params {
        let slot = c.alloc_slot(Loc { line: f.line, col: f.col })?;
        scope.insert(p.clone(), Local { slot, mutable: true });
    }
    c.scopes.push(scope);
    for s in &f.body {
        c.stmt(s)?;
    }
    // Implicit return 0.
    let loc = Loc { line: f.line, col: f.col };
    c.emit(Op::Const(0.0), loc);
    c.emit(Op::Return, loc);
    if !c.loops.is_empty() {
        // Loops are always closed by the compiler; this is just a safety net.
        return Err(CErr { line: loc.line, col: loc.col, message: "internal loop scope error".into() });
    }
    Ok(Function { name: f.name.clone(), arity: f.params.len(), nlocals: c.next_slot, code: c.code })
}

impl<'a> FnCompiler<'a> {
    fn emit(&mut self, op: Op, loc: Loc) -> usize {
        let i = self.code.len();
        self.code.push(Instr { op, line: loc.line, col: loc.col });
        i
    }

    fn patch(&mut self, at: usize, target: usize) {
        match &mut self.code[at].op {
            Op::Jump(t) | Op::JumpIfFalse(t) | Op::JumpIfTrue(t) => *t = target,
            _ => unreachable!("patch target is not a jump"),
        }
    }

    fn alloc_slot(&mut self, loc: Loc) -> Result<usize, CErr> {
        if self.next_slot >= MAX_LOCALS {
            return err(loc, format!("too many local variables in '{}' (max {MAX_LOCALS})", self.fn_name));
        }
        let s = self.next_slot;
        self.next_slot += 1;
        Ok(s)
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
    }

    fn pop_scope(&mut self) {
        self.scopes.pop();
    }

    fn lookup(&self, name: &str) -> Option<Local> {
        for s in self.scopes.iter().rev() {
            if let Some(l) = s.get(name) {
                return Some(*l);
            }
        }
        None
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), CErr> {
        match s {
            Stmt::Let { name, mutable, init, loc } => {
                self.expr(init)?;
                let slot = self.alloc_slot(*loc)?;
                if let Some(top) = self.scopes.last_mut() {
                    if top.contains_key(name) {
                        return err(*loc, format!("variable '{name}' is already declared in this scope"));
                    }
                    top.insert(name.clone(), Local { slot, mutable: *mutable });
                }
                self.emit(Op::Store(slot), *loc);
            }
            Stmt::Assign { name, expr, loc } => {
                let Some(local) = self.lookup(name) else {
                    return err(*loc, format!("undefined variable '{name}'"));
                };
                if !local.mutable {
                    return err(*loc, format!("cannot assign to immutable variable '{name}'"));
                }
                self.expr(expr)?;
                self.emit(Op::Store(local.slot), *loc);
            }
            Stmt::If { cond, then_body, else_body, loc } => {
                self.expr(cond)?;
                let jf = self.emit(Op::JumpIfFalse(0), *loc);
                self.push_scope();
                for s in then_body {
                    self.stmt(s)?;
                }
                self.pop_scope();
                if let Some(else_body) = else_body {
                    let jend = self.emit(Op::Jump(0), *loc);
                    let else_start = self.code.len();
                    self.patch(jf, else_start);
                    self.push_scope();
                    for s in else_body {
                        self.stmt(s)?;
                    }
                    self.pop_scope();
                    let end = self.code.len();
                    self.patch(jend, end);
                } else {
                    let end = self.code.len();
                    self.patch(jf, end);
                }
            }
            Stmt::While { cond, body, loc } => {
                let start = self.code.len();
                self.expr(cond)?;
                let jf = self.emit(Op::JumpIfFalse(0), *loc);
                self.loops.push(LoopCtx { break_jumps: Vec::new(), continue_jumps: Vec::new() });
                self.push_scope();
                for s in body {
                    self.stmt(s)?;
                }
                self.pop_scope();
                self.emit(Op::Jump(start), *loc);
                let end = self.code.len();
                self.patch(jf, end);
                let lo = self.loops.pop().unwrap();
                for j in lo.break_jumps {
                    self.patch(j, end);
                }
                for j in lo.continue_jumps {
                    self.patch(j, start);
                }
            }
            Stmt::For { var, start, end, body, loc } => {
                let var_slot = self.alloc_slot(*loc)?;
                let end_slot = self.alloc_slot(*loc)?;
                self.expr(start)?;
                self.emit(Op::Store(var_slot), *loc);
                self.expr(end)?;
                self.emit(Op::Store(end_slot), *loc);
                let loop_start = self.code.len();
                self.emit(Op::Load(var_slot), *loc);
                self.emit(Op::Load(end_slot), *loc);
                self.emit(Op::Lt, *loc);
                let jf = self.emit(Op::JumpIfFalse(0), *loc);
                self.loops.push(LoopCtx { break_jumps: Vec::new(), continue_jumps: Vec::new() });
                // The loop variable is visible in the body.
                let mut scope = HashMap::new();
                scope.insert(var.clone(), Local { slot: var_slot, mutable: true });
                self.scopes.push(scope);
                for s in body {
                    self.stmt(s)?;
                }
                self.scopes.pop();
                let inc = self.code.len();
                self.emit(Op::IncJumpIfLt { slot: var_slot, end_slot, target: loop_start }, *loc);
                if batch::is_batchable(&self.code, loop_start, inc, var_slot) {
                    self.code[loop_start].op = Op::LoopStart { slot: var_slot, end_slot, inc };
                }
                let after = self.code.len();
                self.patch(jf, after);
                let lo = self.loops.pop().unwrap();
                for j in lo.break_jumps {
                    self.patch(j, after);
                }
                for j in lo.continue_jumps {
                    self.patch(j, inc);
                }
            }
            Stmt::Break(loc) => {
                if self.loops.is_empty() {
                    return err(*loc, "'break' outside of a loop");
                }
                let j = self.emit(Op::Jump(0), *loc);
                self.loops.last_mut().unwrap().break_jumps.push(j);
            }
            Stmt::Continue(loc) => {
                if self.loops.is_empty() {
                    return err(*loc, "'continue' outside of a loop");
                }
                let j = self.emit(Op::Jump(0), *loc);
                self.loops.last_mut().unwrap().continue_jumps.push(j);
            }
            Stmt::Return(e, loc) => {
                match e {
                    Some(e) => self.expr(e)?,
                    None => {
                        self.emit(Op::Const(0.0), *loc);
                    }
                }
                self.emit(Op::Return, *loc);
            }
            Stmt::Expr(e) => {
                self.expr(e)?;
                self.emit(Op::Pop, expr_loc(e));
            }
        }
        Ok(())
    }

    fn expr(&mut self, e: &Expr) -> Result<(), CErr> {
        match &e.kind {
            ExprKind::Num(v) => {
                self.emit(Op::Const(*v), e.loc);
            }
            ExprKind::Str(_) => {
                return err(e.loc, "string literals are only allowed as texture or parameter names");
            }
            ExprKind::Var(name) => {
                if let Some(l) = self.lookup(name) {
                    self.emit(Op::Load(l.slot), e.loc);
                } else if let Some(v) = self.consts.get(name) {
                    self.emit(Op::Const(*v), e.loc);
                } else {
                    return err(e.loc, format!("undefined variable '{name}'"));
                }
            }
            ExprKind::Unary(op, a) => {
                self.expr(a)?;
                match op {
                    UnOp::Neg => {
                        self.emit(Op::Neg, e.loc);
                    }
                    UnOp::Not => {
                        self.emit(Op::Not, e.loc);
                    }
                }
            }
            ExprKind::Binary(op, a, b) => match op {
                BinOp::And => {
                    self.expr(a)?;
                    let jf1 = self.emit(Op::JumpIfFalse(0), e.loc);
                    self.expr(b)?;
                    let jf2 = self.emit(Op::JumpIfFalse(0), e.loc);
                    self.emit(Op::Const(1.0), e.loc);
                    let jend = self.emit(Op::Jump(0), e.loc);
                    let f = self.code.len();
                    self.patch(jf1, f);
                    self.patch(jf2, f);
                    self.emit(Op::Const(0.0), e.loc);
                    let end = self.code.len();
                    self.patch(jend, end);
                }
                BinOp::Or => {
                    self.expr(a)?;
                    let jt1 = self.emit(Op::JumpIfTrue(0), e.loc);
                    self.expr(b)?;
                    let jt2 = self.emit(Op::JumpIfTrue(0), e.loc);
                    self.emit(Op::Const(0.0), e.loc);
                    let jend = self.emit(Op::Jump(0), e.loc);
                    let t = self.code.len();
                    self.patch(jt1, t);
                    self.patch(jt2, t);
                    self.emit(Op::Const(1.0), e.loc);
                    let end = self.code.len();
                    self.patch(jend, end);
                }
                _ => {
                    if let ExprKind::Num(v) = b.kind {
                        let opc = match op {
                            BinOp::Add => Some(Op::AddConst(v)),
                            BinOp::Sub => Some(Op::SubConst(v)),
                            BinOp::Mul => Some(Op::MulConst(v)),
                            BinOp::Div => Some(Op::DivConst(v)),
                            BinOp::Mod => Some(Op::ModConst(v)),
                            _ => None,
                        };
                        if let Some(opc) = opc {
                            self.expr(a)?;
                            self.emit(opc, e.loc);
                            return Ok(());
                        }
                    }
                    self.expr(a)?;
                    self.expr(b)?;
                    let opc = match op {
                        BinOp::Add => Op::Add,
                        BinOp::Sub => Op::Sub,
                        BinOp::Mul => Op::Mul,
                        BinOp::Div => Op::Div,
                        BinOp::Mod => Op::Mod,
                        BinOp::Eq => Op::Eq,
                        BinOp::Ne => Op::Ne,
                        BinOp::Lt => Op::Lt,
                        BinOp::Le => Op::Le,
                        BinOp::Gt => Op::Gt,
                        BinOp::Ge => Op::Ge,
                        BinOp::And | BinOp::Or => unreachable!(),
                    };
                    self.emit(opc, e.loc);
                }
            },
            ExprKind::Call(name, args) => {
                self.call(name, args, e.loc)?;
            }
        }
        Ok(())
    }

    fn call(&mut self, name: &str, args: &[Expr], loc: Loc) -> Result<(), CErr> {
        // Resource-taking builtins.
        match name {
            "param" => {
                if args.len() != 1 {
                    return err(loc, format!("'param' takes 1 argument, got {}", args.len()));
                }
                let pname = match &args[0].kind {
                    ExprKind::Str(s) => s,
                    _ => return err(args[0].loc, "param() expects a string literal"),
                };
                let Some(index) = self.ctx.param_names.iter().position(|p| p == pname) else {
                    return err(args[0].loc, format!("unknown parameter '{pname}'"));
                };
                self.emit(Op::Param { index }, loc);
                return Ok(());
            }
            "tex_r" | "tex_g" | "tex_b" | "tex_a" => {
                let channel = match name {
                    "tex_r" => 0,
                    "tex_g" => 1,
                    "tex_b" => 2,
                    _ => 3,
                };
                if args.len() != 3 {
                    return err(
                        loc,
                        format!(
                            "'{name}' takes 2 arguments after the texture name, got {}",
                            args.len().saturating_sub(1)
                        ),
                    );
                }
                let tname = match &args[0].kind {
                    ExprKind::Str(s) => s,
                    _ => return err(args[0].loc, "texture name must be a string literal"),
                };
                let Some(tex) = self.ctx.texture_names.iter().position(|t| t == tname) else {
                    return err(args[0].loc, format!("unknown texture '{tname}'"));
                };
                self.expr(&args[1])?;
                self.expr(&args[2])?;
                self.emit(Op::Tex { tex, channel }, loc);
                return Ok(());
            }
            "tex_w" | "tex_h" => {
                if args.len() != 1 {
                    return err(loc, format!("'{name}' takes 1 argument (texture name), got {}", args.len()));
                }
                let tname = match &args[0].kind {
                    ExprKind::Str(s) => s,
                    _ => return err(args[0].loc, "texture name must be a string literal"),
                };
                let Some(tex) = self.ctx.texture_names.iter().position(|t| t == tname) else {
                    return err(args[0].loc, format!("unknown texture '{tname}'"));
                };
                self.emit(Op::TexDim { tex, width: name == "tex_w" }, loc);
                return Ok(());
            }
            _ => {}
        }
        if let Some(b) = Builtin::from_name(name) {
            if args.len() != b.arity() {
                return err(loc, format!("'{name}' takes {} arguments, got {}", b.arity(), args.len()));
            }
            for a in args {
                if matches!(a.kind, ExprKind::Str(_)) {
                    return err(a.loc, "string literals are only allowed as texture or parameter names");
                }
                self.expr(a)?;
            }
            self.emit(Op::Builtin { func: b, argc: b.arity() }, loc);
            return Ok(());
        }
        if let Some(&func) = self.fn_indices.get(name) {
            // Arity is checked by looking at the function's definition; store it
            // via a side table lookup in Program? Use fn arities passed through ctx
            // by encoding call with argc and validating at runtime? We validate here
            // using a precomputed table on the compiler struct.
            let expected = self.fn_arities[func];
            if args.len() != expected {
                return err(loc, format!("'{name}' takes {expected} arguments, got {}", args.len()));
            }
            for a in args {
                if matches!(a.kind, ExprKind::Str(_)) {
                    return err(a.loc, "string literals are only allowed as texture or parameter names");
                }
                self.expr(a)?;
            }
            self.emit(Op::Call { func, argc: args.len() }, loc);
            return Ok(());
        }
        err(loc, format!("unknown function '{name}'"))
    }
}

fn expr_loc(e: &Expr) -> Loc {
    e.loc
}

fn collect_mutated_expr(_e: &Expr, _out: &mut std::collections::HashSet<String>) {}

fn collect_mutated_stmts(stmts: &[Stmt], out: &mut std::collections::HashSet<String>) {
    for s in stmts {
        match s {
            Stmt::Assign { name, expr, .. } => {
                out.insert(name.clone());
                collect_mutated_expr(expr, out);
            }
            Stmt::Let { init, .. } => collect_mutated_expr(init, out),
            Stmt::If { cond, then_body, else_body, .. } => {
                collect_mutated_expr(cond, out);
                collect_mutated_stmts(then_body, out);
                if let Some(b) = else_body {
                    collect_mutated_stmts(b, out);
                }
            }
            Stmt::While { cond, body, .. } => {
                collect_mutated_expr(cond, out);
                collect_mutated_stmts(body, out);
            }
            Stmt::For { start, end, body, .. } => {
                collect_mutated_expr(start, out);
                collect_mutated_expr(end, out);
                collect_mutated_stmts(body, out);
            }
            Stmt::Return(Some(e), _) | Stmt::Expr(e) => collect_mutated_expr(e, out),
            Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None, _) => {}
        }
    }
}

fn is_inlinable_expr(e: &Expr, mutated: &std::collections::HashSet<String>) -> bool {
    match &e.kind {
        ExprKind::Num(_) => true,
        ExprKind::Str(_) => false,
        ExprKind::Var(name) => !mutated.contains(name),
        ExprKind::Unary(_, a) => is_inlinable_expr(a, mutated),
        ExprKind::Binary(_, a, b) => is_inlinable_expr(a, mutated) && is_inlinable_expr(b, mutated),
        ExprKind::Call(name, args) => {
            let ok = if let Some(b) = Builtin::from_name(name) {
                b.is_pure()
            } else {
                matches!(name.as_str(), "tex_r" | "tex_g" | "tex_b" | "tex_a" | "tex_w" | "tex_h" | "param")
            };
            ok && args.iter().all(|a| match &a.kind {
                ExprKind::Str(_) => true,
                _ => is_inlinable_expr(a, mutated),
            })
        }
    }
}

fn expr_mentions(e: &Expr, name: &str) -> bool {
    let mut n = 0usize;
    count_var_expr(e, name, &mut n);
    n > 0
}

fn count_var_expr(e: &Expr, name: &str, out: &mut usize) {
    match &e.kind {
        ExprKind::Var(v) => {
            if v == name {
                *out += 1;
            }
        }
        ExprKind::Num(_) | ExprKind::Str(_) => {}
        ExprKind::Unary(_, a) => count_var_expr(a, name, out),
        ExprKind::Binary(_, a, b) => {
            count_var_expr(a, name, out);
            count_var_expr(b, name, out);
        }
        ExprKind::Call(_, args) => {
            for a in args {
                count_var_expr(a, name, out);
            }
        }
    }
}

fn count_var_stmt(s: &Stmt, name: &str, out: &mut usize) {
    match s {
        Stmt::Let { init, .. } => count_var_expr(init, name, out),
        Stmt::Assign { expr, .. } => count_var_expr(expr, name, out),
        Stmt::If { cond, then_body, else_body, .. } => {
            count_var_expr(cond, name, out);
            for s in then_body {
                count_var_stmt(s, name, out);
            }
            if let Some(b) = else_body {
                for s in b {
                    count_var_stmt(s, name, out);
                }
            }
        }
        Stmt::While { cond, body, .. } => {
            count_var_expr(cond, name, out);
            for s in body {
                count_var_stmt(s, name, out);
            }
        }
        Stmt::For { start, end, body, .. } => {
            count_var_expr(start, name, out);
            count_var_expr(end, name, out);
            for s in body {
                count_var_stmt(s, name, out);
            }
        }
        Stmt::Return(Some(e), _) | Stmt::Expr(e) => count_var_expr(e, name, out),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None, _) => {}
    }
}

fn replace_var_expr(e: &mut Expr, name: &str, replacement: &Expr) {
    match &mut e.kind {
        ExprKind::Var(v) if v == name => {
            *e = replacement.clone();
        }
        ExprKind::Num(_) | ExprKind::Str(_) | ExprKind::Var(_) => {}
        ExprKind::Unary(_, a) => replace_var_expr(a, name, replacement),
        ExprKind::Binary(_, a, b) => {
            replace_var_expr(a, name, replacement);
            replace_var_expr(b, name, replacement);
        }
        ExprKind::Call(_, args) => {
            for a in args.iter_mut() {
                replace_var_expr(a, name, replacement);
            }
        }
    }
}

fn replace_var_stmt(s: &mut Stmt, name: &str, replacement: &Expr) {
    match s {
        Stmt::Let { init, .. } => replace_var_expr(init, name, replacement),
        Stmt::Assign { expr, .. } => replace_var_expr(expr, name, replacement),
        Stmt::If { cond, then_body, else_body, .. } => {
            replace_var_expr(cond, name, replacement);
            for s in then_body {
                replace_var_stmt(s, name, replacement);
            }
            if let Some(b) = else_body {
                for s in b {
                    replace_var_stmt(s, name, replacement);
                }
            }
        }
        Stmt::While { cond, body, .. } => {
            replace_var_expr(cond, name, replacement);
            for s in body {
                replace_var_stmt(s, name, replacement);
            }
        }
        Stmt::For { start, end, body, .. } => {
            replace_var_expr(start, name, replacement);
            replace_var_expr(end, name, replacement);
            for s in body {
                replace_var_stmt(s, name, replacement);
            }
        }
        Stmt::Return(Some(e), _) | Stmt::Expr(e) => replace_var_expr(e, name, replacement),
        Stmt::Break(_) | Stmt::Continue(_) | Stmt::Return(None, _) => {}
    }
}

fn optimize_block(stmts: &mut Vec<Stmt>, mutated: &std::collections::HashSet<String>) {
    for s in stmts.iter_mut() {
        match s {
            Stmt::If { then_body, else_body, .. } => {
                optimize_block(then_body, mutated);
                if let Some(b) = else_body {
                    optimize_block(b, mutated);
                }
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => optimize_block(body, mutated),
            _ => {}
        }
    }
    let mut i = 0;
    while i < stmts.len() {
        let candidate = match &stmts[i] {
            Stmt::Let { name, mutable: false, init, .. }
                if is_inlinable_expr(init, mutated) && !expr_mentions(init, name) =>
            {
                Some((name.clone(), init.clone()))
            }
            _ => None,
        };
        if let Some((name, init)) = candidate {
            let mut total = 0usize;
            let mut eligible = 0usize;
            for s in &stmts[i + 1..] {
                count_var_stmt(s, &name, &mut total);
                match s {
                    Stmt::Let { init, .. } | Stmt::Assign { expr: init, .. } | Stmt::Expr(init) => {
                        count_var_expr(init, &name, &mut eligible);
                    }
                    _ => {}
                }
            }
            if total == 1 && eligible == 1 {
                for s in stmts.iter_mut().skip(i + 1) {
                    replace_var_stmt(s, &name, &init);
                }
                stmts.remove(i);
                continue;
            }
        }
        i += 1;
    }
}
