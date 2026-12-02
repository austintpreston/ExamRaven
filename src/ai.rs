//! Adaptive AI jobs: they run on background threads and report back through JobMsg.
use crate::ingest::build_question;
use crate::model::*;
use crate::ollama::{jarr, Client};
use crate::rag::{self, ChunkRec, Index};
use eframe::egui;
use std::sync::mpsc::Sender;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum JobKind {
    Sync,
    Generate,
    Explain,
    Coach,
    Ask,
}

pub enum JobMsg {
    Log(String),
    /// A file was read, filtered and chunked (works offline).
    Indexed {
        rel: String,
        entry: FileEntry,
        chunks: Vec<ChunkRec>,
    },
    EntryUpdated {
        rel: String,
        entry: FileEntry,
    },
    FileRemoved(String),
    Topics(Vec<Topic>),
    TopicBuilt {
        topic: Topic,
        cards: Vec<Card>,
        questions: Vec<Question>,
    },
    TopicDropped(String),
    Questions(Vec<Question>),
    Explanation {
        qid: String,
        text: String,
    },
    Answer {
        text: String,
        sources: Vec<String>,
    },
    Coach(String),
    Models(Result<Vec<String>, String>),
    Folder(std::path::PathBuf),
    Finished(JobKind),
    Failed(JobKind, String),
}

#[derive(Clone)]
pub struct Tx {
    pub tx: Sender<JobMsg>,
    pub ctx: egui::Context,
}

impl Tx {
    pub fn send(&self, m: JobMsg) {
        let _ = self.tx.send(m);
        self.ctx.request_repaint();
    }
    pub fn log(&self, s: impl Into<String>) {
        self.send(JobMsg::Log(s.into()));
    }
}

pub struct GenReq {
    pub topic: Topic,
    pub mastery: f32,
    pub stems: Vec<String>,
    pub misses: Vec<Miss>,
    pub want: usize,
}

/// Writes NEW questions for a topic from retrieved evidence, tuned to your mastery and your recent mistakes.
pub fn generate(
    tx: &Tx,
    client: &Client,
    idx: &Index,
    reqs: Vec<GenReq>,
    style: &str,
    examples: &[String],
) -> Result<(), String> {
    for r in reqs {
        let target = if r.mastery < 35.0 {
            1
        } else if r.mastery < 70.0 {
            2
        } else {
            3
        };
        let t = &r.topic;
        let items = rag::topic_evidence(idx, t);
        let mut ctx = format!(
            "TOPIC: {}\nSUMMARY: {}\n\nEVIDENCE:\n{}",
            t.title,
            t.summary,
            rag::block(&items)
        );
        if !t.how_tested.is_empty() {
            ctx.push_str(&format!(
                "\nHOW THE PROFESSOR TESTS THIS: {}\n",
                t.how_tested
            ));
        }
        if !r.misses.is_empty() {
            ctx.push_str("\nTHE STUDENT RECENTLY MISSED THESE (probe the same misconceptions from a new angle):\n");
            for m in r.misses.iter().take(4) {
                ctx.push_str(&format!(
                    "- Q: {} | they chose: {} | correct: {}\n",
                    m.stem, m.picked, m.correct
                ));
            }
        }
        if !r.stems.is_empty() {
            ctx.push_str("\nALREADY ASKED (do not repeat or paraphrase):\n");
            for s in r.stems.iter().take(8) {
                ctx.push_str(&format!("- {s}\n"));
            }
        }
        let system = format!(
            "You write final-exam practice questions that mimic one specific professor.\n\
             Use ONLY the evidence provided. Write {} new multiple-choice questions at difficulty {} (1=recall, 2=application, 3=tricky/multi-step). \
             Questions must test course concepts, never logistics, grading or the syllabus.\n\
             Return ONLY JSON: {{\"questions\":[{{\"stem\":\"\",\"choices\":[\"\",\"\",\"\",\"\"],\"correct\":\"exact text of the correct choice\",\"explanation\":\"\",\"difficulty\":{},\"cites\":[\"L1\"]}}]}}\n\
             PROFESSOR'S STYLE (match wording, format and trap patterns):\n{}\nEXAMPLE QUESTIONS:\n{}",
            r.want,
            target,
            target,
            if style.is_empty() { "Clear four-choice questions." } else { style },
            examples.join("\n")
        );
        tx.log(format!(
            "Writing new questions for '{}' (difficulty {target})...",
            t.title
        ));
        let v = client.chat_json(&system, &ctx)?;
        let qs: Vec<Question> = jarr(&v, "questions")
            .iter()
            .filter_map(|q| {
                let mut qq = build_question(q, &t.id, "adaptive")?;
                qq.cite = crate::ingest::cite_from(q, &items);
                Some(qq)
            })
            .collect();
        tx.log(format!("  {} usable questions", qs.len()));
        tx.send(JobMsg::Questions(qs));
    }
    Ok(())
}

pub fn explain(
    client: &Client,
    topic: &Topic,
    q: &Question,
    picked: &str,
    idx: &Index,
) -> Result<String, String> {
    let system = "You are a patient tutor helping a student prepare for a final exam. Use ONLY the evidence provided (lecture material is authoritative, textbook is supplementary). \
                  Answer in under 130 words, plain text, no headings: (1) why their answer is wrong, (2) the core idea, (3) one memory hook.";
    let items = rag::topic_evidence(idx, topic);
    let correct = q.choices.get(q.answer).cloned().unwrap_or_default();
    let user = format!(
        "TOPIC: {}\nSUMMARY: {}\n\nEVIDENCE:\n{}\nQUESTION: {}\nSTUDENT CHOSE: {picked}\nCORRECT ANSWER: {correct}\nEXPLANATION GIVEN: {}",
        topic.title,
        topic.summary,
        rag::block(&items),
        q.stem,
        q.explanation
    );
    client.chat(system, &user, false)
}

pub fn coach(client: &Client, summary: &str) -> Result<String, String> {
    let system = "You are a supportive study coach. From the student's stats, write under 200 words, plain text: \
                  what is improving, the top 3 priorities, and a concrete plan for the next 30 minutes. Be specific and name topics.";
    client.chat(system, summary, false)
}

/// "Ask the course": answers only from your lecture / quiz / textbook passages, with citations.
pub fn ask(client: &Client, idx: &Index, question: &str) -> Result<(String, Vec<String>), String> {
    let items = rag::gather(idx, question, &[], 0, &[], 4, 2, 3);
    if items.is_empty() {
        return Ok(("I couldn't find anything about that in your course materials. Try different keywords, or check that the file is included in Course.".into(), vec![]));
    }
    let system = "You are a tutor specialized in ONE course. Answer using ONLY the evidence. Labels: [L#] lecture (authoritative, defines what is on the exam), \
                  [Q#] past quizzes (shows how the professor tests), [T#] textbook (supplementary). Prefer lecture over textbook. Cite labels like [L1]. \
                  If the evidence doesn't contain the answer, say what is missing. Under 180 words.";
    let user = format!("EVIDENCE:\n{}\nQUESTION: {question}", rag::block(&items));
    let text = client.chat(system, &user, false)?;
    let mut files: Vec<String> = Vec::new();
    for it in &items {
        if text.contains(&format!("[{}]", it.label)) && !files.contains(&it.file) {
            files.push(it.file.clone());
        }
    }
    if files.is_empty() {
        files = items
            .iter()
            .map(|i| i.file.clone())
            .fold(Vec::new(), |mut a, f| {
                if !a.contains(&f) {
                    a.push(f);
                }
                a
            });
    }
    Ok((text, files))
}
