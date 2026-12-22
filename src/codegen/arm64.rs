#![allow(unused_variables)]
#![allow(dead_code)]

use std::{collections::HashMap, sync::Arc};

use indexmap::IndexMap;
use log::trace;

const LINE_COMMENT_START: &str = "// ";
use crate::{
    StringKey,
    codegen::{AssemblyDebugLevel, AssemblyOutput, CodeGenBackendTrait},
    il::{
        self, BinOp, CmpOp, ILFunction,
        preprocessed::{VirtualRegister, VirtualRegisterMetaData},
    },
    ssaify::ControlFlowGraph,
    target::CompilationTarget,
    visit,
};

impl AssemblyOutput<Arm64Asm> {
    fn emit_comment(&mut self, comment: &str, level: AssemblyDebugLevel) {
        if self.debug_level < level {
            return;
        }
        self.emit_instr(Arm64Asm::DebugLine(crate::intern::intern_str(comment)));
    }

    fn backpatch_stackframe(&mut self, idx: usize, func: ILFunction, offset: u32) {
        match self.buffer.get_mut(idx) {
            Some(instr) => {
                let Arm64Asm::SysVAllocStackFrame {
                    function,
                    stack_frame_size,
                } = instr
                else {
                    panic!("index {idx} is not a stackframe backpatch.")
                };
                if *function == func {
                    *stack_frame_size = Some(offset);
                } else {
                    panic!(
                        "the index {idx} corresponds to function {func:?}, but the function {function:?} was expected here"
                    )
                }
            }
            None => {
                panic!("index {idx} does not exist")
            }
        }
    }
    fn create_stackframe_backpatch(&mut self, func: il::ILFunction) -> usize {
        let idx = self.buffer.len();
        self.emit_instr(Arm64Asm::SysVAllocStackFrame {
            function: func,
            stack_frame_size: None,
        });
        idx
    }
}

use super::LinuxSystemVABI;

pub enum Arm64Asm {
    SysVAllocStackFrame {
        function: ILFunction,
        stack_frame_size: Option<u32>,
    },
    SysVRestoreSP {
        stack_frame_size: u32,
    },
    MovReg {
        dest: Register,
        n: Register,
    },
    Mov64 {
        dest: Register,
        n: u64,
    },
    Mov32 {
        dest: Register,
        n: u32,
    },
    Mov16 {
        dest: Register,
        n: u16,
    },
    Mov8 {
        dest: Register,
        n: u8,
    },
    /// movk \<dest\>, #\<n\>, lsl #\<sham\>
    ///
    /// sham must be 0, 16, 32 or 48 for X registers, 0,16 for W registers
    MovK16Shifted {
        dest: Register,
        n: u16,
        sham: u8,
    },

    StrReg {
        src: Register,
        addr: Register,
    },
    StrRegLitOffset {
        src: Register,
        base: Register,
        ofs: u64,
    },
    StrRegRegOffset {
        src: Register,
        base: Register,
        ofs: Register,
    },

    LoadReg {
        dest: Register,
        addr: Register,
    },
    LoadSymbol {
        dest: Register,
        globsymb: StringKey,
    },

    BinOp {
        op: BinOp,
        dest: Register,
        lhs: Register,
        rhs: Register,
    },
    GlobalLabel(StringKey),
    LocalLabel(StringKey),
    DebugLine(StringKey),
    Cmp(Register, Register),
    Jump(StringKey),
    BranchCC {
        cc: CmpOp,
        taken: StringKey,
        not_taken: StringKey,
    },
    Call(StringKey),
    Ret,

    Cbnz(Register, StringKey),
}

impl std::fmt::Display for Arm64Asm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Arm64Asm::MovReg { dest, n } => {
                write!(f, "mov {dest}, {n}")
            }
            Arm64Asm::Mov64 { dest: reg, n } => {
                let [b3, b2, b1, b0]: [u16; 4] = split_u64_into_quad_le_u16(*n);
                write!(
                    f,
                    "mov {reg}, #{b0}\n\
                    movk {reg}, #{b1}, lsl #16\n\
                    movk {reg}, #{b2}, lsl #32\n\
                    movk {reg}, #{b3}, lsl #48"
                )
            }
            Arm64Asm::Mov32 { dest: reg, n } => {
                let [b1, b0]: [u16; 2] = split_u32_into_pair_le_u16(*n);
                write!(
                    f,
                    "mov {reg}, #{b0}\n\
                    movk {reg}, #{b1}, lsl #16"
                )
            }
            Arm64Asm::Mov16 { dest: reg, n } => {
                write!(f, "mov {reg}, #{n}")
            }
            Arm64Asm::Mov8 { dest: reg, n } => {
                write!(f, "mov {reg}, #{}", n)
            }
            Arm64Asm::StrReg { src, addr } => {
                if addr.is_stack() {
                    write!(f, "str {src}, {addr}")
                } else {
                    write!(f, "str {src}, [{addr}]")
                }
            }
            Arm64Asm::StrRegLitOffset { src, base, ofs } => {
                if let Register::StackOffset(stack_ofs) = base {
                    write!(
                        f,
                        "str {src}, [{}, #{}]",
                        Register::SP,
                        ofs + *stack_ofs as u64
                    )
                } else {
                    write!(f, "str {src}, [{base}, #{ofs}]")
                }
            }
            Arm64Asm::StrRegRegOffset { src, base, ofs } => {
                write!(f, "str {src}, [{base}, {ofs}]")
            }
            Arm64Asm::LoadReg { dest, addr: src } => {
                if src.is_stack() {
                    write!(f, "ldr {dest}, {src}")
                } else {
                    write!(f, "ldr {dest}, [{src}]")
                }
            }
            Arm64Asm::LoadSymbol { dest, globsymb } => {
                write!(f, "ldr {dest}, ={}", globsymb.unintern())
            }
            Arm64Asm::BinOp { op, dest, lhs, rhs } => {
                let opcode = match op {
                    BinOp::Add => "add",
                    BinOp::Sub => "sub",
                    BinOp::Mul => "mul",
                    BinOp::Rem => todo!(),
                    BinOp::Div => "div",
                    BinOp::And => "and",
                    BinOp::Or => "orr",
                    BinOp::Sar => "asr",
                    BinOp::Shl => "lsl",
                    BinOp::Shr => "lsr",
                    BinOp::Udiv => "udiv",
                    BinOp::Urem => todo!(),
                    BinOp::Xor => "eor",
                };
                write!(f, "{opcode} {dest}, {lhs}, {rhs}")
            }
            Arm64Asm::GlobalLabel(string_key) => {
                write!(f, ".globl {0}\n{0}:", string_key.unintern())
            }
            Arm64Asm::LocalLabel(string_key) => {
                write!(f, "{}:", string_key.unintern())
            }
            Arm64Asm::DebugLine(string_key) => {
                let s = string_key.unintern();
                if s.starts_with(LINE_COMMENT_START) {
                    f.write_str(&s)
                } else {
                    write!(f, "{LINE_COMMENT_START}{s}")
                }
            }
            Arm64Asm::MovK16Shifted { dest, n, sham } => {
                write!(f, "movk {dest}, #{n}, lsl #{sham}")
            }
            Arm64Asm::Cmp(register, register1) => todo!(),
            Arm64Asm::Jump(label) => {
                write!(f, "b {}", label.unintern())
            }
            Arm64Asm::BranchCC {
                cc,
                taken,
                not_taken,
            } => {
                let cc_opcode = match cc {
                    CmpOp::Eq => "b.eq",
                    CmpOp::Ge => "b.ge",
                    CmpOp::Gt => "b.gt",
                    CmpOp::Le => "b.le",
                    CmpOp::Lt => "b.lt",
                    CmpOp::Ne => "b.ne",
                    CmpOp::O => todo!(),
                    CmpOp::Sge => todo!(),
                    CmpOp::Sgt => todo!(),
                    CmpOp::Sle => todo!(),
                    CmpOp::Slt => todo!(),
                    CmpOp::Uge => todo!(),
                    CmpOp::Ugt => todo!(),
                    CmpOp::Ule => todo!(),
                    CmpOp::Ult => todo!(),
                    CmpOp::Uo => todo!(),
                };
                write!(
                    f,
                    "{cc_opcode} {}\nb {}",
                    taken.unintern(),
                    not_taken.unintern()
                )
            }
            Arm64Asm::Call(func_label) => {
                write!(f, "bl {}", func_label.unintern())
            }
            Arm64Asm::Ret => f.write_str("ret"),
            Arm64Asm::Cbnz(cond, label) => {
                write!(f, "cbnz {cond}, {}", label.unintern())
            }
            Arm64Asm::SysVRestoreSP {
                stack_frame_size: offset,
            } => {
                if *offset == 0 {
                    return Ok(());
                }

                write!(f, "add {0}, {0}, {offset}", Register::SP)
            }
            Arm64Asm::SysVAllocStackFrame {
                function,
                stack_frame_size,
            } => match stack_frame_size {
                Some(offset) => {
                    if *offset == 0 {
                        return Ok(());
                    }
                    write!(f, "sub {0}, {0}, {offset}", Register::SP)
                }
                None => panic!("stray backpatch directive for function {function:?}"),
            },
        }
    }
}

struct Arm64RegAlloc {
    integer_regs_used: IndexMap<ILFunction, u8>,
    sse_regs_used: IndexMap<ILFunction, u8>,
}

impl Arm64RegAlloc {
    const INT_REGS: &[Register] = &[
        Register::X(13),
        Register::X(14),
        Register::X(15),
        Register::X(16),
        Register::X(17),
    ];
    const SSE_REGS: &[Register] = &[Register::V(13), Register::V(14)];
    pub fn new() -> Self {
        Self {
            integer_regs_used: IndexMap::new(),
            sse_regs_used: IndexMap::new(),
        }
    }

    fn int_regs_used_in(&mut self, func: ILFunction) -> u8 {
        *self.integer_regs_used.entry(func).or_default()
    }
    fn use_int_reg_in(&mut self, func: ILFunction) {
        *self.integer_regs_used.entry(func).or_default() += 1
    }
    fn sse_regs_used_in(&mut self, func: ILFunction) -> u8 {
        *self.sse_regs_used.entry(func).or_default()
    }
    fn use_sse_reg_in(&mut self, func: ILFunction) {
        *self.sse_regs_used.entry(func).or_default() += 1
    }

    pub fn get_int_reg(&mut self, func: ILFunction, stack_offset_bytes: &mut u32) -> Register {
        let iregs_used = self.int_regs_used_in(func);
        if iregs_used < Self::INT_REGS.len() as u8 {
            let alloc = Self::INT_REGS[iregs_used as usize];
            self.use_int_reg_in(func);
            alloc
        } else {
            let align = stack_offset_bytes.next_multiple_of(16);
            *stack_offset_bytes = align + 8;
            Register::StackOffset(align)
        }
    }
    pub fn get_sse_reg(&mut self, func: ILFunction, stack_offset_bytes: &mut u32) -> Register {
        let fregs_used = self.sse_regs_used_in(func);
        if fregs_used < Self::SSE_REGS.len() as u8 {
            let alloc = Self::SSE_REGS[fregs_used as usize];
            self.use_sse_reg_in(func);
            alloc
        } else {
            let align = stack_offset_bytes.next_multiple_of(16);
            *stack_offset_bytes = align + 8;
            Register::StackOffset(align)
        }
    }
}

pub struct Arm64 {
    /// Map virtual registers to actual ones.
    ///
    /// Currently, this only maps to [`Register::StackOffset`]'s.
    /// In a future update however, a register allocation pass will move (most of the)
    /// stack slots to physical registers.
    regmap: IndexMap<VirtualRegister, Register>,
    /// We keep the target here, perhaps we can extract some useful SIMD related facts
    /// from the underlying type or something idk, it's not used at the moment.
    target: Arc<crate::target::CompilationTarget>,
    vreg_metadata: HashMap<VirtualRegister, VirtualRegisterMetaData>,
    regalloc: Arm64RegAlloc,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Register {
    X(u8),
    V(u8),
    StackOffset(u32),
}

impl std::fmt::Debug for Register {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Register::X(n) => write!(f, "X{n}"),
            Register::V(n) => write!(f, "V{n}"),
            Register::StackOffset(n) => write!(f, "SP+{n}"),
        }
    }
}
/// convert a `u64` into little endian, then split it into four little-endian `u16`'s
/// on little-endian architectures using the produces `u16`'s is just a transmuted read,
/// on big-endian this performs a whole bunch of swaps
fn split_u64_into_quad_le_u16(n: u64) -> [u16; 4] {
    let [b3, b2, b1, b0]: [u16; 4] = unsafe { std::mem::transmute(n.to_le()) };
    [
        u16::from_le(b3),
        u16::from_le(b2),
        u16::from_le(b1),
        u16::from_le(b0),
    ]
}
/// convert a `u32` into little endian, then split it into two little-endian `u16`'s
/// on little-endian architectures using the produces `u16`'s is just a transmuted read,
/// on big-endian this performs a whole bunch of swaps
fn split_u32_into_pair_le_u16(n: u32) -> [u16; 2] {
    let [b1, b0]: [u16; 2] = unsafe { std::mem::transmute(n.to_le()) };
    [u16::from_le(b1), u16::from_le(b0)]
}

impl std::fmt::Display for Register {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            &Self::SP => write!(f, "sp"),
            &Self::LR => write!(f, "lr"),
            &Self::FP => write!(f, "fp"),
            Register::X(n) => write!(f, "x{n}"),
            Register::V(n) => write!(f, "v{n}"),
            Register::StackOffset(n) => write!(f, "[sp, #{n}]"),
        }
    }
}

impl Register {
    // register aliases
    const FP: Register = Self::X(29);
    const LR: Register = Self::X(30);
    const SP: Register = Self::X(31);

    fn is_stack(&self) -> bool {
        if let Register::StackOffset(_) = self {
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
        Register::is_stack(&self)
    }
}

impl LinuxSystemVABI for Arm64 {
    type RegisterLike = Register;
    fn integer_parameter_registers(&self) -> &[Self::RegisterLike] {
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
    fn sse_parameter_registers(&self) -> &[Self::RegisterLike] {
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
            &Register::FP => true,
            &Register::SP => true,
            &Register::LR => true,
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

    fn integer_result_registers(&self) -> &[Self::RegisterLike] {
        self.integer_parameter_registers()
    }
    fn sse_result_registers(&self) -> &[Self::RegisterLike] {
        self.sse_parameter_registers()
    }
}
impl Arm64 {
    pub fn new(target: Arc<CompilationTarget>) -> Self {
        Self {
            regmap: IndexMap::new(),
            target,
            vreg_metadata: HashMap::new(),
            regalloc: Arm64RegAlloc::new(),
        }
    }

    /// Mov between two registers, this emits the appropriate loads and stores if `src` or
    /// `dest` are stack slots
    fn generic_mov(
        &self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        src: Register,
        dest: Register,
        temp: Register,
    ) {
        debug_assert!(!temp.is_stack());
        if src == dest {
            // println!("skipping redundant mov");
            return;
        }
        assembly.emit_comment(
            &format!("gmov {dest} <- {src} (via {temp})"),
            AssemblyDebugLevel::TraceModule,
        );
        let temp = self.fix_unstack_load_variable(assembly, src, temp);
        if dest.is_stack() {
            assembly.emit_instr(Arm64Asm::StrReg {
                src: temp,
                addr: dest,
            });
        } else {
            assembly.emit_instr(Arm64Asm::MovReg { dest, n: temp });
        };
        assembly.emit_comment(
            &format!("gmov {dest} <- {src} (via {temp})"),
            AssemblyDebugLevel::TraceModule,
        );
    }

    fn load_effective_address(
        &mut self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        ctx: &il::preprocessed::Module,
        dest: Register,
        typ: il::ILABITyp,
        base_addr: il::preprocessed::Operand,
        index: il::preprocessed::Operand,
        member_offset: il::preprocessed::Operand,
        stack_offset_bytes: &mut u32,
    ) {
        let sizeoftyp = ctx.size_bytes_of_type(typ.base());
        match (base_addr, index, member_offset) {
            (
                il::preprocessed::Operand::ConstInt(base_addr),
                il::preprocessed::Operand::ConstInt(index),
                il::preprocessed::Operand::ConstInt(member_offset),
            ) => {
                todo!();
            }
            (
                il::preprocessed::Operand::Vreg(base),
                il::preprocessed::Operand::ConstInt(index),
                il::preprocessed::Operand::ConstInt(member_offset),
            ) => {
                todo!();
            }
            (
                il::preprocessed::Operand::Vreg(base),
                il::preprocessed::Operand::Vreg(index),
                il::preprocessed::Operand::ConstInt(member_offset),
            ) => {
                todo!();
            }
            (
                il::preprocessed::Operand::Vreg(base),
                il::preprocessed::Operand::Vreg(index),
                il::preprocessed::Operand::Vreg(member_offset),
            ) => {
                todo!();
            }
            (_, _, _) => {
                todo!();
            }
        }
    }
}

impl Arm64 {
    /// The register used to load into for an operand that must be a register
    ///
    /// is clobbered by basically any operation that might access memory so you should
    /// avoid using it
    const TEMP_REG_OPERAND_A: Register = Register::X(9);

    /// The register used to load a second operand into for two operands that must be
    /// registers
    ///
    /// is clobbered by basically any operation that might access memory so you should
    /// avoid using it
    const TEMP_REG_OPERAND_B: Register = Register::X(10);
    /// The register used to store the result of a instruction into for an assignee that
    /// is a stack-slot
    ///
    /// is clobbered by basically any operation that might access memory so you should
    /// avoid using it
    const TEMP_REG_DEST: Register = Register::X(11);

    /// The register used to load immediate values into that are used as operand for
    /// instruction that do not take immediates.
    const TEMP_LITERAL_A: Register = Register::X(12);

    /// Allocate a 16-byte aligned stack slot of size `size_bytes`
    fn alloc_stack_abi(&self, cur_offset: &mut u32, size_bytes: u32) -> Register {
        let slot = self.alloc_stack_abi_helper(cur_offset, size_bytes);
        Register::StackOffset(slot)
    }

    /// emit the narrowest load-immediate instruction for a literal integer `n` onto the
    /// stack
    fn narrowest_stack_mov_imm_int(
        &self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        cur_offset: &mut u32,
        n: u64,
    ) {
        // we can just allocate an 8-byte slot, since the minimum allocated stack slot is
        // 16 bytes anyway
        let dest = self.alloc_stack_abi(cur_offset, 8);
        match n.bit_width() {
            ..=16 => {
                self.load_imm16(assembly, dest, n as u16);
            }
            17..=32 => {
                self.load_imm32(assembly, dest, n as u32);
            }
            33.. => {
                self.load_imm64(assembly, dest, n);
            }
        }
    }

    /// emit the narrowest load-immediate instruction into a specified register for a
    /// literal integer `n`
    fn narrowest_reg_mov_imm_int(
        &self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        dest: Register,
        n: u64,
    ) {
        match n.bit_width() {
            ..=16 => {
                self.load_imm16(assembly, dest, n as u16);
            }
            17..=32 => {
                self.load_imm32(assembly, dest, n as u32);
            }
            33.. => {
                self.load_imm64(assembly, dest, n);
            }
        }
    }

    /// Emit a 16-bit mov of an immediate `n` into `dest`
    fn load_imm16(&self, assembly: &mut AssemblyOutput<Arm64Asm>, dest: Register, n: u16) {
        if dest.is_stack() {
            let temp = Self::TEMP_LITERAL_A;

            assembly.emit_instr(Arm64Asm::Mov16 { dest: temp, n });
            assembly.emit_instr(Arm64Asm::StrReg {
                src: temp,
                addr: dest,
            });
        } else {
            assembly.emit_instr(Arm64Asm::Mov16 { dest, n });
        }
    }

    /// Emit a 32-bit mov of an immediate `n` into `dest`
    fn load_imm32(&self, assembly: &mut AssemblyOutput<Arm64Asm>, dest: Register, n: u32) {
        if dest.is_stack() {
            let temp = Self::TEMP_LITERAL_A;

            assembly.emit_instr(Arm64Asm::Mov32 { dest: temp, n });
            assembly.emit_instr(Arm64Asm::StrReg {
                src: temp,
                addr: dest,
            });
        } else {
            assembly.emit_instr(Arm64Asm::Mov32 { dest, n });
        }
    }
    /// Emit a 64-bit mov of an immediate `n` into `dest`
    fn load_imm64(&self, assembly: &mut AssemblyOutput<Arm64Asm>, dest: Register, n: u64) {
        if dest.is_stack() {
            let temp = Self::TEMP_LITERAL_A;

            assembly.emit_instr(Arm64Asm::Mov64 { dest: temp, n });
            assembly.emit_instr(Arm64Asm::StrReg {
                src: temp,
                addr: dest,
            });
        } else {
            assembly.emit_instr(Arm64Asm::Mov64 { dest, n });
        }
    }

    // fn bnz(
    //     &self,
    //     assembly: &mut AssemblyOutput<Arm64Instruction>,
    //     cond: Register,
    //     taken: StringKey,
    //     not_taken: StringKey,
    // ) {
    //     let cond = self.fix_unstack_variable(assembly, cond, Self::TEMP_REG_OPERAND_A);
    //     let taken = taken.unintern();
    //     let not_taken = not_taken.unintern();
    //     let s = format!("cbnz {cond}, {taken}\nb {not_taken}");
    //     assembly.emit_instr(&s);
    // }

    // /// emit a cmp instruction followed by a branch-if-equal instruction
    // fn beq(
    //     &self,
    //     assembly: &mut AssemblyOutput<Arm64Instruction>,
    //     lhs: Register,
    //     rhs: Register,
    //     taken: StringKey,
    //     not_taken: StringKey,
    // ) {
    //     self.helper_cmp(assembly, lhs, rhs);
    //     let taken = taken.unintern();
    //     let not_taken = not_taken.unintern();
    //     let s = format!("b.eq {taken}\nb {not_taken}",);
    //     assembly.emit_instr(&s);
    // }

    // /// emit a cmp instruction followed by a conditional-set instruction
    // fn cset_inner(
    //     &self,
    //     assembly: &mut AssemblyOutput<Arm64Instruction>,
    //     condition_code_name: &str,
    //     lhs: Register,
    //     rhs: Register,
    //     dest: Register,
    // ) {
    //     self.helper_cmp(assembly, lhs, rhs);
    //     let s = format!("cset {dest}, {condition_code_name}");
    //     assembly.emit_instr(&s);
    // }

    fn emit_reg_copy_instruction(
        &mut self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        dest: Register,
        rhs: il::preprocessed::Operand,
    ) {
        match rhs {
            il::preprocessed::Operand::Vreg(virtual_register) => {
                let src = self.map_vreg(virtual_register);
                self.generic_mov(assembly, src, dest, Self::TEMP_REG_OPERAND_A);
            }
            il::preprocessed::Operand::Global(globsymb) => {
                assembly.emit_instr(Arm64Asm::LoadSymbol { dest, globsymb });
            }
            il::preprocessed::Operand::ConstDouble(constval) => {
                assembly.emit_instr(Arm64Asm::Mov64 { dest, n: constval });
            }
            il::preprocessed::Operand::ConstInt(constval) => {
                self.narrowest_reg_mov_imm_int(assembly, dest, constval);
            }
            il::preprocessed::Operand::ConstFloat(constval) => {
                assembly.emit_instr(Arm64Asm::Mov32 { dest, n: constval });
            }
        }
    }

    fn map_vreg(&mut self, virtual_register: VirtualRegister) -> Register {
        match self.regmap.get(&virtual_register) {
            Some(reg) => *reg,
            None => {
                panic!("no mapped register for vreg {virtual_register:?}")
            }
        }
    }
}

// helpers
impl Arm64 {
    /// lower an operand
    ///
    /// If the operand is a virtual register, allocate it on the stack
    /// and return `Ok(reg)`, where `reg` contains the mapped register
    ///
    /// If the operand is a global, emit an instruction to load the address of the global
    /// symbol into a `reg` and return `Ok(reg)`
    ///
    /// Returns the register that the operand can be read from
    fn emit_operand(
        &mut self,
        func: il::ILFunction,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        operand: il::preprocessed::Operand,
        stack_offset_bytes: &mut u32,
    ) -> Register {
        let _ = stack_offset_bytes;
        let _ = operand;
        let _ = assembly;
        match operand {
            il::preprocessed::Operand::Vreg(virtual_register) => {
                self.devirtualize_abi_register(virtual_register, func, stack_offset_bytes, 8)
            }
            il::preprocessed::Operand::Global(_) => {
                self.emit_reg_copy_instruction(assembly, Self::TEMP_REG_OPERAND_A, operand);
                Self::TEMP_REG_OPERAND_A
            }
            il::preprocessed::Operand::ConstDouble(literal) => {
                self.load_imm64(assembly, Self::TEMP_LITERAL_A, literal);
                Self::TEMP_LITERAL_A
            }
            il::preprocessed::Operand::ConstInt(literal) => {
                self.narrowest_reg_mov_imm_int(assembly, Self::TEMP_LITERAL_A, literal);
                Self::TEMP_LITERAL_A
            }
            il::preprocessed::Operand::ConstFloat(literal) => {
                self.load_imm32(assembly, Self::TEMP_LITERAL_A, literal);
                Self::TEMP_LITERAL_A
            }
        }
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
    fn fix_unstack_load_variable(
        &self,
        assembly: &mut AssemblyOutput<Arm64Asm>,
        reg: Register,
        fix_reg: Register,
    ) -> Register {
        if reg.is_stack() {
            assembly.emit_instr(Arm64Asm::LoadReg {
                dest: fix_reg,
                addr: reg,
            });
            fix_reg
        } else {
            reg
        }
    }
    /// Emit a `cmp` instruction comparing `lhs` and `rhs`, loading them from stack memory
    /// if necessary
    fn helper_cmp(&self, assembly: &mut AssemblyOutput<Arm64Asm>, lhs: Register, rhs: Register) {
        let lhs = self.fix_unstack_load_variable(assembly, lhs, Self::TEMP_REG_OPERAND_A);
        let rhs = self.fix_unstack_load_variable(assembly, rhs, Self::TEMP_REG_OPERAND_A);
        assembly.emit_instr(Arm64Asm::Cmp(lhs, rhs));
    }

    // fn branch_inner(
    //     &self,
    //     assembly: &mut AssemblyOutput<Arm64Instruction>,
    //     cc_taken: &str,
    //     lhs: Register,
    //     rhs: Register,
    //     taken: StringKey,
    //     not_taken: StringKey,
    // ) {
    //     self.helper_cmp(assembly, lhs, rhs);
    //     let taken = taken.unintern();
    //     let not_taken = not_taken.unintern();
    //     let s = format!("{cc_taken} {taken}\nb {not_taken}",);
    //     assembly.emit_instr(&s);
    // }

    /// Map a virtual register to a physical one, or allocate a stack slot for the
    /// register
    fn devirtualize_abi_register(
        &mut self,
        virtual_register: VirtualRegister,
        func: il::ILFunction,
        stack_offset_bytes: &mut u32,
        size_bytes: u32,
    ) -> Register {
        match self.regmap.get(&virtual_register) {
            Some(reg) => *reg,
            None => {
                let reg = if size_bytes <= 8 {
                    self.regalloc.get_int_reg(func, stack_offset_bytes)
                } else {
                    self.alloc_stack_abi(stack_offset_bytes, size_bytes)
                };
                self.bind_vreg(virtual_register, reg);
                reg
            }
        }
    }

    fn bind_vreg(&mut self, virtual_register: VirtualRegister, reg: Register) {
        self.regmap.insert(virtual_register, reg);
        trace!("binding {virtual_register:?} : {reg}")
    }
}
impl CodeGenBackendTrait for Arm64 {
    type BackendAsm = Arm64Asm;
    fn emit_assign(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: ILFunction,
        ctx: &il::preprocessed::Module,
        assignee: VirtualRegister,
        instr: il::preprocessed::Instruction,
        stack_offset_bytes: &mut u32,
    ) {
        let dest = self.devirtualize_abi_register(assignee, func, stack_offset_bytes, 8);
        match instr {
            il::preprocessed::Instruction::Copy(operand) => {
                self.emit_reg_copy_instruction(assembly, dest, operand);
            }
            il::preprocessed::Instruction::Load(typ, operand) => {
                let operand = self.emit_operand(func, assembly, operand, stack_offset_bytes);
                self.generic_mov(assembly, operand, dest, Self::TEMP_REG_OPERAND_A);
            }
            il::preprocessed::Instruction::Cmp(cmp_op, lhs, rhs) => {
                let cc = match cmp_op {
                    il::CmpOp::Eq => "eq",
                    il::CmpOp::Ne => "ne",
                    _ => todo!(),
                };
                let lhs = self.emit_operand(func, assembly, lhs, stack_offset_bytes);
                let rhs = self.emit_operand(func, assembly, rhs, stack_offset_bytes);
                todo!()
            }
            il::preprocessed::Instruction::Binop(bin_op, lhs, rhs) => {
                let lhs = self.emit_operand(func, assembly, lhs, stack_offset_bytes);

                let rhs = self.emit_operand(func, assembly, rhs, stack_offset_bytes);
                let lhs = self.fix_unstack_load_variable(assembly, lhs, Self::TEMP_REG_OPERAND_A);
                let rhs = self.fix_unstack_load_variable(assembly, rhs, Self::TEMP_REG_OPERAND_B);
                let temp = if dest.is_stack() {
                    Self::TEMP_REG_DEST
                } else {
                    dest
                };
                assembly.emit_instr(Arm64Asm::BinOp {
                    op: bin_op,
                    dest: temp,
                    lhs,
                    rhs,
                });
                self.generic_mov(assembly, temp, dest, temp);
            }
            il::preprocessed::Instruction::UnOp(un_op, operand) => match un_op {
                il::UnOp::Neg => {}
                il::UnOp::Alloc4 => {
                    if let il::preprocessed::Operand::ConstInt(n) = operand {
                        let _offset =
                            self.alloc_stack_aligned_helper(stack_offset_bytes, n as u32, 4);
                    } else {
                        unreachable!("can only alloc4 with literals")
                    }
                }
                il::UnOp::Alloc8 => {
                    if let il::preprocessed::Operand::ConstInt(n) = operand {
                        let _offset =
                            self.alloc_stack_aligned_helper(stack_offset_bytes, n as u32, 8);
                    } else {
                        unreachable!("can only alloc8 with literals")
                    }
                }
                il::UnOp::Alloc16 => {
                    if let il::preprocessed::Operand::ConstInt(n) = operand {
                        let _offset =
                            self.alloc_stack_aligned_helper(stack_offset_bytes, n as u32, 16);
                    } else {
                        unreachable!("can only alloc16 with literals")
                    }
                }
                il::UnOp::Ext(ilabityp) => todo!(),
                il::UnOp::ExtS => todo!(),
                il::UnOp::TruncD => todo!(),
                il::UnOp::ToFloat(ilabityp) => todo!(),
                il::UnOp::FromF64(ilabityp) => todo!(),
                il::UnOp::FromF32(ilabityp) => todo!(),
            },
            il::preprocessed::Instruction::GetMemberAddr {
                typ,
                base_addr,
                index,
                member_offset,
            } => {
                todo!()
            }
            il::preprocessed::Instruction::LoadIndexed {
                typ,
                base_addr,
                index,
            } => todo!(),
        };
        // let dbginfo = format!("\t{assignee:?} (aka {dest}) <- ...");
        // assembly.emit_comment(&dbginfo);
    }

    fn emit_terminator(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: ILFunction,
        ctx: &il::preprocessed::Module,
        terminator: il::preprocessed::Terminator,
        stack_offset_bytes: &mut u32,
    ) {
        let ret_typ = ctx.functions[func].returns;
        match terminator {
            il::preprocessed::Terminator::Jmp(ilfunction, label) => {
                assembly.emit_instr(Arm64Asm::Jump(label));
            }
            il::preprocessed::Terminator::Hlt => {
                let panic_label = crate::intern::intern_str("rQBE.halt.terminate");
                assembly.emit_instr(Arm64Asm::Call(panic_label));
            }
            il::preprocessed::Terminator::Ret => {
                assembly.emit_instr(Arm64Asm::Ret);
            }
            il::preprocessed::Terminator::RetVal(operand) => {
                if ret_typ.base.is_integer() {
                    let ret0 = self.integer_parameter_registers()[0];
                    self.emit_reg_copy_instruction(assembly, ret0, operand);
                } else if ret_typ.base.is_float() {
                    let ret0 = self.sse_parameter_registers()[0];
                    self.emit_reg_copy_instruction(assembly, ret0, operand);
                } else if ret_typ.base.is_zero() {
                    // do nothing
                } else {
                    todo!("MEMORY class return values")
                }
                assembly.emit_instr(Arm64Asm::SysVRestoreSP {
                    stack_frame_size: *stack_offset_bytes,
                });
                assembly.emit_instr(Arm64Asm::Ret);
            }
            il::preprocessed::Terminator::Jnz(operand, taken, not_taken) => {
                let cond = self.emit_operand(func, assembly, operand, stack_offset_bytes);
                let cond_reg =
                    self.fix_unstack_load_variable(assembly, cond, Self::TEMP_REG_OPERAND_A);
                assembly.emit_instr(Arm64Asm::Cbnz(cond_reg, taken));
                assembly.emit_instr(Arm64Asm::Jump(not_taken));
            }
        }
    }
    fn emit_block(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
        block_data: &il::preprocessed::Block,
        stack_offset_bytes: &mut u32,
    ) {
        assembly.emit_instr(Arm64Asm::LocalLabel(block_data.label));

        for item in &block_data.items {
            match item {
                il::preprocessed::BlockItem::Assign { assignee, instr } => {
                    self.emit_assign(assembly, func, ctx, *assignee, *instr, stack_offset_bytes);
                }
                il::preprocessed::BlockItem::Store {
                    value,
                    as_typ,
                    addr,
                } => todo!(),
                il::preprocessed::BlockItem::Call { func_name, args } => todo!(),
            }
        }
        self.emit_terminator(
            assembly,
            func,
            ctx,
            block_data.terminator,
            stack_offset_bytes,
        );
    }

    fn emit_function(
        &mut self,
        assembly: &mut AssemblyOutput<Self::BackendAsm>,
        func: il::ILFunction,
        ctx: &il::preprocessed::Module,
    ) {
        let mut stack_offset_bytes = 0;
        let fdata = &ctx.functions[func];
        match fdata.linkage {
            il::ILLinkage::Export => {
                assembly.emit_instr(Arm64Asm::GlobalLabel(fdata.name));
            }
            il::ILLinkage::Thread => todo!(),
            il::ILLinkage::ExportThread => todo!(),
            il::ILLinkage::Internal => {
                assembly.emit_instr(Arm64Asm::LocalLabel(fdata.name));
            }
        }
        let idx: usize = assembly.create_stackframe_backpatch(func);

        let topdown = ctx.topdown_traversal_for_func(func);
        for b in topdown.iter() {
            let block = fdata.get_block(b);
            self.emit_block(assembly, func, ctx, block, &mut stack_offset_bytes);
        }

        assembly.backpatch_stackframe(idx, func, stack_offset_bytes);
    }
    fn emit_module(
        &mut self,
        module: crate::il::preprocessed::Module,
        debug_level: AssemblyDebugLevel,
    ) -> AssemblyOutput<Arm64Asm> {
        let mut asm = AssemblyOutput::new(debug_level);
        for func in module.functions.keys() {
            self.emit_function(&mut asm, func, &module);
        }
        dbg!(&self.regmap);
        asm
    }
}
