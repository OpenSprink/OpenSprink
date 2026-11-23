//! File-format codecs (spri-io): `.SPR` project files (module `spr`) and the calculation
//! exchange files `Sprink.dat`, `Rohre.dat`, `PumpeAkt.DAT`, `FormSt.dat`, `WASSER.DAT`,
//! `FERTIG.DAT`, `SPRINK.NEU` (module `dat`).
#![forbid(unsafe_code)]

pub mod dat;
pub mod dwg;
pub mod export;
pub mod import;
pub mod spr;
