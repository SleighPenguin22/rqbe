use std::sync::atomic::AtomicU32;

use keyvec::internkey;

use crate::il;
use crate::il::preprocessed::VirtualRegister;
use crate::intern;
use crate::typecheck;

pub struct AssemblyOutput {
    buffer: String,
}
impl AssemblyOutput {
    pub fn new() -> Self {
        Self {
            buffer: String::new(),
        }
    }
    pub fn emit_line(&mut self, line: &str) {
        if self.buffer.ends_with("\n") || line.starts_with("\n") {
            self.buffer.push_str(&line);
        } else {
            self.buffer += "\n";
            self.buffer.push_str(&line);
        }
    }
}

pub trait RegisterLike: Sized {
    fn is_stack(&self) -> bool;
    fn is_register(&self) -> bool;
}

pub trait LinuxSystemVABI {
    type RegisterLike: RegisterLike;
    fn is_callee_saved(&self, reg: &Self::RegisterLike) -> bool;
    fn is_caller_saved(&self, reg: &Self::RegisterLike) -> bool;

    fn integer_arg_registers(&self) -> &[Self::RegisterLike];
    fn float_arg_registers(&self) -> &[Self::RegisterLike];

    /// lower a single statement
    fn emit_assign(
        &mut self,
        assembly: &mut AssemblyOutput,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
        assignee: VirtualRegister,
        instr: il::preprocessed::Instruction,
        stack_offset_bytes: &mut u32,
    );
}

mod arm64;
