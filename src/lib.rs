//! `synten`: native Rust comparative-genomics synteny engine reproducing JCVI's
//! `MCscan` (`jcvi.compara`) workflow with upstream LAST (`lastdb` / `lastal`).

// M0 core dependency plumbing; consumed directly as M1 stages (#3–#6) land.
use flate2 as _;
use rayon as _;
use thiserror as _;
use zstd as _;

pub mod align;
pub mod cli;
pub mod filter;
pub mod io;
pub mod liftover;
pub mod project;
pub mod quota;
pub mod report;
pub mod scan;
