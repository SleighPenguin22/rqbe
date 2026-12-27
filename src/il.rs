use std::collections::HashMap;

use arbitrary::Arbitrary;
use keyvec::{KeySet, KeyVec, internkey};

mod fuzz;

use crate::StringKey;

internkey!(ILGlobal);

internkey!(ILFunction);

internkey!(ILDataLayoutKey);

internkey!(SSATemporary);

#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug)]
pub struct ILBlockIdentifier(pub ILFunction, pub StringKey);

impl ILBlockIdentifier {
    pub const fn func(self) -> ILFunction {
        self.0
    }
    pub const fn label(self) -> StringKey {
        self.1
    }
}

#[derive(Debug)]
pub struct ILModuleContext {
    pub(crate) globals: KeySet<StringKey, ILDataDefinition>,
    pub(crate) functions: KeyVec<ILFunction, ILFunctionData>,
    pub(crate) layouts: KeySet<ILDataLayoutKey, ILDataLayout>,
    pub(crate) layout_names: HashMap<StringKey, ILDataLayoutKey>,
}

impl ILModuleContext {
    pub fn with_capacity(n: usize) -> Self {
        Self {
            globals: KeySet::with_capacity(n),
            functions: KeyVec::with_capacity(n),
            layouts: KeySet::with_capacity(n),
            layout_names: HashMap::with_capacity(n),
        }
    }
    pub fn functions(&self) -> &KeyVec<ILFunction, ILFunctionData> {
        &self.functions
    }
    pub fn get_function(&self, function: ILFunction) -> &ILFunctionData {
        &self.functions[function]
    }
    pub fn globals(&self) -> &KeySet<StringKey, ILDataDefinition> {
        &self.globals
    }
    pub fn get_global(&self, global: StringKey) -> &ILDataDefinition {
        &self.globals[global]
    }
    pub fn find_function(&self, funcname: StringKey) -> Option<&ILFunctionData> {
        self.functions.values().find(|f| f.name == funcname)
    }
    pub fn function_entry_block(&self, function: ILFunction) -> &ILBlockData {
        self.functions[function].entry_block()
    }
    pub fn function_entry_block_mut(&mut self, function: ILFunction) -> &ILBlockData {
        self.functions[function].entry_block_mut()
    }

    pub fn layout_name_as_aggregate_type(&mut self, layout: StringKey) -> ILType {
        ILType::Aggregate(layout)
    }

    pub(crate) fn get_func_name(&self, func: ILFunction) -> StringKey {
        self.functions[func].name
    }
}
#[derive(Debug)]
pub struct ILModule {
    pub(crate) ctx: ILModuleContext,
}

impl ILModule {
    pub fn iter_blocks<'f>(
        &self,
        func_id: ILFunction,
        func: &'f ILFunctionData,
    ) -> impl Iterator<Item = (ILBlockIdentifier, &'f ILBlockData)> {
        func.blocks
            .iter()
            .map(move |v| (ILBlockIdentifier(func_id, v.label), v))
    }
    pub fn entry_block_of_func(&self, f: ILFunction) -> &ILBlockData {
        &self.ctx.functions[f].blocks[0]
    }
    pub fn get_func_name(&self, f: ILFunction) -> StringKey {
        self.ctx.functions[f].name
    }

    pub fn ctx(&self) -> &ILModuleContext {
        &self.ctx
    }

    pub fn get_block_mut(&mut self, block_identifier: ILBlockIdentifier) -> &mut ILBlockData {
        let ILBlockIdentifier(func_id, string_key) = block_identifier;
        self.ctx.functions[func_id].find_block_mut(string_key)
    }
    pub fn get_block(&self, block: ILBlockIdentifier) -> &ILBlockData {
        let ILBlockIdentifier(func_id, string_key) = block;
        self.ctx.functions[func_id].find_block(string_key)
    }

    pub(crate) fn entry_block_identifier_of_func(&self, f: ILFunction) -> ILBlockIdentifier {
        let data = &self.functions()[f];
        let label = data.entry_block().label;
        ILBlockIdentifier(f, label)
    }

    pub(crate) fn iter_block_labels(
        &self,
        f: ILFunction,
    ) -> impl Iterator<Item = ILBlockIdentifier> {
        self.ctx.functions[f]
            .blocks
            .iter()
            .map(move |b| ILBlockIdentifier(f, b.label))
    }

    pub(crate) fn size_bytes_of_type(&self, typ: ILType) -> u32 {
        match typ {
            ILType::I8 => 1,
            ILType::I16 => 2,
            ILType::I32 | ILType::F32 => 4,
            ILType::I64 | ILType::F64 => 8,
            ILType::Zero => 0,
            ILType::Aggregate(layout_name) => {
                self.size_of_layout(self.ctx.layout_names[&layout_name])
            }
        }
    }

    pub(crate) fn size_of_global(&self, glob: &ILDataDefinition) -> u32 {
        self.size_of_layout(glob.layout)
    }

    fn size_of_layout(&self, layout: ILDataLayoutKey) -> u32 {
        let layout = &self.ctx.layouts[layout];
        layout
            .field_declarations
            .iter()
            .map(|&decl| self.size_bytes_of_type(decl))
            .sum()
    }

    pub(crate) fn ctx_mut(&mut self) -> &mut ILModuleContext {
        &mut self.ctx
    }
}

impl ILModule {
    pub fn functions(&self) -> &KeyVec<ILFunction, ILFunctionData> {
        &self.ctx.functions
    }
    pub fn get_function(&self, function: ILFunction) -> &ILFunctionData {
        self.ctx.functions.get(function).unwrap()
    }
    pub fn globals(&self) -> &KeySet<StringKey, ILDataDefinition> {
        &self.ctx.globals
    }
    pub fn get_global(&self, global: StringKey) -> &ILDataDefinition {
        &self.ctx.globals[global]
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILGlobalSymbolData {
    Global(StringKey),
    Func(ILFunction),
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILBlockData {
    /// The label of the block.
    ///
    /// Automatically generated labels have a name in the format of `BB<N>`, where N is an
    /// integer unique to this block, user defined labels are predixed with `BB<N>.`, like
    /// `BB3.mylabel`, N is once again a unique label.
    pub label: StringKey,
    // we keep these as Vec<T>'s instead of Box<[T]>'s
    // since they might mutate during optimizations
    pub phis: Vec<ILPhiNode>,
    pub items: Vec<ILBlockItem>,

    pub terminator: ILTerminator,
}

impl ILBlockData {
    /// Merge two blocks `(a, b)` into one.
    ///
    /// The following must hold:
    /// `a` must have `b` as its only successor.
    /// `b` msut have `a` as its only predecessor.
    /// i.e. the CFG must look like:
    ///```ignore
    ///  \|/
    ///   a
    ///   |
    ///   b
    ///  /|\
    /// ```
    /// The resulting CFG will now look like
    /// ```ignore
    /// \|/
    /// a>b
    /// /|\
    /// ```
    /// where `a>b` represents the merged blocks
    ///
    /// more specifically, `a>b` looks as follows:
    /// ```text
    /// a>b := {
    ///   label: a.label,
    ///   phis: a.phis ++ b.phis,
    ///   items: a.items ++ b.items,
    ///   terminator: b.terminator
    /// }```
    fn merge_linear_control_flow(&mut self, new: Self) -> Option<()> {
        if self.terminator != ILTerminator::Jmp(new.label) {
            return None;
        }

        self.phis.extend(new.phis);
        self.items.extend(new.items);
        self.terminator = new.terminator;
        Some(())
    }
    /// Move the first item in `other` to right after the last item of `self`
    /// (before `self`'s terminator)
    fn move_item_upwards(&mut self, other: &mut Self) -> Option<()> {
        let popped = other.items.try_remove(0)?;
        self.items.push(popped);
        Some(())
    }
}
#[derive(Default, Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILTerminator {
    Halt,
    Jmp(StringKey),
    Jnz(ILOperand, StringKey, StringKey),
    Return,
    ReturnVal(ILOperand),
    #[default]
    FallThrough,
}
impl ILTerminator {}

impl ILInstruction {
    fn imm_i64(n: u64) -> ILInstruction {
        ILInstruction::Immi64(n)
    }

    fn add(a: ILOperand, b: ILOperand) -> ILInstruction {
        ILInstruction::Binop(BinOp::Add, a, b)
    }

    fn cmp_z(as_typ: ILType, val: ILOperand) -> ILInstruction {
        ILInstruction::Cmp(CmpOp::Eq, as_typ, val, ILOperand::ConstInt(0))
    }
}

/// An item within a block, which can be an ILInstr assigning to a temporary,
/// a call or a memory store,
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub enum ILBlockItem {
    Call(ILCall),
    AssignInstr(ILTemp, ILType, ILInstruction),
    Store {
        as_type: ILType,
        value: ILOperand,
        address: ILOperand,
    },
}
impl ILBlockItem {}

// we should maybe intern calls, it could be useful for the fancy kind of optimization
// were you 'specialize' functions which are often called with the same parameters.
//
// using an KeyVec might prove useful to facilitate this?
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILCall {
    pub assignee: Option<(ILTemp, ILType)>,
    pub func: StringKey,
    pub args: Box<[(ILABITyp, ILOperand)]>,
    pub is_variadic: bool,
}

#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub struct ILABITyp {
    pub(crate) base: ILType,
    pub(crate) sign: Option<bool>,
}

impl ILABITyp {
    pub fn signed(base: ILType) -> Self {
        Self {
            base,
            sign: Some(true),
        }
    }
    pub fn unsigned(base: ILType) -> Self {
        Self {
            base,
            sign: Some(false),
        }
    }
    pub fn nonsigned(base: ILType) -> Self {
        Self { base, sign: None }
    }

    pub const fn base(&self) -> ILType {
        self.base
    }
}

/// An instruction that assign to a temporary.
#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone)]
pub enum ILInstruction {
    Load(ILABITyp, ILOperand),
    Immi64(u64),
    Immf64(u64),
    Copy(ILOperand),
    Cmp(CmpOp, ILType, ILOperand, ILOperand),
    Binop(BinOp, ILOperand, ILOperand),
    Unop(UnOp, ILOperand),
}
#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone, Arbitrary)]
pub enum CmpOp {
    Eq,
    Ge,
    Gt,
    Le,
    Lt,
    Ne,
    O,
    Sge,
    Sgt,
    Sle,
    Slt,
    Uge,
    Ugt,
    Ule,
    Ult,
    Uo,
}
impl std::fmt::Display for CmpOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CmpOp::Slt => "slt",
            CmpOp::Ult => "ult",
            CmpOp::Eq => "eq",
            CmpOp::Ge => "ge",
            CmpOp::Gt => "gt",
            CmpOp::Le => "le",
            CmpOp::Lt => "lt",
            CmpOp::Ne => "ne",
            CmpOp::O => "o",
            CmpOp::Sge => "sge",
            CmpOp::Sgt => "sgt",
            CmpOp::Sle => "sle",
            CmpOp::Uge => "uge",
            CmpOp::Ugt => "ugt",
            CmpOp::Ule => "ule",
            CmpOp::Uo => "uo",
        }
        .fmt(f)
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone, Arbitrary)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Rem,
    Div,
    And,
    Or,
    Sar,
    Shl,
    Shr,
    Udiv,
    Urem,
    Xor,
}
impl std::fmt::Display for BinOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BinOp::Add => "add",
            BinOp::Sub => "sub",
            BinOp::Mul => "mul",
            BinOp::Rem => "rem",
            BinOp::Div => "div",
            BinOp::And => "and",
            BinOp::Or => "or",
            BinOp::Sar => "sar",
            BinOp::Shl => "shl",
            BinOp::Shr => "shr",
            BinOp::Udiv => "udiv",
            BinOp::Urem => "urem",
            BinOp::Xor => "xor",
        }
        .fmt(f)
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Copy, Clone)]
pub enum UnOp {
    Neg,
    Alloc4,
    Alloc8,
    Alloc16,
    Ext(ILABITyp),
    /// extend an F32 into an F64
    ExtS,
    /// truncate precision of an F64 into an F32
    TruncD,
    /// Itof instructions
    ToFloat(ILABITyp),
    /// stoI instructions
    FromF64(ILABITyp),
    /// dtoI instructions
    FromF32(ILABITyp),
}

// ILValue is proably what we will place in the E-graphs, as they are the subject of
// constant folding etc.
/// A value that can be an operand of an [`ILInstr`]
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILOperand {
    Temp(ILTemp),
    Global(StringKey),
    ConstInt(u64),
    /// an f32's bits stored verbatim to allow eq
    ConstSingle(u32),
    /// an f64's bits stored verbatim to allow eq
    ConstDouble(u64),
}
impl std::fmt::Display for ILOperand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match *self {
            ILOperand::Temp(iltemp) => iltemp.to_string(),
            ILOperand::Global(string_id) => string_id.unintern().into_string(),
            ILOperand::ConstInt(i) => i.to_string(),
            ILOperand::ConstSingle(f) => format!("s_{}", f32::from_bits(f)),
            ILOperand::ConstDouble(d) => format!("d_{}", f64::from_bits(d)),
        };
        write!(f, "{s}")
    }
}

/// A symbol that can be assigned to, which can exist in SSA or non-SSA form.
///
/// Non SSA temporaries are just strings really, but we intern them to save space.
///
/// SSA Temporaries are just integers.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILTemp {
    NonSSA(StringKey),
    SSA(StringKey, u32),
}
impl std::fmt::Display for ILTemp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ILTemp::NonSSA(string_key) => write!(f, "%{}", string_key.unintern()),
            ILTemp::SSA(string_key, num) => write!(f, "%{}.{num}", string_key.unintern()),
        }
    }
}

impl ILTemp {
    pub const fn name(self) -> StringKey {
        match self {
            Self::NonSSA(n) => n,
            Self::SSA(n, _) => n,
        }
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILSignatureData {
    pub(crate) param_types: Box<[ILABITyp]>,

    pub(crate) param_temporaries: Box<[ILTemp]>,
    pub(crate) returns: ILABITyp,
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILPhiNode {
    pub assignee: ILTemp,
    pub typ: ILType,
    pub incoming: Vec<(StringKey, ILOperand)>,
}
impl ILPhiNode {
    pub(crate) fn sort_incoming_by_label(&mut self) {
        self.incoming.sort_by_key(|a| a.0);
    }
}

#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILDataDefinition {
    pub linkage: ILLinkage,
    pub layout: ILDataLayoutKey,
    pub align: Option<usize>,
    pub name: StringKey,
    pub items: Box<[ILDataItem]>,
}
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILDataLayout {
    pub field_declarations: Box<[ILType]>,
    pub layout_kind: ILDataLayoutKind,
}
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILDataLayoutKind {
    /// All items are alligned to their [`ILType`]'s alignment
    Padded,
    /// Items are packed, with no padding or alignment
    Packed,
}
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILDataItem {
    Global(StringKey),
    ConstInt(u64),
    ConstFloat(u32),
    ConstDouble(u64),
    ConstString { interned: StringKey },
    Zeroed { num_bytes: usize },
}

/// Some Type in the IL
/// These types carry no sign information. [`ILAbiType`] does carry a sign.
///
/// This really only defines the layout of a value.
#[derive(Debug, Hash, PartialEq, Eq, Clone, Copy)]
pub enum ILType {
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Zero,
    Aggregate(StringKey),
}

impl ILType {
    pub const fn is_integer(self) -> bool {
        matches!(self, ILType::I8 | ILType::I16 | ILType::I32 | ILType::I64)
    }
    pub const fn is_float(self) -> bool {
        matches!(self, ILType::F32 | ILType::F64)
    }
    pub const fn is_zero(self) -> bool {
        matches!(self, ILType::Zero)
    }
    pub const fn is_aggregate(self) -> bool {
        matches!(self, ILType::Aggregate(_))
    }
}

impl std::fmt::Display for ILType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ILType::I8 => write!(f, "I8"),
            ILType::I16 => write!(f, "I16"),
            ILType::I32 => write!(f, "I32"),
            ILType::I64 => write!(f, "I64"),
            ILType::F32 => write!(f, "F32"),
            ILType::F64 => write!(f, "F64"),
            ILType::Zero => write!(f, "Zero"),
            ILType::Aggregate(string_key) => write!(f, "{}", string_key.unintern()),
        }
    }
}

pub(crate) mod attribute {
    #[derive(Debug, Clone, PartialEq, Eq, Hash)]
    pub struct ILAttributes {
        pub(crate) items: Box<[ILAttribute]>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ILAttribute {
        /// This block is called often
        Hot,
        /// This block is not called often and should be placed with other cold blocks
        Cold,
        /// If this block is also marked [`ConstructLoop(n)`], then we should unroll that
        /// loop construct
        HintUnroll,
        /// This set of blocks is part of some looping construct
        ConstructLoop(u8),
        /// This set of blocks is part of some looping construct
        ConstructBranch(u8),
        /// This set of blocks is part of some atomic operation
        ConstructAtomic(u8),

        //function attributes
        /// We should inline the marked function
        InlineHint,
        /// We should always inline the marked function
        InlineAlways,

        /// The marked function produces its output using only the provided arguments,
        /// without accessing global state. It might be a good candidate for inlining
        ComputePure,

        /// This function might write to memory
        MemWrites,

        /// This function might read from memory
        MemReads,

        /// This function should be emitted without a prologue or epilogue, probably
        /// because it was part of some ASM- or QBE-block in the frontend
        ABINaked,

        ABINoMangle,
    }
}

/// A Function in the IR
///
/// Blocks are sorted in order of their label.
#[derive(Debug, Hash, PartialEq, Eq, Clone)]
pub struct ILFunctionData {
    // pub(crate) attributes: ILAttributes,
    pub linkage: ILLinkage,
    pub(crate) signature: ILSignatureData,
    pub(crate) name: StringKey,
    /// Entry block is at index 0
    pub(crate) blocks: Vec<ILBlockData>,
    pub(crate) entry_idx: u32,

    pub(crate) stack_frame_size: u32,
}

impl ILFunctionData {
    pub fn entry_block(&self) -> &ILBlockData {
        &self.blocks[self.entry_idx as usize]
    }
    pub fn entry_block_mut(&mut self) -> &mut ILBlockData {
        &mut self.blocks[self.entry_idx as usize]
    }
    pub(crate) fn find_block_idx(needle: StringKey, haystack: &[ILBlockData]) -> Option<usize> {
        haystack
            .binary_search_by(|probe| probe.label.cmp(&needle))
            .ok()
    }
    pub(crate) fn sort_blocks_by_label(blocks: &mut [ILBlockData]) {
        blocks.sort_by_key(|a| a.label);
    }

    pub(crate) fn find_block(&self, label: StringKey) -> &ILBlockData {
        let idx = Self::find_block_idx(label, &self.blocks).unwrap();
        &self.blocks[idx]
    }
    pub(crate) fn find_block_mut(&mut self, label: StringKey) -> &mut ILBlockData {
        let idx = Self::find_block_idx(label, &self.blocks).unwrap_or_else(|| {
            panic!(
                "could not find label {:?} in {}, blocks are {:?}",
                (label, label.unintern()),
                self.name.unintern(),
                self.blocks
                    .iter()
                    .map(|b| (b.label, b.label.unintern()))
                    .collect::<Vec<_>>()
            )
        });
        &mut self.blocks[idx]
    }
    pub fn convert_fallthrough_to_jumps(&mut self) -> Result<(), ()> {
        for i in 0..(self.blocks.len() - 1) {
            if self.blocks[i].terminator == ILTerminator::FallThrough {
                let next_block = self.blocks.get(i + 1);
                let bnext_label = next_block.ok_or(())?.label;
                self.blocks[i].terminator = ILTerminator::Jmp(bnext_label);
            }
        }

        Ok(())
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Hash, Debug, Arbitrary)]
pub enum ILLinkage {
    #[default]
    Export,
    Thread,
    ExportThread,

    Internal,
}

// pub struct ILSectionLinkage {
//     export: bool,
//     thread_local: bool,
//     section: StringID,
//     section_flags: StringID,
// }
#[macro_use]
pub mod builder;

/// A module in SSA-form where temporaries are replaced by virtual registers.
///
/// This module is where the optimization passes occur.
pub mod lowered {
    #[derive(PartialEq, Eq, Copy, Clone, Hash, PartialOrd, Ord)]
    #[repr(transparent)]
    pub struct VirtualRegister(u32);

    internkey!(impl VirtualRegister, u32);
    impl std::fmt::Debug for VirtualRegister {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            write!(f, "vreg{}", self.0)
        }
    }
    static CURRENT_VREG: AtomicU32 = AtomicU32::new(0);
    impl VirtualRegister {
        pub fn fresh() -> Self {
            fresh_virtual_reg()
        }
    }
    /// generate a fresh virtual register
    fn fresh_virtual_reg() -> VirtualRegister {
        let cur = CURRENT_VREG.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        VirtualRegister(cur)
    }
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub struct VirtualRegisterMetaData {
        pub(crate) purpose: VirtualRegisterPurpose,
        pub(crate) size_bytes: u32,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum VirtualRegisterPurpose {
        /// This virtual regster represents a local variable,
        /// so it should be stored in an ABI-valid way
        /// In the arm64-sysV case, its stack slot should be 16-byte aligned
        LocalVar(StringKey),
        Temporary,
    }
    type RegMeta = IndexMap<VirtualRegister, VirtualRegisterMetaData>;

    type RegMap = BTreeMap<UniqueTemp, VirtualRegister>;

    use std::{
        collections::{BTreeMap, HashMap},
        sync::atomic::AtomicU32,
    };

    use arbitrary::Arbitrary;
    use indexmap::IndexMap;
    use keyvec::{KeyVec, internkey};
    use petgraph::unionfind::UnionFind;

    use crate::{
        StringKey,
        il::{ILABITyp, ILFunction, ILGlobal, ILLinkage, ILType},
        ssaify::ControlFlowGraph,
        typecheck::UniqueTemp,
    };

    pub struct Module {
        pub(crate) functions: KeyVec<ILFunction, FunctionData>,
        globals: KeyVec<ILGlobal, DataDefinition>,
        vreg_types: HashMap<VirtualRegister, ILType>,
        cfg: ControlFlowGraph,
    }
    impl Module {
        fn get_vreg_of(&self, unique: UniqueTemp, regmap: &mut RegMap) -> VirtualRegister {
            *regmap.entry(unique).or_insert_with(fresh_virtual_reg)
        }

        pub fn build_module(
            module: super::ILModule,
            cfg: ControlFlowGraph,
            regmap: &mut RegMap,
        ) -> Self {
            let s = Self {
                functions: KeyVec::new(),
                globals: KeyVec::new(),
                vreg_types: HashMap::new(),
                cfg,
            };
            let mut vreg_meta = IndexMap::new();
            s.build(module, regmap, &mut vreg_meta)
        }

        fn build(
            mut self,
            module: super::ILModule,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> Module {
            for (f, fdata) in module.ctx.functions.items() {
                self.build_func(f, fdata, regmap, vreg_meta);
            }
            println!("regmap {{");
            for (k, v) in regmap {
                println!("  {}.{} : {v:?}", k.name().unintern(), k.number());
            }
            println!("}}");
            self
        }

        fn build_func(
            &mut self,
            f: ILFunction,

            fdata: &super::ILFunctionData,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) {
            let mut params = vec![];
            for (t, p) in fdata
                .signature
                .param_types
                .iter()
                .zip(fdata.signature.param_temporaries.iter())
            {
                let fresh = fresh_virtual_reg();
                let unique = p.as_unique(f).unwrap();
                regmap.insert(unique, fresh);
                params.push((*t, fresh));
            }
            let entry = super::ILBlockIdentifier(f, fdata.entry_block().label);
            let topdown_cfg =
                { crate::visit::DomTreeTopDown::new(&self.cfg, &self.cfg.domtree(entry)) };

            let mut checked_blocks = Vec::with_capacity(fdata.blocks.len());
            for block_id in topdown_cfg.iter() {
                let block_data = fdata.find_block(block_id.label());
                let checked_block = self.build_block(f, block_data, regmap, vreg_meta);
                checked_blocks.push(checked_block);
            }

            let new_fdata = FunctionData {
                linkage: fdata.linkage,
                params,
                name: fdata.name,
                blocks: checked_blocks,
                entry_idx: fdata.entry_idx,
                returns: fdata.signature.returns,
            };
            // we insert the function in the order that they appear in the source
            // [`ILModule`] so the same keys can be used
            let _ = self.functions.push(new_fdata);
        }

        fn build_block(
            &self,
            f: ILFunction,
            b: &super::ILBlockData,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> Block {
            let mut items = Vec::with_capacity(b.items.len());
            for item in &b.items {
                items.push(self.build_item(f, item, regmap, vreg_meta));
            }

            let phis = self.build_phis(f, b, regmap, vreg_meta);
            let terminator = match b.terminator {
                super::ILTerminator::Halt => Terminator::Hlt,
                super::ILTerminator::Jmp(string_key) => Terminator::Jmp(f, string_key),
                super::ILTerminator::Jnz(cond, taken, not_taken) => {
                    let cond = self.build_operand(f, cond, regmap, vreg_meta);
                    Terminator::Jnz(cond, taken, not_taken)
                }
                super::ILTerminator::Return => Terminator::Ret,
                super::ILTerminator::ReturnVal(op) => {
                    let op = self.build_operand(f, op, regmap, vreg_meta);
                    Terminator::RetVal(op)
                }
                super::ILTerminator::FallThrough => unreachable!("block:\n{b:?}"),
            };
            Block {
                label: b.label,
                phis,
                items,
                terminator,
            }
        }

        fn build_phis(
            &self,
            f: ILFunction,
            b: &super::ILBlockData,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> Vec<PhiNode> {
            let mut phis = vec![];
            for p in &b.phis {
                let assignee = fresh_virtual_reg();
                let incoming = p
                    .incoming
                    .iter()
                    .map(|(label, value)| {
                        (*label, self.build_operand(f, *value, regmap, vreg_meta))
                    })
                    .collect();
                phis.push(PhiNode { assignee, incoming })
            }
            phis
        }

        fn build_operand(
            &self,
            f: ILFunction,
            op: super::ILOperand,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> Operand {
            // dbg!(&op);

            match op {
                super::ILOperand::Temp(iltemp) => {
                    let unique = iltemp.as_unique(f).unwrap_or_else(|_| {
                        panic!("unknown temp `{}` of {iltemp:?}", iltemp.name().unintern())
                    });
                    let vreg = self.get_vreg_of(unique, regmap);
                    Operand::Vreg(vreg)
                }
                super::ILOperand::Global(string_key) => Operand::Global(string_key),
                super::ILOperand::ConstInt(n) => Operand::ConstInt(n),
                super::ILOperand::ConstSingle(f) => Operand::ConstFloat(f),
                super::ILOperand::ConstDouble(d) => Operand::ConstDouble(d),
            }
        }

        fn build_item(
            &self,
            f: ILFunction,
            item: &super::ILBlockItem,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> BlockItem {
            match item {
                super::ILBlockItem::Call(ilcall) => BlockItem::Call {
                    func_name: ilcall.func,
                    args: ilcall
                        .args
                        .iter()
                        .map(|(t, a)| (*t, self.build_operand(f, *a, regmap, vreg_meta)))
                        .collect(),
                },
                super::ILBlockItem::AssignInstr(temp_assignee, _iltype, ilinstruction) => {
                    let unique = temp_assignee.as_unique(f).unwrap();
                    let assignee = self.get_vreg_of(unique, regmap);
                    BlockItem::Assign {
                        assignee,
                        instr: self.build_instruction(f, *ilinstruction, regmap, vreg_meta),
                    }
                }
                super::ILBlockItem::Store {
                    as_type,
                    value,
                    address,
                } => BlockItem::Store {
                    value: self.build_operand(f, *value, regmap, vreg_meta),
                    as_typ: *as_type,
                    addr: self.build_operand(f, *address, regmap, vreg_meta),
                },
            }
        }

        pub(crate) fn size_bytes_of_type(&self, typ: ILType) -> u32 {
            todo!()
        }

        fn build_instruction(
            &self,
            f: ILFunction,
            ilinstruction: super::ILInstruction,
            regmap: &mut RegMap,
            vreg_meta: &mut RegMeta,
        ) -> Instruction {
            match ilinstruction {
                super::ILInstruction::Load(typ, op) => {
                    let op = self.build_operand(f, op, regmap, vreg_meta);
                    Instruction::Load(typ, op)
                }
                super::ILInstruction::Immi64(n) => Instruction::Copy(Operand::ConstInt(n)),
                super::ILInstruction::Immf64(f) => Instruction::Copy(Operand::ConstDouble(f)),
                super::ILInstruction::Copy(op) => {
                    let op = self.build_operand(f, op, regmap, vreg_meta);
                    Instruction::Copy(op)
                }
                super::ILInstruction::Cmp(cmp_op, _iltype, lhs, rhs) => {
                    let lhs = self.build_operand(f, lhs, regmap, vreg_meta);
                    let rhs = self.build_operand(f, rhs, regmap, vreg_meta);
                    Instruction::Cmp(cmp_op, lhs, rhs)
                }
                super::ILInstruction::Binop(bin_op, lhs, rhs) => {
                    let lhs = self.build_operand(f, lhs, regmap, vreg_meta);
                    let rhs = self.build_operand(f, rhs, regmap, vreg_meta);
                    Instruction::Binop(bin_op, lhs, rhs)
                }
                super::ILInstruction::Unop(un_op, arg) => {
                    let arg = self.build_operand(f, arg, regmap, vreg_meta);
                    Instruction::UnOp(un_op, arg)
                }
            }
        }

        pub(crate) fn cfg(&self) -> &ControlFlowGraph {
            &self.cfg
        }

        pub(crate) fn entry_block_identifier_of_func(
            &self,
            func: ILFunction,
        ) -> super::ILBlockIdentifier {
            let data = &self.functions[func];
            let label = data.blocks[data.entry_idx as usize].label;
            super::ILBlockIdentifier(func, label)
        }

        pub(crate) fn topdown_traversal_for_func(
            &self,
            func: ILFunction,
        ) -> crate::visit::DomTreeTopDown {
            crate::visit::DomTreeTopDown::new(
                &self.cfg,
                &self.cfg.domtree(self.entry_block_identifier_of_func(func)),
            )
        }
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone)]
    pub struct FunctionData {
        // pub(crate) attributes: ILAttributes,
        pub linkage: ILLinkage,
        pub(crate) params: Vec<(ILABITyp, VirtualRegister)>,
        pub(crate) returns: ILABITyp,
        pub(crate) name: StringKey,
        pub(crate) blocks: Vec<Block>,
        pub(crate) entry_idx: u32,
    }
    impl FunctionData {
        pub(crate) fn get_block(&self, block: super::ILBlockIdentifier) -> &Block {
            self.blocks
                .iter()
                .find(|b| b.label == block.label())
                .unwrap_or_else(|| {
                    panic!(
                        "A block named {} does not exist in function {}",
                        block.label().unintern(),
                        self.name.unintern(),
                    )
                })
        }

        fn do_function_constfold(&self, unionfind: &mut UnionFind<VirtualRegister>) {
            for b in &self.blocks {}
        }
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone)]
    pub struct Block {
        pub label: StringKey,
        // we keep these as Vec<T>'s instead of Box<[T]>'s
        // since they might mutate during optimizations
        pub phis: Vec<PhiNode>,
        pub items: Vec<BlockItem>,

        pub terminator: Terminator,
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone)]
    pub struct PhiNode {
        assignee: VirtualRegister,
        incoming: Vec<(StringKey, Operand)>,
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone)]
    pub enum BlockItem {
        Assign {
            assignee: VirtualRegister,
            instr: Instruction,
        },
        Store {
            value: Operand,
            as_typ: ILType,
            addr: Operand,
        },
        Call {
            func_name: StringKey,
            args: Vec<(ILABITyp, Operand)>,
        },
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
    pub enum Instruction {
        Copy(Operand),
        Load(ILABITyp, Operand),
        /// calculate `(base + (scaled_index * sizeof(typ)) + offset)`
        ///
        /// An array accesses `a[i]` is lowered into `base=a` `offset=0`, `scaled_index=i`
        ///
        /// A member access `s.m` in lowered into `base=&s`, `offset=<offset of member
        /// m>`, `scaled_index=1`
        ///
        /// The result is a pointer (aka the result has type `mem`)
        GetMemberAddr {
            typ: ILABITyp,
            base_addr: Operand,
            index: Operand,
            member_offset: Operand,
        },

        /// deference the address at `base + (index * sizeof(typ))`
        ///
        /// when the index is a constant, this is lowered into
        /// ```asm
        /// load res, [base, <sizeof(typ) * index>]
        /// ```
        ///
        /// otherwise:
        /// ```asm
        /// imm size, <sizeof(typ)>
        /// mul addr, index, size
        /// ldr res, [base, addr]
        /// ```
        LoadIndexed {
            typ: ILABITyp,
            base_addr: Operand,
            index: Operand,
        },
        Cmp(super::CmpOp, Operand, Operand),
        Binop(super::BinOp, Operand, Operand),
        UnOp(super::UnOp, Operand),
    }

    impl Instruction {
        /// calculate the address of `struct.member`
        pub const fn calc_member_addr(
            typ: ILABITyp,
            base_addr: Operand,
            member_offset: Operand,
        ) -> Instruction {
            Instruction::GetMemberAddr {
                typ,
                base_addr,
                index: Operand::ConstInt(0),
                member_offset,
            }
        }
        /// calculate the adress of `structs[index].member`
        pub const fn calc_indexed_member_addr(
            typ: ILABITyp,
            base_addr: Operand,
            index: Operand,
            member_offset: Operand,
        ) -> Instruction {
            Instruction::GetMemberAddr {
                typ,
                base_addr,
                index,
                member_offset,
            }
        }
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
    pub enum Operand {
        Vreg(VirtualRegister),
        Global(StringKey),
        ConstInt(u64),
        ConstFloat(u32),
        ConstDouble(u64),
    }
    impl Operand {
        fn as_vreg(self) -> Option<VirtualRegister> {
            match self {
                Self::Vreg(v) => Some(v),
                _ => None,
            }
        }
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone, Copy)]
    pub enum Terminator {
        Jmp(ILFunction, StringKey),
        Hlt,
        Ret,
        RetVal(Operand),
        Jnz(Operand, StringKey, StringKey),
    }

    #[derive(PartialEq, Eq, Hash, Debug, Clone, Arbitrary)]
    pub struct DataDefinition {}
}
