use rayon::prelude::*;
use rustfft::{num_complex::Complex, FftPlanner};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{io::Read, path::{Path, PathBuf}, process::{Command, Stdio}, sync::atomic::{AtomicBool, Ordering}, thread, time::Duration};

pub const RATE: usize = 8000;
pub type Result<T> = std::result::Result<T, String>;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Track { pub path: PathBuf, pub index: usize, pub label: String, pub duration: f64, pub language: String }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mode { DubTransfer, Direct }
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Settings { pub search: f64, pub windows: usize, pub seconds: f64, pub workers: usize }
impl Default for Settings { fn default() -> Self { Self { search: 10., windows: 12, seconds: 16., workers: 2 } } }
impl Settings { pub fn validate(self) -> Result<()> { if !(0.1..=60.).contains(&self.search) || !(3..=48).contains(&self.windows) || !(2.0..=45.).contains(&self.seconds) || !(1..=4).contains(&self.workers) { Err("Invalid analysis settings.".into()) } else { Ok(()) } } }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Hit { pub delay_ms: f64, pub correlation: f64, pub peak_ratio: f64, pub feature: String }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Sample { pub time: f64, pub hit: Option<Hit> }
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all="snake_case")]
pub enum Status { Insufficient, Consistent, Variable }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Comparison { pub name: String, pub samples: Vec<Sample>, pub matched: usize, pub total: usize, pub delay_ms: Option<f64>, pub spread_ms: Option<f64>, pub drift_ms_per_hour: Option<f64>, pub status: Status }
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Report { pub mode: Mode, pub reference: Track, pub source_japanese: Option<Track>, pub target: Track, pub settings: Settings, pub comparisons: Vec<Comparison>, pub recommended_delay_ms: Option<i64>, pub japanese_first_delay_ms: Option<f64>, pub reason: String }
#[derive(Clone, Debug)]
pub enum Event { Stage(String), Sample(String, Sample), Done(Report), Error(String) }

pub fn tool(name: &str) -> PathBuf {
    let exe = if cfg!(windows) { format!("{name}.exe") } else { name.to_owned() };
    if let Some(dir) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        for p in [dir.join("bin").join(&exe), dir.join(&exe)] { if p.is_file() { return p; } }
    }
    if let Ok(dir) = std::env::current_dir() { let p = dir.join("bin").join(&exe); if p.is_file() { return p; } }
    PathBuf::from(exe)
}
fn run(mut command: Command, cancel: &AtomicBool) -> Result<Vec<u8>> {
    if cancel.load(Ordering::Relaxed) { return Err("Cancelled.".into()); }
    #[cfg(windows)] { use std::os::windows::process::CommandExt; command.creation_flags(0x08000000); }
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| format!("Cannot start {:?}: {e}. Check FFmpeg/FFprobe installation.", command.get_program()))?;
    let mut out = child.stdout.take().unwrap(); let mut err = child.stderr.take().unwrap();
    let reader = thread::spawn(move || { let mut buf=Vec::new(); out.read_to_end(&mut buf).map(|_|buf) });
    let errors = thread::spawn(move || { let mut buf=Vec::new(); err.read_to_end(&mut buf).map(|_|buf) });
    let status = loop {
        if cancel.load(Ordering::Relaxed) { let _=child.kill(); let _=child.wait(); break Err("Cancelled.".to_owned()); }
        match child.try_wait() { Ok(Some(s))=>break Ok(s), Ok(None)=>thread::sleep(Duration::from_millis(20)), Err(e)=>{ let _=child.kill(); let _=child.wait(); break Err(e.to_string()); } }
    };
    let stdout=reader.join().map_err(|_|"Output reader failed".to_owned())?.map_err(|e|e.to_string())?;
    let stderr=errors.join().map_err(|_|"Error reader failed".to_owned())?.map_err(|e|e.to_string())?;
    if !status?.success() { return Err(format!("FFmpeg/FFprobe failed: {}", String::from_utf8_lossy(&stderr))); }
    Ok(stdout)
}
fn numeric(v: &Value) -> Option<f64> { v.as_f64().or_else(||v.as_str()?.parse().ok()).filter(|x|x.is_finite() && *x>0.) }
pub fn probe(path: &Path) -> Result<Vec<Track>> {
    let path=path.canonicalize().map_err(|e|format!("{}: {e}",path.display()))?;
    if !path.is_file() { return Err("Choose a media file.".into()); }
    let mut c=Command::new(tool("ffprobe")); c.args(["-v","error","-show_streams","-show_format","-of","json"]).arg(&path);
    let data: Value=serde_json::from_slice(&run(c,&AtomicBool::new(false))?).map_err(|e|e.to_string())?;
    let mut tracks=Vec::new();
    for s in data["streams"].as_array().into_iter().flatten() {
        if s["codec_type"].as_str()!=Some("audio") { continue; }
        let Some(index)=s["index"].as_u64() else {continue};
        let tag=&s["tags"]; let lang=tag["language"].as_str().unwrap_or("und"); let title=tag["title"].as_str().unwrap_or("");
        let codec=s["codec_name"].as_str().unwrap_or("?"); let channels=s["channels"].as_u64().unwrap_or(0);
        let duration=numeric(&s["duration"]).or_else(||numeric(&data["format"]["duration"])).unwrap_or(0.);
        tracks.push(Track{path:path.clone(),index:index as usize,label:format!("#{index} | {lang} | {codec} | {channels}ch | {title}"),duration,language:lang.into()});
    }
    if tracks.is_empty() { Err("No audio tracks found.".into()) } else { Ok(tracks) }
}
fn decode(track:&Track,start:f64,length:f64,cancel:&AtomicBool)->Result<Vec<[f32;2]>> {
    let mut c=Command::new(tool("ffmpeg")); c.args(["-nostdin","-v","error","-ss",&format!("{start:.6}"),"-i"]).arg(&track.path)
        .args(["-map",&format!("0:{}",track.index),"-vn","-sn","-dn","-t",&format!("{length:.6}"),"-ac","2","-af","aresample=8000:async=1:first_pts=0","-ar","8000","-f","f32le","-"]);
    let raw=run(c,cancel)?;
    if raw.len()%8!=0 { return Err("Incomplete PCM sample.".into()); }
    Ok(raw.chunks_exact(8).map(|b|[f32::from_le_bytes(b[0..4].try_into().unwrap()),f32::from_le_bytes(b[4..8].try_into().unwrap())]).collect())
}
// Exact scipy.signal.butter(3, [100,3200], fs=8000, btype="bandpass", output="sos") coefficients from 1.1.
const SOS:[[f64;5];3]=[
    [0.48537736630052969,0.97075473260105938,0.48537736630052969,1.2512981269442531,0.55080141257811421],
    [1.,0.,-1.,-0.42270291363747126,-0.46100631442731815],
    [1.,-2.,1.,-1.9194575466685553,0.92546679535148946],
];
fn feature(audio:&[[f32;2]],side:bool)->Option<Vec<f64>> {
    if audio.is_empty(){return None;}
    let mut x:Vec<f64>=audio.iter().map(|a| if side { ((a[0]-a[1])*0.5) as f64 } else { ((a[0]+a[1])*0.5) as f64 }).collect();
    let mean=x.iter().sum::<f64>()/x.len() as f64;
    if !mean.is_finite() || x.iter().map(|v|(v-mean).powi(2)).sum::<f64>()/x.len() as f64<=1e-10 {return None;}
    for [b0,b1,b2,a1,a2] in SOS { let(mut z1,mut z2)=(0.,0.); for v in &mut x {let y=b0* *v+z1; z1=b1* *v-a1*y+z2; z2=b2* *v-a2*y; *v=y;} }
    Some(x)
}
fn correlate(x:&[f64],y:&[f64],planner:&mut FftPlanner<f64>)->Vec<f64> {
    let n=x.len(); let m=y.len(); let size=(n+m-1).next_power_of_two();
    let mut a=vec![Complex::new(0.,0.);size]; let mut b=a.clone();
    for (z,v) in a.iter_mut().zip(y){z.re=*v;} for (z,v) in b.iter_mut().zip(x.iter().rev()){z.re=*v;}
    let f=planner.plan_fft_forward(size); f.process(&mut a); f.process(&mut b);
    for (z,w) in a.iter_mut().zip(b){*z *=w;}
    planner.plan_fft_inverse(size).process(&mut a);
    a[n-1..m].iter().map(|v|v.re/size as f64).collect()
}
pub fn match_audio(reference:&[[f32;2]],target:&[[f32;2]],base:f64,search:f64)->Option<Hit> {
    if reference.len()<RATE*2 || target.len()<reference.len(){return None;}
    let mut planner=FftPlanner::<f64>::new(); let mut best:Option<(f64,Hit)>=None;
    for side in [false,true] {
        let Some(mut x)=feature(reference,side) else {continue}; let Some(y)=feature(target,side) else {continue};
        let n=x.len(); let mean=x.iter().sum::<f64>()/n as f64; for v in &mut x{*v-=mean;}
        let energy=x.iter().map(|v|v*v).sum::<f64>().max(1e-15);
        let mut c=correlate(&x,&y,&mut planner); let mut sums=Vec::with_capacity(y.len()+1); let mut sq=Vec::with_capacity(y.len()+1); sums.push(0.);sq.push(0.);
        for v in y{ sums.push(sums.last().unwrap()+v); sq.push(sq.last().unwrap()+v*v); }
        for (i,v) in c.iter_mut().enumerate(){ let s=sums[i+n]-sums[i]; let var=(sq[i+n]-sq[i]-s*s/n as f64).max(1e-15); *v=(*v/(var*energy).sqrt()).abs().min(1.); }
        let lo=((base-search)*RATE as f64).ceil().max(0.) as usize;
        let hi=((base+search)*RATE as f64).floor().min((c.len()-1) as f64); if hi<lo as f64 {continue;} let hi=hi as usize;
        let mut k=lo; for i in lo..=hi{if c[i]>c[k]{k=i;}}
        let peak=c[k]; let ex=(0.05*RATE as f64) as usize;
        let alt=c[lo..k.saturating_sub(ex).max(lo)].iter().chain(c[(k+ex).min(hi+1)..hi+1].iter()).copied().fold(0.,f64::max);
        let ratio=peak/alt.max(1e-9); let mut frac=0.;
        if k>0 && k+1<c.len(){let den=c[k-1]-2.*c[k]+c[k+1]; if den<0. {frac=(0.5*(c[k-1]-c[k+1])/den).clamp(-0.5,0.5);}}
        if peak>=0.16 && ratio>=1.12 {let score=peak*ratio.min(2.); let hit=Hit{delay_ms:(base-(k as f64+frac)/RATE as f64)*1000.,correlation:peak,peak_ratio:ratio,feature:(if side{"side"}else{"mid"}).into()}; if best.as_ref().map_or(true,|(s,_)|score>*s){best=Some((score,hit));}}
    }
    best.map(|(_,h)|h)
}
pub fn summarize(name:&str,mut rows:Vec<Sample>)->Comparison {
    rows.sort_by(|a,b|a.time.total_cmp(&b.time)); let good:Vec<_>=rows.iter().filter_map(|s|Some((s.time,s.hit.as_ref()?.delay_ms))).collect();
    let mut vals:Vec<_>=good.iter().map(|(_,d)|*d).collect(); vals.sort_by(f64::total_cmp); let matched=vals.len(); let total=rows.len();
    let (delay,spread)=if matched==0{(None,None)}else{(Some((vals[(matched-1)/2]+vals[matched/2])/2.),Some(vals[matched-1]-vals[0]))};
    let drift=if matched>=3 {let mt=good.iter().map(|(t,_)|t).sum::<f64>()/matched as f64; let md=good.iter().map(|(_,d)|d).sum::<f64>()/matched as f64; let den=good.iter().map(|(t,_)|(t-mt).powi(2)).sum::<f64>(); if den>0.{Some(good.iter().map(|(t,d)|(t-mt)*(d-md)).sum::<f64>()/den*3600.)}else{None}}else{None};
    let status=if matched<3 || matched<(total+1)/2 {Status::Insufficient} else if spread.unwrap_or(f64::INFINITY)<=5. {Status::Consistent}else{Status::Variable};
    Comparison{name:name.into(),samples:rows,matched,total,delay_ms:delay,spread_ms:spread,drift_ms_per_hour:drift,status}
}
fn compare(name:&str,reference:&Track,target:&Track,settings:Settings,pool:&rayon::ThreadPool,cancel:&AtomicBool,emit:&(impl Fn(Event)+Sync))->Result<Comparison>{
    let duration=reference.duration.min(target.duration); let seconds=settings.seconds.min(duration/3.);
    if !duration.is_finite() || seconds<2. {return Err("Unknown duration or audio shorter than six seconds.".into());}
    let end=(duration-seconds-0.3).max(0.); let start=(settings.search+0.3).max(0.3).min(end/3.); let stop=start.max(end-(settings.search+0.3).min(end/3.));
    let points:Vec<f64>=if stop>start{(0..settings.windows).map(|i|((start+(stop-start)*i as f64/(settings.windows-1) as f64)*1000.).round()/1000.).collect()}else{vec![start]};
    emit(Event::Stage(name.into()));
    let rows:Result<Vec<_>>=pool.install(||points.par_iter().map(|&t|{
        if cancel.load(Ordering::Relaxed){return Err("Cancelled.".into());}
        let astart=(t-settings.search).max(0.); let aend=target.duration.min(t+seconds+settings.search);
        let x=decode(reference,t,seconds,cancel)?; let y=decode(target,astart,aend-astart,cancel)?;
        let row=Sample{time:t,hit:match_audio(&x,&y,t-astart,settings.search)};
        if cancel.load(Ordering::Relaxed){return Err("Cancelled.".into());}
        emit(Event::Sample(name.into(),row.clone())); Ok(row)
    }).collect());
    Ok(summarize(name,rows?))
}
pub fn recommend(comps:&[Comparison],mode:Mode)->(Option<i64>,Option<f64>,String){
    let no=|reason:&str,chain| (None,chain,reason.to_owned());
    if mode==Mode::Direct { let Some(c)=comps.first() else{return no("Missing direct comparison.",None)}; return if c.status==Status::Consistent { (c.delay_ms.map(|d|d.round() as i64),None,"Direct synchronization: consistent matches.".into()) } else {no("Direct alignment is insufficient or variable; no fixed delay.",None)}; }
    if comps.len()!=3{return no("Dub transfer requires three comparisons.",None);}
    let (a,b,d)=(&comps[0],&comps[1],&comps[2]);
    if a.status!=Status::Consistent{return no("Japanese alignment is insufficient or variable; no fixed delay.",None);}
    if b.status!=Status::Consistent{return no("Internal dub alignment is insufficient or variable; no fixed delay.",None);}
    let (Some(x),Some(y))=(a.delay_ms,b.delay_ms) else{return no("Missing delay estimates.",None);}; let chain=x+y;
    if d.status==Status::Variable{return no("Direct verification varies; no fixed delay.",Some(chain));}
    if d.status==Status::Consistent && d.delay_ms.map_or(true,|v|(v-chain).abs()>5.){return no("Japanese-first estimate and direct verification disagree.",Some(chain));}
    (Some(chain.round() as i64),Some(chain),(if d.status==Status::Consistent{"Japanese-first estimate; direct verification agrees."}else{"Japanese-first estimate; direct verification inconclusive. Verify playback."}).into())
}
pub fn analyze(mode:Mode,reference:Track,source:Option<Track>,target:Track,settings:Settings,cancel:&AtomicBool,emit:impl Fn(Event)+Sync)->Result<Report>{
    settings.validate()?;
    if mode==Mode::DubTransfer && source.is_none(){return Err("Select all three required tracks.".into());}
    if mode==Mode::Direct && source.is_some(){return Err("Direct mode requires exactly two tracks.".into());}
    let mut tracks=vec![&reference,&target]; if let Some(s)=&source{tracks.push(s);}
    for (i,a) in tracks.iter().enumerate(){for b in tracks.iter().skip(i+1){if a.path==b.path && a.index==b.index{return Err("Choose distinct audio tracks.".into());}}}
    let pool=rayon::ThreadPoolBuilder::new().num_threads(settings.workers).build().map_err(|e|e.to_string())?;
    let mut comparisons=Vec::new();
    if let Some(s)=&source{ comparisons.push(compare("Reference JP / Source JP",&reference,s,settings,&pool,cancel,&emit)?); comparisons.push(compare("Source JP / Source Dub",s,&target,settings,&pool,cancel,&emit)?); }
    comparisons.push(compare(if mode==Mode::DubTransfer{"Reference JP / Source Dub"}else{"Reference / Target"},&reference,&target,settings,&pool,cancel,&emit)?);
    if cancel.load(Ordering::Relaxed){return Err("Cancelled.".into());}
    let (recommended_delay_ms,japanese_first_delay_ms,reason)=recommend(&comparisons,mode);
    Ok(Report{mode,reference,source_japanese:source,target,settings,comparisons,recommended_delay_ms,japanese_first_delay_ms,reason})
}

#[cfg(test)]
mod tests {
    use super::*;
    fn noise(seed:u64,n:usize)->Vec<f32>{let mut s=seed; (0..n).map(|_|{s=s.wrapping_mul(6364136223846793005).wrapping_add(1); ((s>>32) as u32 as f64/u32::MAX as f64*2.-1.) as f32}).collect()}
    fn stereo(seed:u64,n:usize)->Vec<[f32;2]>{let a=noise(seed,n*2);a.chunks_exact(2).map(|x|[x[0],x[1]]).collect()}
    fn constant(d:f64)->Comparison{summarize("test",(0..4).map(|i|Sample{time:i as f64*60.,hit:Some(Hit{delay_ms:d,correlation:0.9,peak_ratio:2.,feature:"mid".into()})}).collect())}
    #[test] fn signed_delays(){let r=stereo(42,RATE*4);for d in [960.,-425.,0.,31.]{let mut t=vec![[0.,0.];RATE*8];let k=((2.-d/1000.)*RATE as f64).round() as usize;t[k..k+r.len()].copy_from_slice(&r);let hit=match_audio(&r,&t,2.,2.).unwrap();assert!((hit.delay_ms-d).abs()<0.2,"{hit:?}");}}
    #[test] fn dub_side(){let shared=noise(3,RATE*4);let a=noise(4,RATE*4);let b=noise(5,RATE*4);let r:Vec<_>=(0..shared.len()).map(|i|[shared[i]+10.*a[i],-shared[i]+10.*a[i]]).collect();let mut t=vec![[0.,0.];RATE*8];let k=(1.04*RATE as f64).round() as usize;for i in 0..shared.len(){t[k+i]=[shared[i]+10.*b[i],-shared[i]+10.*b[i]];}let h=match_audio(&r,&t,2.,2.).unwrap();assert!((h.delay_ms-960.).abs()<0.2);assert_eq!(h.feature,"side");}
    #[test] fn unrelated(){assert!(match_audio(&stereo(9,RATE*4),&stereo(10,RATE*8),2.,2.).is_none());}
    #[test] fn silence(){assert!(match_audio(&vec![[0.,0.];RATE*4],&vec![[0.,0.];RATE*8],2.,2.).is_none());}
    #[test] fn variable(){let mut c=constant(0.);c.samples[3].hit.as_mut().unwrap().delay_ms=100.;let c=summarize("test",c.samples);assert_eq!(c.status,Status::Variable);assert_eq!(recommend(&[c],Mode::Direct).0,None);}
    #[test] fn japanese_first(){let a=constant(928.731);let b=constant(30.616);assert_eq!(recommend(&[a.clone(),b.clone(),constant(959.642)],Mode::DubTransfer).0,Some(959));assert_eq!(recommend(&[a.clone(),b.clone(),constant(970.)],Mode::DubTransfer).0,None);let empty=summarize("empty",vec![]);assert_eq!(recommend(&[a.clone(),b.clone(),empty.clone()],Mode::DubTransfer).0,Some(959));assert_eq!(recommend(&[a.clone(),empty,constant(960.)],Mode::DubTransfer).0,None);assert_eq!(recommend(&[a,b],Mode::DubTransfer).0,None);}
    #[test] fn direct(){assert_eq!(recommend(&[constant(-425.)],Mode::Direct).0,Some(-425));}
    #[test] fn mandatory_source(){let a=Track{path:"a".into(),index:0,label:"a".into(),duration:30.,language:"jpn".into()};let mut b=a.clone();b.index=1;let err=analyze(Mode::DubTransfer,a,None,b,Settings::default(),&AtomicBool::new(false),|_|{}).unwrap_err();assert!(err.contains("three required"));}
    #[test] fn duplicate_tracks(){let a=Track{path:"a".into(),index:0,label:"a".into(),duration:30.,language:"jpn".into()};assert!(analyze(Mode::Direct,a.clone(),None,a,Settings::default(),&AtomicBool::new(false),|_|{}).unwrap_err().contains("distinct"));}
    #[test] fn old_tanya_recommendation(){let old:Value=serde_json::from_str(include_str!("../fixtures/Tanya_python_1.1_baseline.json")).unwrap();let pairs=["Reference JP ← Source JP","Source JP ← Source Dub","Reference JP ← Source Dub"];let c:Vec<_>=pairs.iter().map(|name|{let old_c=&old["comparisons"][*name];let rows=old_c["samples"].as_array().unwrap().iter().map(|s|Sample{time:s["time"].as_f64().unwrap(),hit:s["delay_ms"].as_f64().map(|d|Hit{delay_ms:d,correlation:s["correlation"].as_f64().unwrap(),peak_ratio:s["peak_ratio"].as_f64().unwrap(),feature:s["feature"].as_str().unwrap().into()})}).collect();summarize(name,rows)}).collect();assert_eq!(recommend(&c,Mode::DubTransfer).0,Some(959));}
}
