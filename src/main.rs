#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
use audiosync::{self as engine, Event, Mode, Report, Sample, Settings, Track, Status};
use eframe::egui::{self, Color32, RichText};
use std::{path::PathBuf, sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc::{self, Receiver, Sender}}, thread, time::Duration};

#[derive(Default, Clone)]
struct Slot { path: Option<PathBuf>, tracks: Vec<Track>, selected: usize }
impl Slot { fn track(&self)->Option<Track>{self.tracks.get(self.selected).cloned()} }
#[derive(serde::Serialize,serde::Deserialize)]
struct Prefs { mode: Mode, settings: Settings, dark: bool }
impl Default for Prefs {fn default()->Self {Self{mode:Mode::DubTransfer,settings:Settings::default(),dark:true}}}
enum Message { Probe(usize,PathBuf,engine::Result<Vec<Track>>), Analysis(Event) }
struct App {
    prefs: Prefs, slots: [Slot;3], drop_role: usize, sender: Sender<Message>, receiver: Receiver<Message>,
    probing: bool, running: bool, cancel: Arc<AtomicBool>, report: Option<Report>, rows: Vec<(String,Sample)>,
    status: String, stage: String, log: Vec<String>, done: usize, total: usize,
}
impl App {
    fn new(cc:&eframe::CreationContext<'_>)->Self {
        let prefs:Prefs=cc.storage.and_then(|s|eframe::get_value(s,"prefs")).unwrap_or_default();
        cc.egui_ctx.set_visuals(if prefs.dark{egui::Visuals::dark()}else{egui::Visuals::light()});
        let (sender,receiver)=mpsc::channel();
        Self{prefs,slots:std::array::from_fn(|_|Slot::default()),drop_role:0,sender,receiver,probing:false,running:false,cancel:Arc::new(AtomicBool::new(false)),report:None,rows:Vec::new(),status:"Select the required audio tracks.".into(),stage:String::new(),log:vec!["Ready. Input media is read-only.".into()],done:0,total:0}
    }
    fn dub(&self)->bool{self.prefs.mode==Mode::DubTransfer}
    fn busy(&self)->bool{self.running||self.probing}
    fn clear(&mut self){self.report=None;self.rows.clear();self.done=0;self.total=0;self.stage.clear();self.status="Ready to calculate when all required tracks are selected.".into();}
    fn role(&self,i:usize)->&'static str { match (self.dub(),i) {(true,0)=>"Reference Japanese (BD)",(true,1)=>"Source Japanese (CR)",(true,2)=>"Source Dub (CR)",(false,0)=>"Reference (keep timing)",_=>"Target (adjust timing)"} }
    fn select_default(&self,i:usize,tracks:&[Track])->usize {
        let lang=if i==2{"eng"}else{"jpn"};
        let lang_matches=|t:&Track| t.language.eq_ignore_ascii_case(lang)|| (lang=="jpn" && t.language=="ja") || (lang=="eng" && t.language=="en");
        let is_other=|t:&Track| self.slots.iter().enumerate().filter(|(j,_)|*j!=i && (self.dub()||*j!=1)).all(|(_,s)|s.track().map_or(true,|a|a.path!=t.path||a.index!=t.index));
        tracks.iter().position(|t|(!self.dub()||lang_matches(t))&&is_other(t)).or_else(||tracks.iter().position(is_other)).unwrap_or(0)
    }
    fn assign(&mut self,i:usize,path:PathBuf,tracks:Vec<Track>){
        let selected=self.select_default(i,&tracks);self.slots[i]=Slot{path:Some(path.clone()),tracks:tracks.clone(),selected};
        if self.dub() && i==1 && self.slots[2].path.is_none(){let selected=self.select_default(2,&tracks);self.slots[2]=Slot{path:Some(path),tracks,selected};}
        self.clear();
    }
    fn load(&mut self,i:usize,path:PathBuf,ctx:&egui::Context){
        if self.busy(){return;}
        self.clear();self.slots[i]=Slot::default();self.probing=true;self.status=format!("Reading {}…",path.display());
        let tx=self.sender.clone();let ctx=ctx.clone();
        thread::spawn(move||{let result=engine::probe(&path);let _=tx.send(Message::Probe(i,path,result));ctx.request_repaint();});
    }
    fn reuse(&mut self,from:usize,to:usize){let s=self.slots[from].clone();if let Some(p)=s.path{self.assign(to,p,s.tracks);}}
    fn poll(&mut self){while let Ok(msg)=self.receiver.try_recv(){match msg{
        Message::Probe(i,path,result)=>{self.probing=false;match result{Ok(tracks)=>{self.log.push(format!("{}: {} tracks",self.role(i),tracks.len()));self.assign(i,path,tracks);},Err(e)=>{self.status=e.clone();self.log.push(e);}}},
        Message::Analysis(e)=>match e{Event::Stage(s)=>{self.stage=s.clone();self.log.push(s);},Event::Sample(name,row)=>{self.rows.push((name,row));self.done+=1;},Event::Done(r)=>{self.status=r.reason.clone();self.log.push(r.reason.clone());self.report=Some(r);self.running=false;self.done=self.total;},Event::Error(e)=>{self.status=e.clone();self.log.push(e);self.running=false;}}
    }}}
    fn selection(&self)->engine::Result<(Track,Option<Track>,Track)>{
        let get=|i:usize|self.slots[i].track().ok_or_else(||format!("Select {}.",self.role(i)));
        let r=get(0)?;let t=get(2)?;let s=if self.dub(){Some(get(1)?)}else{None};
        let mut v=vec![&r,&t];if let Some(x)=&s{v.push(x);}for (i,a) in v.iter().enumerate(){if v.iter().skip(i+1).any(|b|a.path==b.path&&a.index==b.index){return Err("Choose distinct audio tracks for each role.".into());}}
        Ok((r,s,t))
    }
    fn start(&mut self,ctx:&egui::Context){
        if self.busy(){return;}let (r,s,t)=match self.selection(){Ok(v)=>v,Err(e)=>{self.status=e;return;}};
        self.clear();self.running=true;self.total=self.prefs.settings.windows*if self.dub(){3}else{1};self.cancel=Arc::new(AtomicBool::new(false));self.status="Analyzing audio…".into();
        let tx=self.sender.clone();let ctx=ctx.clone();let cancel=self.cancel.clone();let mode=self.prefs.mode;let settings=self.prefs.settings;
        thread::spawn(move||{let emit=|e|{let _=tx.send(Message::Analysis(e));ctx.request_repaint();};let result=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||engine::analyze(mode,r,s,t,settings,&cancel,&emit)));match result{Ok(Ok(report))=>emit(Event::Done(report)),Ok(Err(e))=>emit(Event::Error(e)),Err(_)=>emit(Event::Error("Analysis worker panicked.".into()))}});
    }
    fn file_ui(&mut self,ui:&mut egui::Ui,i:usize,ctx:&egui::Context){
        let title=self.role(i);let mut changed=false;let mut browse=false;
        ui.group(|ui|{ui.set_width(ui.available_width());ui.horizontal(|ui|{ui.strong(title);if self.dub(){ui.weak("Required");}});
            ui.horizontal(|ui|{browse=ui.button("Browse…").clicked();let text=self.slots[i].path.as_ref().map(|p|p.display().to_string()).unwrap_or_else(||"No file selected".into());ui.add(egui::Label::new(text).truncate());});
            let s=&mut self.slots[i];let selected=s.tracks.get(s.selected).map(|t|t.label.as_str()).unwrap_or("Select audio stream").to_owned();
            egui::ComboBox::from_id_salt(("track",i)).width(ui.available_width().max(100.)).selected_text(selected).show_ui(ui,|ui|{for (j,t) in s.tracks.iter().enumerate(){changed|=ui.selectable_value(&mut s.selected,j,&t.label).changed();}});
        });
        if changed{self.clear();}
        if browse {if let Some(p)=rfd::FileDialog::new().add_filter("Media",&["mkv","mka","mp4","m4a","webm","wav","flac","aac","ac3","eac3","opus","ogg","mp3","m2ts","ts"]).add_filter("All files",&["*"]).pick_file(){self.load(i,p,ctx);}}
    }
    fn save_report(&mut self){
        let Some(report)=&self.report else{return;};
        if let Some(path)=rfd::FileDialog::new().set_file_name("audio_sync_report.json").add_filter("JSON",&["json"]).save_file(){
            // Never overwrite an existing file, including input media or an existing report.
            let result=(||->engine::Result<()>{let bytes=serde_json::to_vec_pretty(report).map_err(|e|e.to_string())?;use std::io::Write;let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map_err(|e|format!("Choose a new report filename: {e}"))?;file.write_all(&bytes).map_err(|e|e.to_string())})();
            self.log.push(match result{Ok(())=>format!("Saved {}",path.display()),Err(e)=>e});
        }
    }
}
impl Drop for App{fn drop(&mut self){self.cancel.store(true,Ordering::Relaxed);}}
fn ms(v:Option<f64>)->String{v.map(|d|format!("{d:+.3}")).unwrap_or_else(||"—".into())}
fn clock(t:f64)->String{format!("{:02}:{:02}:{:06.3}",(t/3600.) as u64,(t/60.) as u64%60,t%60.)}
fn graph(ui:&mut egui::Ui,report:&Report){
    for comp in &report.comparisons{
        let pts:Vec<_>=comp.samples.iter().filter_map(|s|Some((s.time,s.hit.as_ref()?.delay_ms))).collect();if pts.is_empty(){continue;}
        ui.label(format!("{} · delay (ms) vs. movie time",comp.name));
        let (rect,_)=ui.allocate_exact_size(egui::vec2(ui.available_width().max(100.),90.),egui::Sense::hover());let p=ui.painter();
        let min=pts.iter().map(|v|v.1).fold(f64::INFINITY,f64::min);let max=pts.iter().map(|v|v.1).fold(f64::NEG_INFINITY,f64::max);let mid=(min+max)/2.;let half=((max-min)/2.).max(2.5);
        let end=comp.samples.last().map(|s|s.time).unwrap_or(1.).max(1.);let area=rect.shrink2(egui::vec2(12.,16.));
        let to_pos=|(t,d):(f64,f64)|egui::pos2(area.left()+area.width()*(t/end) as f32,area.center().y-area.height()*0.5*((d-mid)/half) as f32);
        let color=if comp.status==Status::Consistent{Color32::from_rgb(70,170,135)}else{Color32::from_rgb(220,155,65)};
        p.line_segment([egui::pos2(area.left(),area.center().y),egui::pos2(area.right(),area.center().y)],egui::Stroke::new(1.,ui.visuals().weak_text_color()));
        for pair in pts.windows(2){p.line_segment([to_pos(pair[0]),to_pos(pair[1])],egui::Stroke::new(1.4,color));}for &point in &pts{p.circle_filled(to_pos(point),3.,color);}
        p.text(rect.left_top(),egui::Align2::LEFT_TOP,format!("{:+.2} ms",mid+half),egui::FontId::monospace(11.),ui.visuals().text_color());
        p.text(rect.left_bottom(),egui::Align2::LEFT_BOTTOM,format!("{:+.2} ms",mid-half),egui::FontId::monospace(11.),ui.visuals().text_color());
        p.text(rect.right_bottom(),egui::Align2::RIGHT_BOTTOM,clock(end),egui::FontId::monospace(11.),ui.visuals().text_color());
    }
}
impl eframe::App for App{
    fn save(&mut self,storage:&mut dyn eframe::Storage){eframe::set_value(storage,"prefs",&self.prefs);}
    fn update(&mut self,ctx:&egui::Context,_frame:&mut eframe::Frame){
        self.poll();if self.busy(){ctx.request_repaint_after(Duration::from_millis(100));}
        if ctx.input(|i|i.viewport().close_requested())&&self.running{self.cancel.store(true,Ordering::Relaxed);ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);self.status="Cancelling; close again after analysis stops.".into();}
        let dropped=ctx.input(|i|i.raw.dropped_files.iter().filter_map(|f|f.path.clone()).next());if let Some(p)=dropped{if !self.busy(){self.load(self.drop_role,p,ctx);}}
        egui::TopBottomPanel::top("header").show(ctx,|ui|{ui.horizontal(|ui|{ui.heading("AudioSync 2.0");ui.weak("RUST · NATIVE EGUI");ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if ui.checkbox(&mut self.prefs.dark,"Dark mode").changed(){ctx.set_visuals(if self.prefs.dark{egui::Visuals::dark()}else{egui::Visuals::light()});}});});ui.label("Local audio alignment • MKVToolNix delay in milliseconds");});
        egui::TopBottomPanel::bottom("actions").show(ctx,|ui|{ui.horizontal(|ui|{
            if ui.add_enabled(!self.busy()&&self.selection().is_ok(),egui::Button::new("Calculate delay")).clicked(){self.start(ctx);}
            if ui.add_enabled(self.running,egui::Button::new("Cancel")).clicked(){self.cancel.store(true,Ordering::Relaxed);self.status="Cancelling…".into();}
            let fraction=if self.total>0{self.done as f32/self.total as f32}else{0.};ui.add(egui::ProgressBar::new(fraction.clamp(0.,1.)).show_percentage());
        });ui.label(&self.status);if self.running{ui.weak(&self.stage);}});
        egui::CentralPanel::default().show(ctx,|ui|{egui::ScrollArea::vertical().show(ui,|ui|{
            ui.add_enabled_ui(!self.busy(),|ui|{
                let old=self.prefs.mode;ui.horizontal(|ui|{ui.selectable_value(&mut self.prefs.mode,Mode::DubTransfer,"Dub transfer (3 tracks)");ui.selectable_value(&mut self.prefs.mode,Mode::Direct,"Direct sync (2 tracks)");});if old!=self.prefs.mode{self.drop_role=0;self.clear();}
                ui.weak(if self.dub(){"Compare Japanese audio first; measure the internal dub offset; verify directly."}else{"Compare two audio tracks directly."});
                self.file_ui(ui,0,ctx);if self.dub(){self.file_ui(ui,1,ctx);}self.file_ui(ui,2,ctx);
                ui.horizontal_wrapped(|ui|{if ui.add_enabled(self.slots[0].path.is_some(),egui::Button::new("Use reference file for other tracks")).clicked(){if self.dub(){self.reuse(0,1);}self.reuse(0,2);}
                    if self.dub()&&ui.add_enabled(self.slots[1].path.is_some(),egui::Button::new("Use source JP file for dub")).clicked(){self.reuse(1,2);}
                });
                let drop_text=self.role(self.drop_role);ui.horizontal(|ui|{ui.label("Drop a media file anywhere to load:");egui::ComboBox::from_id_salt("drop_role").selected_text(drop_text).show_ui(ui,|ui|{for i in [0,1,2]{if self.dub()||i!=1{let label=self.role(i);ui.selectable_value(&mut self.drop_role,i,label);}}});});
                ui.separator();ui.strong("Analysis settings");let mut changed=false;ui.horizontal_wrapped(|ui|{
                    ui.label("Search ± sec");changed|=ui.add(egui::DragValue::new(&mut self.prefs.settings.search).range(0.1..=60.).speed(0.5)).changed();
                    ui.label("Windows");changed|=ui.add(egui::DragValue::new(&mut self.prefs.settings.windows).range(3..=48)).changed();
                    ui.label("Window sec");changed|=ui.add(egui::DragValue::new(&mut self.prefs.settings.seconds).range(2.0..=45.)).changed();
                    ui.label("Workers");changed|=ui.add(egui::DragValue::new(&mut self.prefs.settings.workers).range(1..=4)).changed();
                });if changed{self.clear();}
            });
            ui.separator();ui.group(|ui|{ui.set_width(ui.available_width());ui.weak("MKVToolNix · Delay (in ms)");let delay=self.report.as_ref().and_then(|r|r.recommended_delay_ms);
                ui.horizontal_wrapped(|ui|{let label=delay.map(|v|format!("{v:+} ms")).unwrap_or_else(||if self.report.is_some(){"No fixed delay".into()}else{"—".into()});ui.label(RichText::new(label).size(32.).strong());if ui.add_enabled(delay.is_some(),egui::Button::new("Copy delay")).clicked(){if let Some(v)=delay{ctx.copy_text(v.to_string());self.log.push(format!("Copied {v} ms"));}}if ui.add_enabled(self.report.is_some(),egui::Button::new("Save JSON report…")).clicked(){self.save_report();}});
                ui.label(&self.status);
            });
            if let Some(report)=&self.report{ui.add_space(6.);ui.strong("Comparison summary");egui::Grid::new("summary").striped(true).show(ui,|ui|{for h in ["Comparison","Median ms","Spread ms","Matches","Status"]{ui.strong(h);}ui.end_row();for c in &report.comparisons{ui.label(&c.name);ui.monospace(ms(c.delay_ms));ui.monospace(ms(c.spread_ms));ui.label(format!("{}/{}",c.matched,c.total));ui.label(format!("{:?}",c.status));ui.end_row();}});ui.collapsing("Synchronization plots",|ui|graph(ui,report));}
            ui.collapsing(format!("Sample diagnostics ({})",self.rows.len()),|ui|{egui::ScrollArea::both().id_salt("samples").max_height(280.).show(ui,|ui|{egui::Grid::new("samples_grid").striped(true).show(ui,|ui|{for h in ["Comparison","Time","Delay ms","Correlation","Peak ratio","Feature"]{ui.strong(h);}ui.end_row();let mut rows=self.rows.iter().collect::<Vec<_>>();rows.sort_by(|a,b|a.0.cmp(&b.0).then(a.1.time.total_cmp(&b.1.time)));for (name,s) in rows{ui.label(name);ui.monospace(clock(s.time));if let Some(h)=&s.hit{ui.monospace(ms(Some(h.delay_ms)));ui.monospace(format!("{:.3}",h.correlation));ui.monospace(format!("{:.2}",h.peak_ratio));ui.label(&h.feature);}else{for _ in 0..4{ui.label("—");}}ui.end_row();}});});});
            ui.collapsing("Diagnostic log",|ui|{for line in self.log.iter().rev().take(100).rev(){ui.label(line);}});
        });});
    }
}
fn main()->eframe::Result<()> {eframe::run_native("AudioSync 2.0",eframe::NativeOptions{viewport:egui::ViewportBuilder::default().with_inner_size([1000.,850.]).with_min_inner_size([760.,600.]),..Default::default()},Box::new(|cc|Ok(Box::new(App::new(cc)))))}
