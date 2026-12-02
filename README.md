# ExamRaven

Adaptive final-exam study app for macOS, written in Rust, with a **local AI** (Ollama).
Bring your own course materials: ExamRaven reads them on your Mac, builds lessons, flashcards and practice
exams that match your professor, and adapts to how you perform. Nothing leaves your computer.

## Install
```bash
# 1. Local AI
brew install ollama
ollama pull llama3.1:8b

# 2. Build the app (Rust + Xcode command line tools required)
xcode-select --install
curl https://sh.rustup.rs -sSf | sh        # then restart Terminal
cargo install cargo-bundle
cargo bundle --release                     # -> target/release/bundle/osx/ExamRaven.app (+ .dmg)
cp -R target/release/bundle/osx/ExamRaven.app /Applications/
```
If the icon looks blank right after installing, run `touch /Applications/ExamRaven.app && killall Dock`.

## First run
Open ExamRaven and follow the checklist on Home:
1. **Choose your course folder** (or drag it onto the window). It should contain subfolders whose names include
   `Lecture`, `Quiz` and `Textbook`. This folder is yours and is never part of this repository.
2. **Connect the local AI** (Ollama running with a model pulled).
3. **Scan your files** (offline, no AI time).
4. **Build your study bank.** The first build takes a while and saves as it goes.

## How it works
- **Scan:** files are split into passages and indexed locally (BM25). Syllabus/schedule/grading files and
  administrative passages are filtered out. Review or override everything on the **Course** screen.
- **Quizzes** teach the app your professor's question style and what gets tested.
- **Lectures** define the topics; topic weight comes from class time and quiz coverage.
- **Textbook** adds depth where it matches a lecture topic.
- Every flashcard and question is generated from retrieved lecture + quiz + textbook evidence and shows its source.
- **Adaptive:** mastery, accuracy and trend per topic; new questions target your weak topics and your actual mistakes.
- **Ask the course:** Q&A grounded only in your materials, with citations.
- New or changed files sync automatically; deleted files are removed. If the folder disappears, nothing is deleted.

## Keys
Flashcards: `Space` flip, `1`-`4` Again/Hard/Good/Easy. Exam: `1`-`6` choose, `Enter` continue.
`X` = "not exam material". `Esc` leaves a session.

## Your data
`~/Library/Application Support/ExamRaven/` (bank, index, progress, settings). Separate from the app and from your
course folder, so updating never wipes it. Upgrading from v1.0 (ExamPrep) migrates your data automatically.

## Development
`cargo run` · `cargo test` · `cargo clippy --all-targets -- -D warnings`.
Regenerate the icon with `python3 tools/make_icon.py` (needs Pillow).
