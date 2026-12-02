//! Content funnel: scan folder -> extract text -> (quizzes: style) (lectures: topics/cards/questions) (textbook: deep dives).
use crate::ai::{JobMsg, Tx};
use crate::model::*;
use crate::ollama::{jarr, jbool, jstr, jstrs, Client};
use crate::rag::{self, ChunkRec, EvItem, Index};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const EXTS: [&str; 5] = ["txt", "md", "pdf", "docx", "pptx"];
const CHUNK: usize = 3500;

pub struct Found {
    pub rel: String,
    pub path: PathBuf,
    pub size: u64,
    pub mtime: u64,
}

pub fn scan(dir: &Path) -> Vec<Found> {
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    out
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Found>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if p.is_dir() {
            if p.join("Cargo.toml").exists() {
                continue; // skip the app's own source folder
            }
            walk(root, &p, out);
            continue;
        }
        let ext = p
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !EXTS.contains(&ext.as_str()) {
            continue;
        }
        let Ok(meta) = e.metadata() else { continue };
        let mtime = meta
            .modified()
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let rel = p
            .strip_prefix(root)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(Found {
            rel,
            path: p,
            size: meta.len(),
            mtime,
        });
    }
}

/// Cheap change detector (names + sizes + mtimes), used for polling.
pub fn fingerprint(found: &[Found]) -> u64 {
    let mut s = String::new();
    for f in found {
        s.push_str(&format!("{}:{}:{};", f.rel, f.size, f.mtime));
    }
    fnv(s.as_bytes()) | 1
}

// ---------- text extraction ----------

pub fn extract(path: &Path) -> Result<String, String> {
    let ext = path
        .extension()
        .and_then(|x| x.to_str())
        .unwrap_or("")
        .to_lowercase();
    match ext.as_str() {
        "txt" | "md" => std::fs::read_to_string(path).map_err(|e| e.to_string()),
        "pdf" => {
            let p = path.to_path_buf();
            std::panic::catch_unwind(move || pdf_extract::extract_text(&p))
                .map_err(|_| "PDF parser crashed on this file".to_string())?
                .map_err(|e| e.to_string())
        }
        "docx" => read_zip(path, |n| n == "word/document.xml", "</w:p>"),
        "pptx" => read_zip(
            path,
            |n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"),
            "</a:p>",
        ),
        _ => Err("unsupported file type".into()),
    }
}

fn read_zip(path: &Path, pick: impl Fn(&str) -> bool, para: &str) -> Result<String, String> {
    let f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut z = zip::ZipArchive::new(f).map_err(|e| e.to_string())?;
    let mut names: Vec<String> = z
        .file_names()
        .filter(|n| pick(n))
        .map(String::from)
        .collect();
    names.sort_by_key(|n| (n.len(), n.clone())); // slide2 before slide10
    let mut out = String::new();
    for n in names {
        let mut xml = String::new();
        z.by_name(&n)
            .map_err(|e| e.to_string())?
            .read_to_string(&mut xml)
            .map_err(|e| e.to_string())?;
        out.push_str(&strip_xml(&xml, para));
        out.push_str("\n\n");
    }
    Ok(out)
}

pub fn strip_xml(xml: &str, para_close: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        let Some(j) = after.find('>') else {
            rest = "";
            break;
        };
        let tag = &after[..=j];
        if tag == para_close {
            out.push('\n');
        } else if tag.starts_with("<w:tab") {
            out.push(' ');
        }
        rest = &after[j + 1..];
    }
    out.push_str(rest);
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

pub fn chunk(text: &str, max: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    for para in text
        .split("\n\n")
        .filter(|p| !p.trim().is_empty())
        .flat_map(|p| split_long(p, max))
    {
        if !cur.is_empty() && cur.len() + para.len() + 2 > max {
            out.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push_str("\n\n");
        }
        cur.push_str(&para);
    }
    if !cur.trim().is_empty() {
        out.push(cur);
    }
    out
}

fn split_long(p: &str, max: usize) -> Vec<String> {
    if p.len() <= max {
        return vec![p.to_string()];
    }
    let mut out = Vec::new();
    let mut cur = String::new();
    for line in p.lines() {
        let pieces: Vec<String> = if line.len() <= max {
            vec![line.to_string()]
        } else {
            line.chars()
                .collect::<Vec<_>>()
                .chunks(max / 2)
                .map(|c| c.iter().collect())
                .collect()
        };
        for piece in pieces {
            if !cur.is_empty() && cur.len() + piece.len() + 1 > max {
                out.push(std::mem::take(&mut cur));
            }
            if !cur.is_empty() {
                cur.push('\n');
            }
            cur.push_str(&piece);
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

// ---------- question building (shared with ai.rs) ----------

fn strip_label(c: &str) -> String {
    let c = c.trim();
    let mut it = c.chars();
    if let (Some(a), Some(b), Some(w)) = (it.next(), it.next(), it.next()) {
        if ('A'..='F').contains(&a.to_ascii_uppercase())
            && (b == ')' || b == '.' || b == ':')
            && w.is_whitespace()
        {
            return c[a.len_utf8() + b.len_utf8()..].trim().to_string();
        }
    }
    c.to_string()
}

fn norm(s: &str) -> String {
    strip_label(s).trim().trim_end_matches('.').to_lowercase()
}

fn find_correct(choices: &[String], correct: &str) -> Option<usize> {
    let want = norm(correct);
    if want.is_empty() {
        return None;
    }
    if let Some(i) = choices.iter().position(|c| norm(c) == want) {
        return Some(i);
    }
    if want.len() == 1 {
        let l = want.chars().next()?;
        if ('a'..='f').contains(&l) {
            let i = l as usize - 'a' as usize;
            if i < choices.len() {
                return Some(i);
            }
        }
    }
    let hits: Vec<usize> = (0..choices.len())
        .filter(|&i| norm(&choices[i]).contains(&want) || want.contains(&norm(&choices[i])))
        .collect();
    if hits.len() == 1 {
        Some(hits[0])
    } else {
        None
    }
}

pub fn shuffle_choices(v: Vec<String>, correct: usize, seed: u64) -> (Vec<String>, usize) {
    let mut idx: Vec<usize> = (0..v.len()).collect();
    let mut s = seed | 1;
    for i in (1..idx.len()).rev() {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        idx.swap(i, (s % (i as u64 + 1)) as usize);
    }
    let ans = idx.iter().position(|&i| i == correct).unwrap_or(0);
    (idx.iter().map(|&i| v[i].clone()).collect(), ans)
}

/// Validates a model-written question and turns it into a Question (None if it's malformed).
pub fn build_question(q: &Value, topic_id: &str, source: &str) -> Option<Question> {
    let stem = jstr(q, "stem");
    let choices: Vec<String> = jstrs(q, "choices").iter().map(|c| strip_label(c)).collect();
    if stem.len() < 10 || !(2..=6).contains(&choices.len()) {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    if !choices.iter().all(|c| seen.insert(c.to_lowercase())) {
        return None;
    }
    let idx = find_correct(&choices, &jstr(q, "correct"))?;
    let is_tf = choices.len() == 2 && choices.iter().any(|c| c.eq_ignore_ascii_case("true"));
    let (choices, answer) = if is_tf {
        (choices, idx)
    } else {
        shuffle_choices(choices, idx, fnv(stem.as_bytes()))
    };
    let difficulty = q
        .get("difficulty")
        .and_then(|d| {
            d.as_u64()
                .or_else(|| d.as_str().and_then(|s| s.trim().parse().ok()))
        })
        .unwrap_or(2)
        .clamp(1, 3) as u8;
    Some(Question {
        id: format!("q{:x}", fnv(format!("{topic_id}|{stem}").as_bytes())),
        topic_id: topic_id.to_string(),
        stem,
        choices,
        answer,
        explanation: jstr(q, "explanation"),
        difficulty,
        remedial_for: None,
        source: source.to_string(),
        cite: String::new(),
    })
}

// ---------- relevance filter ----------

const ADMIN_PHRASES: &[&str] = &[
    "syllabus",
    "office hours",
    "grading",
    "grade breakdown",
    "late policy",
    "late work",
    "academic integrity",
    "attendance",
    "course schedule",
    "important dates",
    "teaching assistant",
    "plagiarism",
    "accommodation",
    "disability",
    "required text",
    "course description",
    "exam dates",
    "weekly schedule",
    "participation",
    "honor code",
    "zoom link",
    "canvas",
    "blackboard",
    "contact information",
    "extra credit",
    "final grade",
    "assignments are due",
    "drop deadline",
    "withdrawal",
    "email me",
    "learning management",
];

pub fn admin_hits(text: &str) -> usize {
    let l = text.to_lowercase();
    ADMIN_PHRASES.iter().filter(|p| l.contains(**p)).count()
}

/// True for passages that are about the course itself (logistics, grading, policies) rather than its subject matter.
pub fn is_admin_chunk(text: &str) -> bool {
    let h = admin_hits(text);
    h >= 3 || (h >= 2 && text.len() < 900)
}

pub fn cite_from(q: &Value, items: &[EvItem]) -> String {
    let labels = jstrs(q, "cites");
    let mut files: Vec<String> = Vec::new();
    for it in items {
        let used = labels.iter().any(|l| {
            l.trim_matches(|c| c == '[' || c == ']')
                .eq_ignore_ascii_case(&it.label)
        });
        if (used || (labels.is_empty() && it.label.starts_with('L'))) && !files.contains(&it.file) {
            files.push(it.file.clone());
        }
    }
    files.join(", ")
}

// ---------- stage 1: map lecture passages to topics ----------

const MAP_SYSTEM: &str = "You are indexing ONE professor's lecture material for final-exam prep. First decide whether the passage teaches examinable course concepts. \
Administrative or housekeeping text (syllabus, schedule, grading, policies, logistics, introductions, announcements) is NOT examinable. \
Return ONLY JSON: {\"examinable\":true,\"topics\":[{\"title\":\"concept name, 2-6 words\",\"summary\":\"1-2 sentences\",\"key_points\":[\"...\"]}]}. \
Use 1-3 topics. If the passage is not examinable return {\"examinable\":false,\"topics\":[]}. Use ONLY facts in the passage.";

fn find_topic(titles: &[(String, String)], name: &str) -> Option<String> {
    titles
        .iter()
        .find(|t| t.0 == slug(name) || similar(&t.1, name))
        .map(|t| t.0.clone())
}

fn resolve(titles: &mut Vec<(String, String)>, title: &str) -> String {
    if let Some(id) = find_topic(titles, title) {
        return id;
    }
    let id = slug(title);
    titles.push((id.clone(), title.trim().to_string()));
    id
}

fn map_lecture(
    client: &Client,
    tx: &Tx,
    rel: &str,
    chunks: &[ChunkRec],
    work: &Bank,
    skip: &HashSet<String>,
) -> Result<Bank, String> {
    let mut delta = Bank::default();
    let mut titles: Vec<(String, String)> = work
        .topics
        .iter()
        .map(|t| (t.id.clone(), t.title.clone()))
        .collect();
    let (mut fails, mut kept, n) = (0, 0, chunks.len());
    for (i, ch) in chunks.iter().enumerate() {
        tx.log(format!("{rel}: reading passage {}/{n}", i + 1));
        let known = titles
            .iter()
            .rev()
            .take(40)
            .map(|t| t.1.clone())
            .collect::<Vec<_>>()
            .join("; ");
        let user = format!("Existing topic titles (reuse one if it fits, otherwise create a concise new title): {known}\n\nPASSAGE:\n{}", ch.text);
        match client.chat_json(MAP_SYSTEM, &user) {
            Ok(v) => {
                fails = 0;
                if jbool(&v, "examinable") == Some(false) {
                    continue;
                }
                let mut any = false;
                for t in jarr(&v, "topics") {
                    let title = jstr(&t, "title");
                    if title.len() < 3 {
                        continue;
                    }
                    let id = resolve(&mut titles, &title);
                    if skip.contains(&id) {
                        continue;
                    }
                    let shown = titles
                        .iter()
                        .find(|x| x.0 == id)
                        .map(|x| x.1.clone())
                        .unwrap_or(title);
                    delta.merge(Bank {
                        topics: vec![Topic {
                            id,
                            title: shown,
                            summary: jstr(&t, "summary"),
                            key_points: jstrs(&t, "key_points"),
                            sources: vec![rel.to_string()],
                            evidence: vec![ch.id.clone()],
                            ..Default::default()
                        }],
                        ..Default::default()
                    });
                    any = true;
                }
                if any {
                    kept += 1;
                }
            }
            Err(e) => {
                fails += 1;
                tx.log(format!("  skipped passage {}: {e}", i + 1));
                if fails >= 3 {
                    return Err(format!("Stopped on {rel}: {e}"));
                }
            }
        }
    }
    tx.log(format!(
        "{rel}: {kept} of {n} passages contained examinable concepts"
    ));
    Ok(delta)
}

// ---------- quizzes: style + what is tested ----------

fn analyze_quiz(client: &Client, text: &str) -> Result<(String, Vec<String>, Vec<String>), String> {
    let system = "You analyze a professor's past quiz to profile their exam style. Return ONLY JSON: \
        {\"style\":\"3-5 sentences on question formats, wording, difficulty, how wrong choices are built, and common traps\",\
        \"examples\":[\"up to 3 representative questions, each with its choices on one line\"],\
        \"topics_tested\":[\"short topic names\"]}";
    let body: String = text.chars().take(12_000).collect();
    let v = client.chat_json(system, &format!("QUIZ:\n{body}"))?;
    Ok((
        jstr(&v, "style"),
        jstrs(&v, "examples"),
        jstrs(&v, "topics_tested"),
    ))
}

// ---------- stage 2: synthesize study material from all three sources ----------

fn synth_system(style: &str, examples: &[String]) -> String {
    format!(
        "You are a study-prep agent specialized for ONE course. You receive evidence from three sources:\n\
         [L#] LECTURE = what the professor teaches. It is authoritative and defines what is on the exam.\n\
         [Q#] QUIZ = past quiz material that shows HOW the professor tests.\n\
         [T#] TEXTBOOK = supplementary depth. Never contradict the lecture.\n\
         Rules: use ONLY facts in the evidence. Everything you write must be examinable subject matter about the topic. \
         NEVER write about course logistics, grading, schedules, policies, the syllabus or the professor. \
         If the evidence contains nothing examinable about this topic, return {{\"skip\":true}}.\n\
         Return ONLY JSON: {{\"skip\":false,\"micro_lesson\":\"80-120 word plain-language lesson from the lecture evidence\",\
         \"how_tested\":\"1-2 sentences on how quizzes test this (empty if no [Q] evidence)\",\
         \"deep_dive\":\"60-100 words of extra depth from [T] evidence only (empty if no [T] evidence)\",\
         \"cards\":[{{\"front\":\"active-recall prompt about a concept, definition, distinction or procedure\",\"back\":\"concise answer\"}}],\
         \"questions\":[{{\"stem\":\"\",\"choices\":[\"\",\"\",\"\",\"\"],\"correct\":\"exact text of the correct choice\",\"explanation\":\"\",\"difficulty\":1,\"cites\":[\"L1\"]}}]}}\n\
         Write 4-6 cards and 3-5 multiple-choice questions (difficulty 1-3, plausible distractors, no 'all of the above'). \
         Mirror the professor's quiz style.\n\
         PROFESSOR'S QUESTION STYLE:\n{}\nEXAMPLE QUESTIONS:\n{}",
        if style.is_empty() { "Clear four-choice questions." } else { style },
        examples.join("\n")
    )
}

type Built = (Topic, Vec<Card>, Vec<Question>);

fn synthesize(
    client: &Client,
    topic: &Topic,
    idx: &Index,
    style: &str,
    examples: &[String],
    blocked: &HashSet<String>,
) -> Result<Option<Built>, String> {
    let items = rag::topic_evidence(idx, topic);
    if items.is_empty() {
        return Ok(None);
    }
    let mut user = format!(
        "TOPIC: {}\nSUMMARY: {}\nKEY POINTS:\n",
        topic.title, topic.summary
    );
    for p in &topic.key_points {
        user.push_str(&format!("- {p}\n"));
    }
    user.push_str(&format!("\nEVIDENCE:\n{}", rag::block(&items)));
    let v = client.chat_json(&synth_system(style, examples), &user)?;
    if jbool(&v, "skip") == Some(true) {
        return Ok(None);
    }
    let lecture_files: Vec<String> = items
        .iter()
        .filter(|i| i.label.starts_with('L'))
        .map(|i| i.file.clone())
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    let book_file = items
        .iter()
        .find(|i| i.label.starts_with('T'))
        .map(|i| i.file.clone());
    let lesson = jstr(&v, "micro_lesson");
    let deep = jstr(&v, "deep_dive");
    let src = format!("topic:{}", topic.id);
    let mut t = topic.clone();
    t.micro_lesson = if lesson.len() > 30 {
        Some(MicroLesson {
            text: lesson,
            source: lecture_files.join(", "),
        })
    } else {
        None
    };
    t.how_tested = jstr(&v, "how_tested");
    t.deep_dive = match (deep.len() > 30, book_file) {
        (true, Some(f)) => vec![Dive {
            source: f,
            text: deep,
        }],
        _ => vec![],
    };
    let lec_cite = lecture_files.join(", ");
    let mut cards = Vec::new();
    for c in jarr(&v, "cards") {
        let (front, back) = (jstr(&c, "front"), jstr(&c, "back"));
        if front.len() < 8 || back.is_empty() || is_admin_chunk(&format!("{front} {back}")) {
            continue;
        }
        let id = format!("c{:x}", fnv(format!("{}|{front}", topic.id).as_bytes()));
        if blocked.contains(&id) {
            continue;
        }
        cards.push(Card {
            id,
            topic_id: topic.id.clone(),
            front,
            back,
            source: src.clone(),
            cite: lec_cite.clone(),
        });
    }
    let mut questions = Vec::new();
    for q in jarr(&v, "questions") {
        if let Some(mut qq) = build_question(&q, &topic.id, &src) {
            if blocked.contains(&qq.id) || is_admin_chunk(&qq.stem) {
                continue;
            }
            let c = cite_from(&q, &items);
            qq.cite = if c.is_empty() { lec_cite.clone() } else { c };
            questions.push(qq);
        }
    }
    if cards.is_empty() && questions.is_empty() {
        return Ok(None);
    }
    Ok(Some((t, cards, questions)))
}

// ---------- the sync job ----------

pub struct SyncCtx {
    pub client: Client,
    pub dir: PathBuf,
    pub man: Manifest,
    pub bank: Bank,
    pub index: Arc<Index>,
    pub settings: Settings,
    pub ai: bool,
}

struct Plan<'a> {
    f: &'a Found,
    role: Role,
    include: bool,
    reason: String,
    key: u64,
}

pub fn run_sync(tx: &Tx, c: SyncCtx) -> Result<(), String> {
    let SyncCtx {
        client,
        dir,
        mut man,
        bank: mut work,
        index,
        settings,
        ai,
    } = c;

    if settings.git_pull {
        // The repo root is often a parent of the content folder, so ask git rather than looking for .git here.
        let in_repo = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["rev-parse", "--is-inside-work-tree"])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if in_repo {
            match std::process::Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(["pull", "--ff-only"])
                .output()
            {
                Ok(o) => tx.log(format!(
                    "git pull: {}",
                    String::from_utf8_lossy(&o.stdout).trim()
                )),
                Err(e) => tx.log(format!("git pull failed: {e}")),
            }
        }
    }

    let found = scan(&dir);
    if found.is_empty() && !man.files.is_empty() {
        // A renamed folder or an unplugged drive must never wipe the study bank.
        tx.log("No course files found in the folder right now. Keeping your existing study bank.");
        return Ok(());
    }
    let mut plans: Vec<Plan> = Vec::new();
    for f in &found {
        let bytes = std::fs::read(&f.path).map_err(|e| format!("{}: {e}", f.rel))?;
        let (role, include, reason) = effective(&f.rel, &settings.rules);
        plans.push(Plan {
            f,
            role,
            include,
            reason,
            key: fnv(&bytes) ^ rule_hash(&f.rel, role, include),
        });
    }
    let changed: HashSet<String> = plans
        .iter()
        .filter(|p| man.files.get(&p.f.rel).map(|e| e.hash) != Some(p.key))
        .map(|p| p.f.rel.clone())
        .collect();
    let pending: HashSet<String> = plans
        .iter()
        .filter(|p| {
            p.include
                && !changed.contains(&p.f.rel)
                && man
                    .files
                    .get(&p.f.rel)
                    .map(|e| !e.analyzed)
                    .unwrap_or(false)
        })
        .map(|p| p.f.rel.clone())
        .collect();
    let removed: Vec<String> = man
        .files
        .keys()
        .filter(|k| !found.iter().any(|f| &f.rel == *k))
        .cloned()
        .collect();
    let excluded_topics: HashSet<String> = settings.excluded_topics.iter().cloned().collect();
    let blocked: HashSet<String> = settings.blocked.iter().cloned().collect();
    let unbuilt = |b: &Bank| -> Vec<String> {
        b.topics
            .iter()
            .filter(|t| !t.sources.is_empty() && !excluded_topics.contains(&t.id))
            .filter(|t| {
                let src = format!("topic:{}", t.id);
                !b.cards.iter().any(|c| c.source == src)
                    && !b.questions.iter().any(|q| q.source == src)
            })
            .map(|t| t.id.clone())
            .collect()
    };

    if changed.is_empty()
        && removed.is_empty()
        && pending.is_empty()
        && (!ai || unbuilt(&work).is_empty())
    {
        tx.log("Content is up to date.");
        return Ok(());
    }

    // ---- Phase 1 (offline): read, filter, chunk, index ----
    let mut work_idx: Index = (*index).clone();
    for rel in &removed {
        tx.log(format!("Removed: {rel}"));
        man.files.remove(rel);
        work.remove_source(rel);
        work_idx.replace_file(rel, vec![]);
        tx.send(JobMsg::FileRemoved(rel.clone()));
    }
    for p in plans.iter().filter(|p| changed.contains(&p.f.rel)) {
        let rel = p.f.rel.clone();
        work.remove_source(&rel);
        let mut entry = FileEntry {
            hash: p.key,
            role: p.role.name().into(),
            ..Default::default()
        };
        let mut recs: Vec<ChunkRec> = Vec::new();
        if !p.include {
            entry.note = p.reason.clone();
            entry.analyzed = true;
            tx.log(format!("{rel}: {}", p.reason));
        } else {
            match extract(&p.f.path) {
                Ok(t) if t.trim().len() > 40 => {
                    for (i, c) in chunk(&t, CHUNK).into_iter().enumerate() {
                        if p.role != Role::Quiz && is_admin_chunk(&c) {
                            entry.skipped += 1;
                            continue;
                        }
                        recs.push(ChunkRec {
                            id: format!("{rel}#{i}"),
                            file: rel.clone(),
                            role: p.role.name().into(),
                            text: c,
                        });
                    }
                    entry.chunks = recs.len() as u32;
                    if recs.is_empty() {
                        entry.note = "only administrative content".into();
                        entry.analyzed = true;
                    }
                    tx.log(format!(
                        "{rel}: {} passages kept, {} skipped as administrative",
                        entry.chunks, entry.skipped
                    ));
                }
                Ok(_) => {
                    entry.note = "no extractable text (scanned PDF? run OCR)".into();
                    entry.analyzed = true;
                    tx.log(format!("{rel}: {}", entry.note));
                }
                Err(e) => {
                    entry.note = format!("unreadable: {e}");
                    entry.analyzed = true;
                    tx.log(format!("{rel}: {}", entry.note));
                }
            }
        }
        work_idx.replace_file(&rel, recs.clone());
        man.files.insert(rel.clone(), entry.clone());
        tx.send(JobMsg::Indexed {
            rel,
            entry,
            chunks: recs,
        });
    }
    if !ai {
        tx.log("Scan complete. Review what's included under Course, then press Build.");
        return Ok(());
    }

    // ---- Phase 2 (needs the AI) ----
    Client::models(&client.url)
        .map_err(|e| format!("Files are indexed, but the AI isn't available yet. {e}"))?;
    let needs_ai: HashSet<String> = plans
        .iter()
        .filter(|p| {
            p.include
                && (changed.contains(&p.f.rel) || pending.contains(&p.f.rel))
                && man
                    .files
                    .get(&p.f.rel)
                    .map(|e| !e.analyzed)
                    .unwrap_or(false)
        })
        .map(|p| p.f.rel.clone())
        .collect();

    // a) quizzes -> style and what is tested
    let quiz_plans: Vec<&Plan> = plans
        .iter()
        .filter(|p| p.role == Role::Quiz && needs_ai.contains(&p.f.rel))
        .collect();
    for p in quiz_plans {
        let rel = &p.f.rel;
        let text = work_idx
            .chunks_of(rel)
            .iter()
            .map(|c| c.text.as_str())
            .collect::<Vec<_>>()
            .join("\n\n");
        tx.log(format!("Learning your professor's style from {rel}"));
        match analyze_quiz(&client, &text) {
            Ok((style, examples, tested)) => {
                let mut e = man.files.get(rel).cloned().unwrap_or_default();
                e.style = style;
                e.examples = examples;
                e.topics_tested = tested;
                e.analyzed = true;
                man.files.insert(rel.clone(), e.clone());
                tx.send(JobMsg::EntryUpdated {
                    rel: rel.clone(),
                    entry: e,
                });
            }
            Err(e) => tx.log(format!("  could not analyze {rel}: {e}")),
        }
    }

    // b) lectures -> topics (only lectures can create topics)
    let mut touched: HashSet<String> = HashSet::new();
    let lecture_plans: Vec<&Plan> = plans
        .iter()
        .filter(|p| p.role == Role::Lecture && needs_ai.contains(&p.f.rel))
        .collect();
    for p in lecture_plans {
        let rel = &p.f.rel;
        let chunks: Vec<ChunkRec> = work_idx.chunks_of(rel).into_iter().cloned().collect();
        let delta = map_lecture(&client, tx, rel, &chunks, &work, &excluded_topics)?;
        for t in &delta.topics {
            touched.insert(t.id.clone());
        }
        work.merge(delta.clone());
        recompute_weights(&mut work, &man);
        tx.send(JobMsg::Topics(delta.topics));
        let mut e = man.files.get(rel).cloned().unwrap_or_default();
        e.analyzed = true;
        man.files.insert(rel.clone(), e.clone());
        tx.send(JobMsg::EntryUpdated {
            rel: rel.clone(),
            entry: e,
        });
    }

    // c) new/changed quiz or textbook files refresh only the topics they actually mention
    for p in plans.iter().filter(|p| {
        p.include && matches!(p.role, Role::Quiz | Role::Textbook) && changed.contains(&p.f.rel)
    }) {
        for t in work.topics.iter().filter(|t| !t.sources.is_empty()) {
            if rag::top_files(&work_idx, t, p.role, 2).contains(&p.f.rel) {
                touched.insert(t.id.clone());
            }
        }
    }

    // d) synthesize cards, questions and lessons per topic from lecture + quiz + textbook evidence
    let mut queue: Vec<String> = work
        .topics
        .iter()
        .filter(|t| touched.contains(&t.id))
        .map(|t| t.id.clone())
        .collect();
    for id in unbuilt(&work) {
        if !queue.contains(&id) {
            queue.push(id);
        }
    }
    queue.retain(|id| !excluded_topics.contains(id));
    let (style, examples) = man.style_text();
    let total = queue.len();
    let mut fails = 0;
    for (i, id) in queue.iter().enumerate() {
        let Some(topic) = work.topics.iter().find(|t| &t.id == id).cloned() else {
            continue;
        };
        tx.log(format!(
            "Building study material {}/{total}: {}",
            i + 1,
            topic.title
        ));
        match synthesize(&client, &topic, &work_idx, &style, &examples, &blocked) {
            Ok(Some((t, cards, questions))) => {
                fails = 0;
                work.replace_topic_build(t.clone(), cards.clone(), questions.clone());
                tx.send(JobMsg::TopicBuilt {
                    topic: t,
                    cards,
                    questions,
                });
            }
            Ok(None) => {
                fails = 0;
                tx.log(format!(
                    "  '{}' has no examinable content. Dropped.",
                    topic.title
                ));
                work.remove_topic(id);
                tx.send(JobMsg::TopicDropped(id.clone()));
            }
            Err(e) => {
                fails += 1;
                tx.log(format!("  failed: {e}"));
                if fails >= 3 {
                    return Err(format!("Stopped while building '{}': {e}", topic.title));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write as _;
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    #[test]
    fn xml_and_chunks() {
        let x = "<w:p><w:r><w:t>Hello &amp; welcome</w:t></w:r></w:p><w:p><w:pPr/><w:t>Line two</w:t></w:p>";
        assert_eq!(strip_xml(x, "</w:p>").trim(), "Hello & welcome\nLine two");
        let text = (0..200)
            .map(|i| format!("Sentence number {i}."))
            .collect::<Vec<_>>()
            .join("\n");
        let cs = chunk(&text, 500);
        assert!(cs.len() > 3 && cs.iter().all(|c| c.len() <= 520));
    }

    #[test]
    fn question_validation() {
        let q = json!({"stem":"Which event shifts demand to the right?","choices":["A) Income rises","B) Price falls","C) Costs fall","D) Tech improves"],"correct":"Income rises","difficulty":"3"});
        let b = build_question(&q, "t1", "x").unwrap();
        assert_eq!(b.choices[b.answer], "Income rises");
        assert_eq!(b.difficulty, 3);
        let bad =
            json!({"stem":"Which event shifts demand?","choices":["same","same"],"correct":"same"});
        assert!(build_question(&bad, "t1", "x").is_none());
    }

    #[test]
    fn admin_detection() {
        assert!(is_admin_chunk("Welcome! Office hours are Tuesday. Grading: 3 exams. Late policy: 10% per day. Attendance is required."));
        assert!(!is_admin_chunk(
            "Elasticity measures how quantity demanded responds to a change in price."
        ));
        assert!(auto_exclude("Lecture Notes/Syllabus.pdf").is_some());
        assert!(auto_exclude("Lecture Notes/Week 3 Elasticity.pdf").is_none());
    }

    fn mock_server(calls: Arc<[AtomicUsize; 3]>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut s = stream.unwrap();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 4096];
                let (head_end, clen) = loop {
                    let n = s.read(&mut tmp).unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                    if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&buf[..p]).to_lowercase();
                        let cl = head
                            .lines()
                            .find_map(|l| {
                                l.strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (p + 4, cl);
                    }
                };
                while buf.len() < head_end + clen {
                    let n = s.read(&mut tmp).unwrap();
                    buf.extend_from_slice(&tmp[..n]);
                }
                let req = String::from_utf8_lossy(&buf).to_string();
                let body = if req.starts_with("GET /api/tags") {
                    json!({"models":[{"name":"mock:1"}]}).to_string()
                } else {
                    let inner = if req.contains("study-prep agent") {
                        calls[2].fetch_add(1, Ordering::SeqCst);
                        json!({"skip":false,"micro_lesson":"Demand falls as price rises; supply rises with price; the market clears where they meet at equilibrium.",
                               "how_tested":"Quizzes ask which event shifts a curve versus moves along it.",
                               "deep_dive":"Equilibrium price is the point where the quantity consumers want equals the quantity producers offer, so no shortage remains.",
                               "cards":[{"front":"What is market equilibrium?","back":"Where quantity supplied equals quantity demanded."}],
                               "questions":[{"stem":"Which event shifts demand to the right?","choices":["A) Income rises","B) Price falls","C) Costs fall","D) Tech improves"],"correct":"Income rises","explanation":"Income is a non-price determinant.","difficulty":2,"cites":["L1","Q1"]}]})
                    } else if req.contains("indexing ONE professor") {
                        calls[1].fetch_add(1, Ordering::SeqCst);
                        json!({"examinable":true,"topics":[{"title":"Supply and Demand","summary":"Price clears the market.","key_points":["Curves cross at equilibrium"]}]})
                    } else {
                        calls[0].fetch_add(1, Ordering::SeqCst);
                        json!({"style":"Four-choice 'which of the following' questions.","examples":["Which of the following shifts demand? a) .. b) .."],"topics_tested":["Supply and demand"]})
                    };
                    json!({"message":{"role":"assistant","content":inner.to_string()}}).to_string()
                };
                let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body);
                s.write_all(resp.as_bytes()).unwrap();
            }
        });
        port
    }

    // Applies the messages exactly like the app does.
    fn apply(rx: &mpsc::Receiver<JobMsg>, bank: &mut Bank, man: &mut Manifest, idx: &mut Index) {
        while let Ok(m) = rx.try_recv() {
            match m {
                JobMsg::Indexed { rel, entry, chunks } => {
                    bank.remove_source(&rel);
                    idx.replace_file(&rel, chunks);
                    man.files.insert(rel, entry);
                    recompute_weights(bank, man);
                }
                JobMsg::EntryUpdated { rel, entry } => {
                    man.files.insert(rel, entry);
                    recompute_weights(bank, man);
                }
                JobMsg::Topics(ts) => {
                    bank.merge(Bank {
                        topics: ts,
                        ..Default::default()
                    });
                    recompute_weights(bank, man);
                }
                JobMsg::TopicBuilt {
                    topic,
                    cards,
                    questions,
                } => bank.replace_topic_build(topic, cards, questions),
                JobMsg::TopicDropped(id) => bank.remove_topic(&id),
                _ => {}
            }
        }
    }

    #[test]
    fn filtered_rag_pipeline_against_mock_ollama() {
        let calls = Arc::new([
            AtomicUsize::new(0),
            AtomicUsize::new(0),
            AtomicUsize::new(0),
        ]);
        let port = mock_server(calls.clone());
        let dir = std::env::temp_dir().join(format!("examprep-test-{}-{}", now_secs(), port));
        let intro = "Welcome to the course! Office hours are Tuesday at 3pm. Grading: three exams and a project. Late policy: ten percent per day. Attendance is required.";
        for (sub, name, text) in [
            ("Lecture Notes", "Syllabus.txt", "Course syllabus. Supply and demand will be covered in week two of the schedule."),
            ("Lecture Notes", "w0-intro.txt", intro),
            ("Lecture Notes", "w1-supply-demand.txt", "Supply and demand lecture. The market clears where supply meets demand and price adjusts to remove shortages and surpluses."),
            ("Quizzes", "q1.txt", "Quiz 1. Which of the following shifts demand? a) income b) price c) costs d) tech. Answer: a. Supply and demand."),
            ("Textbook", "ch1.txt", &"Supply and demand determine price. Supply curves slope up and demand curves slope down. ".repeat(8)),
        ] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
            std::fs::write(dir.join(sub).join(name), text).unwrap();
        }
        let ctx = eframe::egui::Context::default();
        let (stx, rx) = mpsc::channel();
        let tx = Tx { tx: stx, ctx };
        let client = Client {
            url: format!("http://127.0.0.1:{port}"),
            model: "mock:1".into(),
        };
        let (mut bank, mut man, mut idx) = (Bank::default(), Manifest::default(), Index::default());
        let mk = |bank: &Bank, man: &Manifest, idx: &Index, ai: bool| SyncCtx {
            client: client.clone(),
            dir: dir.clone(),
            man: man.clone(),
            bank: bank.clone(),
            index: Arc::new(idx.clone()),
            settings: Settings::default(),
            ai,
        };

        // Scan only: indexes offline, spends no AI calls.
        run_sync(&tx, mk(&bank, &man, &idx, false)).unwrap();
        apply(&rx, &mut bank, &mut man, &mut idx);
        assert_eq!(
            calls
                .iter()
                .map(|c| c.load(Ordering::SeqCst))
                .sum::<usize>(),
            0
        );
        assert!(
            man.files["Lecture Notes/Syllabus.txt"]
                .note
                .contains("administrative"),
            "syllabus must be excluded by name"
        );
        assert_eq!(man.files["Lecture Notes/w0-intro.txt"].chunks, 0);
        assert!(
            man.files["Lecture Notes/w0-intro.txt"].skipped > 0,
            "admin passage must be filtered"
        );
        assert!(idx
            .recs()
            .iter()
            .all(|r| !r.text.to_lowercase().contains("office hours")
                && !r.text.to_lowercase().contains("syllabus")));

        // Full build.
        run_sync(&tx, mk(&bank, &man, &idx, true)).unwrap();
        apply(&rx, &mut bank, &mut man, &mut idx);
        assert_eq!(
            calls[1].load(Ordering::SeqCst),
            1,
            "only the real lecture is mapped (syllabus and intro never reach the model)"
        );
        assert_eq!(bank.topics.len(), 1);
        let t = &bank.topics[0];
        assert_eq!((t.weight.lecture, t.weight.quiz), (1, 1));
        assert!(!t.how_tested.is_empty());
        assert_eq!(t.deep_dive.len(), 1, "textbook supplements the topic");
        assert_eq!((bank.cards.len(), bank.questions.len()), (1, 1));
        assert!(
            bank.cards[0].cite.contains("w1-supply-demand"),
            "cards cite their lecture source"
        );
        assert!(man.style_text().0.contains("Four-choice"));

        // Nothing changed: zero AI calls.
        let before: usize = calls.iter().map(|c| c.load(Ordering::SeqCst)).sum();
        run_sync(&tx, mk(&bank, &man, &idx, true)).unwrap();
        assert_eq!(
            calls
                .iter()
                .map(|c| c.load(Ordering::SeqCst))
                .sum::<usize>(),
            before
        );

        // You override the filter: include the syllabus as lecture content -> it gets processed.
        let mut settings = Settings::default();
        settings.rules.insert(
            "Lecture Notes/Syllabus.txt".into(),
            FileRule {
                include: Some(true),
                role: None,
            },
        );
        let mut c = mk(&bank, &man, &idx, true);
        c.settings = settings;
        run_sync(&tx, c).unwrap();
        apply(&rx, &mut bank, &mut man, &mut idx);
        assert!(
            man.files["Lecture Notes/Syllabus.txt"].chunks > 0,
            "user override wins over the auto filter"
        );
        // The folder disappears (renamed / drive unplugged): nothing is deleted.
        let gone = std::env::temp_dir().join(format!("examraven-missing-{}", now_secs()));
        std::fs::create_dir_all(&gone).unwrap();
        let mut c = mk(&bank, &man, &idx, true);
        c.dir = gone.clone();
        run_sync(&tx, c).unwrap();
        let removed = std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|m| matches!(m, JobMsg::FileRemoved(_)))
            .count();
        assert_eq!(
            removed, 0,
            "an empty or missing folder must not purge the bank"
        );
        let _ = std::fs::remove_dir_all(gone);
        let _ = std::fs::remove_dir_all(dir);
    }
}
