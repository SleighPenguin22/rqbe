use crate::{
    StringKey,
    il::{self, ILBlockData, ILFunction, ILFunctionData, ILModule, ILTemp, ILType},
};

/// ensure a function has only one occurence of the `ret` instruction,
///
/// When a function has more than one `ret` instructions,
///
///
/// every exisiting `ret` gets replaced with an assignment to a temporary like
/// `%.opt.normret.res` and a `jmp` to `@.opt.normret.retblock`
///
/// this retblock simply contains `ret %.opt.normret.res`
///
/// This pass is performed before SSAification and typechecking as to simplify its
/// implementation
pub struct NormalizeReturns;

pub struct PreSSAFunctionPasses {
    pre_ssa: Vec<Box<dyn PreSSAFunctionPass>>,
}

impl PreSSAFunctionPasses {
    pub fn new() -> Self {
        Self {
            pre_ssa: vec![Box::new(NormalizeReturns)],
        }
    }
    pub fn add_pre_ssa_pass(&mut self, pass: Box<dyn PreSSAFunctionPass>) {
        self.pre_ssa.push(pass);
    }
    pub fn run(self, module: &mut ILModule) {
        let mut s = self;
        for (f, fdata) in module.ctx_mut().functions.items_mut() {
            for pre in &mut s.pre_ssa {
                while PreSSAFunctionPass::walk_function(pre.as_mut(), f, fdata) {}
            }
        }
    }
}

pub trait FunctionPass {
    fn is_pre_ssa(&self) -> bool;
    fn walk_function(&mut self, func_id: ILFunction, func: &mut ILFunctionData) -> bool;
}

pub trait PreSSAFunctionPass: FunctionPass {
    fn walk_function(&mut self, func_id: ILFunction, func: &mut ILFunctionData) -> bool {
        <Self as FunctionPass>::walk_function(self, func_id, func)
    }
}

impl NormalizeReturns {
    const SYNTHESIZED_TEMP_NAME: &str = "t.result";
    const SYNTHESIZED_BLOCK_NAME: &str = "l.return";
    fn synthesized_temp(&self, func: ILFunction) -> ILTemp {
        ILTemp::NonSSA(crate::intern::intern_str(Self::SYNTHESIZED_TEMP_NAME))
    }
    fn synthesized_label(&self, func: ILFunction) -> StringKey {
        crate::intern::intern_str(Self::SYNTHESIZED_BLOCK_NAME)
    }
    fn count_return_intrs(&self, func: &ILFunctionData) -> u32 {
        let mut count = 0;
        for b in &func.blocks {
            count += match b.terminator {
                il::ILTerminator::Return | il::ILTerminator::ReturnVal(_) => 1,
                _ => 0,
            }
        }
        count
    }

    fn synthesize_retblock(&self, func_id: ILFunction, func: &mut ILFunctionData) {
        let block = ILBlockData {
            label: self.synthesized_label(func_id),
            phis: vec![],
            items: vec![],
            terminator: il::ILTerminator::ReturnVal(il::ILOperand::Temp(
                self.synthesized_temp(func_id),
            )),
        };
        let entry_label = func.entry_block().label;
        func.blocks.push(block);
        il::ILFunctionData::sort_blocks_by_label(&mut func.blocks);
        let entry_idx = ILFunctionData::find_block_idx(entry_label, &func.blocks)
            .expect("entry block disappeared...");
        func.entry_idx = entry_idx as u32;
    }

    fn convert_ret_to_assign_and_jmp(
        &self,
        func: ILFunction,
        func_ret_base: ILType,
        block: &mut ILBlockData,
    ) {
        match &mut block.terminator {
            il::ILTerminator::Return => {
                block.terminator = il::ILTerminator::Jmp(self.synthesized_label(func));
            }
            il::ILTerminator::ReturnVal(val) => {
                block.items.push(il::ILBlockItem::AssignInstr(
                    self.synthesized_temp(func),
                    func_ret_base,
                    il::ILInstruction::Copy(*val),
                ));
                block.terminator = il::ILTerminator::Jmp(self.synthesized_label(func));
            }
            il::ILTerminator::Halt
            | il::ILTerminator::Jmp(_)
            | il::ILTerminator::Jnz(..)
            | il::ILTerminator::FallThrough => {}
        }
    }
}

impl FunctionPass for NormalizeReturns {
    fn is_pre_ssa(&self) -> bool {
        true
    }
    fn walk_function(&mut self, func_id: ILFunction, func: &mut ILFunctionData) -> bool {
        if self.count_return_intrs(func) < 2 {
            return false;
        }
        let func_ret_base = func.signature.returns.base();
        let entry = &mut func.blocks[func.entry_idx as usize];
        entry.items.insert(
            0,
            il::ILBlockItem::AssignInstr(
                self.synthesized_temp(func_id),
                func_ret_base,
                il::ILInstruction::Copy(il::ILOperand::ConstInt(0)),
            ),
        );
        for b in &mut func.blocks {
            self.convert_ret_to_assign_and_jmp(func_id, func_ret_base, b);
        }
        self.synthesize_retblock(func_id, func);

        return false;
    }
}

impl PreSSAFunctionPass for NormalizeReturns {}

pub fn normalize_returns(module: &mut ILModule) {
    let mut n = NormalizeReturns;
    for (f, fdata) in module.ctx_mut().functions.items_mut() {
        FunctionPass::walk_function(&mut n, f, fdata);
    }
}
