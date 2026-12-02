//! ExamRaven screens: sidebar, home, topics, study sessions, ask, course scope and settings.
use super::*;
use crate::theme::{self, Icon};
use eframe::egui::{
    pos2, vec2, Align, Align2, CornerRadius, FontFamily, FontId, Layout, Margin, Sense, Stroke,
    UiBuilder,
};

fn step_row(
    ui: &mut egui::Ui,
    n: usize,
    done: bool,
    title: &str,
    desc: &str,
    action: impl FnOnce(&mut egui::Ui),
) {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(34.0, 34.0), Sense::hover());
        let p = ui.painter();
        let c = r.center();
        if done {
            p.circle_filled(c, 16.0, theme::GOOD);
            p.line_segment(
                [c + vec2(-6.0, 0.5), c + vec2(-1.5, 5.0)],
                Stroke::new(2.4_f32, Color32::WHITE),
            );
            p.line_segment(
                [c + vec2(-1.5, 5.0), c + vec2(7.0, -5.0)],
                Stroke::new(2.4_f32, Color32::WHITE),
            );
        } else {
            p.circle_stroke(c, 15.5, Stroke::new(1.5_f32, theme::HOVER));
            p.text(
                c,
                Align2::CENTER_CENTER,
                n.to_string(),
                FontId::new(15.0, FontFamily::Proportional),
                theme::TEXT_DIM,
            );
        }
        let w = (ui.available_width() - 220.0).max(220.0);
        ui.allocate_ui(vec2(w, 0.0), |ui| {
            ui.vertical(|ui| {
                ui.label(RichText::new(title).size(16.0).strong());
                ui.add(egui::Label::new(theme::dim(desc).size(13.5)).wrap());
            });
        });
        ui.with_layout(Layout::right_to_left(Align::Center), action);
    });
    ui.add_space(6.0);
}

fn left_label(ui: &mut egui::Ui, text: impl Into<egui::WidgetText>, w: f32) {
    ui.allocate_ui_with_layout(vec2(w, 22.0), Layout::left_to_right(Align::Center), |ui| {
        ui.add(egui::Label::new(text).truncate());
    });
}

fn big_button(text: &str) -> egui::Button<'static> {
    egui::Button::new(
        RichText::new(text.to_string())
            .size(15.5)
            .strong()
            .color(Color32::from_rgb(52, 24, 120)),
    )
    .fill(Color32::WHITE)
    .stroke(Stroke::NONE)
    .corner_radius(CornerRadius::same(255))
    .min_size(vec2(160.0, 42.0))
}

impl App {
    pub(crate) fn course_title(&self) -> String {
        if !self.settings.course_name.trim().is_empty() {
            return self.settings.course_name.trim().to_string();
        }
        if !self.bank.course.is_empty() {
            return self.bank.course.clone();
        }
        Path::new(self.settings.content_dir.trim_end_matches('/'))
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Your course".into())
    }

    /// Mastery averaged across topics, weighted by how much each one matters for the exam.
    fn readiness(&self) -> f32 {
        let (mut num, mut den) = (0.0, 0.0);
        for t in &self.bank.topics {
            let w = 1.0 + t.weight.lecture as f32 + t.weight.quiz as f32;
            num += w * self.progress.mastery_of(&t.id);
            den += w;
        }
        if den == 0.0 {
            0.0
        } else {
            num / den / 100.0
        }
    }

    fn study_topic(&mut self, id: &str, quiz: bool, next: &mut Option<Screen>) {
        let title = self
            .bank
            .topics
            .iter()
            .find(|t| t.id == id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        if quiz {
            let ids = self.build_exam_for(12, Some(id));
            if ids.is_empty() {
                self.status =
                    "No questions for this topic yet. Try 'New questions' on Home.".into();
            } else {
                *next = Some(Screen::Exam(self.new_exam(ids)));
            }
        } else {
            let ids = self.build_topic_cards(id);
            if ids.is_empty() {
                self.status = "No flashcards for this topic yet.".into();
            } else {
                *next = Some(Screen::Cards(self.new_cards(&title, ids)));
            }
        }
    }

    pub(crate) fn dev_start(&mut self, which: &str) {
        self.screen = match which {
            "topics" => Screen::Topics,
            "course" => Screen::Course,
            "settings" => Screen::Settings,
            "ask" => Screen::Ask(AskState {
                input: String::new(),
                turns: vec![Turn {
                    q: "What is the difference between a pointer and an array?".into(),
                    a: Some("An array is a block of contiguous elements whose name decays to a pointer to its first element in most expressions, while a pointer is a variable that stores an address. [L1] The lecture stresses that sizeof gives different results for each. [L2]".into()),
                    sources: vec!["Lectures/2.4 - Arrays and Passing Pointers.pdf".into(), "Textbook/Ch3.pdf".into()],
                }],
            }),
            "cards" | "cards-back" => {
                let ids = self.build_card_queue(10, Some(3), true);
                let mut s = self.new_cards("Weakest Links", ids);
                s.revealed = which == "cards-back";
                Screen::Cards(s)
            }
            "exam" => {
                let ids = self.build_exam(10);
                Screen::Exam(self.new_exam(ids))
            }
            _ => Screen::Dashboard,
        };
    }

    // ---------- chrome ----------

    pub(crate) fn sidebar_panel(
        &mut self,
        ctx: &egui::Context,
        screen: &Screen,
        next: &mut Option<Screen>,
    ) {
        egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(232.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(Margin::symmetric(14, 14)),
            )
            .show(ctx, |ui| {
                ui.add_space(26.0); // room for the window buttons
                ui.horizontal(|ui| {
                    ui.add_space(4.0);
                    if let Some(t) = &self.logo {
                        ui.image((t.id(), vec2(32.0, 32.0)));
                    }
                    ui.label(RichText::new("ExamRaven").size(20.0).strong());
                });
                ui.add_space(16.0);
                ui.label(theme::dim("STUDY").size(11.5));
                let home_on = matches!(
                    screen,
                    Screen::Dashboard | Screen::Cards(_) | Screen::Exam(_)
                );
                if theme::nav_item(ui, Icon::Home, "Home", home_on).clicked()
                    && !matches!(screen, Screen::Dashboard)
                {
                    *next = Some(Screen::Dashboard);
                }
                if theme::nav_item(ui, Icon::Grid, "Topics", matches!(screen, Screen::Topics))
                    .clicked()
                    && !matches!(screen, Screen::Topics)
                {
                    *next = Some(Screen::Topics);
                }
                if theme::nav_item(
                    ui,
                    Icon::Chat,
                    "Ask the course",
                    matches!(screen, Screen::Ask(_)),
                )
                .clicked()
                    && !matches!(screen, Screen::Ask(_))
                {
                    *next = Some(Screen::Ask(AskState::default()));
                }
                ui.add_space(12.0);
                ui.label(theme::dim("LIBRARY").size(11.5));
                if theme::nav_item(ui, Icon::Folder, "Course", matches!(screen, Screen::Course))
                    .clicked()
                    && !matches!(screen, Screen::Course)
                {
                    *next = Some(Screen::Course);
                }
                if theme::nav_item(
                    ui,
                    Icon::Gear,
                    "Settings",
                    matches!(screen, Screen::Settings),
                )
                .clicked()
                    && !matches!(screen, Screen::Settings)
                {
                    *next = Some(Screen::Settings);
                }
                ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                    ui.add_space(4.0);
                    ui.label(theme::dim(format!("v{}", env!("CARGO_PKG_VERSION"))).size(11.5));
                    let (text, col) = match &self.ollama {
                        Some(Ok(_)) => {
                            (format!("AI online · {}", self.settings.model), theme::GOOD)
                        }
                        Some(Err(_)) => ("AI offline".to_string(), theme::BAD),
                        None => ("AI checking...".to_string(), theme::TEXT_DIM),
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(4.0);
                        let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.5, col);
                        ui.label(theme::dim(text).size(12.5));
                    });
                });
            });
    }

    /// "Now playing" bar: shows what the AI is doing in the background.
    pub(crate) fn status_panel(&mut self, ctx: &egui::Context) {
        if !(self.bank_job || self.coach_busy) {
            return;
        }
        egui::TopBottomPanel::bottom("status")
            .exact_height(60.0)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(Margin::symmetric(24, 10))
                    .stroke(Stroke::new(1.0_f32, theme::STROKE)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spinner();
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if self.bank_job {
                                "Working on your study bank"
                            } else {
                                "Coach is reviewing your progress"
                            })
                            .strong(),
                        );
                        let line = self.logs.last().cloned().unwrap_or_default();
                        ui.add(egui::Label::new(theme::dim(line).size(12.5)).truncate());
                    });
                });
            });
    }

    // ---------- home ----------

    pub(crate) fn home(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        let course = self.course_title();
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let due = self.build_card_queue(usize::MAX, None, false).len();
                let sub = if self.bank.topics.is_empty() {
                    "Let's set up your study space".to_string()
                } else {
                    format!(
                        "{} topics · {} cards due today",
                        self.bank.topics.len(),
                        due
                    )
                };
                theme::title(ui, &course, &sub);
                if !self.status.is_empty() {
                    theme::chip(ui, &self.status.clone(), theme::INFO);
                }
                if self.bank.topics.is_empty() {
                    self.onboarding(ui, next);
                    return;
                }
                self.hero(ui, next);
                theme::section(ui, "Jump back in");
                self.quick_actions(ui, due, next);
                theme::section(ui, "Needs attention");
                self.topic_shelf(ui, next);
                if self.coach_busy || !self.coach.is_empty() {
                    theme::section(ui, "Coach");
                    theme::card(ui, |ui| {
                        if self.coach_busy {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(theme::dim("Reviewing your performance..."));
                            });
                        } else {
                            ui.add(egui::Label::new(RichText::new(&self.coach).size(15.0)).wrap());
                        }
                    });
                }
                ui.add_space(24.0);
            });
    }

    fn onboarding(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        let folder_ok = Path::new(self.settings.content_dir.trim()).is_dir();
        let ai_ok = self.ai_ready();
        let scanned = !self.manifest.files.is_empty();
        let busy = self.bank_job;
        let (mut pick, mut scan, mut build, mut recheck, mut review) =
            (false, false, false, false, false);
        theme::card(ui, |ui| {
            ui.label(RichText::new("Welcome to ExamRaven").size(24.0).strong());
            ui.add(
                egui::Label::new(theme::dim("Bring your own course materials. ExamRaven reads them with a local AI on this Mac, then builds lessons, flashcards and practice exams that match your professor. Nothing leaves your computer.").size(14.5))
                    .wrap(),
            );
            ui.add_space(14.0);
            let folder_desc = if folder_ok {
                self.settings.content_dir.clone()
            } else {
                "Pick the folder that holds your Lectures, Quizzes and Textbook subfolders. You can also drag it onto this window.".to_string()
            };
            step_row(
                ui,
                1,
                folder_ok,
                "Choose your course folder",
                &folder_desc,
                |ui| {
                    if ui
                        .add(if folder_ok {
                            theme::secondary("Change...")
                        } else {
                            theme::primary("Choose folder...")
                        })
                        .clicked()
                    {
                        pick = true;
                    }
                },
            );
            let ai_desc = match &self.ollama {
                Some(Ok(_)) => format!("Connected to {}.", self.settings.model),
                Some(Err(_)) => "Install Ollama from ollama.com, run  ollama pull llama3.1:8b  in Terminal, and keep Ollama running.".to_string(),
                None => "Checking...".to_string(),
            };
            step_row(ui, 2, ai_ok, "Connect the local AI", &ai_desc, |ui| {
                if !ai_ok && ui.add(theme::secondary("Check again")).clicked() {
                    recheck = true;
                }
            });
            let scan_desc = if scanned {
                format!(
                    "{} files indexed. Review what's included, then build.",
                    self.manifest.files.len()
                )
            } else {
                "Reads your files and filters out syllabus and admin text. No AI time is used."
                    .to_string()
            };
            step_row(ui, 3, scanned, "Scan your files", &scan_desc, |ui| {
                if scanned {
                    if ui.add(theme::secondary("Review scope")).clicked() {
                        review = true;
                    }
                } else if ui
                    .add_enabled(folder_ok && !busy, theme::primary("Scan files"))
                    .clicked()
                {
                    scan = true;
                }
            });
            step_row(ui, 4, false, "Build your study bank", "The AI maps your lectures into topics, then writes flashcards and questions from lectures, quizzes and textbook together. The first build takes a while and saves as it goes.", |ui| {
                if ui.add_enabled(scanned && ai_ok && !busy, theme::primary("Build study bank")).clicked() {
                    build = true;
                }
            });
        });
        if pick {
            self.pick_folder();
        }
        if recheck {
            self.ollama = None;
            self.probe();
        }
        if scan {
            self.started_sync = true;
            self.start_sync(false);
        }
        if build {
            self.started_sync = true;
            self.start_sync(true);
        }
        if review {
            *next = Some(Screen::Course);
        }
    }

    fn hero(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 200.0), Sense::hover());
        theme::gradient_rrect(
            ui.painter(),
            rect,
            26.0,
            Color32::from_rgb(120, 80, 245),
            Color32::from_rgb(226, 62, 150),
        );
        let ready = self.readiness();
        let c = pos2(rect.max.x - 120.0, rect.center().y);
        let p = ui.painter();
        theme::ring(
            p,
            c,
            58.0,
            13.0,
            ready,
            Color32::from_white_alpha(46),
            Color32::WHITE,
        );
        p.text(
            c + vec2(0.0, -7.0),
            Align2::CENTER_CENTER,
            format!("{:.0}%", ready * 100.0),
            FontId::new(30.0, FontFamily::Proportional),
            Color32::WHITE,
        );
        p.text(
            c + vec2(0.0, 19.0),
            Align2::CENTER_CENTER,
            "exam ready",
            FontId::new(12.5, FontFamily::Proportional),
            Color32::from_white_alpha(200),
        );
        let weakest: Vec<String> = self
            .ranked()
            .into_iter()
            .take(3)
            .map(|t| theme::ellipsize(&t.title, 21))
            .collect();
        let inner = egui::Rect::from_min_max(
            rect.min + vec2(34.0, 30.0),
            pos2(rect.max.x - 250.0, rect.max.y - 26.0),
        );
        let mut start = false;
        {
            let ui = &mut ui.new_child(
                UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            ui.label(
                RichText::new("WEAKEST LINKS")
                    .size(12.0)
                    .color(Color32::from_white_alpha(190)),
            );
            ui.label(
                RichText::new("5 minutes on what matters most")
                    .size(28.0)
                    .strong()
                    .color(Color32::WHITE),
            );
            ui.label(
                RichText::new(weakest.join("  ·  "))
                    .size(14.0)
                    .color(Color32::from_white_alpha(215)),
            );
            ui.add_space(8.0);
            if ui.add(big_button("Start review")).clicked() {
                start = true;
            }
        }
        if start {
            let ids = self.build_card_queue(10, Some(3), true);
            if ids.is_empty() {
                self.status = "No flashcards found for your weakest topics yet.".into();
            } else {
                *next = Some(Screen::Cards(self.new_cards("Weakest Links", ids)));
            }
        }
    }

    fn quick_actions(&mut self, ui: &mut egui::Ui, due: usize, next: &mut Option<Screen>) {
        let ai = self.ai_ready();
        let idle = !self.bank_job;
        ui.columns(4, |cols| {
            if theme::action_card(
                &mut cols[0],
                "Due cards",
                &format!("{due} ready to review"),
                theme::INFO,
                due > 0,
            )
            .clicked()
                && due > 0
            {
                let q = self.build_card_queue(30, None, false);
                *next = Some(Screen::Cards(self.new_cards("Due cards", q)));
            }
            if theme::action_card(
                &mut cols[1],
                "Practice exam",
                "10 adaptive questions",
                theme::ACCENT,
                true,
            )
            .clicked()
            {
                let q = self.build_exam(10);
                if q.is_empty() {
                    self.status = "No multiple-choice questions yet.".into();
                } else {
                    *next = Some(Screen::Exam(self.new_exam(q)));
                }
            }
            if theme::action_card(
                &mut cols[2],
                "New questions",
                "AI writes new ones",
                theme::PINK,
                ai && idle,
            )
            .clicked()
                && ai
                && idle
            {
                self.start_generate(true);
            }
            if theme::action_card(
                &mut cols[3],
                "Coach report",
                "What to do next",
                theme::WARN,
                ai && !self.coach_busy,
            )
            .clicked()
                && ai
            {
                self.start_coach();
            }
        });
    }

    fn topic_shelf(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        let topics: Vec<Topic> = self.ranked().into_iter().take(12).collect();
        let mut go: Option<String> = None;
        egui::ScrollArea::horizontal()
            .id_salt("shelf")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 18.0;
                    for t in &topics {
                        let (rect, resp) =
                            ui.allocate_exact_size(vec2(176.0, 236.0), Sense::click());
                        let art = egui::Rect::from_min_size(rect.min, vec2(176.0, 176.0));
                        let (c1, c2) = theme::topic_colors(&t.id);
                        let m = self.progress.mastery_of(&t.id);
                        let (label, col) = self.understanding(t);
                        let p = ui.painter();
                        theme::gradient_rrect(p, art, 16.0, c1, c2);
                        theme::ring(
                            p,
                            art.center(),
                            46.0,
                            9.0,
                            m / 100.0,
                            Color32::from_black_alpha(70),
                            Color32::WHITE,
                        );
                        p.text(
                            art.center(),
                            Align2::CENTER_CENTER,
                            format!("{m:.0}%"),
                            FontId::new(24.0, FontFamily::Proportional),
                            Color32::WHITE,
                        );
                        if resp.hovered() {
                            p.rect_filled(
                                art,
                                CornerRadius::same(16),
                                Color32::from_white_alpha(20),
                            );
                        }
                        p.text(
                            pos2(rect.min.x + 2.0, art.max.y + 16.0),
                            Align2::LEFT_CENTER,
                            theme::ellipsize(&t.title, 22),
                            FontId::new(15.0, FontFamily::Proportional),
                            theme::TEXT,
                        );
                        p.text(
                            pos2(rect.min.x + 2.0, art.max.y + 38.0),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::new(13.0, FontFamily::Proportional),
                            col,
                        );
                        if resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                        {
                            go = Some(t.id.clone());
                        }
                    }
                });
            });
        if let Some(id) = go {
            self.study_topic(&id, false, next);
        }
    }

    // ---------- topics ----------

    pub(crate) fn topics_screen(&mut self, ui: &mut egui::Ui, next: &mut Option<Screen>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            theme::title(ui, "Topics", "Sorted by what needs attention first. L = class time, Q = how often quizzes test it.");
            if !self.status.is_empty() {
                theme::chip(ui, &self.status.clone(), theme::INFO);
            }
            let topics = self.ranked();
            if topics.is_empty() {
                ui.label(theme::dim("No topics yet. Build your study bank from Home."));
                return;
            }
            let mut act: Option<(bool, String)> = None;
            let avail_w = ui.available_width();
            let cols = ((avail_w + 16.0) / (262.0 + 16.0)).floor().max(1.0);
            let card_w = ((avail_w - (cols - 1.0) * 16.0) / cols).floor() - 1.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(16.0, 16.0);
                for t in &topics {
                    let (rect, _) = ui.allocate_exact_size(vec2(card_w, 202.0), Sense::hover());
                    let (c1, c2) = theme::topic_colors(&t.id);
                    let m = self.progress.mastery_of(&t.id);
                    let ncards = self.bank.cards.iter().filter(|c| c.topic_id == t.id).count();
                    let due = self.bank.cards.iter().filter(|c| c.topic_id == t.id && self.card_due(c)).count();
                    let nq = self.bank.questions.iter().filter(|q| q.topic_id == t.id).count();
                    let (label, col) = self.understanding(t);
                    let p = ui.painter();
                    p.rect_filled(rect, CornerRadius::same(18), theme::SURFACE);
                    p.rect_stroke(rect, CornerRadius::same(18), Stroke::new(1.0_f32, theme::STROKE), egui::StrokeKind::Inside);
                    let band = egui::Rect::from_min_size(rect.min, vec2(rect.width(), 72.0));
                    theme::gradient_rrect(p, band, 18.0, c1, c2);
                    p.rect_filled(egui::Rect::from_min_max(pos2(band.min.x, band.max.y - 20.0), band.max), CornerRadius::ZERO, theme::mix(c1, c2, 0.5).gamma_multiply(0.0));
                    p.text(band.min + vec2(18.0, 24.0), Align2::LEFT_CENTER, theme::ellipsize(&t.title, 21), FontId::new(17.0, FontFamily::Proportional), Color32::WHITE);
                    p.text(band.min + vec2(18.0, 50.0), Align2::LEFT_CENTER, format!("L{}  Q{}", t.weight.lecture, t.weight.quiz), FontId::new(12.5, FontFamily::Proportional), Color32::from_white_alpha(210));
                    theme::ring(p, pos2(band.max.x - 38.0, band.center().y), 20.0, 5.0, m / 100.0, Color32::from_black_alpha(70), Color32::WHITE);
                    p.text(pos2(band.max.x - 38.0, band.center().y), Align2::CENTER_CENTER, format!("{m:.0}"), FontId::new(13.0, FontFamily::Proportional), Color32::WHITE);
                    let trend = self.progress.trend(&t.id).map(|d| if d > 0.2 { ("Improving", theme::GOOD) } else if d < -0.2 { ("Slipping", theme::BAD) } else { ("Steady", theme::TEXT_DIM) });
                    let body = egui::Rect::from_min_max(pos2(rect.min.x + 16.0, band.max.y + 10.0), pos2(rect.max.x - 16.0, rect.max.y - 12.0));
                    {
 let ui = &mut ui.new_child(UiBuilder::new().max_rect(body).layout(Layout::top_down(Align::Min)));
                        ui.horizontal(|ui| {
                            theme::chip(ui, label, col);
                            if let Some((txt, c)) = trend {
                                theme::chip(ui, txt, c);
                            }
                        });
                        ui.label(theme::dim(format!("{ncards} cards · {due} due · {nq} questions")).size(12.5));
                        ui.horizontal(|ui| {
                            if ui.add(theme::tinted("Cards", theme::INFO).min_size(vec2(0.0, 30.0))).clicked() {
                                act = Some((false, t.id.clone()));
                            }
                            if ui.add(theme::tinted("Quiz", theme::ACCENT_LIGHT).min_size(vec2(0.0, 30.0))).clicked() {
                                act = Some((true, t.id.clone()));
                            }
                        });
                    }
                }
            });
            if let Some((quiz, id)) = act {
                self.study_topic(&id, quiz, next);
            }
            ui.add_space(24.0);
        });
    }

    // ---------- study: flashcards ----------

    pub(crate) fn cards_screen(
        &mut self,
        ui: &mut egui::Ui,
        s: &mut CardSession,
        k: &Keys,
        next: &mut Option<Screen>,
    ) {
        if k.esc {
            *next = Some(Screen::Dashboard);
            return;
        }
        let col_w = ui.available_width().min(800.0);
        ui.horizontal(|ui| {
            if ui.add(theme::secondary("Back")).clicked() {
                *next = Some(Screen::Dashboard);
            }
            ui.label(RichText::new(&s.title).size(19.0).strong());
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(theme::dim(format!("{} left", s.queue.len())));
            });
        });
        theme::bar(
            ui,
            s.done as f32 / s.total.max(1) as f32,
            6.0,
            theme::ACCENT,
        );
        ui.add_space(16.0);
        let card = s
            .queue
            .front()
            .and_then(|id| self.bank.cards.iter().find(|c| &c.id == id))
            .cloned();
        let Some(card) = card else {
            ui.add_space(60.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("Session complete").size(32.0).strong());
                ui.label(theme::dim(format!("{} cards reviewed", s.done)));
                ui.add_space(14.0);
                if ui.add(theme::primary("Back to Home")).clicked() || k.enter {
                    *next = Some(Screen::Dashboard);
                }
            });
            return;
        };
        let topic = self
            .bank
            .topics
            .iter()
            .find(|t| t.id == card.topic_id)
            .map(|t| t.title.clone())
            .unwrap_or_default();
        let (mut reveal, mut block, mut rating) =
            (k.space || k.enter, k.x, k.num.filter(|n| *n < 4));
        let revealed = s.revealed;
        ui.vertical_centered(|ui| {
            ui.set_max_width(col_w);
            egui::Frame::new()
                .fill(theme::SURFACE)
                .corner_radius(CornerRadius::same(26))
                .inner_margin(Margin::symmetric(40, 34))
                .stroke(Stroke::new(1.0_f32, theme::STROKE))
                .show(ui, |ui| {
                    ui.set_width(col_w - 82.0);
                    ui.set_min_height(300.0);
                    ui.vertical_centered(|ui| {
                        theme::chip(ui, &theme::ellipsize(&topic, 40), theme::ACCENT_LIGHT);
                        ui.add_space(22.0);
                        ui.add(egui::Label::new(RichText::new(&card.front).size(28.0)).wrap());
                        if revealed {
                            ui.add_space(20.0);
                            ui.separator();
                            ui.add_space(14.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&card.back)
                                        .size(22.0)
                                        .color(theme::ACCENT_LIGHT),
                                )
                                .wrap(),
                            );
                            if !card.cite.is_empty() {
                                ui.add_space(14.0);
                                ui.label(theme::dim(format!("Source: {}", card.cite)).size(12.5));
                            }
                        }
                    });
                });
            ui.add_space(18.0);
            if !revealed {
                if ui
                    .add(theme::primary("Show answer   (Space)").min_size(vec2(240.0, 46.0)))
                    .clicked()
                {
                    reveal = true;
                }
            } else {
                ui.horizontal(|ui| {
                    ui.add_space(((col_w - 4.0 * 150.0 - 3.0 * 10.0) / 2.0).max(0.0));
                    for (i, (name, col)) in [
                        ("Again", theme::BAD),
                        ("Hard", theme::WARN),
                        ("Good", theme::GOOD),
                        ("Easy", theme::INFO),
                    ]
                    .iter()
                    .enumerate()
                    {
                        if ui
                            .add(
                                theme::tinted(format!("{}  {}", i + 1, name), *col)
                                    .min_size(vec2(150.0, 46.0)),
                            )
                            .clicked()
                        {
                            rating = Some(i);
                        }
                    }
                });
            }
            ui.add_space(8.0);
            if ui
                .add(
                    egui::Button::new(theme::dim("Not exam material  (X)").size(13.0))
                        .fill(Color32::TRANSPARENT)
                        .stroke(Stroke::NONE),
                )
                .clicked()
            {
                block = true;
            }
        });
        if block {
            self.settings.blocked.push(card.id.clone());
            self.bank.cards.retain(|c| c.id != card.id);
            self.save();
            self.save_settings();
            s.queue.pop_front();
            s.revealed = false;
            return;
        }
        if !revealed {
            if reveal {
                s.revealed = true;
            }
            return;
        }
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

    // ---------- study: practice exam ----------

    pub(crate) fn exam_screen(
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
                    ui.add_space(50.0);
                    ui.vertical_centered(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(150.0, 150.0), Sense::hover());
                        let frac = if s.answered == 0 {
                            0.0
                        } else {
                            s.correct as f32 / s.answered as f32
                        };
                        theme::ring(
                            ui.painter(),
                            rect.center(),
                            62.0,
                            14.0,
                            frac,
                            theme::SURFACE_HI,
                            theme::ACCENT,
                        );
                        ui.painter().text(
                            rect.center(),
                            Align2::CENTER_CENTER,
                            format!("{:.0}%", frac * 100.0),
                            FontId::new(34.0, FontFamily::Proportional),
                            theme::TEXT,
                        );
                        ui.label(RichText::new("Exam finished").size(30.0).strong());
                        ui.label(theme::dim(format!(
                            "{} of {} correct",
                            s.correct, s.answered
                        )));
                        ui.add_space(12.0);
                        if ui.add(theme::primary("Back to Home")).clicked() || k.enter {
                            *next = Some(Screen::Dashboard);
                        }
                    });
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
        let col_w = ui.available_width().min(840.0);
        let stage0 = s.stage;

        ui.horizontal(|ui| {
            if ui.add(theme::secondary("Back")).clicked() {
                *next = Some(Screen::Dashboard);
            }
            ui.label(
                RichText::new(if s.remedial {
                    "Warm-up question"
                } else {
                    "Practice exam"
                })
                .size(19.0)
                .strong(),
            );
            if s.remedial {
                theme::chip(ui, "Easier", theme::WARN);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(theme::dim(format!(
                    "{} of {} answered",
                    s.answered.min(s.total),
                    s.total
                )));
            });
        });
        theme::bar(
            ui,
            s.answered.min(s.total) as f32 / s.total.max(1) as f32,
            6.0,
            theme::ACCENT,
        );
        ui.add_space(14.0);

        let mut chosen: Option<usize> = if stage0 == Stage::Ask {
            k.num.filter(|n| *n < q.choices.len())
        } else {
            None
        };
        let (mut go, mut block, mut explain_req, mut remedial_go) = (k.enter, k.x, false, k.enter);
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_max_width(col_w);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        if stage0 == Stage::Lesson {
                            theme::card(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let name =
                                    topic.as_ref().map(|t| t.title.clone()).unwrap_or_default();
                                theme::chip(ui, "Quick lesson", theme::WARN);
                                ui.label(RichText::new(name).size(24.0).strong());
                                if let Some(t) = &topic {
                                    match &t.micro_lesson {
                                        Some(m) if !m.text.is_empty() => {
                                            ui.add(
                                                egui::Label::new(RichText::new(&m.text).size(15.5))
                                                    .wrap(),
                                            );
                                            if !m.source.is_empty() {
                                                ui.label(
                                                    theme::dim(format!("Source: {}", m.source))
                                                        .size(12.5),
                                                );
                                            }
                                        }
                                        _ => {
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(&t.summary).size(15.5),
                                                )
                                                .wrap(),
                                            );
                                        }
                                    }
                                    for p in &t.key_points {
                                        ui.add(egui::Label::new(format!("•  {p}")).wrap());
                                    }
                                    if !t.how_tested.is_empty() {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("How your professor tests this")
                                                .strong()
                                                .color(theme::ACCENT_LIGHT),
                                        );
                                        ui.add(egui::Label::new(&t.how_tested).wrap());
                                    }
                                    if let Some(d) = t.deep_dive.first() {
                                        ui.add_space(4.0);
                                        ui.label(
                                            RichText::new("From the textbook")
                                                .strong()
                                                .color(theme::ACCENT_LIGHT),
                                        );
                                        ui.add(egui::Label::new(&d.text).wrap());
                                    }
                                }
                                let ex: Option<Option<String>> = self
                                    .explain
                                    .as_ref()
                                    .filter(|(id, _)| *id == q.id)
                                    .map(|(_, t)| t.clone());
                                match ex {
                                    Some(Some(text)) => {
                                        egui::Frame::new()
                                            .fill(theme::SURFACE_HI)
                                            .corner_radius(CornerRadius::same(12))
                                            .inner_margin(Margin::same(14))
                                            .show(ui, |ui| {
                                                ui.add(egui::Label::new(text).wrap());
                                            });
                                    }
                                    Some(None) => {
                                        ui.horizontal(|ui| {
                                            ui.spinner();
                                            ui.label(theme::dim("Thinking..."));
                                        });
                                    }
                                    None => {
                                        if ui
                                            .add_enabled(
                                                self.ai_ready(),
                                                theme::secondary("Explain it differently (AI)"),
                                            )
                                            .clicked()
                                        {
                                            explain_req = true;
                                        }
                                    }
                                }
                            });
                            ui.add_space(8.0);
                            if ui
                                .add(
                                    theme::primary("Try an easier question   (Enter)")
                                        .min_size(vec2(260.0, 44.0)),
                                )
                                .clicked()
                            {
                                remedial_go = true;
                            }
                            return;
                        }

                        ui.label(
                            theme::dim(topic.as_ref().map(|t| t.title.clone()).unwrap_or_default())
                                .size(13.0),
                        );
                        ui.add(egui::Label::new(RichText::new(&q.stem).size(23.0).strong()).wrap());
                        ui.add_space(8.0);
                        for (i, c) in q.choices.iter().enumerate() {
                            let state = if stage0 == Stage::Feedback {
                                if i == q.answer {
                                    1
                                } else if Some(i) == s.picked {
                                    2
                                } else {
                                    3
                                }
                            } else {
                                0
                            };
                            if theme::choice_row(ui, i + 1, c, state).clicked()
                                && stage0 == Stage::Ask
                            {
                                chosen = Some(i);
                            }
                        }
                        if stage0 == Stage::Feedback {
                            ui.add_space(6.0);
                            theme::card(ui, |ui| {
                                ui.set_width(ui.available_width());
                                if s.last_ok {
                                    ui.label(
                                        RichText::new("Correct")
                                            .size(20.0)
                                            .strong()
                                            .color(theme::GOOD),
                                    );
                                } else {
                                    ui.label(
                                        RichText::new("Not quite")
                                            .size(20.0)
                                            .strong()
                                            .color(theme::BAD),
                                    );
                                }
                                if !q.explanation.is_empty() {
                                    ui.add(
                                        egui::Label::new(RichText::new(&q.explanation).size(15.0))
                                            .wrap(),
                                    );
                                }
                                if !q.cite.is_empty() {
                                    ui.label(theme::dim(format!("Source: {}", q.cite)).size(12.5));
                                }
                            });
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        theme::primary("Continue   (Enter)")
                                            .min_size(vec2(200.0, 44.0)),
                                    )
                                    .clicked()
                                {
                                    go = true;
                                }
                                if ui
                                    .add(
                                        egui::Button::new(
                                            theme::dim("Not exam material  (X)").size(13.0),
                                        )
                                        .fill(Color32::TRANSPARENT)
                                        .stroke(Stroke::NONE),
                                    )
                                    .clicked()
                                {
                                    block = true;
                                }
                            });
                        }
                        ui.add_space(20.0);
                    });
                });
            });

        match stage0 {
            Stage::Ask => {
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
                }
            }
            Stage::Feedback => {
                if block {
                    self.settings.blocked.push(q.id.clone());
                    self.bank.questions.retain(|x| x.id != q.id);
                    self.save();
                    self.save_settings();
                    s.current = None;
                } else if go {
                    if !s.last_ok && !s.remedial && !s.retried.contains(&q.id) {
                        s.stage = Stage::Lesson;
                    } else {
                        s.current = None;
                    }
                }
            }
            Stage::Lesson => {
                if explain_req {
                    let picked = s
                        .picked
                        .and_then(|i| q.choices.get(i))
                        .cloned()
                        .unwrap_or_default();
                    self.start_explain(&q, picked, topic.clone());
                } else if remedial_go {
                    s.retried.insert(q.id.clone());
                    if let Some(r) = self.pick_remedial(&q, &s.queue) {
                        s.queue.push_front(r.clone());
                        s.pending_remedial = Some(r);
                    }
                    let pos = s.queue.len().min(4);
                    s.queue.insert(pos, q.id.clone());
                    s.current = None;
                }
            }
        }
    }

    // ---------- ask the course ----------

    pub(crate) fn ask_screen(&mut self, ui: &mut egui::Ui, s: &mut AskState) {
        theme::title(
            ui,
            "Ask the course",
            "Answers come only from your lecture notes, past quizzes and textbook, with sources.",
        );
        let input_h = 56.0;
        let avail = ui.available_height();
        egui::ScrollArea::vertical().max_height((avail - input_h - 24.0).max(120.0)).auto_shrink([false, false]).stick_to_bottom(true).show(ui, |ui| {
            if s.turns.is_empty() {
                ui.add_space(20.0);
                ui.label(theme::dim("Try: \"Explain how malloc and free work\" or \"What kinds of mistakes do quizzes test on pointers?\""));
            }
            for t in &s.turns {
                ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
                    egui::Frame::new().fill(theme::ACCENT).corner_radius(CornerRadius::same(18)).inner_margin(Margin::symmetric(16, 11)).show(ui, |ui| {
                        ui.set_max_width(560.0);
                        ui.add(egui::Label::new(RichText::new(&t.q).size(15.5).color(Color32::WHITE)).wrap());
                    });
                });
                ui.add_space(4.0);
                match &t.a {
                    Some(a) => {
                        egui::Frame::new()
                            .fill(theme::SURFACE)
                            .corner_radius(CornerRadius::same(18))
                            .stroke(Stroke::new(1.0_f32, theme::STROKE))
                            .inner_margin(Margin::symmetric(18, 14))
                            .show(ui, |ui| {
                                ui.set_max_width(700.0);
                                ui.add(egui::Label::new(RichText::new(a).size(15.5)).wrap());
                                if !t.sources.is_empty() {
                                    ui.add_space(4.0);
                                    ui.horizontal_wrapped(|ui| {
                                        for f in &t.sources {
                                            theme::chip(ui, &theme::ellipsize(f, 44), theme::ACCENT_LIGHT);
                                        }
                                    });
                                }
                            });
                    }
                    None => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(theme::dim("Searching your materials..."));
                        });
                    }
                }
                ui.add_space(14.0);
            }
        });
        ui.add_space(8.0);
        let busy = s.turns.last().map(|t| t.a.is_none()).unwrap_or(false);
        let mut send = false;
        ui.horizontal(|ui| {
            let r = ui.add_sized(
                [(ui.available_width() - 110.0).max(200.0), 44.0],
                egui::TextEdit::singleline(&mut s.input)
                    .hint_text("Ask anything about the course")
                    .margin(vec2(16.0, 12.0))
                    .frame(true),
            );
            if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                send = true;
                r.request_focus();
            }
            if ui
                .add_enabled(!busy && !s.input.trim().is_empty(), theme::primary("Ask"))
                .clicked()
            {
                send = true;
            }
        });
        if send && !busy && !s.input.trim().is_empty() {
            let q = s.input.trim().to_string();
            s.input.clear();
            s.turns.push(Turn {
                q: q.clone(),
                a: None,
                sources: vec![],
            });
            self.start_ask(q);
        }
    }

    // ---------- course scope ----------

    pub(crate) fn course_screen(&mut self, ui: &mut egui::Ui, _next: &mut Option<Screen>) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            theme::title(ui, "Course", "Lectures define what's examinable. Quizzes show how it's tested. The textbook adds depth. Admin text is filtered out automatically.");
            let (mut pick, mut scan, mut build, mut rebuild) = (false, false, false, false);
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Course folder").size(17.0).strong());
                let dir = if self.settings.content_dir.is_empty() { "No folder chosen yet".to_string() } else { self.settings.content_dir.clone() };
                ui.add(egui::Label::new(theme::dim(dir)).truncate());
                ui.horizontal_wrapped(|ui| {
                    if ui.add(theme::primary("Choose folder...")).clicked() {
                        pick = true;
                    }
                    if ui.add_enabled(!self.bank_job, theme::secondary("Scan files (no AI)")).clicked() {
                        scan = true;
                    }
                    if ui.add_enabled(!self.bank_job && self.ai_ready(), theme::secondary("Build study bank (AI)")).clicked() {
                        build = true;
                    }
                    if ui.add_enabled(!self.bank_job, theme::secondary("Rebuild everything")).clicked() {
                        rebuild = true;
                    }
                    if self.bank_job {
                        ui.spinner();
                    }
                });
                if !self.status.is_empty() {
                    theme::chip(ui, &self.status.clone(), theme::INFO);
                }
            });
            if pick {
                self.pick_folder();
            }
            if scan {
                self.started_sync = true;
                self.start_sync(false);
            }
            if build {
                self.started_sync = true;
                self.start_sync(true);
            }
            if rebuild {
                self.wipe_derived();
                self.started_sync = true;
                self.start_sync(self.ai_ready());
            }

            theme::section(ui, &format!("Files · {} passages indexed", self.index.len()));
            let mut rels: Vec<String> = self.manifest.files.keys().cloned().collect();
            rels.sort();
            let mut changed = false;
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                if rels.is_empty() {
                    ui.label(theme::dim("No files scanned yet."));
                }
                egui::Grid::new("files").num_columns(4).spacing([18.0, 10.0]).show(ui, |ui| {
                    for rel in &rels {
                        let Some(entry) = self.manifest.files.get(rel).cloned() else { continue };
                        let (role, include, _) = effective(rel, &self.settings.rules);
                        let (mut role_now, mut inc) = (role, include);
                        left_label(ui, rel, 320.0);
                        egui::ComboBox::from_id_salt(("role", rel)).selected_text(role.name()).width(96.0).show_ui(ui, |ui| {
                            for r in [Role::Lecture, Role::Quiz, Role::Textbook] {
                                ui.selectable_value(&mut role_now, r, r.name());
                            }
                        });
                        ui.checkbox(&mut inc, "include");
                        let status = if !entry.note.is_empty() {
                            entry.note.clone()
                        } else {
                            format!("{} passages used, {} skipped as admin{}", entry.chunks, entry.skipped, if entry.analyzed { "" } else { " (not built yet)" })
                        };
                        ui.label(theme::dim(status).size(12.5));
                        ui.end_row();
                        if role_now != role || inc != include {
                            let rule = self.settings.rules.entry(rel.clone()).or_default();
                            rule.role = Some(role_now.name().to_string());
                            rule.include = Some(inc);
                            changed = true;
                        }
                    }
                });
            });
            if changed {
                self.save_settings();
                self.status = "Scope changed. Press 'Build study bank' to apply it.".into();
            }

            theme::section(ui, "Topics");
            let mut remove: Option<String> = None;
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.bank.topics.is_empty() {
                    ui.label(theme::dim("No topics yet."));
                }
                for t in self.ranked() {
                    let nc = self.bank.cards.iter().filter(|c| c.topic_id == t.id).count();
                    let nq = self.bank.questions.iter().filter(|q| q.topic_id == t.id).count();
                    ui.horizontal(|ui| {
                        left_label(ui, &t.title, 300.0);
                        ui.label(theme::dim(format!("L{} Q{} · {} passages · {} cards · {} questions", t.weight.lecture, t.weight.quiz, t.evidence.len(), nc, nq)).size(12.5));
                        if ui.add(theme::tinted("Remove", theme::BAD).min_size(vec2(0.0, 28.0))).clicked() {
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
                    ui.label(theme::dim(format!("{} removed topics stay blocked.", self.settings.excluded_topics.len())).size(12.5));
                    if ui.add(theme::secondary("Restore them").min_size(vec2(0.0, 28.0))).clicked() {
                        self.settings.excluded_topics.clear();
                        self.save_settings();
                    }
                });
            }
            if !self.logs.is_empty() {
                theme::section(ui, "Activity");
                theme::card(ui, |ui| {
                    ui.set_width(ui.available_width());
                    for l in self.logs.iter().rev().take(14) {
                        ui.add(egui::Label::new(theme::dim(l).size(12.5)).truncate());
                    }
                });
            }
            ui.add_space(24.0);
        });
    }

    // ---------- settings ----------

    pub(crate) fn settings_screen(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            theme::title(ui, "Settings", "Changes apply when you leave this screen.");
            let mut pick = false;
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Your course").size(17.0).strong());
                ui.label(theme::dim("Course name"));
                ui.add(egui::TextEdit::singleline(&mut self.settings.course_name).desired_width(380.0).hint_text("e.g. COMP 2401 Final"));
                ui.label(theme::dim("Course folder (contains your Lectures, Quizzes and Textbook subfolders)"));
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.settings.content_dir).desired_width(460.0).hint_text("/Users/you/Classes/MyCourse"));
                    if ui.add(theme::secondary("Choose...")).clicked() {
                        pick = true;
                    }
                });
                ui.checkbox(&mut self.settings.auto_sync, "Auto-sync when files in the folder change");
                ui.checkbox(&mut self.settings.git_pull, "Run `git pull` in the folder before each sync");
            });
            if pick {
                self.pick_folder();
            }
            ui.add_space(8.0);
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("Local AI (Ollama)").size(17.0).strong());
                ui.horizontal(|ui| {
                    ui.label(theme::dim("Address"));
                    ui.add(egui::TextEdit::singleline(&mut self.settings.ollama_url).desired_width(260.0));
                    ui.label(theme::dim("Model"));
                    ui.add(egui::TextEdit::singleline(&mut self.settings.model).desired_width(190.0));
                });
                if let Some(Ok(list)) = &self.ollama {
                    egui::ComboBox::from_label("Installed models").selected_text(&self.settings.model).show_ui(ui, |ui| {
                        for m in list {
                            ui.selectable_value(&mut self.settings.model, m.clone(), m);
                        }
                    });
                    if !list.contains(&self.settings.model) {
                        ui.label(RichText::new(format!("'{}' isn't installed. Run in Terminal:  ollama pull {}", self.settings.model, self.settings.model)).color(theme::WARN));
                    } else {
                        ui.label(RichText::new("Connected").color(theme::GOOD));
                    }
                } else if let Some(Err(e)) = &self.ollama {
                    ui.add(egui::Label::new(RichText::new(e).color(theme::BAD)).wrap());
                }
                ui.label(theme::dim("First time: install Ollama from ollama.com, then run  ollama pull llama3.1:8b  in Terminal.").size(13.0));
                if ui.add(theme::secondary("Test connection")).clicked() {
                    self.ollama = None;
                    self.probe();
                }
            });
            ui.add_space(8.0);
            theme::card(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new("About").size(17.0).strong());
                ui.label(theme::dim(format!("ExamRaven v{}", env!("CARGO_PKG_VERSION"))));
                ui.label(theme::dim(format!("Your progress and study bank live in {}. It is separate from your course folder, so updating the app or the folder never wipes it.", self.dir.display())).size(13.0));
            });
            ui.add_space(24.0);
        });
    }
}
