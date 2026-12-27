//! This module contains [`Arbitrary`] implementations for parts of the IL.
//!
//! We provide a method to create up to `N` parameterless functions that do not contain
//! global usages or calls into other functions (leaf fucntions).
use std::ops::ControlFlow;

use arbitrary::Arbitrary;
use keyvec::InternKey;

use crate::StringKey;
use crate::il::{
    BinOp, CmpOp, ILABITyp, ILBlockIdentifier, ILBlockItem, ILInstruction, ILOperand, ILTerminator,
    ILType, UnOp, builder,
};
use crate::il::{ILFunction, ILModule};

use super::ILTemp;

fn remap_byte_ranges(buf: &mut [u8], min: u8, max: u8) {
    let diff = min.abs_diff(max);
    let (min, max) = (min.min(max), min.max(max));
    for c in buf.iter_mut() {
        *c = (*c % diff) + min;
    }
}

fn make_printable_ascii(buf: &mut [u8]) {
    remap_byte_ranges(buf, '!' as u8, '~' as u8);
}
fn make_ascii_lowercase(buf: &mut [u8]) {
    remap_byte_ranges(buf, 'a' as u8, 'z' as u8);
}

fn make_valid_ascii_alpha(buf: &mut Vec<u8>) {
    const ASCII_CAP_A: u8 = 'A' as u8;
    const ASCII_CAP_Z: u8 = 'Z' as u8;
    const ASCII_CAP_DISTANCE: u8 = 'a' as u8 - 'A' as u8;
    const ASCII_CAP_RANGE: u8 = ASCII_CAP_Z - ASCII_CAP_A;
    for c in buf.iter_mut() {
        // branchless capitalization
        // =1 if highest bit set, =0 if highest bit not set
        let capitalize = (*c & 0b1000_0000) >> (u8::BITS - 1);

        // map c to the range 'A'..'Z'
        let in_ascii_range = *c % (ASCII_CAP_RANGE) + ASCII_CAP_A;
        // then maybe do capitalization since high bit is unused in ASCII anyway
        let maybe_capitalized = in_ascii_range + capitalize * ASCII_CAP_DISTANCE;
        *c = maybe_capitalized;
    }
    assert!(buf.is_ascii());
}

pub fn arbitrary_ascii_lowercase_string<'a>(
    u: &mut arbitrary::Unstructured<'a>,
) -> arbitrary::Result<String> {
    let len = u.int_in_range(1..=10)?;
    let mut s: Vec<u8> = Vec::with_capacity(len);
    s.resize(len, 0);
    u.fill_buffer(&mut s)?;
    make_ascii_lowercase(&mut s);
    // SAFETY:
    // A valid ASCII lowercase string is a valid UTF-8 string.
    let s = unsafe { String::from_utf8_unchecked(s) };
    Ok(s)
}
impl<'a> ILType {
    /// Fuzz an arbitrary integer type `I8`, `I16`. `I32`, `I64`
    fn arbitrary_inttype(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let choices = [Self::I8, Self::I16, Self::I32, Self::I64];
        u.choose_iter(choices)
    }
    /// Fuzz an arbitrary integer type `I8`, `I16`. `I32`, `I64`
    fn arbitrary_temptype(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let choices = [Self::I32, Self::I64];
        u.choose_iter(choices)
    }
}

impl StringKey {
    /// Fuzz an arbitrary valid `StringKey`
    ///
    /// In practice, this synthesizes a valid `StringKey` that is in the range
    /// `0..(interner.len())`, which guarantees a valid `StringKey`
    ///
    /// This method can be considerably faster because it needs only enough bytes to
    /// generate an integer
    fn arbitrary_existing<'a>(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let len = crate::intern::interner_read().len();
        let idx = u.choose_index(len)?;
        Ok(StringKey::from_usize(idx))
    }
    /// Fuzz an arbitrary alphabetic string and intern it, returning its `StringKey`
    fn arbitrary_new_alnum<'a>(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let alphabetic = arbitrary_ascii_lowercase_string(u)?;
        Ok(crate::intern::intern_string(alphabetic))
    }
}

impl<'a> ILABITyp {
    /// Fuzz an arbitrary integer type with random sign `Signed`, `Unsigned` or
    /// `NonSigned`
    fn arbitrary_base_inttype(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let base = ILType::arbitrary_inttype(u)?;
        let choices = [
            Self::signed(base),
            Self::unsigned(base),
            Self::nonsigned(base),
        ];
        u.choose_iter(choices)
    }
}

impl<'a> builder::ILModuleBuilder {
    /// Fuzz an arbitrary function that has no parameters, uses no globals and does not
    /// contain any `call` instructions
    pub(crate) fn arbitrary_paramless_leaf_function(
        &mut self,
        u: &mut arbitrary::Unstructured<'a>,
    ) -> arbitrary::Result<ILFunction> {
        let arb_basetype = ILABITyp::arbitrary_base_inttype(u)?;
        let arb_name = StringKey::arbitrary_new_alnum(u)?.unintern();
        let f = self.add_function(&arb_name, arb_basetype);
        let mut f = f.finish_signature();

        let mut blocks = vec![];

        u.arbitrary_loop(Some(1), Some(20), |u| {
            let block = f.arbitrary_block(u, &mut blocks)?;
            Ok(std::ops::ControlFlow::Continue(()))
        })?;

        match f.finish_function() {
            Ok(f) => Ok(f),
            Err(_) => Err(arbitrary::Error::IncorrectFormat),
        }
    }

    /// Fuzz up to `max` arbitrary functions that have no parameters, use no globals and
    /// do not contain any `call` instructions
    pub fn arbitrary_paramless_leaf_functions(
        mut self,
        u: &mut arbitrary::Unstructured<'a>,
        max: Option<u32>,
    ) -> arbitrary::Result<ILModule> {
        u.arbitrary_loop(Some(1), max, |u| {
            self.arbitrary_paramless_leaf_function(u)?;
            Ok(ControlFlow::Continue(()))
        })?;
        Ok(self.finish())
    }
}

impl<'a> ILOperand {
    /// Fuzz an arbitrary non-global
    fn arbitrary_nonglobal(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let idx = u.choose_index(4)?;

        Ok(match idx {
            0 => Self::Temp(ILTemp::NonSSA(StringKey::arbitrary_existing(u)?)),
            1 => Self::ConstInt(u64::arbitrary(u)?),
            2 => Self::ConstSingle(f32::arbitrary(u)?.to_bits()),
            _ => Self::ConstDouble(f64::arbitrary(u)?.to_bits()),
        })
    }
    fn arbitrary_constant_typed(
        u: &mut arbitrary::Unstructured<'a>,
        typ: ILABITyp,
    ) -> arbitrary::Result<Self> {
        if typ.base().is_integer() {
            Ok(Self::ConstInt(u64::arbitrary(u)?))
        } else if typ.base() == ILType::F32 {
            Ok(Self::ConstSingle(f32::arbitrary(u)?.to_bits()))
        } else if typ.base() == ILType::F64 {
            Ok(Self::ConstDouble(f64::arbitrary(u)?.to_bits()))
        } else {
            Ok(Self::Temp(ILTemp::NonSSA(StringKey::arbitrary_existing(
                u,
            )?)))
        }
    }
}

impl<'a> UnOp {
    fn arbitrary_nonalloc(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let typ = ILABITyp::arbitrary_base_inttype(u)?;
        let idx = u.choose_index(7)?;
        Ok(match idx {
            0 => Self::Neg,
            1 => Self::ExtS,
            2 => Self::TruncD,
            3 => Self::Ext(typ),
            4 => {
                if typ.base().is_float() {
                    return Err(arbitrary::Error::IncorrectFormat);
                }
                Self::ToFloat(typ)
            }
            5 => {
                if typ.base() != ILType::F64 {
                    return Err(arbitrary::Error::IncorrectFormat);
                }
                Self::FromF64(typ)
            }
            _ => {
                if typ.base() != ILType::F32 {
                    return Err(arbitrary::Error::IncorrectFormat);
                }
                Self::FromF32(typ)
            }
        })
    }
}

impl<'a> ILBlockItem {
    fn arbitrary_assign(u: &mut arbitrary::Unstructured<'a>) -> arbitrary::Result<Self> {
        let assignee = StringKey::arbitrary_new_alnum(u)?;
        let iltype = ILType::arbitrary_temptype(u)?;
        let instr_lhs: ILOperand = ILOperand::arbitrary_nonglobal(u)?;
        let instr_rhs: ILOperand = ILOperand::arbitrary_nonglobal(u)?;

        let idx = u.choose_index(4)?;
        let instr = match idx {
            0 => ILInstruction::Copy(instr_lhs),
            1 => ILInstruction::Cmp(
                CmpOp::arbitrary(u)?,
                ILType::arbitrary_inttype(u)?,
                instr_lhs,
                instr_rhs,
            ),
            2 => ILInstruction::Binop(BinOp::arbitrary(u)?, instr_lhs, instr_rhs),
            _ => ILInstruction::Unop(UnOp::arbitrary_nonalloc(u)?, instr_lhs),
        };
        Ok(ILBlockItem::AssignInstr(
            ILTemp::NonSSA(assignee),
            iltype,
            instr,
        ))
    }
}
impl<'a> ILTerminator {
    fn arbitrary_jmp_or_ret(
        u: &mut arbitrary::Unstructured<'a>,
        existing_blocks: &[(ILBlockIdentifier, StringKey)],
    ) -> arbitrary::Result<Self> {
        let idx = u.choose_index(4)?;
        Ok(match idx {
            0 => Self::Return,
            1 => Self::ReturnVal(ILOperand::arbitrary_nonglobal(u)?),
            2 => {
                let (_, taken) = u.choose(existing_blocks)?;
                Self::Jmp(*taken)
            }
            _ => {
                let (_, taken) = u.choose(existing_blocks)?;
                let (_, ntaken) = u.choose(existing_blocks)?;
                Self::Jnz(ILOperand::arbitrary_nonglobal(u)?, *taken, *ntaken)
            }
        })
    }
    /// Generate an arbitrary terminator that type-checks for the given return type
    fn arbitrary_jmp_or_ret_typed(
        u: &mut arbitrary::Unstructured<'a>,
        func_returns: ILABITyp,
        existing_blocks: &[ILBlockIdentifier],
    ) -> arbitrary::Result<Self> {
        let idx = u.choose_index(3)?;
        Ok(match idx {
            0 => {
                if func_returns.base().is_zero() {
                    Self::Return
                } else {
                    Self::ReturnVal(ILOperand::arbitrary_constant_typed(u, func_returns)?)
                }
            }
            1 => {
                let taken = u.choose(existing_blocks)?;
                Self::Jmp(taken.label())
            }
            _ => {
                let taken = u.choose(existing_blocks)?;
                let ntaken = u.choose(existing_blocks)?;
                Self::Jnz(
                    ILOperand::arbitrary_nonglobal(u)?,
                    taken.label(),
                    ntaken.label(),
                )
            }
        })
    }
}
impl<'a, 'm> builder::ILFunctionBuilder<'m> {
    fn arbitrary_block(
        &mut self,
        u: &mut arbitrary::Unstructured<'a>,
        existing_blocks: &mut Vec<ILBlockIdentifier>,
    ) -> arbitrary::Result<ILBlockIdentifier> {
        let name = StringKey::arbitrary_new_alnum(u)?;
        let b = self.new_named_block(&name.unintern());
        existing_blocks.push(b);
        u.arbitrary_loop(Some(0), Some(20), |u| {
            let assign = ILBlockItem::arbitrary_assign(u)?;
            self.modify_active_block_with(|b| b.items.push(assign));
            Ok(std::ops::ControlFlow::Continue(()))
        })?;

        let arb_term = ILTerminator::arbitrary_jmp_or_ret_typed(
            u,
            self.signature().unwrap().returns,
            existing_blocks,
        )?;
        self.modify_active_block_with(|b| b.terminator = arb_term);
        if u.ratio(1, 20)? {
            self.set_entry_block(b);
        }
        Ok(self.finish_active_block())
    }
}
