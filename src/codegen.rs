//! This module contains the traits and structs used for code generation.
//!
//! A target architecture implements two traits: [`CodeGenBackend`] and
//! [`LinuxSystemVABI`]. The first trait defines methods for the emission of various
//! QBE-IL-level constructs such as a module, function, block or assignment instruction.
//!
//! The lowering of calls is defined uniquely per backend [`LinuxSystemVABI`], as the ABI
//! defines registers used for argument and results. I currently do not deem it necessary
//! to abstract the emission of function into a trait.
//!
//! A backend (in the current implementation) defines three datatypes to implement these
//! traits:
//! - A `Register`-enum, which defines hardware- and stack registers that can be used as
//!   operands.
//! - An `Assembly`-enum that defines assembly-level instructions that implement
//!   `Display`.
//! - Some kind of struct to hold state and metadata during codegen
//!
//! The `Assembly` enum is used as the associated `CodeGenAsm` type for the
//! [`CodeGenBackend`] trait.

use std::fmt::Display;
use std::sync::Arc;

use crate::il::preprocessed::VirtualRegister;
use crate::il::{self, ILFunction};
use crate::ssaify::ControlFlowGraph;
use crate::target::CompilationTarget;

#[derive(Clone, Copy, PartialEq, PartialOrd, Eq, Ord, Debug, Default, clap::ValueEnum)]
pub enum AssemblyDebugLevel {
    None,
    #[default]
    Info,
    TraceModule,
}

/// A buffer for target-specific assembly.
/// When displaying, comments are emitted only if they satisfy the [`AssemblyDebugLevel`]
/// threshold
pub struct AssemblyOutput<Asm: Display> {
    buffer: Vec<Asm>,
    pub debug_level: AssemblyDebugLevel,
}

impl<Asm: Display> AssemblyOutput<Asm> {
    /// Instantiate a new assembly buffer
    pub fn new(debug_level: AssemblyDebugLevel) -> Self {
        Self {
            buffer: Vec::new(),
            debug_level,
        }
    }
    /// emit an instruction
    pub fn emit_instr(&mut self, instr: Asm) {
        self.buffer.push(instr);
    }

    /// get a view into the underlying buffer
    pub fn buffer(&self) -> &[Asm] {
        &self.buffer
    }
}

impl<Asm: Display> std::fmt::Display for AssemblyOutput<Asm> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for instr in &self.buffer {
            writeln!(f, "{instr}")?;
        }
        Ok(())
    }
}

pub trait RegisterLike: Sized {
    /// Is this register a memory location?
    fn is_stack(&self) -> bool;
    /// Is this register an actual non-memory register?
    fn is_register(&self) -> bool;
}

pub trait LinuxSystemVABI {
    type RegisterLike: RegisterLike;
    /// The callee must restore these registers to their state before the call was
    /// invoked;
    /// Used to hold local variable of the calling function.
    fn is_callee_saved(&self, reg: &Self::RegisterLike) -> bool;
    /// The caller must take care to push these registers onto stack, as the called
    /// function may overwrite them;
    /// Used to hold temporary values during a function call.
    fn is_caller_saved(&self, reg: &Self::RegisterLike) -> bool;

    /// Retrieve an ordered list that INTEGER-class arguments should be placed in.
    fn integer_parameter_registers(&self) -> &[Self::RegisterLike];
    /// Retrieve an ordered list that SSE-class arguments should be placed in.
    fn sse_parameter_registers(&self) -> &[Self::RegisterLike];
    /// Retrieve an ordered list that INTEGER-class return values should be placed in
    fn integer_result_registers(&self) -> &[Self::RegisterLike];
    /// Retrieve an ordered list that SSE-class return values should be placed in
    fn sse_result_registers(&self) -> &[Self::RegisterLike];
}
pub trait LinuxSystemVABIStackFrame {
    fn create_backpatch(&mut self, func: ILFunction) -> usize;
    fn fix_backpatch(&mut self, backpatch_idx: usize, func: ILFunction, offset: u32);
}

pub trait CodeGenBackendTrait {
    type BackendAsm: Display;
    /// Emit instructions for a single assignment operations
    fn emit_assign(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
        assignee: VirtualRegister,
        instr: il::preprocessed::Instruction,
        stack_offset_bytes: &mut u32,
    );
    /// lower a block terminator, which in most cases is some kind of branch
    fn emit_terminator(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
        terminator: il::preprocessed::Terminator,
        stack_offset_bytes: &mut u32,
    );
    /// Emit all instructions within a block, including the declaration of its label
    fn emit_block(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
        block_data: &il::preprocessed::Block,
        stack_offset_bytes: &mut u32,
    );
    /// Emit all blocks within a function
    fn emit_function(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
    );

    /// Emit all items in a module.
    ///
    /// This is currently limited to just its functions
    fn emit_module(
        &mut self,
        module: crate::il::preprocessed::Module,
        debug_level: AssemblyDebugLevel,
    ) -> AssemblyOutput<Self::BackendAsm>;
}

/// A supported backend
///
/// Each variant implements [`CodeGenBackendTrait`]
///
/// [`CodeGenBackendTrait::emit_module`] calls are statically dispatched, as we will
/// probably only have a handful of backend supported.
pub enum CodeGenBackend {
    /// The 64-bit ARM architecture
    Arm64(arm64::Arm64),
}

impl CodeGenBackend {
    /// Let the given backend emit the assembly of a module
    pub fn emit(
        &mut self,
        module: il::preprocessed::Module,
        debug_level: AssemblyDebugLevel,
    ) -> String {
        match self {
            CodeGenBackend::Arm64(arm64) => arm64.emit_module(module, debug_level).to_string(),
        }
    }
}

mod arm64;

#[derive(Default, Debug)]
struct FunctionCodeGenData {
    /// The size of the stack frame, in bytes.
    ///
    /// This is used to generate a `stack_pointer -= stack_frame_size_bytes` instruction
    /// at the start of a function body
    stack_frame_size_bytes: u32,
}

/// Select a backend appropriate for the given target.
pub fn select_backend(
    target: Arc<CompilationTarget>,
) -> Result<CodeGenBackend, Arc<CompilationTarget>> {
    match target.triple().architecture {
        target_lexicon::Architecture::Aarch64(target_lexicon::Aarch64Architecture::Aarch64) => {
            Ok(CodeGenBackend::Arm64(arm64::Arm64::new(target)))
        }
        _ => todo!("target triple {} is not supported", target.triple()),
    }
}
