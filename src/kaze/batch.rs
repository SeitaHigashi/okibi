//! Runs `for` loops many iterations at a time. The compiler turns a loop body into register code with user functions
//! inlined; at run time every instruction works on `LANES` iterations, and lanes that take another branch are masked.
//! The pixels and the step count are identical to the scalar VM.

use std::collections::HashMap;

use crate::canvas::Canvas;
use crate::kaze::builtins::{call_canvas, eval_pure, fbm2_lanes, floor_mod, Builtin, Texture};
use crate::kaze::{Function, Op};
use crate::wallpaper::Background;

pub const LANES: usize = 64;
pub type Lanes = [f32; LANES];

/// Below this many iterations the scalar VM is about as fast.
const MIN_ITERATIONS: f32 = 8.0;
/// Instructions of the loop header: load variable, load end, compare, jump.
const HEADER: usize = 4;
/// Instructions the scalar VM runs per iteration outside the body.
const LOOP_STEPS: u64 = HEADER as u64 + 1;
/// Longest constant loop that runs inside a batch. Longer ones are pixel loops, better batched themselves.
const MAX_INNER_TRIPS: f32 = 64.0;
/// Inlining can grow code exponentially, so larger bodies stay on the scalar VM.
const MAX_CODE: usize = 4096;
const MAX_REGS: usize = 1024;
/// Drawing calls held back per batch; a pack could otherwise use up the memory.
const MAX_DRAWS: usize = 1024;
/// While compiling, registers from here on number the entries of `Loop::preload`.
const PRELOAD: usize = 1 << 16;

#[derive(Debug, Clone, Copy)]
enum Code {
    /// Computes `op`, which takes two operands or, for `Neg` and `Not`, one.
    Math {
        op: Op,
        dst: usize,
        a: usize,
        b: usize,
    },
    Copy {
        dst: usize,
        src: usize,
    },
    Tex {
        tex: usize,
        channel: usize,
        dst: usize,
        u: usize,
        v: usize,
    },
    Builtin {
        func: Builtin,
        dst: usize,
        args: [usize; 9],
        argc: usize,
    },
    /// The scalar VM would have run this many instructions since the last count.
    Steps(u64),
    Label,
    Goto(usize),
    /// Jumps if the truth of `cond` is `on`.
    Branch {
        cond: usize,
        on: bool,
        to: usize,
    },
    /// End of an inner `for` loop.
    Next {
        var: usize,
        end: usize,
        to: usize,
    },
}

/// A value that is the same for all iterations.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Preload {
    Const(u32),
    Param(usize),
    TexDim { tex: usize, width: bool },
}

#[derive(Debug, Clone)]
pub struct Loop {
    var: usize,
    end: usize,
    code: Vec<Code>,
    /// Slots of the enclosing function that the body reads.
    inputs: Vec<usize>,
    /// Filled into the registers from `first_preload` on.
    preload: Vec<Preload>,
    first_preload: usize,
}

/// Marks the loops of all functions that can run in batches.
pub fn find_loops(functions: &mut [Function]) {
    for f in 0..functions.len() {
        for inc in 0..functions[f].code.len() {
            let Op::IncJumpIfLt { slot, end_slot, target } = functions[f].code[inc].op else { continue };
            if let Some(l) = compile_loop(functions, f, target, inc, slot, end_slot) {
                let index = functions[f].loops.len();
                functions[f].loops.push(l);
                functions[f].code[target].op = Op::LoopStart { slot, end_slot, inc, index };
            }
        }
    }
}

fn compile_loop(fs: &[Function], f: usize, start: usize, inc: usize, var: usize, end: usize) -> Option<Loop> {
    let mut b = Builder {
        functions: fs,
        shared: end + 1,
        code: Vec::new(),
        labels: Vec::new(),
        inputs: Vec::new(),
        preload: Vec::new(),
        regs: fs[f].nlocals,
        steps: 0,
    };
    b.body(&fs[f], start + HEADER..inc, 0, None)?;
    b.count_steps();
    let Builder { mut code, labels, mut inputs, preload, regs, .. } = b;
    let reg = |r: &mut usize| *r = if *r >= PRELOAD { *r - PRELOAD + regs } else { *r };
    for c in &mut code {
        match c {
            Code::Math { a, b, .. } => [a, b].into_iter().for_each(reg),
            Code::Copy { src, .. } => reg(src),
            Code::Tex { u, v, .. } => [u, v].into_iter().for_each(reg),
            Code::Builtin { args, argc, .. } => args[..*argc].iter_mut().for_each(reg),
            Code::Branch { cond, to, .. } => {
                reg(cond);
                *to = labels[*to];
            }
            Code::Goto(to) | Code::Next { to, .. } => *to = labels[*to],
            Code::Steps(_) | Code::Label => {}
        }
    }
    inputs.sort_unstable();
    inputs.dedup();
    inputs.retain(|&slot| slot != var);
    (regs + preload.len() <= MAX_REGS).then_some(Loop { var, end, code, inputs, preload, first_preload: regs })
}

struct Builder<'a> {
    functions: &'a [Function],
    /// Slots below this belong to code outside the loop.
    shared: usize,
    code: Vec<Code>,
    /// Position of each label in `code`.
    labels: Vec<usize>,
    inputs: Vec<usize>,
    preload: Vec<Preload>,
    /// Registers used, not counting `preload`.
    regs: usize,
    steps: u64,
}

impl Builder<'_> {
    /// Translates `range` of `f`, whose locals are the registers from `base` on, followed by its operand stack.
    /// `ret` is the label behind an inlined function, which leaves its result in `base`; None for the loop itself.
    /// Returns None for a loop that cannot run in batches.
    fn body(&mut self, f: &Function, range: std::ops::Range<usize>, base: usize, ret: Option<usize>) -> Option<()> {
        let code = &f.code;
        let mut labels = HashMap::new();
        for instr in &code[range.clone()] {
            let (Op::Jump(to) | Op::JumpIfFalse(to) | Op::JumpIfTrue(to) | Op::IncJumpIfLt { target: to, .. }) =
                instr.op
            else {
                continue;
            };
            // Leaving the loop with `break` ends later iterations too.
            if to < range.start || to > range.end {
                return None;
            }
            labels.entry(to).or_insert_with(|| self.new_label());
        }
        let at = |depth: usize| base + f.nlocals + depth;
        // Registers of the operands. An operand in its own place `at(depth)` survives a jump, others are moved there.
        let mut stack: Vec<usize> = Vec::new();
        let mut depth_at: HashMap<usize, usize> = HashMap::new();
        let mut reachable = true;
        for ip in range.start..=range.end {
            if let Some(&label) = labels.get(&ip) {
                if reachable {
                    self.settle(&mut stack, at);
                } else if let Some(&depth) = depth_at.get(&ip) {
                    stack = (0..depth).map(at).collect();
                    reachable = true;
                }
                if reachable {
                    self.place(label);
                }
            }
            if ip == range.end {
                break;
            }
            if !reachable {
                continue;
            }
            if self.code.len() > MAX_CODE {
                return None;
            }
            self.steps += 1;
            self.regs = self.regs.max(at(stack.len()) + 1);
            match code[ip].op {
                Op::Const(v) => stack.push(self.preload(Preload::Const(v.to_bits()))),
                Op::Param { index } => stack.push(self.preload(Preload::Param(index))),
                Op::TexDim { tex, width } => stack.push(self.preload(Preload::TexDim { tex, width })),
                Op::Load(slot) | Op::LoopStart { slot, .. } => {
                    if ret.is_none() && slot < self.shared {
                        self.inputs.push(slot);
                    }
                    stack.push(base + slot);
                }
                Op::Store(slot) => {
                    // A variable from outside may carry a value to the next iteration.
                    if ret.is_none() && slot < self.shared {
                        return None;
                    }
                    let (dst, src) = (base + slot, stack.pop()?);
                    match self.code.last_mut() {
                        // Write a fresh result straight into the variable.
                        Some(Code::Math { dst: d, .. } | Code::Tex { dst: d, .. } | Code::Builtin { dst: d, .. })
                            if *d == src && src == at(stack.len()) =>
                        {
                            *d = dst
                        }
                        _ => self.code.push(Code::Copy { dst, src }),
                    }
                }
                Op::Pop => {
                    stack.pop()?;
                }
                op @ (Op::AddConst(c) | Op::SubConst(c) | Op::MulConst(c) | Op::DivConst(c) | Op::ModConst(c)) => {
                    let op = match op {
                        Op::AddConst(_) => Op::Add,
                        Op::SubConst(_) => Op::Sub,
                        Op::MulConst(_) => Op::Mul,
                        Op::DivConst(_) => Op::Div,
                        _ => Op::Mod,
                    };
                    let (a, b) = (stack.pop()?, self.preload(Preload::Const(c.to_bits())));
                    self.code.push(Code::Math { op, dst: at(stack.len()), a, b });
                    stack.push(at(stack.len()));
                }
                op @ (Op::Neg | Op::Not) => {
                    let a = stack.pop()?;
                    self.code.push(Code::Math { op, dst: at(stack.len()), a, b: a });
                    stack.push(at(stack.len()));
                }
                op @ (Op::Add
                | Op::Sub
                | Op::Mul
                | Op::Div
                | Op::Mod
                | Op::Eq
                | Op::Ne
                | Op::Lt
                | Op::Le
                | Op::Gt
                | Op::Ge) => {
                    let (b, a) = (stack.pop()?, stack.pop()?);
                    self.code.push(Code::Math { op, dst: at(stack.len()), a, b });
                    stack.push(at(stack.len()));
                }
                Op::Tex { tex, channel } => {
                    let (v, u) = (stack.pop()?, stack.pop()?);
                    self.code.push(Code::Tex { tex, channel, dst: at(stack.len()), u, v });
                    stack.push(at(stack.len()));
                }
                Op::Builtin { func, argc } => {
                    let mut args = [0; 9];
                    let first = stack.len().checked_sub(argc)?;
                    args[..argc].copy_from_slice(&stack[first..]);
                    stack.truncate(first);
                    self.code.push(Code::Builtin { func, dst: at(first), args, argc });
                    stack.push(if func.draws() { self.preload(Preload::Const(0)) } else { at(first) });
                }
                Op::Call { func, argc } => {
                    self.settle(&mut stack, at);
                    let first = stack.len().checked_sub(argc)?;
                    stack.truncate(first);
                    let callee = &self.functions[func];
                    let done = self.new_label();
                    // The arguments already lie where the callee expects its first locals.
                    self.regs = self.regs.max(at(first) + callee.nlocals + 1);
                    if self.regs > MAX_REGS {
                        return None;
                    }
                    self.body(callee, 0..callee.code.len(), at(first), Some(done))?;
                    if matches!(self.code.last(), Some(Code::Goto(to)) if *to == done) {
                        self.code.pop();
                    }
                    self.place(done);
                    stack.push(at(first));
                }
                Op::Return => {
                    let src = stack.pop()?;
                    self.code.push(Code::Copy { dst: base, src });
                    self.count_steps();
                    self.code.push(Code::Goto(ret?));
                    reachable = false;
                }
                Op::Jump(to) => {
                    self.settle(&mut stack, at);
                    self.count_steps();
                    depth_at.insert(to, stack.len());
                    self.code.push(Code::Goto(labels[&to]));
                    reachable = false;
                }
                op @ (Op::JumpIfFalse(to) | Op::JumpIfTrue(to)) => {
                    let cond = stack.pop()?;
                    self.settle(&mut stack, at);
                    self.count_steps();
                    depth_at.insert(to, stack.len());
                    self.code.push(Code::Branch { cond, on: matches!(op, Op::JumpIfTrue(_)), to: labels[&to] });
                }
                Op::IncJumpIfLt { slot, end_slot, target } => {
                    let (Op::Const(from), Op::Const(to)) = (code[target - 4].op, code[target - 2].op) else {
                        return None;
                    };
                    if !matches!((code[target - 3].op, code[target - 1].op), (Op::Store(a), Op::Store(b)) if (a, b) == (slot, end_slot))
                        || to - from > MAX_INNER_TRIPS
                    {
                        return None;
                    }
                    self.count_steps();
                    self.code.push(Code::Next { var: base + slot, end: base + end_slot, to: labels[&target] });
                    // Lanes that are done wait here for the others.
                    self.code.push(Code::Label);
                }
            }
        }
        Some(())
    }

    fn new_label(&mut self) -> usize {
        self.labels.push(usize::MAX);
        self.labels.len() - 1
    }

    fn place(&mut self, label: usize) {
        self.count_steps();
        self.labels[label] = self.code.len();
        self.code.push(Code::Label);
    }

    fn count_steps(&mut self) {
        if self.steps > 0 {
            self.code.push(Code::Steps(std::mem::take(&mut self.steps)));
        }
    }

    fn settle(&mut self, stack: &mut [usize], at: impl Fn(usize) -> usize) {
        for (depth, src) in stack.iter_mut().enumerate() {
            let dst = at(depth);
            if *src != dst {
                self.code.push(Code::Copy { dst, src: *src });
                *src = dst;
            }
        }
    }

    fn preload(&mut self, value: Preload) -> usize {
        let i = self.preload.iter().position(|p| *p == value).unwrap_or_else(|| {
            self.preload.push(value);
            self.preload.len() - 1
        });
        PRELOAD + i
    }
}

pub struct Resources<'a> {
    pub background: Option<&'a Background>,
    pub textures: &'a [Texture],
    pub params: &'a [f32],
}

/// Buffers reused between loops of one frame.
#[derive(Default)]
pub struct Scratch {
    regs: Vec<Lanes>,
    draws: Vec<Draw>,
    /// Arguments of `draws`, one after the other.
    draw_args: Vec<Lanes>,
    /// A batch did not fit, so the rest of the frame runs on the scalar VM.
    off: bool,
}

/// A drawing call held back until all lanes are done, because pixels must be blended in iteration order.
struct Draw {
    func: Builtin,
    argc: usize,
    mask: [bool; LANES],
}

/// Runs iterations of the loop while they fit into `budget` steps, and moves the loop variable in `locals`. Returns
/// the steps used. If the loop is not finished, the scalar VM carries on from its header.
pub fn run(
    l: &Loop,
    locals: &mut [f32],
    scratch: &mut Scratch,
    canvas: &mut Canvas,
    res: &Resources,
    budget: u64,
) -> u64 {
    let (mut v, end) = (locals[l.var], locals[l.end]);
    if scratch.off || v.is_nan() || end.is_nan() || end - v < MIN_ITERATIONS {
        return 0;
    }
    let regs = &mut scratch.regs;
    regs.resize(regs.len().max(l.first_preload + l.preload.len()), [0.0; LANES]);
    for &slot in &l.inputs {
        regs[slot] = [locals[slot]; LANES];
    }
    for (reg, value) in regs[l.first_preload..].iter_mut().zip(&l.preload) {
        *reg = [match *value {
            Preload::Const(bits) => f32::from_bits(bits),
            Preload::Param(index) => res.params.get(index).copied().unwrap_or(0.0),
            Preload::TexDim { tex, width } => {
                res.textures.get(tex).map_or(0, |tx| if width { tx.width } else { tx.height }) as f32
            }
        }; LANES];
    }
    let mut used = 0;
    while v < end {
        let mut n = 0;
        let mut next = v;
        for lane in &mut scratch.regs[l.var] {
            *lane = next;
            if next < end {
                n += 1;
                v = next + 1.0;
            }
            next += 1.0;
        }
        let fixed = n as u64 * LOOP_STEPS;
        let steps = budget.checked_sub(used + fixed).and_then(|left| run_fast(&l.code, n, scratch, canvas, res, left));
        let Some(steps) = steps else {
            scratch.off = true;
            break;
        };
        for lane in 0..n {
            let mut rest = &scratch.draw_args[..];
            for d in &scratch.draws {
                let (lanes, tail) = rest.split_at(d.argc);
                rest = tail;
                if d.mask[lane] {
                    let mut args = [0.0; 9];
                    for (arg, lanes) in args.iter_mut().zip(lanes) {
                        *arg = lanes[lane];
                    }
                    call_canvas(d.func, &args[..d.argc], canvas, None);
                }
            }
        }
        used += fixed + steps;
        locals[l.var] = v;
    }
    used
}

/// `run_code` with AVX2 if the CPU has it. Neither version fuses multiply and add, so the results are the same.
fn run_fast(
    code: &[Code],
    n: usize,
    scratch: &mut Scratch,
    canvas: &mut Canvas,
    res: &Resources,
    budget: u64,
) -> Option<u64> {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2")]
        fn run_avx2(c: &[Code], n: usize, s: &mut Scratch, cv: &mut Canvas, r: &Resources, b: u64) -> Option<u64> {
            run_code(c, n, s, cv, r, b)
        }
        if std::arch::is_x86_feature_detected!("avx2") {
            // SAFETY: the CPU supports AVX2.
            return unsafe { run_avx2(code, n, scratch, canvas, res, budget) };
        }
    }
    run_code(code, n, scratch, canvas, res, budget)
}

/// Runs the body once for `n` lanes and collects its drawing calls. Lanes from `n` on hold unused values.
/// Returns the steps, or None if they exceed `budget` or there are too many drawing calls.
#[inline(always)]
fn run_code(
    code: &[Code],
    n: usize,
    scratch: &mut Scratch,
    canvas: &mut Canvas,
    res: &Resources,
    budget: u64,
) -> Option<u64> {
    let Scratch { regs, draws, draw_args, .. } = scratch;
    draws.clear();
    draw_args.clear();
    let mut steps = 0;
    let mut mask: [bool; LANES] = std::array::from_fn(|i| i < n);
    let mut active = n;
    // Where the lanes that are not active wait. All jumps but those to a loop head go forward.
    let mut waiting = [usize::MAX; LANES];
    let mut ip = 0;
    while ip < code.len() {
        let mut out = [0.0; LANES];
        let dst = match code[ip] {
            Code::Steps(k) => {
                steps += k * active as u64;
                if steps > budget {
                    return None;
                }
                ip += 1;
                continue;
            }
            Code::Label => {
                if active < n {
                    for (m, w) in mask.iter_mut().zip(&mut waiting) {
                        if *w == ip {
                            *m = true;
                            *w = usize::MAX;
                            active += 1;
                        }
                    }
                }
                ip += 1;
                continue;
            }
            Code::Goto(to) if to < ip => {
                ip = to;
                continue;
            }
            Code::Goto(to) => {
                active = leave(&mut mask, &mut waiting, to, |_| true);
                ip = if active == 0 { first_waiting(&waiting) } else { ip + 1 };
                continue;
            }
            Code::Branch { cond, on, to } => {
                let cond = &regs[cond];
                active = leave(&mut mask, &mut waiting, to, |i| (cond[i] != 0.0) == on);
                ip = if active == 0 { first_waiting(&waiting) } else { ip + 1 };
                continue;
            }
            Code::Next { var, end, to } => {
                for (v, m) in regs[var].iter_mut().zip(&mask) {
                    *v += f32::from(*m);
                }
                let (var, end) = (&regs[var], &regs[end]);
                let done = |i: usize| var[i].partial_cmp(&end[i]) != Some(std::cmp::Ordering::Less);
                active = leave(&mut mask, &mut waiting, ip + 1, done);
                ip = if active == 0 { ip + 1 } else { to };
                continue;
            }
            Code::Math { op, dst, a, b } => {
                let (a, b) = (&regs[a], &regs[b]);
                match op {
                    Op::Add => each(&mut out, a, b, |a, b| a + b),
                    Op::Sub => each(&mut out, a, b, |a, b| a - b),
                    Op::Mul => each(&mut out, a, b, |a, b| a * b),
                    Op::Div => each(&mut out, a, b, |a, b| a / b),
                    Op::Mod => each(&mut out, a, b, floor_mod),
                    Op::Neg => each(&mut out, a, b, |a, _| -a),
                    Op::Not => each(&mut out, a, b, |a, _| f32::from(a == 0.0)),
                    Op::Eq => each(&mut out, a, b, |a, b| f32::from(a == b)),
                    Op::Ne => each(&mut out, a, b, |a, b| f32::from(a != b)),
                    Op::Lt => each(&mut out, a, b, |a, b| f32::from(a < b)),
                    Op::Le => each(&mut out, a, b, |a, b| f32::from(a <= b)),
                    Op::Gt => each(&mut out, a, b, |a, b| f32::from(a > b)),
                    Op::Ge => each(&mut out, a, b, |a, b| f32::from(a >= b)),
                    _ => unreachable!("not a math instruction"),
                }
                dst
            }
            Code::Copy { dst, src } => {
                out = regs[src];
                dst
            }
            Code::Tex { tex, channel, dst, u, v } => {
                if let Some(tx) = res.textures.get(tex) {
                    for i in (0..n).filter(|&i| mask[i]) {
                        out[i] = tx.sample(regs[u][i], regs[v][i], channel);
                    }
                }
                dst
            }
            Code::Builtin { func, args, argc, .. } if func.draws() => {
                if draws.len() == MAX_DRAWS {
                    return None;
                }
                let mut mask = mask;
                if func == Builtin::Plot {
                    // Most pixels of a typical effect are transparent.
                    for (m, a) in mask.iter_mut().zip(&regs[args[5]]) {
                        *m &= *a > 0.0;
                    }
                }
                if mask.contains(&true) {
                    draws.push(Draw { func, argc, mask });
                    draw_args.extend(args[..argc].iter().map(|&r| regs[r]));
                }
                ip += 1;
                continue;
            }
            Code::Builtin { func, dst, args, argc } => {
                let [a, b, c] = [args[0], args[1], args[2]].map(|r| &regs[r]);
                // With the function known, the compiler can vectorise the loop.
                macro_rules! pure {
                    ($($f:ident)*) => {
                        match func {
                            Builtin::Fbm2 => {
                                out = *a;
                                fbm2_lanes(&mut out, b, c);
                            }
                            // One octave of fbm2 is noise2.
                            Builtin::Noise2 => {
                                out = *a;
                                fbm2_lanes(&mut out, b, &[1.0; LANES]);
                            }
                            $(Builtin::$f => {
                                for (i, out) in out.iter_mut().enumerate() {
                                    *out = eval_pure(Builtin::$f, &[a[i], b[i], c[i]]);
                                }
                            })*
                            _ => {
                                for i in (0..n).filter(|&i| mask[i]) {
                                    let mut values = [0.0; 9];
                                    for (value, &r) in values.iter_mut().zip(&args[..argc]) {
                                        *value = regs[r][i];
                                    }
                                    out[i] = call_canvas(func, &values[..argc], canvas, res.background);
                                }
                            }
                        }
                    };
                }
                pure!(Abs Floor Ceil Round Fract Sqrt Min Max Mix Step Smoothstep Hash1 Hash2 Noise1);
                dst
            }
        };
        if active == n {
            regs[dst] = out;
        } else {
            for ((r, out), m) in regs[dst].iter_mut().zip(out).zip(&mask) {
                *r = if *m { out } else { *r };
            }
        }
        ip += 1;
    }
    Some(steps)
}

/// Sends the active lanes for which `goes` holds to wait at `to`. Returns how many stay active.
#[inline(always)]
fn leave(mask: &mut [bool; LANES], waiting: &mut [usize; LANES], to: usize, goes: impl Fn(usize) -> bool) -> usize {
    let mut active = 0;
    for i in 0..LANES {
        if mask[i] && goes(i) {
            mask[i] = false;
            waiting[i] = to;
        }
        active += mask[i] as usize;
    }
    active
}

fn first_waiting(waiting: &[usize; LANES]) -> usize {
    waiting.iter().copied().min().unwrap_or(usize::MAX)
}

#[inline(always)]
fn each(out: &mut Lanes, a: &Lanes, b: &Lanes, f: impl Fn(f32, f32) -> f32) {
    for ((out, a), b) in out.iter_mut().zip(a).zip(b) {
        *out = f(*a, *b);
    }
}
