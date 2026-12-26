//! Runs simple innermost `for` loops many iterations at a time. The result is bit-identical to the scalar VM.

use crate::canvas::Canvas;
use crate::kaze::builtins::{call_canvas, eval_pure, fbm2_lanes, floor_mod, smoothstep_f, Builtin, Texture};
use crate::kaze::{Instr, Op};
use crate::wallpaper::Background;

pub const LANES: usize = 64;
/// Below this many iterations the scalar VM is about as fast.
const MIN_ITERATIONS: f32 = 8.0;
/// Instructions of the loop header: load variable, load end, compare, jump.
const HEADER: usize = 4;

pub type Lanes = [f32; LANES];

/// Whether iterations of the loop at `code[start..=inc]` can run side by side: no jumps or calls, no value carried
/// from one iteration to the next, and at most one drawing call, so pixels are still blended in order.
pub fn is_batchable(code: &[Instr], start: usize, inc: usize, var: usize) -> bool {
    let body = &code[start + HEADER..inc];
    let mut draws = 0;
    for (i, instr) in body.iter().enumerate() {
        match instr.op {
            Op::Jump(_) | Op::JumpIfFalse(_) | Op::JumpIfTrue(_) | Op::IncJumpIfLt { .. } | Op::LoopStart { .. } => {
                return false
            }
            Op::Call { .. } | Op::Return => return false,
            Op::Store(slot) if slot == var => return false,
            // A slot read before it is written holds the value of the previous iteration.
            Op::Store(slot)
                if body[..i].iter().map(|b| b.op).find_map(|op| match op {
                    Op::Load(s) if s == slot => Some(true),
                    Op::Store(s) if s == slot => Some(false),
                    _ => None,
                }) == Some(true) =>
            {
                return false
            }
            Op::Builtin { func, .. } if func.draws() => draws += 1,
            _ => {}
        }
    }
    draws <= 1
}

pub struct Resources<'a> {
    pub background: Option<&'a Background>,
    pub textures: &'a [Texture],
    pub params: &'a [f32],
}

/// Buffers reused between loops of one frame.
#[derive(Default)]
pub struct Scratch {
    locals: Vec<Lanes>,
    stack: Vec<Lanes>,
}

/// Runs iterations of the loop at `code[start..=inc]` while whole batches fit into `budget` steps, and updates
/// `locals` as if they had run one by one. Returns the steps used; if the loop is not finished, the scalar VM carries on
/// from its header.
#[allow(clippy::too_many_arguments)]
pub fn run(
    code: &[Instr],
    (start, inc): (usize, usize),
    (var, end_slot): (usize, usize),
    locals: &mut [f32],
    scratch: &mut Scratch,
    canvas: &mut Canvas,
    res: &Resources,
    budget: u64,
) -> u64 {
    let steps_per_iteration = (inc - start + 1) as u64;
    let end = locals[end_slot];
    if end.is_nan() || locals[var].is_nan() || end - locals[var] < MIN_ITERATIONS {
        return 0;
    }
    scratch.locals.clear();
    scratch.locals.extend(locals.iter().map(|&v| [v; LANES]));
    let mut used = 0;
    let mut v = locals[var];
    while v < end {
        let mut n = 0;
        let mut next = v;
        for lane in &mut scratch.locals[var] {
            *lane = next;
            if next < end {
                n += 1;
            }
            next += 1.0;
        }
        let steps = n as u64 * steps_per_iteration;
        if used + steps > budget {
            break;
        }
        used += steps;
        run_body(&code[start + HEADER..inc], n, scratch, canvas, res);
        for (slot, lanes) in locals.iter_mut().zip(&scratch.locals) {
            *slot = lanes[n - 1];
        }
        // The variable is left where the scalar loop would leave it.
        v = scratch.locals[var][n - 1] + 1.0;
        locals[var] = v;
    }
    used
}

/// Runs the body for `n` iterations. Lanes from `n` on hold unused values.
fn run_body(body: &[Instr], n: usize, scratch: &mut Scratch, canvas: &mut Canvas, res: &Resources) {
    let Scratch { locals, stack } = scratch;
    stack.clear();
    for instr in body {
        match instr.op {
            Op::Const(v) => stack.push([v; LANES]),
            Op::Load(slot) => stack.push(locals[slot]),
            Op::Store(slot) => locals[slot] = pop(stack),
            Op::Add => binary(stack, |a, b| a + b),
            Op::Sub => binary(stack, |a, b| a - b),
            Op::Mul => binary(stack, |a, b| a * b),
            Op::Div => binary(stack, |a, b| a / b),
            Op::Mod => binary(stack, floor_mod),
            Op::AddConst(c) => unary(stack, |a| a + c),
            Op::SubConst(c) => unary(stack, |a| a - c),
            Op::MulConst(c) => unary(stack, |a| a * c),
            Op::DivConst(c) => unary(stack, |a| a / c),
            Op::ModConst(c) => unary(stack, |a| floor_mod(a, c)),
            Op::Neg => unary(stack, |a| -a),
            Op::Not => unary(stack, |a| f32::from(a == 0.0)),
            Op::Eq => binary(stack, |a, b| f32::from(a == b)),
            Op::Ne => binary(stack, |a, b| f32::from(a != b)),
            Op::Lt => binary(stack, |a, b| f32::from(a < b)),
            Op::Le => binary(stack, |a, b| f32::from(a <= b)),
            Op::Gt => binary(stack, |a, b| f32::from(a > b)),
            Op::Ge => binary(stack, |a, b| f32::from(a >= b)),
            Op::Pop => {
                stack.pop();
            }
            Op::Builtin { func: Builtin::Fbm2, .. } => {
                let (oct, y) = (pop(stack), pop(stack));
                let x = top(stack);
                fbm2_lanes(x, &y, &oct);
            }
            Op::Builtin { func: Builtin::Smoothstep, .. } => {
                let (x, e1) = (pop(stack), pop(stack));
                for ((e0, e1), x) in top(stack).iter_mut().zip(e1).zip(x) {
                    *e0 = smoothstep_f(*e0, e1, x);
                }
            }
            Op::Builtin { func, argc } => {
                let base = stack.len() - argc;
                let mut out = [0.0; LANES];
                for (i, out) in out.iter_mut().enumerate().take(n) {
                    let mut args = [0f32; 9];
                    for (arg, lanes) in args.iter_mut().zip(&stack[base..]) {
                        *arg = lanes[i];
                    }
                    *out = if func.is_pure() {
                        eval_pure(func, &args[..argc])
                    } else {
                        call_canvas(func, &args[..argc], canvas, res.background)
                    };
                }
                stack.truncate(base);
                stack.push(out);
            }
            Op::Tex { tex, channel } => {
                let v = pop(stack);
                for (u, v) in top(stack).iter_mut().zip(v).take(n) {
                    *u = res.textures.get(tex).map_or(0.0, |tx| tx.sample(*u, v, channel));
                }
            }
            Op::TexDim { tex, width } => {
                let dim = res.textures.get(tex).map_or(0, |tx| if width { tx.width } else { tx.height });
                stack.push([dim as f32; LANES]);
            }
            Op::Param { index } => stack.push([res.params.get(index).copied().unwrap_or(0.0); LANES]),
            Op::Jump(_)
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::IncJumpIfLt { .. }
            | Op::LoopStart { .. }
            | Op::Call { .. }
            | Op::Return => unreachable!("is_batchable refuses control flow"),
        }
    }
}

fn pop(stack: &mut Vec<Lanes>) -> Lanes {
    stack.pop().unwrap_or([0.0; LANES])
}

fn top(stack: &mut [Lanes]) -> &mut Lanes {
    stack.last_mut().expect("the compiler balances the stack")
}

#[inline(always)]
fn unary(stack: &mut [Lanes], f: impl Fn(f32) -> f32) {
    for a in top(stack) {
        *a = f(*a);
    }
}

#[inline(always)]
fn binary(stack: &mut Vec<Lanes>, f: impl Fn(f32, f32) -> f32) {
    let b = pop(stack);
    for (a, b) in top(stack).iter_mut().zip(b) {
        *a = f(*a, b);
    }
}
