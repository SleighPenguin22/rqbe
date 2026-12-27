#![no_main]

use libfuzzer_sys::fuzz_target;
use librqbe::codegen::DebugInfoLevel;
use librqbe::ssaify::{ControlFlowGraph, PhiNodeInsertion};
use librqbe::target::CompilationTarget;
use std::sync::Arc;
fuzz_target!(|data: &[u8]| {
    println!("___________");
    let target = Arc::new(CompilationTarget::host());
    let mut arb = arbitrary::Unstructured::new(data);
    let builder = librqbe::il::builder::ILModuleBuilder::start();
    let mut module = match builder.arbitrary_paramless_leaf_functions(&mut arb, Some(1)) {
        Ok(m) => {
            // println!("{}", m.display_module());
            m
        }
        Err(e) => return,
    };
    librqbe::opts::normalize_returns(&mut module);

    println!("{}", module.display_module());
    let cfg = match ControlFlowGraph::build(&module) {
        Ok(it) => it,
        Err(err) => {
            panic!("{err}");
        }
    };
    let mut phi_inserter = PhiNodeInsertion::new(cfg);
    let func_keys: Vec<_> = module.functions().keys().collect();
    for &f in &func_keys {
        phi_inserter.ssaify_function(f, &mut module);
    }
    let mut errs = vec![];
    let mut type_check =
        librqbe::typecheck::TypeCheck::new(&module, phi_inserter.cfg(), target.as_ref());
    let check = type_check.check_module(&mut errs);
    if let Err(efirst) = check {
        // let efirst = efirst.clone();
        // if errs.len() > 1 {
        //     // error!("multiple type errors encountered:");
        //     for e in errs {
        //         // error!("{e}");
        //     }
        // }
        return; // Err(QBEDriverError::type_check_error(efirst));
    }
    let mut regmap = type_check.vreg_map();

    for &f in &func_keys {
        phi_inserter.dessaify_function(f, &mut module);
    }
    let checked = librqbe::il::lowered::Module::build_module(module, phi_inserter.cfg, &mut regmap);
    let Ok(mut backend) = librqbe::codegen::select_backend(Arc::clone(&target)) else {
        return;
    };
    let asm = backend.emit(checked, DebugInfoLevel::None);
});
