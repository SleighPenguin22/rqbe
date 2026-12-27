use std::error::Error;
use std::fs::read_to_string;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use clap::Parser;
use librqbe::codegen::DebugInfoLevel;
use librqbe::ssaify::{ControlFlowGraph, PhiNodeInsertion};
use librqbe::target::CompilationTarget;
use log::{LevelFilter, error, info};

macro_rules! recast_boxdyn_err {
    (file $infile:expr, $e:expr) => {
        match $e {
            Ok(v) => v,
            Err(err) => {
                error!("error in {}:\n{err}", $infile.display());
                return Err(err);
            }
        }
    };
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(err) => {
                // error!("{err}");
                return Err(err);
            }
        }
    };
}
#[derive(clap::Parser)]
#[command(name = "rQBE")]
#[command(version = "0.1")]
#[command(
    about = "The QBE compiler backend",
    long_about = "compile a file containing QBE IL into assembly"
)]
#[derive(Debug)]
struct Cli {
    infiles: Vec<PathBuf>,
    #[clap(short = 'o')]
    outfile: Option<PathBuf>,
    #[clap(long = "dbginfo", default_value = "none")]
    dbginfo: DebugInfoLevel,

    #[clap(short = 'd',action = clap::ArgAction::Count, help = "logging verbosity")]
    logging_verbosity: u8,

    #[clap(long, default_value_t = false)]
    batch_parallel: bool,
}

impl Cli {
    fn logging_verbosity(&self) -> LevelFilter {
        let mut start = LevelFilter::Off;
        for _ in 0..self.logging_verbosity {
            start = start.increment_severity();
        }
        start
    }

    fn is_batch_mode(&self) -> bool {
        self.infiles.len() > 1
    }
    fn outfile_for(&self, infile: &Path) -> PathBuf {
        // if self.is_batch_mode() {
        let mut buf = infile.to_path_buf();
        buf.add_extension("s");
        buf
        // } else {
        // self.outfile()
        // }
    }
    fn create_outfile(&self, infile: &Path) -> std::io::Result<std::fs::File> {
        let name = self.outfile_for(infile);
        let f = std::fs::File::create(name);
        match f {
            Ok(v) => Ok(v),
            Err(err) => {
                return Err(err);
            }
        }
    }
}

static _LOCK_STDOUT: Mutex<()> = Mutex::new(());

fn thread_work(
    ticker_number: usize,
    cli: Arc<Cli>,
    path: PathBuf,
    target: Arc<CompilationTarget>,
) -> Result<(), Box<dyn Error + Send>> {
    let _ = ticker_number;
    let outfile = cli.outfile_for(&path);
    let s =
        read_to_string(&path).map_err(|_| QBEDriverError::file_not_found(path.to_path_buf()))?;
    let p = librqbe::parse::Parser::new(&s, Arc::clone(&target));

    let mut module = match p.parse_module() {
        Ok(it) => it,
        Err(
            err @ (librqbe::parse::ParseError::UnexpectedToken(t)
            | librqbe::parse::ParseError::ExpectedBaseType(_, t)
            | librqbe::parse::ParseError::ExpectedFloatType(_, t)),
        ) => {
            error!(
                "parse error in {}:\n{}",
                path.display(),
                t.span.view_lines_around(&s, 5)
            );
            return Err(QBEDriverError::parse_error(err));
        }
        Err(err) => {
            return Err(QBEDriverError::parse_error(err));
        }
    };
    librqbe::opts::normalize_returns(&mut module);

    let cfg = match ControlFlowGraph::build(&module) {
        Ok(it) => it,
        Err(err) => {
            return Err(QBEDriverError::invalid_temp_usage(err));
        }
    };
    let _pretty_cfg = cfg.dump_cfg_dot(module.ctx());
    let _pretty_domtree = cfg.dump_domtree_dot(module.ctx());
    let module_immparsed = module.display_module();
    println!("before ssa:\n\n{module_immparsed}");

    let mut phi_inserter = PhiNodeInsertion::new(cfg);
    let func_keys: Vec<_> = module.functions().keys().collect();
    for &f in &func_keys {
        phi_inserter.ssaify_function(f, &mut module);
    }
    let _module_ssa_pretty = module.display_module();
    let module_ssa = module.display_module();
    println!("after ssa:\n\n{module_ssa}");

    // opts
    let mut errs = vec![];
    let mut type_check =
        librqbe::typecheck::TypeCheck::new(&module, phi_inserter.cfg(), target.as_ref());
    let check = type_check.check_module(&mut errs);
    if let Err(efirst) = check {
        let efirst = efirst.clone();
        if errs.len() > 1 {
            error!("multiple type errors encountered:");
            for e in errs {
                error!("{e}");
            }
        }
        return Err(QBEDriverError::type_check_error(efirst));
    }

    let mut regmap = type_check.vreg_map();

    for &f in &func_keys {
        phi_inserter.dessaify_function(f, &mut module);
    }
    let module_dessa_pretty = module.display_module();

    // let locked = LOCK_STDOUT.lock().unwrap();
    println!("after de-ssa:\n\n{module_dessa_pretty}");
    // println!("digraph {{\n{pretty_cfg}\n{pretty_domtree}\n}}");
    // drop(locked);

    let checked = librqbe::il::lowered::Module::build_module(module, phi_inserter.cfg, &mut regmap);

    let mut backend = librqbe::codegen::select_backend(Arc::clone(&target))
        .map_err(QBEDriverError::unsupported_target)?;
    let asm = backend.emit(checked, cli.dbginfo);
    // println!("asm:\n{}", asm);

    info!(
        "{}: writing assembly to {}",
        path.display(),
        outfile.display()
    );
    let mut outfile = cli.create_outfile(&path).map_err(QBEDriverError::from_io)?;
    outfile
        .write_all(asm.as_bytes())
        .map_err(QBEDriverError::from_io)?;

    info!("{}: done!", path.display());
    Ok(())
}

#[derive(Debug, thiserror::Error)]
enum QBEDriverError {
    #[error("type error:\n{0}")]
    TypeCheckError(#[from] librqbe::typecheck::TypeCheckError),
    #[error("missing input file")]
    MissingInputFiles,
    #[error("unsupported backend {0:?}")]
    UnsupportedTarget(Arc<CompilationTarget>),
    #[error("cannot run batch mode when an output filename is provided")]
    InvalidBatchModeUsage,
    #[error("{0}")]
    IO(#[from] std::io::Error),
    #[error("File not found: {0}")]
    FileNotFound(PathBuf),
    #[error("{0}")]
    InvalidUse(#[from] librqbe::ssaify::TempUsageError),
    #[error("{0}")]
    ParseError(#[from] librqbe::parse::ParseError),
}

impl QBEDriverError {
    pub fn from_io(err: std::io::Error) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::IO(err))
    }
    pub fn missing_input_files() -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::MissingInputFiles).dynify()
    }
    pub fn unsupported_target(t: Arc<CompilationTarget>) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::UnsupportedTarget(t))
    }
    pub fn invalid_batch_mode_usage() -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::InvalidBatchModeUsage)
    }
    pub fn type_check_error(err: librqbe::typecheck::TypeCheckError) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::TypeCheckError(err))
    }
    pub fn invalid_temp_usage(err: librqbe::ssaify::TempUsageError) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::InvalidUse(err)).dynify()
    }
    pub fn parse_error(err: librqbe::parse::ParseError) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::ParseError(err)).dynify()
    }
    pub fn file_not_found(path: PathBuf) -> Box<dyn Error + Send> {
        Box::new(QBEDriverError::FileNotFound(path)).dynify()
    }
    pub fn dynify(self: Box<Self>) -> Box<dyn Error + Send> {
        self
    }
}

fn main_driver() -> Result<(), Box<dyn Error>> {
    let cli = Arc::new(Cli::parse());

    colog::basic_builder()
        .default_format()
        .format_module_path(true)
        .format_target(false)
        .format_timestamp(None)
        .format_level(true)
        .filter(None, cli.logging_verbosity())
        .try_init()
        .expect("logger already initialized");
    let target = Arc::new(CompilationTarget::host());

    dbg!(&cli);

    if cli.infiles.is_empty() {
        return Err(QBEDriverError::missing_input_files());
    }
    if cli.is_batch_mode() && cli.outfile.is_some() {
        return Err(QBEDriverError::invalid_batch_mode_usage());
    }
    println!("launchgin rQBE for target triple {}", target.triple());

    match cli.batch_parallel {
        true => {
            let mut errcount = 0;
            let total_jobs = cli.infiles.len();
            std::thread::scope(|s| {
                let mut handles = Vec::with_capacity(cli.infiles.len());
                for (id, path) in cli.infiles.iter().enumerate() {
                    let thread_target = Arc::clone(&target);
                    let thread_cli = Arc::clone(&cli);
                    handles.push((
                        id,
                        path,
                        s.spawn(move || {
                            thread_work(id, thread_cli, path.to_path_buf(), thread_target)
                        }),
                    ));
                }
                for (id, path, handle) in handles {
                    if let Err(e) = handle.join().unwrap() {
                        errcount += 1;
                        error!("error in batch job {id}: {}: {e}", path.display());
                    }
                }
            });
            if errcount > 0 {
                error!("{errcount}/{total_jobs} failed!");
            }
            info!("completed {total_jobs} jobs");
        }
        false => {
            for (i, path) in cli.infiles.iter().enumerate() {
                let thread_target = Arc::clone(&target);
                let thread_cli = Arc::clone(&cli);
                recast_boxdyn_err!(thread_work(
                    i,
                    thread_cli,
                    path.to_path_buf(),
                    thread_target
                ));
            }
        }
    }

    Ok(())
}

fn main() {
    match main_driver() {
        Ok(_) => std::process::exit(0),
        Err(e) => {
            error!("{e}");
            std::process::exit(1)
        }
    }
}
