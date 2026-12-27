pub mod batch;
pub mod builtins;
pub mod compile;
pub mod lexer;
pub mod parser;
pub mod vm;

use crate::canvas::Canvas;
use crate::kaze::builtins::Builtin;
use crate::wallpaper::Background;

pub use builtins::Texture;
pub use builtins::{fbm2, hash1, hash2, noise1, noise2};

#[derive(Debug, Clone)]
pub struct KazeError {
    pub file: String,
    pub line: u32,
    pub col: u32,
    pub message: String,
}

impl std::fmt::Display for KazeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}:{}: {}", self.file, self.line, self.col, self.message)
    }
}

impl std::error::Error for KazeError {}

#[derive(Debug, Clone, Copy)]
pub enum Op {
    Const(f32),
    Load(usize),
    Store(usize),
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    AddConst(f32),
    SubConst(f32),
    MulConst(f32),
    DivConst(f32),
    ModConst(f32),
    Neg,
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Jump(usize),
    JumpIfFalse(usize),
    JumpIfTrue(usize),
    IncJumpIfLt {
        slot: usize,
        end_slot: usize,
        target: usize,
    },
    /// `Load(slot)` at the head of a loop that `batch` can run; `inc` is its `IncJumpIfLt`,
    /// `index` its place in `Function::loops`.
    LoopStart {
        slot: usize,
        end_slot: usize,
        inc: usize,
        index: usize,
    },
    Call {
        func: usize,
        argc: usize,
    },
    Builtin {
        func: Builtin,
        argc: usize,
    },
    Tex {
        tex: usize,
        channel: usize,
    },
    TexDim {
        tex: usize,
        width: bool,
    },
    Param {
        index: usize,
    },
    Return,
    Pop,
}

#[derive(Debug, Clone, Copy)]
pub struct Instr {
    pub op: Op,
    pub line: u32,
    pub col: u32,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub name: String,
    pub arity: usize,
    pub nlocals: usize,
    pub code: Vec<Instr>,
    pub loops: Vec<batch::Loop>,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub file: String,
    pub functions: Vec<Function>,
    pub entry: usize,
}

impl Program {
    pub fn compile(
        source: &str,
        file: &str,
        texture_names: &[String],
        param_names: &[String],
    ) -> Result<Program, KazeError> {
        compile::compile(source, file, texture_names, param_names)
    }

    pub fn run(
        &self,
        canvas: &mut Canvas,
        t: f32,
        background: Option<&Background>,
        textures: &[Texture],
        params: &[f32],
        max_steps: u64,
    ) -> Result<(), KazeError> {
        vm::execute(self, canvas, t, background, textures, params, max_steps)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn run_frame(
        &self,
        width: u32,
        height: u32,
        t: f32,
        background: Option<&Background>,
        textures: &[Texture],
        params: &[f32],
        max_steps: u64,
    ) -> Result<Canvas, KazeError> {
        let mut canvas = Canvas::new(width, height);
        self.run(&mut canvas, t, background, textures, params, max_steps)?;
        Ok(canvas)
    }
}
