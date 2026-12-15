use std::error::Error;
use std::fs::read_to_string;
use std::sync::{Arc, Mutex};

use librqbe::ssaify::{ControlFlowGraph, PhiNodeInsertion};
use librqbe::target::CompilationTarget;
use log::error;

macro_rules! recast_boxdyn_err {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(err) => {
                error!("{err}");
                return Err(err);
            }
        }
    };
}

static _LOCK_STDOUT: Mutex<()> = Mutex::new(());

fn thread_work(path: &str, target: Arc<CompilationTarget>) -> Result<(), Box<dyn Error + Send>> {
    let s = read_to_string(path).expect("could not read file");
    let p = librqbe::parse::Parser::new(&s, Arc::clone(&target));
    let mut module = match p.parse_module() {
        Ok(it) => it,
        Err(err @ librqbe::parse::ParseError::UnexpectedToken(t)) => {
            error!("\n{}\n{err}", t.span.view_lines_around(&s, 5));
            return Err(Box::new(err));
        }
        Err(err) => {
            error!("{err}");
            return Err(Box::new(err));
        }
    };
    let cfg = match ControlFlowGraph::build(&module) {
        Ok(it) => it,
        Err(err) => {
            error!("{err}\n{}", module.display_module());
            return Err(Box::new(err));
        }
    };
    let pretty_cfg = cfg.dump_cfg_dot(module.ctx());
    let pretty_domtree = cfg.dump_domtree_dot(module.ctx());
    let module_immparsed = module.display_module();
    let mut phi_inserter = PhiNodeInsertion::new(cfg);
    let func_keys: Vec<_> = module.functions().keys().collect();
    for &f in &func_keys {
        phi_inserter.ssaify_function(f, &mut module);
    }
    let module_ssa_pretty = module.display_module();

    // opts

    for &f in &func_keys {
        phi_inserter.dessaify_function(f, &mut module);
    }
    let module_dessa_pretty = module.display_module();

    // let locked = LOCK_STDOUT.lock().unwrap();
    println!("before phi\n{module_immparsed}\n\nafter phi:\n{module_dessa_pretty}");
    // println!("digraph {{\n{pretty_cfg}\n{pretty_domtree}\n}}");
    // drop(locked);

    let mut errs = vec![];
    let check = librqbe::typecheck::TypeCheck::new(&module, phi_inserter.cfg(), target.as_ref())
        .check_module(&mut errs);
    if let Err(efirst) = check {
        let efirst = efirst.clone();
        if errs.len() > 1 {
            for e in errs {
                error!("{e}");
            }
        }
        return Err(Box::new(efirst));
    }

    let checked = librqbe::il::preprocessed::Module::build_module(module, phi_inserter.cfg);

    let backend = librqbe::codegen::select_backend(Arc::clone(&target))
        .map_err(|target| Box::new(QBEDriverError::UnsupportedTarget(target)));
    let mut backend = recast_boxdyn_err!(backend);
    let asm = backend.emit(checked, librqbe::codegen::AssemblyDebugLevel::TraceModule);
    println!("asm:\n{}", asm);

    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum QBEDriverError {
    #[error("type error:\n{0}")]
    TypeCheckError(#[from] librqbe::typecheck::TypeCheckError),
    #[error("missing input file")]
    MissingInputFiles,
    #[error("unsupported backend {0:?}")]
    UnsupportedTarget(Arc<CompilationTarget>),
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    simplelog::SimpleLogger::init(log::LevelFilter::Error, simplelog::Config::default()).unwrap();
    let target = Arc::new(CompilationTarget::host());

    // std::thread::scope(|s| {
    //     let mut handles = Vec::with_capacity(args.len());
    //     for path in &args {
    //         let t_clone = Arc::clone(&t);
    //         handles.push(s.spawn(move || thread_work(path, t_clone)));
    //     }
    //     for handle in handles {
    //         let id = handle.thread().id();
    //         if let Err(e) = handle.join().unwrap() {
    //             trace!("thread with {id:?} errored:\n{e}");
    //         }
    //     }
    // });
    if args.is_empty() {
        return Err(Box::new(QBEDriverError::MissingInputFiles));
    }
    println!("launchgin rQBE for target triple {}", target.triple());
    for path in &args {
        recast_boxdyn_err!(thread_work(path, Arc::clone(&target)))
    }

    Ok(())
}
