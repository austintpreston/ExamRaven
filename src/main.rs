mod ai;
mod ingest;
mod model;
mod ollama;
mod rag;
mod theme;
mod ui;

use ai::{GenReq, JobKind, JobMsg, Tx};
use eframe::egui::{self, Color32, RichText};
use model::*;
use ollama::Client;
use rag::{ChunkRec, Index};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

// ---------- Sessions ----------

struct CardSession {
    title: String,
    queue: VecDeque<String>,
    revealed: bool,
    done: usize,
    total: usize,
}

#[derive(PartialEq, Clone, Copy)]
enum Stage {
    Ask,
    Feedback,
    Lesson,
}

struct ExamSession {
    queue: VecDeque<String>,
    current: Option<String>,
    picked: Option<usize>,
    stage: Stage,
    last_ok: bool,
    remedial: bool,
    pending_remedial: Option<String>,
    retried: HashSet<String>,
    correct: usize,
    answered: usize,
    total: usize,
}

struct Turn {
    q: String,
    a: Option<String>,
    sources: Vec<String>,
}

#[derive(Default)]
struct AskState {
    input: String,
    turns: Vec<Turn>,
}

enum Screen {
    Dashboard,
    Topics,
    Settings,
    Course,
    Ask(AskState),
    Cards(CardSession),
    Exam(ExamSession),
}

struct Keys {
    x: bool,
    space: bool,
    enter: bool,
    esc: bool,
    num: Option<usize>,
}

// ---------- App ----------

struct App {
    bank: Bank,
    progress: Progress,
    manifest: Manifest,
    settings: Settings,
    index: Arc<Index>,
    screen: Screen,
    status: String,
    dir: PathBuf,
    tx: Tx,
    rx: Receiver<JobMsg>,
    bank_job: bool,
    logs: Vec<String>,
    ollama: Option<Result<Vec<String>, String>>,
    coach: String,
    coach_busy: bool,
    explain: Option<(String, Option<String>)>,
    started_sync: bool,
    last_fp: u64,
    last_poll: Instant,
    logo: Option<egui::TextureHandle>,
}

fn data_dir() -> PathBuf {
    let Ok(home) = std::env::var("HOME") else {
        return PathBuf::from("data");
    };
    let base = PathBuf::from(&home).join("Library/Application Support/ExamRaven");
    let old = PathBuf::from(&home).join("Library/Application Support/ExamPrep");
    if !base.exists() {
        let _ = std::fs::create_dir_all(&base);
        // v1.0 was called ExamPrep: carry progress, bank and settings over once.
        if let Ok(rd) = std::fs::read_dir(&old) {
            for e in rd.flatten() {
                let _ = std::fs::copy(e.path(), base.join(e.file_name()));
            }
        }
    }
    base
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn write_json<T: serde::Serialize>(p: &Path, v: &T) {
    if let Ok(s) = serde_json::to_string_pretty(v) {
        let _ = std::fs::write(p, s);
    }
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::apply(&cc.egui_ctx);
        theme::fonts(&cc.egui_ctx);
        let logo = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon_256.png"))
            .ok()
            .map(|i| {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [i.width as usize, i.height as usize],
                    &i.rgba,
                );
                cc.egui_ctx
                    .load_texture("logo", img, egui::TextureOptions::LINEAR)
            });
        let dir = data_dir();
        let (stx, rx) = mpsc::channel();
        let mut app = App {
            index: Arc::new(
                read_json::<Vec<ChunkRec>>(&dir.join("index.json"))
                    .map(Index::build)
                    .unwrap_or_default(),
            ),
            bank: read_json(&dir.join("bank.json")).unwrap_or_default(),
            progress: read_json(&dir.join("progress.json")).unwrap_or_default(),
            manifest: read_json(&dir.join("manifest.json")).unwrap_or_default(),
            settings: read_json(&dir.join("settings.json")).unwrap_or_default(),
            screen: Screen::Dashboard,
            status: String::new(),
            dir,
            tx: Tx {
                tx: stx,
                ctx: cc.egui_ctx.clone(),
            },
            rx,
            bank_job: false,
            logs: Vec::new(),
            ollama: None,
            coach: String::new(),
            coach_busy: false,
            explain: None,
            started_sync: false,
            last_fp: 0,
            last_poll: Instant::now(),
            logo,
        };
        if app.manifest.version != PIPELINE_VERSION {
            app.wipe_derived(); // older versions generated material from everything; rebuild with the filtered pipeline
        }
        app.probe();
        if let Ok(start) = std::env::var("EXAMRAVEN_START") {
            app.dev_start(&start); // developer hook used for screenshots
        }
        app
    }

    /// Forget everything the pipeline derived (keeps hand-imported material and your progress).
    fn wipe_derived(&mut self) {
        self.bank.cards.retain(|c| c.source.is_empty());
        self.bank.questions.retain(|q| q.source.is_empty());
        self.bank.topics.retain(|t| t.sources.is_empty());
        self.index = Arc::new(Index::default());
        self.manifest = Manifest {
            version: PIPELINE_VERSION,
            ..Default::default()
        };
        self.save();
        self.save_index();
    }
    fn save_index(&self) {
        write_json(&self.dir.join("index.json"), &self.index.recs());
    }

    fn save(&self) {
        write_json(&self.dir.join("bank.json"), &self.bank);
        write_json(&self.dir.join("progress.json"), &self.progress);
        write_json(&self.dir.join("manifest.json"), &self.manifest);
    }
    fn save_settings(&self) {
        write_json(&self.dir.join("settings.json"), &self.settings);
    }
    fn push_log(&mut self, s: String) {
        self.logs.push(s);
        if self.logs.len() > 200 {
            self.logs.remove(0);
        }
    }

    // ---------- background jobs ----------

    fn client(&self) -> Client {
        Client {
            url: self.settings.ollama_url.clone(),
            model: self.settings.model.clone(),
        }
    }

    fn ai_ready(&self) -> bool {
        matches!(self.ollama, Some(Ok(_)))
    }

    fn probe(&self) {
        let (tx, url) = (self.tx.clone(), self.settings.ollama_url.clone());
        std::thread::spawn(move || tx.send(JobMsg::Models(Client::models(&url))));
    }

    fn start_sync(&mut self, ai: bool) {
        if self.bank_job {
            return;
        }
        let dir = PathBuf::from(self.settings.content_dir.trim());
        if !dir.is_dir() {
            self.status = "Set your content folder in Settings first.".into();
            return;
        }
        self.bank_job = true;
        let ctx = ingest::SyncCtx {
            client: self.client(),
            dir,
            man: self.manifest.clone(),
            bank: self.bank.clone(),
            index: self.index.clone(),
            settings: self.settings.clone(),
            ai,
        };
        let tx = self.tx.clone();
        std::thread::spawn(move || match ingest::run_sync(&tx, ctx) {
            Ok(()) => tx.send(JobMsg::Finished(JobKind::Sync)),
            Err(e) => tx.send(JobMsg::Failed(JobKind::Sync, e)),
        });
    }

    fn start_ask(&mut self, question: String) {
        let (tx, client, idx) = (self.tx.clone(), self.client(), self.index.clone());
        std::thread::spawn(move || match ai::ask(&client, &idx, &question) {
            Ok((text, sources)) => tx.send(JobMsg::Answer { text, sources }),
            Err(e) => tx.send(JobMsg::Failed(JobKind::Ask, e)),
        });
    }

    fn seen_map(&self) -> HashMap<String, u32> {
        let mut m = HashMap::new();
        for a in &self.progress.history {
            *m.entry(a.qid.clone()).or_insert(0) += 1;
        }
        m
    }

    /// Writes fresh questions for the weakest topics, using your mastery and recent mistakes.
    fn start_generate(&mut self, force: bool) {
        if self.bank_job {
            return;
        }
        let seen = self.seen_map();
        let mut reqs = Vec::new();
        for t in self.ranked().into_iter().take(3) {
            let qs: Vec<&Question> = self
                .bank
                .questions
                .iter()
                .filter(|q| q.topic_id == t.id)
                .collect();
            let unseen = qs
                .iter()
                .filter(|q| q.remedial_for.is_none() && !seen.contains_key(&q.id))
                .count();
            if !force && unseen >= 4 {
                continue;
            }
            let mastery = self.progress.mastery_of(&t.id);
            let misses: Vec<Miss> = self
                .progress
                .misses
                .iter()
                .rev()
                .filter(|m| m.topic == t.id)
                .take(4)
                .cloned()
                .collect();
            reqs.push(GenReq {
                stems: qs.iter().map(|q| q.stem.clone()).collect(),
                misses,
                want: if mastery < 40.0 { 4 } else { 3 },
                mastery,
                topic: t,
            });
        }
        if reqs.is_empty() {
            if force {
                self.status = "Nothing to generate yet. Sync your content first.".into();
            }
            return;
        }
        self.bank_job = true;
        let (tx, client, idx) = (self.tx.clone(), self.client(), self.index.clone());
        let (style, examples) = self.manifest.style_text();
        std::thread::spawn(move || {
            match ai::generate(&tx, &client, &idx, reqs, &style, &examples) {
                Ok(()) => tx.send(JobMsg::Finished(JobKind::Generate)),
                Err(e) => tx.send(JobMsg::Failed(JobKind::Generate, e)),
            }
        });
    }

    fn start_coach(&mut self) {
        if self.coach_busy {
            return;
        }
        self.coach_busy = true;
        self.coach.clear();
        let mut s = String::from("STUDENT STATS (weakest priority first):\n");
        for t in self.ranked() {
            let st = self.progress.stats.get(&t.id).cloned().unwrap_or_default();
            let trend = match self.progress.trend(&t.id) {
                Some(d) if d > 0.2 => "improving",
                Some(d) if d < -0.2 => "slipping",
                Some(_) => "steady",
                None => "not enough data",
            };
            s.push_str(&format!(
                "- {}: mastery {:.0}%, {}/{} correct, trend {trend}\n",
                t.title,
                self.progress.mastery_of(&t.id),
                st.correct,
                st.attempts
            ));
        }
        s.push_str("RECENT MISTAKES:\n");
        for m in self.progress.misses.iter().rev().take(6) {
            s.push_str(&format!(
                "- {} (chose '{}', correct '{}')\n",
                m.stem, m.picked, m.correct
            ));
        }
        let (tx, client) = (self.tx.clone(), self.client());
        std::thread::spawn(move || match ai::coach(&client, &s) {
            Ok(t) => tx.send(JobMsg::Coach(t)),
            Err(e) => tx.send(JobMsg::Failed(JobKind::Coach, e)),
        });
    }

    fn start_explain(&mut self, q: &Question, picked: String, topic: Option<Topic>) {
        let Some(topic) = topic else { return };
        self.explain = Some((q.id.clone(), None));
        let (tx, client, q, idx) = (
            self.tx.clone(),
            self.client(),
            q.clone(),
            self.index.clone(),
        );
        std::thread::spawn(
            move || match ai::explain(&client, &topic, &q, &picked, &idx) {
                Ok(text) => tx.send(JobMsg::Explanation {
                    qid: q.id.clone(),
                    text,
                }),
                Err(e) => tx.send(JobMsg::Failed(JobKind::Explain, e)),
            },
        );
    }

    fn drain(&mut self) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                JobMsg::Log(s) => self.push_log(s),
                JobMsg::Indexed { rel, entry, chunks } => {
                    self.bank.remove_source(&rel);
                    Arc::make_mut(&mut self.index).replace_file(&rel, chunks);
                    self.manifest.files.insert(rel, entry);
                    recompute_weights(&mut self.bank, &self.manifest);
                    self.save();
                    self.save_index();
                }
                JobMsg::EntryUpdated { rel, entry } => {
                    self.manifest.files.insert(rel, entry);
                    recompute_weights(&mut self.bank, &self.manifest);
                    self.save();
                }
                JobMsg::FileRemoved(rel) => {
                    self.bank.remove_source(&rel);
                    Arc::make_mut(&mut self.index).replace_file(&rel, vec![]);
                    self.manifest.files.remove(&rel);
                    recompute_weights(&mut self.bank, &self.manifest);
                    self.save();
                    self.save_index();
                }
                JobMsg::Topics(ts) => {
                    let ts: Vec<Topic> = ts
                        .into_iter()
                        .filter(|t| !self.settings.excluded_topics.contains(&t.id))
                        .collect();
                    self.bank.merge(Bank {
                        topics: ts,
                        ..Default::default()
                    });
                    recompute_weights(&mut self.bank, &self.manifest);
                    self.save();
                }
                JobMsg::TopicBuilt {
                    topic,
                    cards,
                    questions,
                } => {
                    if !self.settings.excluded_topics.contains(&topic.id) {
                        let cards = cards
                            .into_iter()
                            .filter(|c| !self.settings.blocked.contains(&c.id))
                            .collect();
                        let questions = questions
                            .into_iter()
                            .filter(|q| !self.settings.blocked.contains(&q.id))
                            .collect();
                        self.bank.replace_topic_build(topic, cards, questions);
                        recompute_weights(&mut self.bank, &self.manifest);
                        self.save();
                    }
                }
                JobMsg::TopicDropped(id) => {
                    self.bank.remove_topic(&id);
                    self.save();
                }
                JobMsg::Questions(qs) => {
                    let qs = qs
                        .into_iter()
                        .filter(|q| !self.settings.blocked.contains(&q.id))
                        .collect();
                    self.bank.merge(Bank {
                        questions: qs,
                        ..Default::default()
                    });
                    self.save();
                }
                JobMsg::Explanation { qid, text } => {
                    if let Some((id, t)) = &mut self.explain {
                        if *id == qid {
                            *t = Some(text);
                        }
                    }
                }
                JobMsg::Answer { text, sources } => {
                    if let Screen::Ask(st) = &mut self.screen {
                        if let Some(t) = st.turns.iter_mut().rev().find(|t| t.a.is_none()) {
                            t.a = Some(text);
                            t.sources = sources;
                        }
                    }
                }
                JobMsg::Coach(t) => {
                    self.coach = t;
                    self.coach_busy = false;
                }
                JobMsg::Models(r) => self.ollama = Some(r),
                JobMsg::Folder(p) => self.set_content_dir(&p),
                JobMsg::Finished(k) => {
                    if matches!(k, JobKind::Sync | JobKind::Generate) {
                        self.bank_job = false;
                    }
                    self.push_log(format!("{k:?} finished."));
                }
                JobMsg::Failed(k, e) => {
                    match k {
                        JobKind::Sync | JobKind::Generate => self.bank_job = false,
                        JobKind::Ask => {
                            if let Screen::Ask(st) = &mut self.screen {
                                if let Some(t) = st.turns.iter_mut().rev().find(|t| t.a.is_none()) {
                                    t.a = Some(format!("The AI couldn't answer: {e}"));
                                }
                            }
                        }
                        JobKind::Coach => {
                            self.coach_busy = false;
                            self.coach = format!("Coach unavailable: {e}");
                        }
                        JobKind::Explain => {
                            if let Some((_, t)) = &mut self.explain {
                                if t.is_none() {
                                    *t = Some(format!("The AI couldn't answer: {e}"));
                                }
                            }
                        }
                    }
                    self.status = e.clone();
                    self.push_log(format!("{k:?} failed: {e}"));
                }
            }
        }
    }

    /// Detects new/changed files (on launch, then every 20s) and syncs automatically.
    fn autosync(&mut self) {
        let dir = PathBuf::from(self.settings.content_dir.trim());
        if !self.settings.auto_sync || self.bank_job || !dir.is_dir() {
            return;
        }
        if self.started_sync && self.last_poll.elapsed() < Duration::from_secs(20) {
            return;
        }
        self.last_poll = Instant::now();
        let fp = ingest::fingerprint(&ingest::scan(&dir));
        if !self.started_sync || fp != self.last_fp {
            self.started_sync = true;
            self.last_fp = fp;
            // First scan of a new folder is offline-only, so you can review what's included before any AI time is spent.
            self.start_sync(!self.manifest.files.is_empty());
        }
    }

    fn import(&mut self, path: &Path) {
        match std::fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|s| serde_json::from_str::<Bank>(&s).map_err(|e| e.to_string()))
        {
            Ok(b) => {
                let (t, c, q) = (b.topics.len(), b.cards.len(), b.questions.len());
                self.bank.merge(b);
                self.save();
                self.status = format!("Imported {t} topics, {c} cards, {q} questions.");
            }
            Err(e) => self.status = format!("Import failed: {e}"),
        }
    }

    // ---------- study logic ----------

    // priority = (100 - mastery) * (1 + lecture weight + quiz weight)
    fn priority(&self, t: &Topic) -> f32 {
        (100.0 - self.progress.mastery_of(&t.id))
            * (1.0 + t.weight.lecture as f32 + t.weight.quiz as f32)
    }

    fn ranked(&self) -> Vec<Topic> {
        let mut v = self.bank.topics.clone();
        v.sort_by(|a, b| {
            self.priority(b)
                .partial_cmp(&self.priority(a))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        v
    }

    fn card_due(&self, c: &Card) -> bool {
        self.progress
            .cards
            .get(&c.id)
            .map(|s| s.due <= today())
            .unwrap_or(true)
    }

    fn build_card_queue(
        &self,
        limit: usize,
        top_topics: Option<usize>,
        ignore_due: bool,
    ) -> Vec<String> {
        let mut out = Vec::new();
        for t in self
            .ranked()
            .into_iter()
            .take(top_topics.unwrap_or(usize::MAX))
        {
            for c in self.bank.cards.iter().filter(|c| c.topic_id == t.id) {
                if ignore_due || self.card_due(c) {
                    out.push(c.id.clone());
                }
            }
        }
        out.truncate(limit);
        out
    }

    // Round-robin across topics (weakest first). Within a topic: unseen questions first, then closest to your target difficulty.
    fn build_exam(&self, n: usize) -> Vec<String> {
        self.build_exam_for(n, None)
    }

    fn build_topic_cards(&self, topic_id: &str) -> Vec<String> {
        self.bank
            .cards
            .iter()
            .filter(|c| c.topic_id == topic_id)
            .map(|c| c.id.clone())
            .collect()
    }

    fn new_cards(&self, title: &str, ids: Vec<String>) -> CardSession {
        CardSession {
            title: title.into(),
            total: ids.len(),
            queue: ids.into(),
            revealed: false,
            done: 0,
        }
    }

    fn new_exam(&self, ids: Vec<String>) -> ExamSession {
        ExamSession {
            total: ids.len(),
            queue: ids.into(),
            current: None,
            picked: None,
            stage: Stage::Ask,
            last_ok: false,
            remedial: false,
            pending_remedial: None,
            retried: HashSet::new(),
            correct: 0,
            answered: 0,
        }
    }

    fn pick_folder(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || match choose_folder() {
            Some(p) => tx.send(JobMsg::Folder(p)),
            None => tx.log("No folder chosen. You can also drag a folder onto the window."),
        });
    }

    fn set_content_dir(&mut self, p: &Path) {
        self.settings.content_dir = p.to_string_lossy().trim_end_matches('/').to_string();
        self.save_settings();
        self.started_sync = false; // triggers an offline scan of the new folder
        self.status = String::new();
        self.push_log(format!("Course folder: {}", self.settings.content_dir));
    }

    fn build_exam_for(&self, n: usize, only: Option<&str>) -> Vec<String> {
        let seen = self.seen_map();
        let mut groups: Vec<Vec<&Question>> = Vec::new();
        for t in self
            .ranked()
            .into_iter()
            .filter(|t| only.is_none_or(|o| o == t.id))
        {
            let m = self.progress.mastery_of(&t.id);
            let target: i32 = if m < 35.0 {
                1
            } else if m < 70.0 {
                2
            } else {
                3
            };
            let mut g: Vec<&Question> = self
                .bank
                .questions
                .iter()
                .filter(|q| q.topic_id == t.id && q.remedial_for.is_none() && q.choices.len() >= 2)
                .collect();
            g.sort_by_key(|q| {
                (
                    seen.get(&q.id).copied().unwrap_or(0),
                    (q.difficulty as i32 - target).abs(),
                )
            });
            groups.push(g);
        }
        let mut out = Vec::new();
        let mut round = 0;
        while out.len() < n && groups.iter().any(|g| round < g.len()) {
            for g in &groups {
                if out.len() < n && round < g.len() {
                    out.push(g[round].id.clone());
                }
            }
            round += 1;
        }
        out
    }

    fn pick_remedial(&self, q: &Question, queue: &VecDeque<String>) -> Option<String> {
        let mut c: Vec<&Question> = self
            .bank
            .questions
            .iter()
            .filter(|x| {
                x.topic_id == q.topic_id
                    && x.id != q.id
                    && x.choices.len() >= 2
                    && !queue.contains(&x.id)
            })
            .collect();
        c.sort_by_key(|x| {
            (
                x.remedial_for.as_deref() != Some(q.id.as_str()),
                x.difficulty,
            )
        });
        c.first().map(|x| x.id.clone())
    }

    fn understanding(&self, t: &Topic) -> (&'static str, Color32) {
        let attempts = self
            .progress
            .stats
            .get(&t.id)
            .map(|s| s.attempts)
            .unwrap_or(0);
        let m = self.progress.mastery_of(&t.id);
        if attempts == 0 {
            ("Not started", theme::TEXT_DIM)
        } else if m < 40.0 {
            ("Shaky", theme::WARN)
        } else if m < 70.0 {
            ("Getting there", theme::INFO)
        } else {
            ("Solid", theme::GOOD)
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain();
        self.autosync();
        ctx.request_repaint_after(Duration::from_secs(2));

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for p in dropped {
            if p.is_dir() {
                self.set_content_dir(&p);
            } else {
                self.import(&p);
            }
        }
        let keys = ctx.input(|i| Keys {
            x: i.key_pressed(egui::Key::X),
            space: i.key_pressed(egui::Key::Space),
            enter: i.key_pressed(egui::Key::Enter),
            esc: i.key_pressed(egui::Key::Escape),
            num: [
                egui::Key::Num1,
                egui::Key::Num2,
                egui::Key::Num3,
                egui::Key::Num4,
                egui::Key::Num5,
                egui::Key::Num6,
            ]
            .iter()
            .position(|k| i.key_pressed(*k)),
        });

        let mut screen = std::mem::replace(&mut self.screen, Screen::Dashboard);
        let mut next: Option<Screen> = None;
        self.sidebar_panel(ctx, &screen, &mut next);
        self.status_panel(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin {
                        left: 36,
                        right: 36,
                        top: 34,
                        bottom: 20,
                    }),
            )
            .show(ctx, |ui| match &mut screen {
                Screen::Dashboard => self.home(ui, &mut next),
                Screen::Topics => self.topics_screen(ui, &mut next),
                Screen::Settings => self.settings_screen(ui),
                Screen::Course => self.course_screen(ui, &mut next),
                Screen::Ask(s) => self.ask_screen(ui, s),
                Screen::Cards(s) => self.cards_screen(ui, s, &keys, &mut next),
                Screen::Exam(s) => self.exam_screen(ui, s, &keys, &mut next),
            });
        if matches!(screen, Screen::Settings) && next.is_some() {
            self.save_settings(); // settings apply when you leave the screen
            self.started_sync = false;
            self.probe();
        }
        let finished_session = matches!(screen, Screen::Cards(_) | Screen::Exam(_))
            && matches!(next, Some(Screen::Dashboard));
        self.screen = next.unwrap_or(screen);
        if finished_session && self.ai_ready() {
            self.start_generate(false); // learn from this session: top up questions for weak topics in the background
        }
    }
}

/// Native macOS folder picker (via the system's own dialog). Returns None on cancel or on other platforms.
fn choose_folder() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let out = std::process::Command::new("osascript")
        .args([
            "-e",
            "POSIX path of (choose folder with prompt \"Choose your course folder\")",
        ])
        .output()
        .ok()?;
    let p = String::from_utf8_lossy(&out.stdout)
        .trim()
        .trim_end_matches('/')
        .to_string();
    (out.status.success() && !p.is_empty()).then(|| PathBuf::from(p))
}

fn main() -> eframe::Result<()> {
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1180.0, 780.0])
        .with_min_inner_size([960.0, 640.0])
        .with_title("ExamRaven")
        .with_fullsize_content_view(true)
        .with_title_shown(false)
        .with_titlebar_shown(false);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon_256.png")) {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "ExamRaven",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
