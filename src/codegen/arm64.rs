use std::{collections::HashMap, sync::Arc};

use petgraph::visit::EdgeFilteredNeighborsDirected;

use crate::{
    StringKey,
    codegen::AssemblyOutput,
    il::{self, ILFunction, ILType, preprocessed::VirtualRegister},
    typecheck,
};

use super::LinuxSystemVABI;

pub struct Arm64 {
    regmap: HashMap<VirtualRegister, Register>,
    target: Arc<crate::target::CompilationTarget>,
    /// (general-purpose, floats)
    used_registers: HashMap<ILFunction, (u8, u8)>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Register {
    X(u8),
    V(u8),
    Sp,
    Fp,
    Lr,
    SpOffset(u32),
}
impl std::fmt::Display for Register {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Register::X(n) => write!(f, "x{n}"),
            Register::V(n) => write!(f, "v{n}"),
            Register::Sp => write!(f, "sp"),
            Register::Fp => write!(f, "fp"),
            Register::Lr => write!(f, "lr"),
            Register::SpOffset(n) => write!(f, "[sp, #{n}]"),
        }
    }
}

impl Register {
    fn is_stack(&self) -> bool {
        if let Register::SpOffset(_) = self {
            true
        } else {
            false
        }
    }
}

impl super::RegisterLike for Register {
    fn is_register(&self) -> bool {
        !self.is_stack()
    }
    fn is_stack(&self) -> bool {
        self.is_stack()
    }
}

impl LinuxSystemVABI for Arm64 {
    type RegisterLike = Register;
    fn integer_arg_registers(&self) -> &[Self::RegisterLike] {
        &[
            Register::X(0),
            Register::X(1),
            Register::X(2),
            Register::X(3),
            Register::X(4),
            Register::X(5),
            Register::X(6),
            Register::X(7),
        ]
    }
    fn float_arg_registers(&self) -> &[Self::RegisterLike] {
        &[
            Register::V(0),
            Register::V(1),
            Register::V(2),
            Register::V(3),
            Register::V(4),
            Register::V(5),
            Register::V(6),
            Register::V(7),
        ]
    }
    fn is_callee_saved(&self, reg: &Self::RegisterLike) -> bool {
        match reg {
            Register::X(19..=28) => true,
            Register::Fp => true,
            Register::Sp => true,
            Register::Lr => true,
            Register::V(8..=15) => true,
            _ => false,
        }
    }
    fn is_caller_saved(&self, reg: &Self::RegisterLike) -> bool {
        match reg {
            Register::X(0..=18) => true,
            Register::V(0..=7) => true,
            Register::V(16..=31) => true,
            _ => false,
        }
    }
    fn emit_assign(
        &mut self,
        assembly: &mut AssemblyOutput,
        func: ILFunction,
        ctx: &il::preprocessed::Module,
        assignee: VirtualRegister,
        instr: il::preprocessed::Instruction,
        stack_offset_bytes: &mut u32,
    ) {
        todo!()
    }
}
impl Arm64 {
    const UNSTACK_TEMP_B: Register = Register::X(21);
    const UNSTACK_TEMP_A: Register = Register::X(20);

    /// Allocate a 16-byte aligned stack slot of size `size_bytes`
    fn alloc_stack_abi(&self, cur_offset: &mut u32, size_bytes: u32) -> Register {
        let slot = self.alloc_stack_abi_helper(cur_offset, size_bytes);
        Register::SpOffset(slot)
    }
    fn alloc_stack(
        &self,
        stack_offset_bytes: &mut u32,
        size_bytes: u32,
        align_bytes: u32,
    ) -> Register {
        let offset = self.alloc_stack_aligned_helper(stack_offset_bytes, size_bytes, align_bytes);
        Register::SpOffset(offset)
    }

    /// emit the narrowest load-immediate instruction for a literal integer `n`
    fn mov_imm_int_alloc_stack(&self, assembly: &mut AssemblyOutput, cur_offset: &mut u32, n: u64) {
        if n.bit_width() < 32 {
            self.regload_imm32(assembly, self.alloc_stack_abi(cur_offset, 4), n as u32);
        } else {
            self.regload_imm64(assembly, self.alloc_stack_abi(cur_offset, 8), n);
        }
    }

    /// Emit a 32-bit mov of an immediate `n` into `dest`
    ///
    /// panics if `dest` is a stack slot
    fn regload_imm32(&self, assembly: &mut AssemblyOutput, dest: Register, n: u32) {
        debug_assert!(!dest.is_stack());
        let s = format!("mov {dest}, #{n}");
        assembly.emit_line(&s);
    }
    /// Emit a 64-bit mov of an immediate `n` into `dest`
    ///
    /// panics if `dest` is a stack slot
    fn regload_imm64(&self, assembly: &mut AssemblyOutput, dest: Register, n: u64) {
        let _ = n;
        let _ = assembly;
        debug_assert!(!dest.is_stack());
        todo!()
    }

    /// emit a cmp instruction followed by a branch-if-equal instruction
    fn beq(
        &self,
        assembly: &mut AssemblyOutput,
        lhs: Register,
        rhs: Register,
        taken: StringKey,
        not_taken: StringKey,
    ) {
        self.branch_inner(assembly, "beq", lhs, rhs, taken, not_taken);
    }
    /// emit a cmp instruction followed by a conditional-set instruction
    fn cset_inner(
        &self,
        assembly: &mut AssemblyOutput,
        condition_code_name: &str,
        lhs: Register,
        rhs: Register,
        dest: Register,
    ) {
        self.helper_cmp(assembly, lhs, rhs);
        let s = format!("cset {dest}, {condition_code_name}");
        assembly.emit_line(&s);
    }
}

// helpers
impl Arm64 {
    /// lower an operand
    ///
    /// If the operand is a virtual register, allocate it to a register or on the stack
    /// and return `Ok(reg)`, where `reg` contains the mapped register
    ///
    /// If the operand is a global, emit an instruction to load the address of the global
    /// symbol into a `reg` and return `Ok(reg)`
    ///
    /// If the operand is a literal, return `Err(s)`, where `s` is the string that must be
    /// inserted as the operand of the instruction
    fn emit_operand(
        &mut self,
        func: il::ILFunction,
        assembly: &mut AssemblyOutput,
        operand: il::preprocessed::Operand,
        stack_offset_bytes: &mut u32,
    ) -> Register {
        let _ = stack_offset_bytes;
        let _ = operand;
        let _ = assembly;
        let _ = func;
        todo!()
    }
    /// get the offset to the start of a slot of size `size_bytes`, which is 16-byte
    /// aligned per the systemV ABI
    fn alloc_stack_abi_helper(&self, stack_offset_bytes: &mut u32, size_bytes: u32) -> u32 {
        self.alloc_stack_aligned_helper(stack_offset_bytes, size_bytes, 16)
    }

    /// get the offset to the start of a slot of size `size_bytes`, which is
    /// `align_bytes`-byte aligned
    fn alloc_stack_aligned_helper(
        &self,
        stack_offset_bytes: &mut u32,
        size_bytes: u32,
        align_bytes: u32,
    ) -> u32 {
        let aligned = stack_offset_bytes.next_multiple_of(align_bytes);
        *stack_offset_bytes = aligned + size_bytes;
        aligned
    }
    /// emit a mov-`reg`-into-`fix_reg` if `reg` is a stack offset
    /// to ensure that `reg` is always a register
    ///
    /// then return the non-stack register, which is `reg` if it wasn't a stack slot to
    /// begin with, otherwise, return `fix_reg`
    fn fix_unstack_variable(
        &self,
        assembly: &mut AssemblyOutput,
        reg: Register,
        fix_reg: Register,
    ) -> Register {
        if reg.is_stack() {
            let fix = format!("ldr {fix_reg}, {reg}");
            assembly.emit_line(&fix);
            fix_reg
        } else {
            reg
        }
    }
    /// Emit a `cmp` instruction comparing `lhs` and `rhs`, loading them from stack memory
    /// if necessary
    fn helper_cmp(&self, assembly: &mut AssemblyOutput, lhs: Register, rhs: Register) {
        let lhs = self.fix_unstack_variable(assembly, lhs, Self::UNSTACK_TEMP_A);
        let rhs = self.fix_unstack_variable(assembly, rhs, Self::UNSTACK_TEMP_B);
        let s = format!("cmp {lhs}, {rhs}");
        assembly.emit_line(&s);
    }
    fn branch_inner(
        &self,
        assembly: &mut AssemblyOutput,
        cc_taken: &str,
        lhs: Register,
        rhs: Register,
        taken: StringKey,
        not_taken: StringKey,
    ) {
        self.helper_cmp(assembly, lhs, rhs);
        let taken = taken.unintern();
        let not_taken = not_taken.unintern();
        let s = format!("{cc_taken} {taken}\nb {not_taken}",);
        assembly.emit_line(&s);
    }

    fn devirtualize_abi_register(
        &mut self,
        virtual_register: VirtualRegister,
        stack_offset_bytes: &mut u32,
        size_bytes: u32,
    ) -> Register {
        let reg = self.alloc_stack_abi(stack_offset_bytes, size_bytes);
        self.regmap.insert(virtual_register, reg);
        reg
    }
    fn devirtualize_register(
        &mut self,
        virtual_register: VirtualRegister,
        stack_offset_bytes: &mut u32,
        size_bytes: u32,
        align_bytes: u32,
    ) -> Register {
        let reg = self.alloc_stack(stack_offset_bytes, size_bytes, align_bytes);
        self.regmap.insert(virtual_register, reg);
        reg
    }
}
