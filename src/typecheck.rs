use std::collections::{BTreeMap, HashMap};

use log::trace;

use crate::{
    StringKey,
    il::{
        ILCall, ILFunction, ILInstruction, ILModule, ILOperand, ILTemp, ILType,
        lowered::VirtualRegister,
    },
    ssaify::ControlFlowGraph,
    target::CompilationTarget,
    visit,
};

#[derive(PartialEq, Eq, PartialOrd, Ord, Clone, Copy, Debug, Hash)]
pub struct UniqueTemp(ILFunction, StringKey, u32);

impl UniqueTemp {
    pub fn new(ilfunction: ILFunction, string_key: StringKey, number: u32) -> Self {
        Self(ilfunction, string_key, number)
    }

    pub const fn func(self) -> ILFunction {
        self.0
    }
    pub const fn name(self) -> StringKey {
        self.1
    }
    pub const fn number(self) -> u32 {
        self.2
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TypeCheckError {
    /// The assignment to a regular temporary is invalid.
    #[error(
        "while typechecking the function `{func_name}`:\n\
        The temporary {unique_temp_name}.{unique_temp_number} \
        is declared with the type {expected}, \
        but a value of type {received} was provided.\
        \n\
        Consider assigning to {unique_temp_name}.{unique_temp_number} \
        an instruction which produces value of type {expected}."
    )]
    InvalidAssignment {
        func_name: Box<str>,
        unique_temp_name: Box<str>,
        unique_temp_number: u32,
        expected: ILType,
        received: ILType,
    },
    #[error(
        "while typechecking the function `{func_name}`:\n\
        The operand {operand} was expected to have the type {expected}, \
        but it has type {received}.\
        \n\
        Consider supplying a value of type {expected}"
    )]
    InvalidOperandType {
        func_name: Box<str>,
        operand: ILOperand,
        expected: ILType,
        received: ILType,
    },
    #[error(
        "while typechecking the function `{func_name}`:\n\
        The temporary {temp} is not in SSA form after SSA-ification\
        \n\
        Typechecking expects all temporaries to be in SSA-form"
    )]
    StrayNonSSATemp { func_name: Box<str>, temp: Box<str> },
    #[error(
        "while typechecking the function `{func_name}`:\n\
        A value of type {expected} was expected, which has size {expected_size}.\
        The supplied value (operand {operand}) uses the global `{received_global}`, \
        which has a size of {received_global_size} bytes.\n"
    )]
    InvalidGlobalUsage {
        func_name: Box<str>,
        operand: ILOperand,
        expected: ILType,
        expected_size: u32,
        received_global: Box<str>,
        received_global_size: u32,
    },
    #[error(
        "while typechecking the function `{func_name}`:\n\
        An integer operand was expected, but the operand `{operand}` was given, \
        which has type {received}.\
        \n\
        Consider supplying a value of type I8, I16, I32 or I64."
    )]
    NonIntegerOperand {
        func_name: Box<str>,
        operand: ILOperand,
        received: ILType,
    },
    /// An assignee was expected to have an integer type, but it has another
    #[error(
        "while typechecking the function `{func_name}`:\n\
        An integer operand was assigned to {unique_temp_name}.{unique_temp_number}, \
        but its declared type is {received}"
    )]
    NonIntegerAssignee {
        func_name: Box<str>,
        unique_temp_name: Box<str>,
        unique_temp_number: u32,
        instr: ILInstruction,
        received: ILType,
    },
    /// A return value was given that does not match the function's return type
    #[error(
        "while typechecking the function `{func_name}`:\n\
        the function `{func_name}` has the return type {expected}, \
        but this return statement returns a value of type {received}.\
        \n\
        Consider returning a value of type {expected}"
    )]
    MismatchedReturnValue {
        func_name: Box<str>,
        expected: ILType,
        received: ILType,
    },
    /// A return value was given for a function that returns [`ILType::Zero`]
    #[error(
        "while typechecking the function `{func_name}`:\n\
        the function `{func_name}` does not return values, \
        but this return statement returns a value of type {received}.\
        \n\
        Consider omitting the value in this return instruction"
    )]
    UnexpectedNonZeroReturnvalue {
        func_name: Box<str>,
        received: ILType,
    },
    /// A value-less return exists in a non-[`ILType::Zero`] function
    #[error(
        "while typechecking the function `{func_name}`:\n\
        the function {func_name} returns values of type {expected}, \
        but this return statement does not provide a value.\
        \n\
        Consider returning a value of type {expected}"
    )]
    UnexpectedZeroReturnvalue {
        func_name: Box<str>,
        expected: ILType,
    },
    #[error(
        "functions called `main` must return an integer type or the `Zero` type, \
        but this definition returns values of type {0}.\
        \n\
        Consider changing the declaration type of `main` to have type `Zero`"
    )]
    InvalidMainReturnType(ILType),

    #[error(
        "functions called `main` must return an integer type or the `Zero` type, \
        but the return-value {operand:?} has type {received}.\
        \n\
        Consider returning a value of type Zero, I8, I16, I32 or I64."
    )]
    InvalidMainReturnValue {
        operand: ILOperand,
        received: ILType,
    },
}
/// The structure that walks the CFG and typechecks all definitions and uses of temps,
/// globals etc
///
/// This structure also performs vreg-mapping since that must otherwise be done in a whole
/// separate pass, call it high-level loop-fusion if you will.
pub struct TypeCheck<'m> {
    ctx: &'m ILModule,
    cfg: &'m ControlFlowGraph,
    binding_types: HashMap<UniqueTemp, ILType>,
    vreg_map: BTreeMap<UniqueTemp, VirtualRegister>,
    target: &'m CompilationTarget,
}
#[derive(Clone, Copy, Debug)]
enum FunctionKind {
    Main,
    Regular,
}

impl<'m> TypeCheck<'m> {
    pub fn new(
        ctx: &'m ILModule,
        cfg: &'m ControlFlowGraph,
        target: &'m CompilationTarget,
    ) -> Self {
        Self {
            ctx,
            binding_types: HashMap::new(),
            vreg_map: BTreeMap::new(),
            cfg,
            target,
        }
    }

    pub fn check_module<'e>(
        &mut self,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        for f in self.ctx.ctx.functions.keys() {
            self.check_function(f, err_sink)?;
        }
        if !err_sink.is_empty() {
            Err(&err_sink[0])
        } else {
            Ok(())
        }
    }

    fn check_function<'e>(
        &mut self,
        func: ILFunction,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_data = &self.ctx.functions()[func];

        let sig = &func_data.signature;
        let sig_returns = self.verify_func_return_type(err_sink, func_data, sig)?;
        dbg!(sig_returns);
        self.check_params(func, sig, err_sink)?;
        let topdown = visit::DomTreeTopDown::new(
            self.cfg,
            &self
                .cfg
                .domtree(self.ctx.entry_block_identifier_of_func(func)),
        );
        for block in topdown.iter() {
            let block = self.ctx.get_block(block);
            for phi in &block.phis {
                let assignee = self.temp_check_ssa(func, phi.assignee, err_sink)?;
                self.bind_temp(assignee, phi.typ);
            }
            for item in &block.items {
                self.check_item_assignees(func, item, err_sink)?;
                self.check_item_operands(func, item, err_sink)?;
            }
            self.check_terminator(func, sig_returns, func_data, block, err_sink)?;
        }
        for block in topdown.iter() {
            let block = self.ctx.get_block(block);
            for phi in &block.phis {
                self.check_phi_operands(func, phi, err_sink)?;
            }
        }
        Ok(())
    }

    fn verify_func_return_type<'e>(
        &mut self,
        err_sink: &'e mut Vec<TypeCheckError>,
        func_data: &crate::il::ILFunctionData,
        sig: &crate::il::ILSignatureData,
    ) -> Result<FunctionKind, &'e TypeCheckError> {
        if let "main" = func_data.name.unintern().as_ref() {
            match sig.returns.base() {
                ILType::I8 | ILType::I16 | ILType::I32 | ILType::I64 | ILType::Zero => {
                    Ok(FunctionKind::Main)
                }
                _ => {
                    self.sink_error(
                        TypeCheckError::InvalidMainReturnType(sig.returns.base()),
                        err_sink,
                    )?;
                }
            }
        } else {
            Ok(FunctionKind::Regular)
        }
    }

    fn check_params<'e>(
        &mut self,
        func: ILFunction,
        sig: &crate::il::ILSignatureData,
        recoverable_errors: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        for (typ, param) in sig.param_types.iter().zip(sig.param_temporaries.iter()) {
            let param = self.temp_check_ssa(func, *param, recoverable_errors)?;
            self.bind_temp(param, typ.base());
        }
        Ok(())
    }

    fn check_phi_operands<'e>(
        &mut self,
        func: ILFunction,
        phi: &crate::il::ILPhiNode,
        recoverable_errors: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        for (_, inbound) in &phi.incoming {
            self.compare_operand_type(func, *inbound, phi.typ, recoverable_errors)?;
        }
        Ok(())
    }

    fn check_item_operands<'e>(
        &mut self,
        func: ILFunction,
        item: &crate::il::ILBlockItem,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        match item {
            crate::il::ILBlockItem::Call(ILCall { assignee, .. }) => {
                if let Some((assignee, typ)) = assignee {
                    let assignee = self.temp_check_ssa(func, *assignee, err_sink)?;
                    self.bind_temp(assignee, *typ);
                }
                todo!("check arguments")
            }
            crate::il::ILBlockItem::AssignInstr(iltemp, typ, ilinstruction) => {
                let assignee = self.temp_check_ssa(func, *iltemp, err_sink)?;
                self.bind_temp(assignee, *typ);
                self.check_instruction(func, assignee, *ilinstruction, err_sink)?;
            }
            crate::il::ILBlockItem::Store {
                as_type,
                value,
                address,
            } => {
                self.require_integer_operand(func, *address, err_sink)?;
            }
        }
        Ok(())
    }

    fn bind_temp(&mut self, unique: UniqueTemp, typ: ILType) {
        self.binding_types.entry(unique).or_insert(typ);
        self.vreg_map
            .entry(unique)
            .or_insert_with(VirtualRegister::fresh);
        trace!(
            "binding {}.{}: {typ:?}",
            unique.name().unintern(),
            unique.number()
        );
    }

    fn check_terminator<'e>(
        &mut self,
        func: ILFunction,
        sig_returns: FunctionKind,
        func_data: &crate::il::ILFunctionData,
        block: &crate::il::ILBlockData,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        match (block.terminator, sig_returns) {
            (crate::il::ILTerminator::ReturnVal(return_value), FunctionKind::Regular) => {
                self.compare_func_return_types(
                    func,
                    return_value,
                    func_data.signature.returns.base,
                    err_sink,
                )?;
            }
            (crate::il::ILTerminator::Return, FunctionKind::Regular) => {
                if func_data.signature.returns.base != ILType::Zero {
                    return self
                        .sink_error(
                            TypeCheckError::MismatchedReturnValue {
                                func_name: func_data.name.unintern(),
                                expected: func_data.signature.returns.base,
                                received: ILType::Zero,
                            },
                            err_sink,
                        )
                        .map(|_| ());
                }
            }
            (crate::il::ILTerminator::Return, FunctionKind::Main) => {}
            (crate::il::ILTerminator::ReturnVal(return_value), FunctionKind::Main) => {
                self.compare_main_func_return_types(func, return_value, err_sink)?;
            }
            _ => {}
        };
        Ok(())
    }

    fn get_temp_typ(&self, temp: UniqueTemp) -> ILType {
        match self.binding_types.get(&temp) {
            Some(t) => *t,
            None => {
                let UniqueTemp(f, t, n) = temp;
                let fname = self.ctx.get_func_name(f);
                panic!(
                    "unique temp {}::{}.{} not bound",
                    fname.unintern(),
                    t.unintern(),
                    n
                )
            }
        }
    }

    fn compare_typs(
        &self,
        func_name: StringKey,
        unique_temp: UniqueTemp,
        expected: ILType,
        got: ILType,
    ) -> Result<(), TypeCheckError> {
        if expected == got {
            Ok(())
        } else {
            Err(TypeCheckError::InvalidAssignment {
                func_name: func_name.unintern(),
                unique_temp_name: unique_temp.1.unintern(),
                unique_temp_number: unique_temp.2,
                expected,
                received: got,
            })
        }
    }
    fn compare_operand_type<'e>(
        &self,
        func: ILFunction,
        operand: ILOperand,
        expected: ILType,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        match operand {
            ILOperand::Temp(temp) => {
                let unique_temp = self.temp_check_ssa(func, temp, err_sink)?;
                let received = self.get_temp_typ(unique_temp);
                if received == expected {
                    Ok(())
                } else {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand,
                            expected,
                            received,
                        },
                        err_sink,
                    );
                    Ok(())
                }
            }
            ILOperand::Global(glob_name) => {
                let glob_data = self.ctx.get_global(glob_name);
                let received_global_size = self.ctx.size_of_global(glob_data);
                if received_global_size >= self.ctx.size_bytes_of_type(expected) {
                    Ok(())
                } else {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::InvalidGlobalUsage {
                            func_name,
                            operand,
                            expected,
                            expected_size: self.ctx.size_bytes_of_type(expected),
                            received_global: glob_name.unintern(),
                            received_global_size,
                        },
                        err_sink,
                    );
                    Ok(())
                }
            }
            ILOperand::ConstInt(_) => match expected {
                ILType::I8 | ILType::I16 | ILType::I32 | ILType::I64 => Ok(()),
                _ => {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand,
                            expected,
                            received: ILType::I32,
                        },
                        err_sink,
                    );
                    Ok(())
                }
            },
            ILOperand::ConstSingle(_) => {
                let received = ILType::F32;
                if let ILType::F32 = expected {
                    Ok(())
                } else {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand,
                            expected,
                            received,
                        },
                        err_sink,
                    );
                    Ok(())
                }
            }
            ILOperand::ConstDouble(_) => {
                let received = ILType::F64;
                if let ILType::F32 = expected {
                    Ok(())
                } else {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand,
                            expected,
                            received,
                        },
                        err_sink,
                    );
                    Ok(())
                }
            }
        }
    }
    fn temp_check_ssa<'e>(
        &self,
        func: ILFunction,
        temp: ILTemp,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<UniqueTemp, &'e TypeCheckError> {
        match temp
            .as_unique(func)
            .map_err(|temp| TypeCheckError::StrayNonSSATemp {
                func_name: self.ctx.get_func_name(func).unintern(),
                temp: temp.unintern(),
            }) {
            Ok(t) => Ok(t),
            Err(e) => Err(err_sink.push_mut(e)),
        }
    }

    /// Sink an error into `err_sink`
    fn sink_error<'e>(
        &self,
        err: TypeCheckError,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<!, &'e TypeCheckError> {
        Err(err_sink.push_mut(err))
    }

    fn compare_func_return_types<'e>(
        &self,
        func: ILFunction,
        value_operand: ILOperand,
        func_returns: ILType,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        let value_typ: ILType = match value_operand {
            ILOperand::Temp(temp) => {
                let unique = self.temp_check_ssa(func, temp, err_sink)?;
                let value_typ = self.get_temp_typ(unique);
                value_typ
            }
            ILOperand::Global(_string_key) => todo!(),
            ILOperand::ConstInt(_) => match func_returns {
                ILType::I8 | ILType::I16 | ILType::I32 | ILType::I64 => func_returns,
                _ => {
                    let _nonfatal = self.sink_error(
                        TypeCheckError::MismatchedReturnValue {
                            func_name,
                            expected: func_returns,
                            received: ILType::I32,
                        },
                        err_sink,
                    );
                    return Ok(());
                }
            },

            ILOperand::ConstSingle(_) => {
                if func_returns != ILType::F32 {
                    ILType::F32
                } else {
                    func_returns
                }
            }
            ILOperand::ConstDouble(_) => {
                if func_returns != ILType::F64 {
                    ILType::I64
                } else {
                    func_returns
                }
            }
        };
        match (func_returns, value_typ) {
            (ILType::Zero, received) => self
                .sink_error(
                    TypeCheckError::UnexpectedNonZeroReturnvalue {
                        func_name,
                        received,
                    },
                    err_sink,
                )
                .map(|_| ()),
            (expected, ILType::Zero) => self
                .sink_error(
                    TypeCheckError::UnexpectedZeroReturnvalue {
                        func_name,
                        expected,
                    },
                    err_sink,
                )
                .map(|_| ()),
            (expected, received)
                if !(expected.is_integer() && received.is_integer()) && expected != received =>
            {
                self.sink_error(
                    TypeCheckError::MismatchedReturnValue {
                        func_name,
                        expected,
                        received,
                    },
                    err_sink,
                )
                .map(|_| ())
            }
            _ => Ok(()),
        }
    }

    fn check_instruction<'e>(
        &self,
        func: ILFunction,
        assignee: UniqueTemp,
        instr: crate::il::ILInstruction,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let assignee_typ = self.get_temp_typ(assignee);
        match instr {
            crate::il::ILInstruction::Load(ilabityp, iloperand) => todo!(),
            crate::il::ILInstruction::Immi64(_) => todo!(),
            crate::il::ILInstruction::Immf64(_) => todo!(),
            crate::il::ILInstruction::Copy(iloperand) => {
                self.compare_operand_type(func, iloperand, assignee_typ, err_sink)
            }
            crate::il::ILInstruction::Cmp(cmp_op, iltype, iloperand, iloperand1) => todo!(),
            crate::il::ILInstruction::Binop(bin_op, lhs, rhs) => match bin_op {
                crate::il::BinOp::Add
                | crate::il::BinOp::Sub
                | crate::il::BinOp::Mul
                | crate::il::BinOp::Div => {
                    self.compare_operand_type(func, lhs, assignee_typ, err_sink)?;
                    self.compare_operand_type(func, rhs, assignee_typ, err_sink)
                }
                crate::il::BinOp::Rem
                | crate::il::BinOp::Udiv
                | crate::il::BinOp::Urem
                | crate::il::BinOp::Xor
                | crate::il::BinOp::And
                | crate::il::BinOp::Or => {
                    self.require_integer_operand(func, lhs, err_sink)?;
                    self.require_integer_operand(func, rhs, err_sink)?;
                    self.require_assignee_integer(func, assignee, assignee_typ, instr, err_sink)
                }
                crate::il::BinOp::Sar | crate::il::BinOp::Shl | crate::il::BinOp::Shr => {
                    self.require_integer_operand(func, lhs, err_sink)?;
                    self.compare_operand_type(func, rhs, self.target.type_word(), err_sink)
                }
            },
            crate::il::ILInstruction::Unop(un_op, arg) => match un_op {
                crate::il::UnOp::Neg => {
                    self.compare_operand_type(func, arg, assignee_typ, err_sink)
                }
                crate::il::UnOp::Alloc4 | crate::il::UnOp::Alloc8 | crate::il::UnOp::Alloc16 => {
                    let _nonfatal = self.require_assignee_integer(
                        func,
                        assignee,
                        assignee_typ,
                        instr,
                        err_sink,
                    );
                    self.require_operand_typ(func, arg, self.target.type_long(), err_sink)?;
                    Ok(())
                }
                crate::il::UnOp::Ext(ilabityp) => todo!(),
                crate::il::UnOp::ExtS => {
                    self.compare_operand_type(func, arg, self.target.type_single(), err_sink)?;
                    self.require_assignee_typ(
                        func,
                        assignee,
                        ILType::F32,
                        assignee_typ,
                        instr,
                        err_sink,
                    )
                }
                crate::il::UnOp::TruncD => todo!(),
                crate::il::UnOp::ToFloat(ilabityp) => todo!(),
                crate::il::UnOp::FromF64(ilabityp) => todo!(),
                crate::il::UnOp::FromF32(ilabityp) => todo!(),
            },
        }
    }

    fn compare_main_func_return_types<'e>(
        &self,
        func: ILFunction,
        return_value: ILOperand,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        match return_value {
            ILOperand::Temp(temp) => {
                let unique = self.temp_check_ssa(func, temp, err_sink)?;
                let value_typ = self.get_temp_typ(unique);
                if value_typ.is_integer() || value_typ.is_zero() {
                    return Ok(());
                } else {
                    self.sink_error(
                        TypeCheckError::InvalidMainReturnValue {
                            operand: return_value,
                            received: value_typ,
                        },
                        err_sink,
                    )?;
                }
            }
            ILOperand::Global(_string_key) => todo!(),
            ILOperand::ConstInt(_) => return Ok(()),

            ILOperand::ConstSingle(_) => {
                self.sink_error(
                    TypeCheckError::InvalidMainReturnValue {
                        operand: return_value,
                        received: ILType::F32,
                    },
                    err_sink,
                )?;
            }
            ILOperand::ConstDouble(_) => {
                self.sink_error(
                    TypeCheckError::InvalidMainReturnValue {
                        operand: return_value,
                        received: ILType::F64,
                    },
                    err_sink,
                )?;
            }
        };
    }

    fn check_item_assignees<'e>(
        &mut self,
        func: ILFunction,
        item: &crate::il::ILBlockItem,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        match item {
            crate::il::ILBlockItem::Call(ILCall { assignee, .. }) => {
                if let Some((assignee, typ)) = assignee {
                    let assignee = self.temp_check_ssa(func, *assignee, err_sink)?;
                    self.bind_temp(assignee, *typ);
                }
            }
            crate::il::ILBlockItem::AssignInstr(iltemp, typ, ilinstruction) => {
                let assignee = self.temp_check_ssa(func, *iltemp, err_sink)?;
                self.bind_temp(assignee, *typ);
            }
            crate::il::ILBlockItem::Store {
                as_type,
                value,
                address,
            } => {}
        }
        Ok(())
    }

    pub fn vreg_map(self) -> BTreeMap<UniqueTemp, VirtualRegister> {
        self.vreg_map
    }
}
impl TypeCheck<'_> {
    fn require_assignee_typ<'e>(
        &self,
        func: ILFunction,
        assignee: UniqueTemp,
        expected_typ: ILType,
        received_typ: ILType,
        instr: ILInstruction,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        let unique_temp_name = assignee.name().unintern();
        if expected_typ.is_integer() {
            if received_typ.is_integer() {
                Ok(())
            } else {
                let _nonfatal = self.sink_error(
                    TypeCheckError::NonIntegerAssignee {
                        func_name,
                        unique_temp_name,
                        unique_temp_number: assignee.number(),
                        received: received_typ,
                        instr,
                    },
                    err_sink,
                );
                Ok(())
            }
        } else {
            if expected_typ == received_typ {
                Ok(())
            } else {
                let _nonfatal = self.sink_error(
                    TypeCheckError::InvalidAssignment {
                        func_name,
                        unique_temp_name,
                        unique_temp_number: assignee.number(),
                        expected: expected_typ,
                        received: received_typ,
                    },
                    err_sink,
                );
                Ok(())
            }
        }
    }
    /// assert that the assignee of `instr` must be of integer type
    fn require_assignee_integer<'e>(
        &self,
        func: ILFunction,
        assignee: UniqueTemp,
        received_typ: ILType,
        instr: ILInstruction,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        let unique_temp_name = assignee.name().unintern();
        if received_typ.is_integer() {
            Ok(())
        } else {
            self.sink_error(
                TypeCheckError::NonIntegerAssignee {
                    func_name,
                    unique_temp_name,
                    unique_temp_number: assignee.number(),
                    instr,
                    received: received_typ,
                },
                err_sink,
            )?;
        }
    }

    fn require_operand_typ<'e>(
        &self,
        func: ILFunction,
        arg: ILOperand,
        expected_typ: ILType,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        match arg {
            ILOperand::Temp(iltemp) => {
                let temp = self.temp_check_ssa(func, iltemp, err_sink)?;
                let temp_typ = self.get_temp_typ(temp);
                if expected_typ == temp_typ {
                    Ok(())
                } else {
                    self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand: arg,
                            expected: expected_typ,
                            received: temp_typ,
                        },
                        err_sink,
                    )
                    .map(|_| ())
                }
            }
            ILOperand::Global(string_key) => todo!(),
            ILOperand::ConstInt(_) => {
                if expected_typ.is_integer() {
                    Ok(())
                } else {
                    self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand: arg,
                            expected: expected_typ,
                            received: ILType::I32,
                        },
                        err_sink,
                    )
                    .map(|_| ())
                }
            }
            ILOperand::ConstSingle(_) => {
                if expected_typ == ILType::F32 {
                    Ok(())
                } else {
                    self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand: arg,
                            expected: expected_typ,
                            received: ILType::F32,
                        },
                        err_sink,
                    )
                    .map(|_| ())
                }
            }
            ILOperand::ConstDouble(_) => {
                if expected_typ == ILType::F64 {
                    Ok(())
                } else {
                    self.sink_error(
                        TypeCheckError::InvalidOperandType {
                            func_name,
                            operand: arg,
                            expected: expected_typ,
                            received: ILType::F64,
                        },
                        err_sink,
                    )
                    .map(|_| ())
                }
            }
        }
    }
    fn require_integer_operand<'e>(
        &self,
        func: ILFunction,
        operand: ILOperand,
        err_sink: &'e mut Vec<TypeCheckError>,
    ) -> Result<(), &'e TypeCheckError> {
        let func_name = self.ctx.get_func_name(func).unintern();
        match operand {
            ILOperand::Temp(iltemp) => {
                let unique = self.temp_check_ssa(func, iltemp, err_sink)?;
                let received = self.get_temp_typ(unique);
                match received {
                    ILType::I8 | ILType::I16 | ILType::I32 | ILType::I64 => Ok(()),
                    _ => self
                        .sink_error(
                            TypeCheckError::NonIntegerOperand {
                                func_name,
                                operand,
                                received,
                            },
                            err_sink,
                        )
                        .map(|_| ()),
                }
            }
            ILOperand::Global(string_key) => todo!(),
            ILOperand::ConstInt(_) => Ok(()),
            ILOperand::ConstSingle(_) => self
                .sink_error(
                    TypeCheckError::NonIntegerOperand {
                        func_name,
                        operand,
                        received: ILType::F32,
                    },
                    err_sink,
                )
                .map(|_| ()),
            ILOperand::ConstDouble(_) => self
                .sink_error(
                    TypeCheckError::NonIntegerOperand {
                        func_name,
                        operand,
                        received: ILType::F64,
                    },
                    err_sink,
                )
                .map(|_| ()),
        }
    }
}
impl ILTemp {
    pub(crate) fn as_unique(self, in_func: ILFunction) -> Result<UniqueTemp, StringKey> {
        match self {
            ILTemp::NonSSA(string_key) => Err(string_key),
            ILTemp::SSA(string_key, num) => Ok(UniqueTemp(in_func, string_key, num)),
        }
    }
}
