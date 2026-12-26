#![no_main]

use libfuzzer_sys::fuzz_target;

use librqbe::ssaify::{ControlFlowGraph, PhiNodeInsertion};
fuzz_target!(|data: &[u8]| {
    println!("___________");
    let mut arb = arbitrary::Unstructured::new(data);
    let builder = librqbe::il::builder::ILModuleBuilder::start();
    let mut m = match builder.arbitrary_paramless_leaf_functions(&mut arb, Some(1)) {
        Ok(m) => {
            // println!("{}", m.display_module());
            m
        }
        Err(e) => return,
    };
    librqbe::opts::normalize_returns(&mut m);

    println!("{}", m.display_module());
    let cfg = match ControlFlowGraph::build(&m) {
        Ok(it) => it,
        Err(err) => {
            panic!("{err}");
        }
    };
    let mut phi_inserter = PhiNodeInsertion::new(cfg);
    let func_keys: Vec<_> = m.functions().keys().collect();
    for &f in &func_keys {
        phi_inserter.ssaify_function(f, &mut m);
    }
});
