use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}
pub fn today() -> i64 {
    now_secs() / 86_400
}

// ---------- small text helpers ----------

/// Stable (cross-version) 64-bit FNV-1a hash.
pub fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

pub fn slug(s: &str) -> String {
    let cleaned: String = s
        .to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    cleaned.split_whitespace().collect::<Vec<_>>().join("-")
}

pub fn words(s: &str) -> HashSet<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() > 2)
        .map(String::from)
        .collect()
}

/// Strict match, used to merge topic titles across lecture chunks.
pub fn similar(a: &str, b: &str) -> bool {
    if slug(a) == slug(b) {
        return true;
    }
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    wa.intersection(&wb).count() as f32 / wa.union(&wb).count() as f32 >= 0.6
}

/// Looser match, used to connect "topics tested" on quizzes to lecture topics.
pub fn similar_loose(a: &str, b: &str) -> bool {
    let (wa, wb) = (words(a), words(b));
    if wa.is_empty() || wb.is_empty() {
        return false;
    }
    wa.intersection(&wb).count() as f32 / wa.len().min(wb.len()) as f32 >= 0.6
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Lecture,
    Quiz,
    Textbook,
}

impl Role {
    pub fn name(&self) -> &'static str {
        match self {
            Role::Lecture => "lecture",
            Role::Quiz => "quiz",
            Role::Textbook => "textbook",
        }
    }
    pub fn parse(s: &str) -> Option<Role> {
        match s {
            "lecture" => Some(Role::Lecture),
            "quiz" => Some(Role::Quiz),
            "textbook" => Some(Role::Textbook),
            _ => None,
        }
    }
}

/// Role is decided by the top-level folder name: Quizzes = format, Textbook = supplementary, anything else = lectures.
pub fn role_of(rel: &str) -> Role {
    let first = rel.split('/').next().unwrap_or("").to_lowercase();
    if first.contains("quiz") || first.contains("exam") {
        Role::Quiz
    } else if first.contains("text") || first.contains("book") || first.contains("reading") {
        Role::Textbook
    } else {
        Role::Lecture
    }
}

// ---------- Settings & manifest ----------

/// Your override for one file: force it in/out, or change its role.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct FileRule {
    pub include: Option<bool>,
    pub role: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct Settings {
    pub rules: HashMap<String, FileRule>,
    pub blocked: Vec<String>,
    pub excluded_topics: Vec<String>,
    pub course_name: String,
    pub content_dir: String,
    pub ollama_url: String,
    pub model: String,
    pub auto_sync: bool,
    pub git_pull: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            rules: HashMap::new(),
            blocked: Vec::new(),
            excluded_topics: Vec::new(),
            course_name: String::new(),
            content_dir: String::new(),
            ollama_url: "http://localhost:11434".into(),
            model: "llama3.1:8b".into(),
            auto_sync: true,
            git_pull: false,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct FileEntry {
    pub hash: u64,
    pub role: String,
    pub analyzed: bool,
    pub chunks: u32,
    pub skipped: u32,
    pub note: String,
    pub topics_tested: Vec<String>,
    pub style: String,
    pub examples: Vec<String>,
}

pub const PIPELINE_VERSION: u32 = 2;

impl FileEntry {
    pub fn role(&self, rel: &str) -> Role {
        Role::parse(&self.role).unwrap_or_else(|| role_of(rel))
    }
}

/// Remembers which files were already processed (by content hash), so only new/changed files cost AI time.
#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Manifest {
    pub version: u32,
    pub files: HashMap<String, FileEntry>,
}

const AUTO_EXCLUDE: &[&str] = &[
    "syllabus",
    "schedule",
    "calendar",
    "policies",
    "policy",
    "rubric",
    "welcome",
    "course info",
    "course-info",
    "logistics",
    "grading",
];

pub fn auto_exclude(rel: &str) -> Option<&'static str> {
    let l = rel.to_lowercase();
    AUTO_EXCLUDE.iter().find(|k| l.contains(**k)).copied()
}

/// What the app will actually do with a file: (role, included?, reason if excluded). Your rules always win.
pub fn effective(rel: &str, rules: &HashMap<String, FileRule>) -> (Role, bool, String) {
    let r = rules.get(rel);
    let role = r
        .and_then(|r| r.role.as_deref())
        .and_then(Role::parse)
        .unwrap_or_else(|| role_of(rel));
    let auto = if role == Role::Quiz {
        None
    } else {
        auto_exclude(rel)
    };
    let (include, reason) = match r.and_then(|r| r.include) {
        Some(true) => (true, String::new()),
        Some(false) => (false, "excluded by you".to_string()),
        None => match auto {
            Some(k) => (false, format!("excluded: looks administrative ('{k}')")),
            None => (true, String::new()),
        },
    };
    (role, include, reason)
}

pub fn rule_hash(rel: &str, role: Role, include: bool) -> u64 {
    fnv(format!("{rel}|{}|{include}", role.name()).as_bytes())
}

impl Manifest {
    /// The professor's question-style profile, assembled from every analysed quiz file.
    pub fn style_text(&self) -> (String, Vec<String>) {
        let mut keys: Vec<&String> = self
            .files
            .iter()
            .filter(|(k, e)| e.role(k) == Role::Quiz)
            .map(|(k, _)| k)
            .collect();
        keys.sort();
        let mut style = Vec::new();
        let mut examples = Vec::new();
        for k in keys {
            let e = &self.files[k];
            if !e.style.is_empty() && style.len() < 3 {
                style.push(e.style.clone());
            }
            for x in &e.examples {
                if examples.len() < 5 {
                    examples.push(x.clone());
                }
            }
        }
        (style.join("\n"), examples)
    }
}

// ---------- Question bank ----------

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Weight {
    #[serde(default)]
    pub lecture: u8,
    #[serde(default)]
    pub quiz: u8,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct MicroLesson {
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Dive {
    pub source: String,
    pub text: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Topic {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub weight: Weight,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub key_points: Vec<String>,
    #[serde(default)]
    pub micro_lesson: Option<MicroLesson>,
    /// Supplementary textbook explanations
    #[serde(default)]
    pub deep_dive: Vec<Dive>,
    /// Lecture files this topic was extracted from
    #[serde(default)]
    pub sources: Vec<String>,
    /// Lecture passages (chunk ids) that teach this topic. More passages = more class time = higher weight.
    #[serde(default)]
    pub evidence: Vec<String>,
    /// How past quizzes test this topic
    #[serde(default)]
    pub how_tested: String,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub topic_id: String,
    pub front: String,
    pub back: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub cite: String,
}

fn d2() -> u8 {
    2
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    pub id: String,
    pub topic_id: String,
    pub stem: String,
    #[serde(default)]
    pub choices: Vec<String>,
    #[serde(default)]
    pub answer: usize,
    #[serde(default)]
    pub explanation: String,
    #[serde(default = "d2")]
    pub difficulty: u8,
    #[serde(default)]
    pub remedial_for: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub cite: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Bank {
    #[serde(default)]
    pub course: String,
    #[serde(default)]
    pub topics: Vec<Topic>,
    #[serde(default)]
    pub cards: Vec<Card>,
    #[serde(default)]
    pub questions: Vec<Question>,
}

fn upsert<T: Clone>(dst: &mut Vec<T>, src: Vec<T>, id: impl Fn(&T) -> &str) {
    for item in src {
        match dst.iter().position(|x| id(x) == id(&item)) {
            Some(i) => dst[i] = item,
            None => dst.push(item),
        }
    }
}

fn merge_topic(dst: &mut Topic, src: Topic) {
    if src.summary.len() > dst.summary.len() {
        dst.summary = src.summary;
    }
    for p in src.key_points {
        if dst.key_points.len() < 12 && !dst.key_points.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
            dst.key_points.push(p);
        }
    }
    for d in src.deep_dive {
        if dst.deep_dive.len() < 6 && !dst.deep_dive.iter().any(|x| x.text == d.text) {
            dst.deep_dive.push(d);
        }
    }
    for s in src.sources {
        if !dst.sources.contains(&s) {
            dst.sources.push(s);
        }
    }
    for e in src.evidence {
        if dst.evidence.len() < 10 && !dst.evidence.contains(&e) {
            dst.evidence.push(e);
        }
    }
    if !src.how_tested.is_empty() {
        dst.how_tested = src.how_tested;
    }
    if src.micro_lesson.is_some() {
        dst.micro_lesson = src.micro_lesson;
    }
    dst.weight.lecture = dst.weight.lecture.max(src.weight.lecture);
    dst.weight.quiz = dst.weight.quiz.max(src.weight.quiz);
}

impl Bank {
    /// Merge by id: topics are combined (never clobbered), cards/questions are upserted.
    pub fn merge(&mut self, other: Bank) {
        if self.course.is_empty() {
            self.course = other.course;
        }
        for t in other.topics {
            match self.topics.iter().position(|x| x.id == t.id) {
                Some(i) => merge_topic(&mut self.topics[i], t),
                None => self.topics.push(t),
            }
        }
        upsert(&mut self.cards, other.cards, |c| &c.id);
        upsert(&mut self.questions, other.questions, |q| &q.id);
    }

    /// Forget everything that came from one file (before re-processing it, or when it was deleted).
    pub fn remove_source(&mut self, file: &str) {
        self.cards.retain(|c| c.source != file);
        self.questions.retain(|q| q.source != file);
        let prefix = format!("{file}#");
        let mut orphaned = Vec::new();
        for t in &mut self.topics {
            t.deep_dive.retain(|d| d.source != file);
            t.evidence.retain(|e| !e.starts_with(&prefix));
            if t.sources.iter().any(|s| s == file) {
                t.sources.retain(|s| s != file);
                if t.sources.is_empty() {
                    orphaned.push(t.id.clone());
                }
            }
        }
        for id in orphaned {
            self.remove_topic(&id);
        }
    }

    /// Removes a topic and everything generated for it.
    pub fn remove_topic(&mut self, id: &str) {
        self.topics.retain(|t| t.id != id);
        self.cards.retain(|c| c.topic_id != id);
        self.questions.retain(|q| q.topic_id != id);
    }

    /// Replaces the generated study material of one topic (cards/questions tagged "topic:<id>").
    pub fn replace_topic_build(&mut self, t: Topic, cards: Vec<Card>, questions: Vec<Question>) {
        let src = format!("topic:{}", t.id);
        self.cards.retain(|c| c.source != src);
        self.questions.retain(|q| q.source != src);
        match self.topics.iter_mut().find(|x| x.id == t.id) {
            Some(e) => {
                e.micro_lesson = t.micro_lesson;
                e.how_tested = t.how_tested;
                e.deep_dive = t.deep_dive;
            }
            None => self.topics.push(t),
        }
        upsert(&mut self.cards, cards, |c| &c.id);
        upsert(&mut self.questions, questions, |q| &q.id);
    }
}

/// Lecture weight = how much class time the topic got (number of lecture passages). Quiz weight = how many quizzes test it.
pub fn recompute_weights(bank: &mut Bank, man: &Manifest) {
    for t in &mut bank.topics {
        if t.sources.is_empty() {
            continue; // hand-imported topics keep their weights
        }
        t.weight.lecture = t
            .evidence
            .len()
            .max(t.sources.len())
            .div_ceil(3)
            .clamp(1, 3) as u8;
        let quiz = man
            .files
            .iter()
            .filter(|(rel, e)| {
                e.role(rel) == Role::Quiz
                    && e.topics_tested.iter().any(|x| similar_loose(x, &t.title))
            })
            .count();
        t.weight.quiz = quiz.min(3) as u8;
    }
}

// ---------- Your progress ----------

#[derive(Serialize, Deserialize, Clone)]
pub struct CardState {
    pub ease: f32,
    pub interval: u32,
    pub due: i64,
    pub lapses: u32,
}

impl Default for CardState {
    fn default() -> Self {
        CardState {
            ease: 2.5,
            interval: 0,
            due: today(),
            lapses: 0,
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Attempt {
    pub qid: String,
    pub correct: bool,
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct TopicStats {
    pub attempts: u32,
    pub correct: u32,
    pub recent: Vec<bool>,
}

/// A wrong answer, kept so the AI can target the exact misconception.
#[derive(Serialize, Deserialize, Clone)]
pub struct Miss {
    pub qid: String,
    pub topic: String,
    pub stem: String,
    pub picked: String,
    pub correct: String,
    pub ts: i64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Progress {
    #[serde(default)]
    pub mastery: HashMap<String, f32>,
    #[serde(default)]
    pub cards: HashMap<String, CardState>,
    #[serde(default)]
    pub history: Vec<Attempt>,
    #[serde(default)]
    pub stats: HashMap<String, TopicStats>,
    #[serde(default)]
    pub misses: Vec<Miss>,
}

impl Progress {
    pub fn mastery_of(&self, topic: &str) -> f32 {
        self.mastery.get(topic).copied().unwrap_or(0.0)
    }
    pub fn nudge(&mut self, topic: &str, delta: f32) {
        let m = self.mastery.entry(topic.to_string()).or_insert(0.0);
        *m = (*m + delta).clamp(0.0, 100.0);
    }
    pub fn record(&mut self, topic: &str, ok: bool) {
        let s = self.stats.entry(topic.to_string()).or_default();
        s.attempts += 1;
        if ok {
            s.correct += 1;
        }
        s.recent.push(ok);
        if s.recent.len() > 20 {
            s.recent.remove(0);
        }
    }
    pub fn add_attempt(&mut self, a: Attempt) {
        self.history.push(a);
        if self.history.len() > 5000 {
            self.history.remove(0);
        }
    }
    pub fn add_miss(&mut self, m: Miss) {
        self.misses.push(m);
        if self.misses.len() > 100 {
            self.misses.remove(0);
        }
    }
    /// Accuracy of the last 5 answers minus the 5 before that. Positive = you're starting to get it.
    pub fn trend(&self, topic: &str) -> Option<f32> {
        let r = &self.stats.get(topic)?.recent;
        if r.len() < 6 {
            return None;
        }
        let n = r.len();
        let acc = |s: &[bool]| s.iter().filter(|b| **b).count() as f32 / s.len() as f32;
        Some(acc(&r[n - 5..]) - acc(&r[n.saturating_sub(10)..n - 5]))
    }
    /// Again / Hard / Good / Easy -> SM-2-style scheduling. Returns true if the card should reappear this session.
    pub fn rate_card(&mut self, card: &Card, rating: usize) -> bool {
        let st = self.cards.entry(card.id.clone()).or_default();
        match rating {
            0 => {
                st.ease = (st.ease - 0.2).max(1.3);
                st.interval = 0;
                st.lapses += 1;
            }
            1 => {
                st.ease = (st.ease - 0.15).max(1.3);
                st.interval = ((st.interval as f32 * 1.2).round() as u32).max(1);
            }
            2 => {
                st.interval = if st.interval == 0 {
                    1
                } else {
                    (st.interval as f32 * st.ease).round() as u32
                };
            }
            _ => {
                st.ease += 0.15;
                st.interval = if st.interval == 0 {
                    3
                } else {
                    (st.interval as f32 * st.ease * 1.3).round() as u32
                };
            }
        }
        st.due = today() + st.interval as i64;
        let delta = [-8.0, -2.0, 5.0, 10.0][rating.min(3)];
        self.nudge(&card.topic_id, delta);
        self.record(&card.topic_id, rating >= 2);
        rating == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(id: &str, topic: &str, src: &str) -> Card {
        Card {
            id: id.into(),
            topic_id: topic.into(),
            front: "f".into(),
            back: "b".into(),
            source: src.into(),
            cite: String::new(),
        }
    }

    #[test]
    fn sample_parses_and_merges() {
        let s = include_str!("../bank/sample_bank.json");
        let b: Bank = serde_json::from_str(s).unwrap();
        assert_eq!(b.topics.len(), 2);
        let mut a = Bank::default();
        a.merge(b.clone());
        a.merge(b);
        assert_eq!(a.questions.len(), 3);
        assert_eq!(a.topics[0].key_points.len(), 3); // no duplicate key points after double merge
    }

    #[test]
    fn scheduling_mastery_and_trend() {
        let c = card("c", "t", "");
        let mut p = Progress::default();
        assert!(p.rate_card(&c, 0));
        assert!(!p.rate_card(&c, 2));
        assert_eq!(p.cards["c"].interval, 1);
        assert!(p.mastery_of("t") <= 100.0);
        for ok in [
            false, false, false, false, false, true, true, true, true, true,
        ] {
            p.record("x", ok);
        }
        assert!(p.trend("x").unwrap() > 0.5);
    }

    #[test]
    fn remove_source_drops_only_that_files_content() {
        let mut b = Bank::default();
        let t = |src: &str| Topic {
            id: "t1".into(),
            title: "T".into(),
            sources: vec![src.into()],
            ..Default::default()
        };
        b.merge(Bank {
            topics: vec![t("Lectures/a.txt")],
            cards: vec![card("c1", "t1", "Lectures/a.txt")],
            ..Default::default()
        });
        b.merge(Bank {
            topics: vec![t("Lectures/b.txt")],
            cards: vec![card("c2", "t1", "Lectures/b.txt")],
            ..Default::default()
        });
        assert_eq!(b.topics[0].sources.len(), 2);
        b.remove_source("Lectures/a.txt");
        assert_eq!(b.cards.len(), 1);
        assert_eq!(b.topics.len(), 1);
        b.remove_source("Lectures/b.txt");
        assert!(b.topics.is_empty() && b.cards.is_empty());
    }

    #[test]
    fn roles_by_folder() {
        assert_eq!(role_of("Quizzes Folder/q1.pdf"), Role::Quiz);
        assert_eq!(role_of("Textbook/ch1.pdf"), Role::Textbook);
        assert_eq!(role_of("Lecture Notes/w1.pptx"), Role::Lecture);
        assert_eq!(role_of("Lectures Folder/w1.pptx"), Role::Lecture);
    }
}
