mod ai;
mod ingest;
mod model;
mod ollama;
mod rag;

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
}

fn data_dir() -> PathBuf {
    let base = std::env::var("HOME")
        .map(|h| PathBuf::from(h).join("Library/Application Support/ExamPrep"))
        .unwrap_or_else(|_| PathBuf::from("data"));
    let _ = std::fs::create_dir_all(&base);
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
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.style_mut(|s| {
            s.spacing.item_spacing = egui::vec2(10.0, 10.0);
            s.spacing.button_padding = egui::vec2(14.0, 8.0);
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
        };
        if app.manifest.version != PIPELINE_VERSION {
            app.wipe_derived(); // older versions generated material from everything; rebuild with the filtered pipeline
        }
        app.probe();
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
        let seen = self.seen_map();
        let mut groups: Vec<Vec<&Question>> = Vec::new();
        for t in self.ranked() {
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
            ("not started", Color32::GRAY)
        } else if m < 40.0 {
            ("shaky", Color32::from_rgb(235, 140, 60))
        } else if m < 70.0 {
            ("getting there", Color32::from_rgb(230, 200, 70))
        } else {
            ("solid", Color32::LIGHT_GREEN)
        }
    }

    // ---------- screens ----------

    fn dashboard(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        ui.horizontal(|ui| {
            let title = if self.bank.course.is_empty() {
                "Final Exam Prep".to_string()
            } else {
                self.bank.course.clone()
            };
            ui.heading(RichText::new(title).size(26.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                match &self.ollama {
                    Some(Ok(_)) => ui.colored_label(
                        Color32::LIGHT_GREEN,
                        format!("AI online: {}", self.settings.model),
                    ),
                    Some(Err(_)) => {
                        ui.colored_label(Color32::LIGHT_RED, "AI offline (see Settings)")
                    }
                    None => ui.label("AI: checking..."),
                };
            });
        });

        if self.bank.topics.is_empty() {
            ui.label("No study material yet. Open Settings, point the app at your content folder, and it will build your study bank with the local AI.");
        } else {
            let due = self.build_card_queue(usize::MAX, None, false).len();
            ui.horizontal(|ui| {
                if ui.button(format!("Study due cards ({due})")).clicked() {
                    let q = self.build_card_queue(30, None, false);
                    if q.is_empty() {
                        self.status = "No cards due. Try a practice exam.".into();
                    } else {
                        *next = Some(Screen::Cards(CardSession {
                            title: "Due cards".into(),
                            queue: q.into(),
                            revealed: false,
                            done: 0,
                        }));
                    }
                }
                if ui.button("Weakest Links (5 min)").clicked() {
                    let q = self.build_card_queue(10, Some(3), true);
                    if q.is_empty() {
                        self.status = "No cards found for your weakest topics.".into();
                    } else {
                        *next = Some(Screen::Cards(CardSession {
                            title: "Weakest Links".into(),
                            queue: q.into(),
                            revealed: false,
                            done: 0,
                        }));
                    }
                }
                if ui.button("Practice exam").clicked() {
                    let q = self.build_exam(10);
                    if q.is_empty() {
                        self.status = "No multiple-choice questions in the bank yet.".into();
                    } else {
                        *next = Some(Screen::Exam(ExamSession {
                            queue: q.into(),
                            current: None,
                            picked: None,
                            stage: Stage::Ask,
                            last_ok: false,
                            remedial: false,
                            pending_remedial: None,
                            retried: HashSet::new(),
                            correct: 0,
                            answered: 0,
                        }));
                    }
                }
            });
        }

        ui.horizontal(|ui| {
            let idle = !self.bank_job;
            if ui
                .add_enabled(
                    idle,
                    egui::Button::new(if idle { "Sync content" } else { "Working..." }),
                )
                .clicked()
            {
                self.started_sync = true;
                self.start_sync(true);
            }
            if ui
                .add_enabled(
                    idle && self.ai_ready() && !self.bank.topics.is_empty(),
                    egui::Button::new("New questions for weak topics"),
                )
                .clicked()
            {
                self.start_generate(true);
            }
            if ui
                .add_enabled(
                    !self.coach_busy && self.ai_ready() && !self.bank.topics.is_empty(),
                    egui::Button::new("Coach report"),
                )
                .clicked()
            {
                self.start_coach();
            }
            if ui
                .add_enabled(
                    self.index.len() > 0 && self.ai_ready(),
                    egui::Button::new("Ask the course"),
                )
                .clicked()
            {
                *next = Some(Screen::Ask(AskState::default()));
            }
            if ui.button("Course").clicked() {
                *next = Some(Screen::Course);
            }
            if ui.button("Settings").clicked() {
                *next = Some(Screen::Settings);
            }
            if self.bank_job || self.coach_busy {
                ui.spinner();
            }
        });

        if !self.manifest.files.is_empty() && self.bank.topics.is_empty() && !self.bank_job {
            ui.colored_label(Color32::from_rgb(230, 200, 70), "Your files are scanned. Open Course to review what's included, then press Sync content to build your study bank.");
        }
        if !self.status.is_empty() {
            ui.colored_label(Color32::LIGHT_BLUE, &self.status);
        }
        if self.coach_busy || !self.coach.is_empty() {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.label(RichText::new("Coach").strong());
                if self.coach_busy {
                    ui.label("Reviewing your performance...");
                } else {
                    ui.label(&self.coach);
                }
            });
        }
        if !self.logs.is_empty() {
            ui.collapsing("Activity", |ui| {
                for l in self.logs.iter().rev().take(10) {
                    ui.small(l);
                }
            });
        }

        ui.separator();
        ui.label(RichText::new("Topics (highest priority first)").strong());
        egui::ScrollArea::vertical()
            .max_height((ui.available_height() - 60.0).max(120.0))
            .show(ui, |ui| {
                for t in self.ranked() {
                    let m = self.progress.mastery_of(&t.id);
                    let cards: Vec<&Card> = self
                        .bank
                        .cards
                        .iter()
                        .filter(|c| c.topic_id == t.id)
                        .collect();
                    let due = cards.iter().filter(|c| self.card_due(c)).count();
                    let nq = self
                        .bank
                        .questions
                        .iter()
                        .filter(|q| q.topic_id == t.id)
                        .count();
                    let (label, col) = self.understanding(&t);
                    let trend = self.progress.trend(&t.id).map(|d| {
                        if d > 0.2 {
                            ("improving", Color32::LIGHT_GREEN)
                        } else if d < -0.2 {
                            ("slipping", Color32::LIGHT_RED)
                        } else {
                            ("steady", Color32::GRAY)
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.add_sized([230.0, 20.0], egui::Label::new(&t.title).truncate());
                        ui.add(
                            egui::ProgressBar::new(m / 100.0)
                                .desired_width(140.0)
                                .text(format!("{m:.0}%")),
                        );
                        ui.add_sized(
                            [95.0, 20.0],
                            egui::Label::new(RichText::new(label).color(col)),
                        );
                        if let Some((txt, c)) = trend {
                            ui.add_sized(
                                [70.0, 20.0],
                                egui::Label::new(RichText::new(txt).color(c)),
                            );
                        }
                        ui.small(format!(
                            "L{} Q{} | {} cards ({} due) | {} questions",
                            t.weight.lecture,
                            t.weight.quiz,
                            cards.len(),
                            due,
                            nq
                        ));
                    });
                }
            });
    }

    fn course_screen(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        ui.horizontal(|ui| {
            ui.heading("Course scope");
            if ui.button("Back").clicked() {
                *next = Some(Screen::Dashboard);
            }
        });
        ui.label("Lectures decide what is examinable. Quizzes show how it is tested. The textbook adds depth. Administrative text (syllabus, schedule, grading) is filtered out automatically; override anything below.");
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!self.bank_job, egui::Button::new("Scan files (no AI)"))
                .clicked()
            {
                self.started_sync = true;
                self.start_sync(false);
            }
            if ui
                .add_enabled(
                    !self.bank_job && self.ai_ready(),
                    egui::Button::new("Build study bank (AI)"),
                )
                .clicked()
            {
                self.started_sync = true;
                self.start_sync(true);
            }
            if ui
                .add_enabled(!self.bank_job, egui::Button::new("Rebuild everything"))
                .clicked()
            {
                self.wipe_derived();
                self.started_sync = true;
                self.start_sync(self.ai_ready());
            }
            if self.bank_job {
                ui.spinner();
            }
        });
        if !self.status.is_empty() {
            ui.colored_label(Color32::LIGHT_BLUE, &self.status);
        }
        ui.separator();
        ui.label(RichText::new(format!("Files ({} passages indexed)", self.index.len())).strong());
        let mut rels: Vec<String> = self.manifest.files.keys().cloned().collect();
        rels.sort();
        let mut changed = false;
        egui::ScrollArea::vertical()
            .id_salt("files")
            .max_height(260.0)
            .show(ui, |ui| {
                for rel in rels {
                    let Some(entry) = self.manifest.files.get(&rel).cloned() else {
                        continue;
                    };
                    let (role, include, _) = effective(&rel, &self.settings.rules);
                    let (mut role_now, mut inc) = (role, include);
                    ui.horizontal(|ui| {
                        ui.add_sized([300.0, 20.0], egui::Label::new(&rel).truncate());
                        egui::ComboBox::from_id_salt(("role", &rel))
                            .selected_text(role.name())
                            .width(90.0)
                            .show_ui(ui, |ui| {
                                for r in [Role::Lecture, Role::Quiz, Role::Textbook] {
                                    ui.selectable_value(&mut role_now, r, r.name());
                                }
                            });
                        ui.checkbox(&mut inc, "include");
                        let status = if !entry.note.is_empty() {
                            entry.note.clone()
                        } else {
                            format!(
                                "{} passages used, {} skipped as admin{}",
                                entry.chunks,
                                entry.skipped,
                                if entry.analyzed {
                                    ""
                                } else {
                                    " (not built yet)"
                                }
                            )
                        };
                        ui.small(status);
                    });
                    if role_now != role || inc != include {
                        let rule = self.settings.rules.entry(rel.clone()).or_default();
                        rule.role = Some(role_now.name().to_string());
                        rule.include = Some(inc);
                        changed = true;
                    }
                }
            });
        if changed {
            self.save_settings();
            self.status = "Scope changed. Press Build study bank to apply it.".into();
        }
        ui.separator();
        ui.label(RichText::new("Topics").strong());
        let mut remove: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("topics")
            .max_height(220.0)
            .show(ui, |ui| {
                for t in self.ranked() {
                    let nc = self
                        .bank
                        .cards
                        .iter()
                        .filter(|c| c.topic_id == t.id)
                        .count();
                    let nq = self
                        .bank
                        .questions
                        .iter()
                        .filter(|q| q.topic_id == t.id)
                        .count();
                    ui.horizontal(|ui| {
                        ui.add_sized([280.0, 20.0], egui::Label::new(&t.title).truncate());
                        ui.small(format!(
                            "L{} Q{} | {} passages | {} cards | {} questions",
                            t.weight.lecture,
                            t.weight.quiz,
                            t.evidence.len(),
                            nc,
                            nq
                        ));
                        if ui.small_button("Remove").clicked() {
                            remove = Some(t.id.clone());
                        }
                    });
                }
            });
        if let Some(id) = remove {
            self.bank.remove_topic(&id);
            self.settings.excluded_topics.push(id);
            self.save();
            self.save_settings();
        }
        if !self.settings.excluded_topics.is_empty() {
            ui.horizontal(|ui| {
                ui.small(format!(
                    "{} removed topics stay blocked.",
                    self.settings.excluded_topics.len()
                ));
                if ui.small_button("Restore them").clicked() {
                    self.settings.excluded_topics.clear();
                    self.save_settings();
                }
            });
        }
    }

    fn ask_screen(&mut self, ui: &mut egui::Ui, s: &mut AskState, next: &mut Option<Screen>) {
        ui.horizontal(|ui| {
            ui.heading("Ask the course");
            if ui.button("Back").clicked() {
                *next = Some(Screen::Dashboard);
            }
        });
        ui.small(
            "Answers come only from your lecture notes, past quizzes and textbook, with sources.",
        );
        let r = ui.add(
            egui::TextEdit::singleline(&mut s.input)
                .desired_width(640.0)
                .hint_text("Ask anything about the course, then press Enter"),
        );
        let busy = s.turns.last().map(|t| t.a.is_none()).unwrap_or(false);
        if r.lost_focus()
            && ui.input(|i| i.key_pressed(egui::Key::Enter))
            && !s.input.trim().is_empty()
            && !busy
        {
            let q = s.input.trim().to_string();
            s.input.clear();
            s.turns.push(Turn {
                q: q.clone(),
                a: None,
                sources: vec![],
            });
            self.start_ask(q);
            r.request_focus();
        }
        egui::ScrollArea::vertical()
            .stick_to_bottom(true)
            .show(ui, |ui| {
                for t in &s.turns {
                    ui.label(RichText::new(&t.q).strong());
                    match &t.a {
                        Some(a) => {
                            ui.label(a);
                            if !t.sources.is_empty() {
                                ui.small(format!("Sources: {}", t.sources.join(", ")));
                            }
                        }
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Searching your materials...");
                            });
                        }
                    }
                    ui.separator();
                }
            });
    }

    fn settings_screen(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        ui.heading("Settings");
        ui.label("Content folder (the folder containing your Lecture Notes, Quizzes and Textbook subfolders). You can also drag the folder onto this window.");
        ui.add(
            egui::TextEdit::singleline(&mut self.settings.content_dir)
                .desired_width(560.0)
                .hint_text("/Users/you/Classes/MyCourse"),
        );
        ui.checkbox(
            &mut self.settings.auto_sync,
            "Auto-sync: on launch and whenever files in the folder change",
        );
        ui.checkbox(
            &mut self.settings.git_pull,
            "Run `git pull` in the content folder before each sync",
        );
        ui.separator();
        ui.label(RichText::new("Local AI (Ollama)").strong());
        ui.horizontal(|ui| {
            ui.label("URL");
            ui.add(egui::TextEdit::singleline(&mut self.settings.ollama_url).desired_width(260.0));
            ui.label("Model");
            ui.add(egui::TextEdit::singleline(&mut self.settings.model).desired_width(180.0));
        });
        if let Some(Ok(list)) = &self.ollama {
            egui::ComboBox::from_label("Installed models")
                .selected_text(&self.settings.model)
                .show_ui(ui, |ui| {
                    for m in list {
                        ui.selectable_value(&mut self.settings.model, m.clone(), m);
                    }
                });
            if !list.contains(&self.settings.model) {
                ui.colored_label(
                    Color32::from_rgb(235, 140, 60),
                    format!(
                        "'{}' isn't installed. Run in Terminal:  ollama pull {}",
                        self.settings.model, self.settings.model
                    ),
                );
            } else {
                ui.colored_label(Color32::LIGHT_GREEN, "Connected.");
            }
        } else if let Some(Err(e)) = &self.ollama {
            ui.colored_label(Color32::LIGHT_RED, e);
        }
        ui.small("First-time setup: install Ollama from ollama.com, then run  ollama pull llama3.1:8b  in Terminal.");
        ui.horizontal(|ui| {
            if ui.button("Test connection").clicked() {
                self.ollama = None;
                self.probe();
            }
            if ui.button("Save and close").clicked() {
                self.save_settings();
                self.started_sync = false;
                self.probe();
                *next = Some(Screen::Dashboard);
            }
        });
        ui.separator();
        ui.small(format!("Your progress and study bank live in {} (outside the content folder, so pulling or rebuilding never wipes them).", self.dir.display()));
    }

    fn cards_screen(
        &mut self,
        ui: &mut egui::Ui,
        s: &mut CardSession,
        k: &Keys,
        next: &mut Option<Screen>,
    ) {
        ui.horizontal(|ui| {
            ui.heading(&s.title);
            ui.label(format!("{} done, {} left", s.done, s.queue.len()));
            if ui.button("Exit (Esc)").clicked() {
                *next = Some(Screen::Dashboard);
            }
        });
        if k.esc {
            *next = Some(Screen::Dashboard);
            return;
        }
        let card = s
            .queue
            .front()
            .and_then(|id| self.bank.cards.iter().find(|c| &c.id == id))
            .cloned();
        let Some(card) = card else {
            ui.add_space(30.0);
            ui.label(RichText::new("Session complete.").size(22.0));
            if ui.button("Back to dashboard").clicked() || k.enter {
                *next = Some(Screen::Dashboard);
            }
            return;
        };
        let topic = self
            .bank
            .topics
            .iter()
            .find(|t| t.id == card.topic_id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        ui.label(RichText::new(topic).weak());
        ui.add_space(20.0);
        ui.label(RichText::new(&card.front).size(24.0));
        let mut block = k.x;
        if ui.small_button("Not exam material (X)").clicked() {
            block = true;
        }
        if block {
            self.settings.blocked.push(card.id.clone());
            self.bank.cards.retain(|c| c.id != card.id);
            self.save();
            self.save_settings();
            s.queue.pop_front();
            s.revealed = false;
            return;
        }
        if !s.revealed {
            ui.add_space(20.0);
            if ui.button("Show answer (Space)").clicked() || k.space || k.enter {
                s.revealed = true;
            }
            return;
        }
        ui.separator();
        ui.label(
            RichText::new(&card.back)
                .size(20.0)
                .color(Color32::LIGHT_GREEN),
        );
        if !card.cite.is_empty() {
            ui.small(format!("Source: {}", card.cite));
        }
        ui.add_space(16.0);
        let mut rating = k.num.filter(|n| *n < 4);
        ui.horizontal(|ui| {
            for (i, name) in ["Again", "Hard", "Good", "Easy"].iter().enumerate() {
                if ui.button(format!("{} {}", i + 1, name)).clicked() {
                    rating = Some(i);
                }
            }
        });
        if let Some(r) = rating {
            let again = self.progress.rate_card(&card, r);
            self.save();
            s.queue.pop_front();
            if again {
                s.queue.push_back(card.id.clone());
            } else {
                s.done += 1;
            }
            s.revealed = false;
        }
    }

    fn exam_screen(
        &mut self,
        ui: &mut egui::Ui,
        s: &mut ExamSession,
        k: &Keys,
        next: &mut Option<Screen>,
    ) {
        if k.esc {
            *next = Some(Screen::Dashboard);
            return;
        }
        if s.current.is_none() {
            match s.queue.pop_front() {
                Some(id) => {
                    s.remedial = s.pending_remedial.as_deref() == Some(id.as_str());
                    if s.remedial {
                        s.pending_remedial = None;
                    }
                    s.current = Some(id);
                    s.picked = None;
                    s.stage = Stage::Ask;
                    self.explain = None;
                }
                None => {
                    ui.heading("Exam finished");
                    ui.label(
                        RichText::new(format!("{} / {} correct", s.correct, s.answered)).size(24.0),
                    );
                    if ui.button("Back to dashboard").clicked() || k.enter {
                        *next = Some(Screen::Dashboard);
                    }
                    return;
                }
            }
        }
        let qid = s.current.clone().unwrap_or_default();
        let Some(q) = self.bank.questions.iter().find(|q| q.id == qid).cloned() else {
            s.current = None;
            ui.ctx().request_repaint();
            return;
        };
        let topic = self
            .bank
            .topics
            .iter()
            .find(|t| t.id == q.topic_id)
            .cloned();

        ui.horizontal(|ui| {
            ui.heading(if s.remedial {
                "Warm-up question (easier)"
            } else {
                "Practice exam"
            });
            ui.label(format!("{} left in queue", s.queue.len()));
            if ui.button("Exit (Esc)").clicked() {
                *next = Some(Screen::Dashboard);
            }
        });

        if s.stage == Stage::Lesson {
            let name = topic.as_ref().map(|t| t.title.clone()).unwrap_or_default();
            ui.label(
                RichText::new(format!("Quick lesson: {name}"))
                    .size(22.0)
                    .strong(),
            );
            if let Some(t) = &topic {
                match &t.micro_lesson {
                    Some(m) if !m.text.is_empty() => {
                        ui.label(&m.text);
                        if !m.source.is_empty() {
                            ui.label(RichText::new(format!("Source: {}", m.source)).weak());
                        }
                    }
                    _ => {
                        ui.label(&t.summary);
                    }
                }
                for p in &t.key_points {
                    ui.label(format!("•  {p}"));
                }
                if !t.how_tested.is_empty() {
                    ui.label(RichText::new("How your professor tests this").strong());
                    ui.label(&t.how_tested);
                }
                if let Some(d) = t.deep_dive.first() {
                    ui.label(RichText::new("From the textbook").strong());
                    ui.label(&d.text);
                }
            }
            let ex: Option<Option<String>> = self
                .explain
                .as_ref()
                .filter(|(id, _)| *id == q.id)
                .map(|(_, t)| t.clone());
            match ex {
                Some(Some(text)) => {
                    egui::Frame::group(ui.style()).show(ui, |ui| ui.label(text));
                }
                Some(None) => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Thinking...");
                    });
                }
                None => {
                    if ui
                        .add_enabled(
                            self.ai_ready(),
                            egui::Button::new("Explain it differently (AI)"),
                        )
                        .clicked()
                    {
                        let picked = s
                            .picked
                            .and_then(|i| q.choices.get(i))
                            .cloned()
                            .unwrap_or_default();
                        self.start_explain(&q, picked, topic.clone());
                    }
                }
            }
            ui.add_space(8.0);
            if ui.button("Try an easier question (Enter)").clicked() || k.enter {
                s.retried.insert(q.id.clone());
                if let Some(r) = self.pick_remedial(&q, &s.queue) {
                    s.queue.push_front(r.clone());
                    s.pending_remedial = Some(r);
                }
                let pos = s.queue.len().min(4);
                s.queue.insert(pos, q.id.clone());
                s.current = None;
            }
            return;
        }

        ui.label(RichText::new(topic.as_ref().map(|t| t.title.clone()).unwrap_or_default()).weak());
        ui.label(RichText::new(&q.stem).size(21.0));
        ui.add_space(8.0);

        let mut chosen: Option<usize> = None;
        for (i, c) in q.choices.iter().enumerate() {
            let fill = if s.stage == Stage::Feedback {
                if i == q.answer {
                    Color32::from_rgb(30, 110, 60)
                } else if Some(i) == s.picked {
                    Color32::from_rgb(140, 40, 40)
                } else {
                    Color32::from_gray(40)
                }
            } else {
                Color32::from_gray(50)
            };
            let btn = egui::Button::new(RichText::new(format!("{}   {}", i + 1, c)).size(16.0))
                .fill(fill)
                .min_size(egui::vec2(ui.available_width(), 38.0));
            if ui.add(btn).clicked() && s.stage == Stage::Ask {
                chosen = Some(i);
            }
        }
        if s.stage == Stage::Ask {
            if let Some(n) = k.num {
                if n < q.choices.len() {
                    chosen = Some(n);
                }
            }
        }
        if let Some(i) = chosen {
            let ok = i == q.answer;
            s.picked = Some(i);
            s.stage = Stage::Feedback;
            s.last_ok = ok;
            s.answered += 1;
            if ok {
                s.correct += 1;
            }
            self.progress.nudge(
                &q.topic_id,
                if ok {
                    4.0 + 2.0 * q.difficulty as f32
                } else {
                    -8.0
                },
            );
            self.progress.record(&q.topic_id, ok);
            self.progress.add_attempt(Attempt {
                qid: q.id.clone(),
                correct: ok,
                ts: now_secs(),
            });
            if !ok {
                self.progress.add_miss(Miss {
                    qid: q.id.clone(),
                    topic: q.topic_id.clone(),
                    stem: q.stem.clone(),
                    picked: q.choices.get(i).cloned().unwrap_or_default(),
                    correct: q.choices.get(q.answer).cloned().unwrap_or_default(),
                    ts: now_secs(),
                });
            }
            self.save();
            return;
        }

        if s.stage == Stage::Feedback {
            ui.add_space(6.0);
            if s.last_ok {
                ui.colored_label(Color32::LIGHT_GREEN, RichText::new("Correct").size(18.0));
            } else {
                ui.colored_label(Color32::LIGHT_RED, RichText::new("Not quite").size(18.0));
            }
            if !q.explanation.is_empty() {
                ui.label(&q.explanation);
            }
            if !q.cite.is_empty() {
                ui.small(format!("Source: {}", q.cite));
            }
            let mut block = k.x;
            if ui.small_button("Not exam material (X)").clicked() {
                block = true;
            }
            if block {
                self.settings.blocked.push(q.id.clone());
                self.bank.questions.retain(|x| x.id != q.id);
                self.save();
                self.save_settings();
                s.current = None;
                return;
            }
            if ui.button("Continue (Enter)").clicked() || k.enter {
                if !s.last_ok && !s.remedial && !s.retried.contains(&q.id) {
                    s.stage = Stage::Lesson;
                } else {
                    s.current = None;
                }
            }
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
                self.settings.content_dir = p.to_string_lossy().to_string();
                self.save_settings();
                self.started_sync = false;
                self.status = format!("Content folder set to {}", self.settings.content_dir);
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
        egui::CentralPanel::default().show(ctx, |ui| match &mut screen {
            Screen::Dashboard => self.dashboard(ui, &mut next),
            Screen::Settings => self.settings_screen(ui, &mut next),
            Screen::Course => self.course_screen(ui, &mut next),
            Screen::Ask(s) => self.ask_screen(ui, s, &mut next),
            Screen::Cards(s) => self.cards_screen(ui, s, &keys, &mut next),
            Screen::Exam(s) => self.exam_screen(ui, s, &keys, &mut next),
        });
        let finished_session = matches!(screen, Screen::Cards(_) | Screen::Exam(_))
            && matches!(next, Some(Screen::Dashboard));
        self.screen = next.unwrap_or(screen);
        if finished_session && self.ai_ready() {
            self.start_generate(false); // learn from this session: top up questions for weak topics in the background
        }
    }
}

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1040.0, 720.0])
            .with_title("ExamPrep"),
        ..Default::default()
    };
    eframe::run_native(
        "ExamPrep",
        options,
        Box::new(|cc| Ok(Box::new(App::new(cc)))),
    )
}
