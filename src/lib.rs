//! `synten`: native Rust comparative-genomics synteny engine reproducing JCVI's
//! `MCscan` (`jcvi.compara`) workflow with upstream LAST (`lastdb` / `lastal`).

pub mod align;
pub mod cli;
pub mod filter;
pub mod io;
pub mod liftover;
pub mod project;
pub mod quota;
pub mod report;
pub mod scan;
