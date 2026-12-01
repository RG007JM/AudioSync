//! CLI for testing the same engine used by the desktop GUI.
use audiosync::{analyze,probe,Event,Mode,Settings};
use std::{path::Path, sync::atomic::AtomicBool};
fn main()->Result<(),String>{
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.len()!=4{return Err("Usage: verify <media.mkv> <reference-stream-index> <source-JP-stream-index> <dub-stream-index>".into());}
    let tracks=probe(Path::new(&args[0]))?;
    let get=|i:usize|->Result<_,String>{let index=args[i].to_string_lossy().parse::<usize>().map_err(|e|e.to_string())?;tracks.iter().find(|t|t.index==index).cloned().ok_or_else(||format!("Stream {index} not found"))};
    let report=analyze(Mode::DubTransfer,get(1)?,Some(get(2)?),get(3)?,Settings::default(),&AtomicBool::new(false),|e|match e{Event::Stage(s)=>eprintln!("{s}"),Event::Sample(s,r)=>eprintln!("{s}: {:.3}s {:?}",r.time,r.hit.map(|h|h.delay_ms)),_=>{}})?;
    println!("{}",serde_json::to_string_pretty(&report).map_err(|e|e.to_string())?);
    if report.recommended_delay_ms.is_none(){return Err("No fixed delay recommended".into());}Ok(())
}
