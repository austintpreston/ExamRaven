//! Course-specific retrieval: a local BM25 index over lecture / quiz / textbook passages.
//! Lectures are primary, quizzes show how the professor tests, textbook is supplementary.
use crate::model::*;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Serialize, Deserialize, Clone)]
pub struct ChunkRec {
    pub id: String,
    pub file: String,
    pub role: String,
    pub text: String,
}

#[derive(Clone)]
struct Doc {
    rec: ChunkRec,
    tf: HashMap<String, u16>,
    len: usize,
}

impl Doc {
    fn new(rec: ChunkRec) -> Doc {
        let toks = tokenize(&rec.text);
        let mut tf: HashMap<String, u16> = HashMap::new();
        for t in &toks {
            *tf.entry(t.clone()).or_insert(0) += 1;
        }
        Doc {
            len: toks.len(),
            tf,
            rec,
        }
    }
}

#[derive(Clone, Default)]
pub struct Index {
    docs: Vec<Doc>,
    df: HashMap<String, u32>,
    avg_len: f32,
}

const STOP: &[&str] = &[
    "the", "and", "for", "are", "but", "not", "you", "all", "can", "has", "have", "was", "were",
    "with", "this", "that", "from", "they", "will", "would", "there", "their", "what", "which",
    "when", "where", "who", "how", "why", "into", "than", "then", "also", "its", "our", "your",
    "been", "being", "does", "did", "may", "might", "such", "these", "those", "them", "some",
    "any", "each", "other", "about", "over", "under", "between", "using", "use", "used",
];

fn stem(w: &str) -> String {
    for suf in ["ing", "ed", "es", "ly", "s"] {
        if w.len() > suf.len() + 2 && w.ends_with(suf) {
            return w[..w.len() - suf.len()].to_string();
        }
    }
    w.to_string()
}

pub fn tokenize(s: &str) -> Vec<String> {
    s.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3 && !STOP.contains(w))
        .map(stem)
        .collect()
}

const K1: f32 = 1.4;
const B: f32 = 0.75;

impl Index {
    pub fn build(recs: Vec<ChunkRec>) -> Index {
        let mut i = Index {
            docs: recs.into_iter().map(Doc::new).collect(),
            ..Default::default()
        };
        i.recompute();
        i
    }

    pub fn replace_file(&mut self, file: &str, recs: Vec<ChunkRec>) {
        self.docs.retain(|d| d.rec.file != file);
        self.docs.extend(recs.into_iter().map(Doc::new));
        self.recompute();
    }

    fn recompute(&mut self) {
        self.df.clear();
        for d in &self.docs {
            for t in d.tf.keys() {
                *self.df.entry(t.clone()).or_insert(0) += 1;
            }
        }
        let total: usize = self.docs.iter().map(|d| d.len).sum();
        self.avg_len = if self.docs.is_empty() {
            1.0
        } else {
            total as f32 / self.docs.len() as f32
        };
    }

    pub fn recs(&self) -> Vec<ChunkRec> {
        self.docs.iter().map(|d| d.rec.clone()).collect()
    }
    pub fn len(&self) -> usize {
        self.docs.len()
    }
    pub fn get(&self, id: &str) -> Option<&ChunkRec> {
        self.docs.iter().map(|d| &d.rec).find(|r| r.id == id)
    }
    pub fn chunks_of(&self, file: &str) -> Vec<&ChunkRec> {
        self.docs
            .iter()
            .map(|d| &d.rec)
            .filter(|r| r.file == file)
            .collect()
    }

    /// BM25 search. `require` + `need`: a passage must contain at least `need` of the `require` tokens.
    pub fn search(
        &self,
        query: &str,
        role: Option<Role>,
        k: usize,
        require: &[String],
        need: usize,
    ) -> Vec<(f32, &ChunkRec)> {
        let n = self.docs.len() as f32;
        if n == 0.0 {
            return vec![];
        }
        let mut q = tokenize(query);
        q.sort();
        q.dedup();
        let mut out: Vec<(f32, &ChunkRec)> = Vec::new();
        for d in &self.docs {
            if let Some(r) = role {
                if d.rec.role != r.name() {
                    continue;
                }
            }
            if need > 0 && require.iter().filter(|t| d.tf.contains_key(*t)).count() < need {
                continue;
            }
            let mut s = 0.0f32;
            for t in &q {
                if let Some(&f) = d.tf.get(t) {
                    let df = *self.df.get(t).unwrap_or(&0) as f32;
                    let idf = ((n - df + 0.5) / (df + 0.5) + 1.0).ln();
                    let f = f as f32;
                    s += idf * (f * (K1 + 1.0))
                        / (f + K1 * (1.0 - B + B * d.len as f32 / self.avg_len.max(1.0)));
                }
            }
            if s > 0.0 {
                out.push((s, &d.rec));
            }
        }
        out.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        out.truncate(k);
        out
    }
}

// ---------- evidence assembly (what the AI is allowed to see) ----------

pub struct EvItem {
    pub label: String,
    pub file: String,
    pub text: String,
}

fn trunc(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

pub fn topic_query(t: &Topic) -> String {
    format!(
        "{0} {0} {1} {2}",
        t.title,
        t.key_points.join(" "),
        t.summary
    )
}

/// Lecture passages first (the topic's own evidence, then best matches), then quiz and textbook passages that actually mention the topic.
#[allow(clippy::too_many_arguments)]
pub fn gather(
    idx: &Index,
    query: &str,
    require: &[String],
    need: usize,
    lec_ids: &[String],
    nl: usize,
    nq: usize,
    nt: usize,
) -> Vec<EvItem> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut lec: Vec<&ChunkRec> = Vec::new();
    for id in lec_ids {
        if lec.len() >= nl {
            break;
        }
        if let Some(c) = idx.get(id) {
            if seen.insert(c.id.clone()) {
                lec.push(c);
            }
        }
    }
    for (_, c) in idx.search(query, Some(Role::Lecture), nl, &[], 0) {
        if lec.len() >= nl {
            break;
        }
        if seen.insert(c.id.clone()) {
            lec.push(c);
        }
    }
    let mut items = Vec::new();
    for (i, c) in lec.iter().enumerate() {
        items.push(EvItem {
            label: format!("L{}", i + 1),
            file: c.file.clone(),
            text: trunc(&c.text, 1200),
        });
    }
    for (i, (_, c)) in idx
        .search(query, Some(Role::Quiz), nq, require, need)
        .into_iter()
        .enumerate()
    {
        items.push(EvItem {
            label: format!("Q{}", i + 1),
            file: c.file.clone(),
            text: trunc(&c.text, 1200),
        });
    }
    for (i, (_, c)) in idx
        .search(query, Some(Role::Textbook), nt, require, need)
        .into_iter()
        .enumerate()
    {
        items.push(EvItem {
            label: format!("T{}", i + 1),
            file: c.file.clone(),
            text: trunc(&c.text, 1200),
        });
    }
    items
}

pub fn topic_evidence(idx: &Index, t: &Topic) -> Vec<EvItem> {
    let req = tokenize(&t.title);
    let need = if req.is_empty() {
        0
    } else {
        req.len().div_ceil(2).max(1)
    };
    gather(idx, &topic_query(t), &req, need, &t.evidence, 3, 2, 2)
}

/// Files of the best quiz/textbook passages for a topic (used to decide which topics a new file affects).
pub fn top_files(idx: &Index, t: &Topic, role: Role, k: usize) -> Vec<String> {
    let req = tokenize(&t.title);
    let need = if req.is_empty() {
        0
    } else {
        req.len().div_ceil(2).max(1)
    };
    idx.search(&topic_query(t), Some(role), k, &req, need)
        .into_iter()
        .map(|(_, c)| c.file.clone())
        .collect()
}

pub fn block(items: &[EvItem]) -> String {
    items
        .iter()
        .map(|e| format!("[{}] (from {})\n{}\n", e.label, e.file, e.text))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(id: &str, file: &str, role: Role, text: &str) -> ChunkRec {
        ChunkRec {
            id: id.into(),
            file: file.into(),
            role: role.name().into(),
            text: text.into(),
        }
    }

    #[test]
    fn bm25_ranks_and_filters_by_role() {
        let idx = Index::build(vec![
            rec("a#0", "Lectures/a.txt", Role::Lecture, "Elasticity measures how quantity demanded responds to price changes. Elastic demand means large responses."),
            rec("a#1", "Lectures/a.txt", Role::Lecture, "The professor's office hours are Tuesday and grading uses three exams."),
            rec("q#0", "Quizzes/q1.txt", Role::Quiz, "Q3. If demand is elastic and price rises, total revenue will: a) rise b) fall"),
            rec("t#0", "Textbook/ch.txt", Role::Textbook, "Photosynthesis converts light into chemical energy in chloroplasts."),
        ]);
        let hits = idx.search("price elasticity of demand", Some(Role::Lecture), 3, &[], 0);
        assert_eq!(hits[0].1.id, "a#0");
        let q = idx.search("price elasticity of demand", Some(Role::Quiz), 3, &[], 0);
        assert_eq!(q.len(), 1);
        assert!(idx
            .search("elasticity", Some(Role::Textbook), 3, &[], 0)
            .is_empty());
        let t = Topic {
            id: "e".into(),
            title: "Price Elasticity".into(),
            evidence: vec!["a#0".into()],
            ..Default::default()
        };
        let ev = topic_evidence(&idx, &t);
        assert_eq!(ev[0].label, "L1");
        assert!(ev.iter().any(|e| e.label == "Q1"));
        assert!(
            !ev.iter().any(|e| e.label.starts_with('T')),
            "unrelated textbook text must not be served"
        );
    }
}
