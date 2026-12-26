use crate::canvas::Canvas;
use crate::kaze::batch;
use crate::kaze::builtins::{call_canvas, Texture};
use crate::kaze::{Instr, KazeError, Op, Program};
use crate::wallpaper::Background;

const MAX_CALL_DEPTH: usize = 32;

struct Frame {
    func: usize,
    ip: usize,
    locals: Vec<f32>,
    stack: Vec<f32>,
}

#[inline]
fn rt(file: &str, instr: &Instr, msg: impl Into<String>) -> KazeError {
    KazeError { file: file.to_string(), line: instr.line, col: instr.col, message: msg.into() }
}

#[inline(always)]
fn pop(stack: &mut Vec<f32>) -> f32 {
    stack.pop().unwrap_or(0.0)
}

pub fn execute(
    program: &Program,
    canvas: &mut Canvas,
    t: f32,
    background: Option<&Background>,
    textures: &[Texture],
    params: &[f32],
    max_steps: u64,
) -> Result<(), KazeError> {
    let entry = &program.functions[program.entry];
    let mut locals = vec![0.0f32; entry.nlocals.max(3)];
    locals[0] = t;
    locals[1] = canvas.width as f32;
    locals[2] = canvas.height as f32;
    let mut current = Frame { func: program.entry, ip: 0, locals, stack: Vec::with_capacity(16) };
    let mut call_stack: Vec<Frame> = Vec::with_capacity(8);
    let mut steps: u64 = 0;
    let mut scratch = batch::Scratch::default();
    let res = batch::Resources { background, textures, params };
    let file = program.file.as_str();
    loop {
        let func = &program.functions[current.func];
        if current.ip >= func.code.len() {
            // Implicit return 0 if execution falls off the end.
            let v = current.stack.pop().unwrap_or(0.0);
            if let Some(mut parent) = call_stack.pop() {
                parent.stack.push(v);
                current = parent;
                continue;
            }
            break;
        }
        let instr = func.code[current.ip];
        current.ip += 1;
        steps += 1;
        if steps > max_steps {
            return Err(rt(file, &instr, format!("step budget exceeded (max_steps = {max_steps})")));
        }
        match instr.op {
            Op::Const(v) => current.stack.push(v),
            Op::Load(slot) => {
                let v = current.locals.get(slot).copied().unwrap_or(0.0);
                current.stack.push(v);
            }
            Op::LoopStart { slot, end_slot, inc } => {
                let head = (current.ip - 1, inc);
                let locals = &mut current.locals;
                // This instruction is already counted, and is also the first one of the first iteration.
                let budget = max_steps - steps + 1;
                let used = batch::run(&func.code, head, (slot, end_slot), locals, &mut scratch, canvas, &res, budget);
                steps += used;
                if used > 0 && current.locals[slot] >= current.locals[end_slot] {
                    steps -= 1;
                    current.ip = inc + 1;
                    continue;
                }
                current.stack.push(current.locals[slot]);
            }
            Op::Store(slot) => {
                let v = pop(&mut current.stack);
                if slot >= current.locals.len() {
                    return Err(rt(file, &instr, "invalid local slot"));
                }
                current.locals[slot] = v;
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Mod => {
                let b = pop(&mut current.stack);
                let a = pop(&mut current.stack);
                let v = match instr.op {
                    Op::Add => a + b,
                    Op::Sub => a - b,
                    Op::Mul => a * b,
                    Op::Div => a / b,
                    Op::Mod => crate::kaze::builtins::floor_mod(a, b),
                    _ => unreachable!(),
                };
                current.stack.push(v);
            }
            Op::AddConst(c) | Op::SubConst(c) | Op::MulConst(c) | Op::DivConst(c) | Op::ModConst(c) => {
                let a = pop(&mut current.stack);
                let v = match instr.op {
                    Op::AddConst(_) => a + c,
                    Op::SubConst(_) => a - c,
                    Op::MulConst(_) => a * c,
                    Op::DivConst(_) => a / c,
                    Op::ModConst(_) => crate::kaze::builtins::floor_mod(a, c),
                    _ => unreachable!(),
                };
                current.stack.push(v);
            }
            Op::Neg => {
                let v = pop(&mut current.stack);
                current.stack.push(-v);
            }
            Op::Not => {
                let v = pop(&mut current.stack);
                current.stack.push(if v == 0.0 { 1.0 } else { 0.0 });
            }
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                let b = pop(&mut current.stack);
                let a = pop(&mut current.stack);
                let c = match instr.op {
                    Op::Eq => a == b,
                    Op::Ne => a != b,
                    Op::Lt => a < b,
                    Op::Le => a <= b,
                    Op::Gt => a > b,
                    Op::Ge => a >= b,
                    _ => unreachable!(),
                };
                current.stack.push(if c { 1.0 } else { 0.0 });
            }
            Op::Jump(target) => {
                current.ip = target;
            }
            Op::JumpIfFalse(target) => {
                let v = pop(&mut current.stack);
                if v == 0.0 {
                    current.ip = target;
                }
            }
            Op::JumpIfTrue(target) => {
                let v = pop(&mut current.stack);
                if v != 0.0 {
                    current.ip = target;
                }
            }
            Op::Pop => {
                current.stack.pop();
            }
            Op::Builtin { func: b, argc } => {
                use crate::kaze::builtins::Builtin;
                let v = match b {
                    Builtin::Plot => {
                        let a = pop(&mut current.stack);
                        let bb = pop(&mut current.stack);
                        let g = pop(&mut current.stack);
                        let r = pop(&mut current.stack);
                        let y = pop(&mut current.stack);
                        let x = pop(&mut current.stack);
                        canvas.plot(x, y, r, g, bb, a);
                        0.0
                    }
                    Builtin::Clear => {
                        let a = pop(&mut current.stack);
                        let bb = pop(&mut current.stack);
                        let g = pop(&mut current.stack);
                        let r = pop(&mut current.stack);
                        canvas.clear(r, g, bb, a);
                        0.0
                    }
                    Builtin::Fbm2 => {
                        let oct = pop(&mut current.stack);
                        let y = pop(&mut current.stack);
                        let x = pop(&mut current.stack);
                        crate::kaze::builtins::fbm2(x, y, oct)
                    }
                    Builtin::Smoothstep => {
                        let x = pop(&mut current.stack);
                        let e1 = pop(&mut current.stack);
                        let e0 = pop(&mut current.stack);
                        crate::kaze::builtins::smoothstep_f(e0, e1, x)
                    }
                    _ => {
                        let mut args = [0f32; 9];
                        for slot in args.iter_mut().take(argc).rev() {
                            *slot = pop(&mut current.stack);
                        }
                        call_canvas(b, &args[..argc], canvas, background)
                    }
                };
                current.stack.push(v);
            }
            Op::Tex { tex, channel } => {
                let v = pop(&mut current.stack);
                let u = pop(&mut current.stack);
                let val = textures.get(tex).map(|tx| tx.sample(u, v, channel)).unwrap_or(0.0);
                current.stack.push(val);
            }
            Op::TexDim { tex, width } => {
                let val =
                    textures.get(tex).map(|tx| if width { tx.width as f32 } else { tx.height as f32 }).unwrap_or(0.0);
                current.stack.push(val);
            }
            Op::Param { index } => {
                let val = params.get(index).copied().unwrap_or(0.0);
                current.stack.push(val);
            }
            Op::IncJumpIfLt { slot, end_slot, target } => {
                if slot >= current.locals.len() || end_slot >= current.locals.len() {
                    return Err(rt(file, &instr, "invalid local slot"));
                }
                let v = current.locals[slot] + 1.0;
                current.locals[slot] = v;
                if v < current.locals[end_slot] {
                    current.ip = target;
                }
            }
            Op::Call { func: callee, argc } => {
                if call_stack.len() + 1 >= MAX_CALL_DEPTH {
                    return Err(rt(file, &instr, format!("call depth exceeds {MAX_CALL_DEPTH}")));
                }
                let target = &program.functions[callee];
                if argc != target.arity {
                    return Err(rt(file, &instr, format!("internal: arity mismatch calling '{}'", target.name)));
                }
                let mut args = [0f32; 64];
                for slot in args.iter_mut().take(argc).rev() {
                    *slot = pop(&mut current.stack);
                }
                let mut locals = vec![0.0f32; target.nlocals];
                for (i, v) in args.iter().take(argc).enumerate() {
                    if i < locals.len() {
                        locals[i] = *v;
                    }
                }
                let parent = std::mem::replace(
                    &mut current,
                    Frame { func: callee, ip: 0, locals, stack: Vec::with_capacity(16) },
                );
                call_stack.push(parent);
            }
            Op::Return => {
                let v = current.stack.pop().unwrap_or(0.0);
                if let Some(mut parent) = call_stack.pop() {
                    parent.stack.push(v);
                    current = parent;
                } else {
                    break;
                }
            }
        }
    }
    Ok(())
}
