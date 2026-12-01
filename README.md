# ExamPrep (native Rust, macOS) with a local, adaptive AI

Reads your course folder, builds a study bank with a local Ollama model, and keeps adapting
to how you perform. Nothing leaves your Mac.

## One-time setup
```bash
# 1. Local AI
brew install ollama            # or download from ollama.com
ollama pull llama3.1:8b        # ~5 GB; any chat model works

# 2. Build the app
xcode-select --install
curl https://sh.rustup.rs -sSf | sh   # then restart Terminal
cargo install cargo-bundle
cargo bundle --release         # -> target/release/bundle/osx/ExamPrep.app  (drag to Applications)
```
Launch the app, open **Settings**, paste (or drag in) your content folder, click **Save and close**.

## Folder rules (top-level folder name decides the role)
| Folder name contains | Role |
|---|---|
| `quiz` / `exam` | Format: the AI learns your professor's question style, wording and traps |
| `text` / `book` / `reading` | Supplementary: only the excerpts that best match each lecture topic are used, for "deep dive" notes |
| anything else (Lecture Notes, Lectures...) | Main content: topics, flashcards, practice questions |

Supported files: `.pdf` (text-based), `.docx`, `.pptx`, `.txt`, `.md`. Scanned/image-only PDFs are skipped (run OCR first).

## How the course agent works
The app is a retrieval-based agent specialised to your course. Nothing is generated from a file in isolation.

1. **Scan (offline, no AI):** every file is read, split into passages and indexed (local BM25 search). Administrative
   files (syllabus, schedule, grading, policies...) are excluded by name, and administrative *passages* inside any lecture
   file (office hours, late policy, attendance...) are dropped. They never enter the index.
2. **Learn the professor:** past quizzes are analysed for question style, traps, and which topics get tested.
3. **Map the course:** only *lecture* passages can create topics, and the model must confirm each passage is examinable.
   Topic weight = how much class time it got (number of lecture passages) + how many quizzes test it.
4. **Synthesize per topic:** for each topic the agent retrieves evidence from all three sources
   (lecture = authoritative, quizzes = how it's tested, textbook = depth) and writes the mini-lesson, flashcards and
   practice questions from that evidence only. Each item keeps a **Source:** citation. A topic with nothing examinable is dropped.
5. **Adapt:** your answers update mastery/trend per topic; new questions target your weak topics and the exact wrong
   choices you made, again built from retrieved evidence.

**You stay in control** (Course screen): see exactly which files and passages were used, include/exclude any file, change its
role, remove a topic, and press **X** on any card or question to say "not exam material". Those choices are remembered and
survive re-syncs.

**Ask the course** answers questions using only your materials, with citations.

**First run:** the first scan of a folder is offline-only so you can review scope before any AI time is spent.
Then press **Sync content** (or Build study bank) to generate. After that, new or changed files sync automatically.

## Keys
Flashcards: Space flip, 1-4 rate. Exam: 1-6 choose, Enter continue. X = "not exam material". Esc exits any session.

## Your data
`~/Library/Application Support/ExamPrep/` (bank, progress, manifest, settings). It is separate from the
content folder and from the app, so rebuilding or pulling updates never wipes progress.

## Updating the app itself
`git pull && cargo bundle --release`, then replace the .app. Progress is untouched.
