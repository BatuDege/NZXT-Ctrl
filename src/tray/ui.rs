use super::device::Reading;
use super::history::{self, History};
use super::settings::{self, Settings};
use eframe::egui;
use std::time::{Duration, Instant};

fn elapsed(ui: &egui::Ui, measured_at: Instant) -> String {
    let age = measured_at.elapsed().as_secs();
    let step = if age < 60 { 5 } else { 60 };
    ui.ctx()
        .request_repaint_after(Duration::from_secs(step - age % step));
    if age < 60 {
        format!("{age} s")
    } else {
        format!("{} min", age / 60)
    }
}

pub fn runtime_label(runtime: Duration) -> String {
    let minutes = runtime.as_secs() / 60;
    match (runtime.as_secs(), minutes) {
        (0, _) => "0 min".into(),
        (_, 0) => "< 1 min".into(),
        (_, 1..=59) => format!("ca. {minutes} min"),
        _ => format!("ca. {} h {:02} min", minutes / 60, minutes % 60),
    }
}

pub fn draw_ui(
    ui: &mut egui::Ui,
    reading: Option<&Reading>,
    connected: bool,
    attempted: bool,
    interval: u64,
    remaining_runtime: Option<Duration>,
) {
    match reading {
        None if !attempted => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Suche nach NZXT Lift Elite …");
            });
        }
        None => {
            ui.strong("Nicht verbunden");
            ui.weak("Die Gerätesuche läuft im Hintergrund.");
        }
        Some(Reading {
            battery,
            connection,
            measured_at,
        }) => {
            let percent = battery.percentage;
            let [r, g, b, _] = super::icon::battery_color(percent);
            let tint = if connected {
                egui::Color32::from_rgb(r, g, b)
            } else {
                ui.visuals().weak_text_color()
            };
            let card = egui::Frame::NONE
                .fill(ui.visuals().faint_bg_color)
                .corner_radius(10.0)
                .inner_margin(10.0);

            ui.horizontal(|ui| {
                card.show(ui, |ui| {
                    ui.label(egui::RichText::new("🖱").size(23.0));
                });
                ui.vertical(|ui| {
                    ui.strong("NZXT Lift Elite");
                    ui.weak(if connected {
                        *connection
                    } else {
                        "Nicht verbunden · letzter Messwert"
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(format!("{percent} %"))
                            .color(tint)
                            .size(27.0)
                            .strong(),
                    );
                });
            });
            ui.add_space(8.0);
            ui.add(
                egui::ProgressBar::new(f32::from(percent) / 100.0)
                    .fill(tint)
                    .desired_height(9.0)
                    .corner_radius(5.0),
            );
            ui.add_space(12.0);
            ui.columns(2, |columns| {
                let [voltage, charging] = columns else { return };
                card.show(voltage, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.weak("Spannung");
                    ui.strong(format!("{} mV", battery.voltage_mv));
                });
                card.show(charging, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.weak("Ladestatus");
                    ui.strong(if !connected {
                        "Unbekannt"
                    } else if battery.charging {
                        "Lädt"
                    } else {
                        "Akku"
                    });
                });
            });
            ui.add_space(10.0);
            if connected && !battery.charging {
                if let Some(runtime) = remaining_runtime {
                    ui.strong(format!("Restzeit: {}", runtime_label(runtime)));
                } else {
                    ui.weak("Restzeit: Noch zu wenig Verbrauchsdaten");
                }
            }
            let age = elapsed(ui, *measured_at);
            if connected {
                ui.weak(format!("Letzte Messung vor {age} · Intervall {interval} s"));
            } else {
                ui.weak(format!("Letzte Messung vor {age} · Gerätesuche läuft"));
            }
        }
    }
}

pub fn draw_diagnostics(
    ui: &mut egui::Ui,
    reading: Option<&Reading>,
    last_error: Option<&(String, Instant)>,
    history_error: Option<&str>,
) {
    ui.collapsing("Diagnose", |ui| {
        if let Some(reading) = reading {
            ui.label(format!(
                "Letzte erfolgreiche Messung vor {} · {}",
                elapsed(ui, reading.measured_at),
                reading.connection
            ));
        } else {
            ui.label("Noch keine erfolgreiche Messung in dieser Sitzung");
        }
        if let Some((error, time)) = last_error {
            ui.label(format!(
                "Letzter Gerätefehler vor {}\n{error}",
                elapsed(ui, *time)
            ));
        } else {
            ui.label("Bisher kein Gerätefehler");
        }
        if let Some(error) = history_error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
    });
}

pub fn run_history_demo() -> eframe::Result {
    struct HistoryDemo(History);

    impl eframe::App for HistoryDemo {
        fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
            egui::Frame::NONE.inner_margin(16).show(ui, |ui| {
                draw_history(ui, &self.0);
            });
        }
    }

    let now = history::timestamp();
    let mut history = History::default();
    // (minutes ago, percentage, charging, connects to previous point)
    let points = [
        (1380, 94, false, false),
        (1320, 91, false, true),
        (1260, 87, false, true),
        (1200, 82, false, true),
        (1140, 75, false, true),
        (1080, 68, false, true),
        (1020, 59, false, true),
        (960, 50, false, true),
        (900, 42, false, true),
        (840, 35, false, true),
        (690, 31, false, false),
        (630, 24, false, true),
        (570, 15, false, true),
        (540, 15, true, false),
        (510, 38, true, true),
        (480, 62, true, true),
        (450, 82, true, true),
        (420, 95, true, true),
        (390, 100, true, true),
        (360, 100, false, false),
        (300, 96, false, true),
        (240, 91, false, true),
        (180, 85, false, true),
        (120, 78, false, true),
        (60, 70, false, true),
        (30, 66, false, true),
        (0, 63, false, true),
    ];
    history
        .samples
        .extend(points.map(
            |(minutes, percentage, charging, continues)| history::Sample {
                time: now.saturating_sub(minutes * 60),
                percentage,
                charging,
                continues,
            },
        ));

    eframe::run_native(
        "NZXT Battery Monitor · Verlauf mit Testdaten",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default().with_inner_size([420.0, 170.0]),
            ..Default::default()
        },
        Box::new(move |_| Ok(Box::new(HistoryDemo(history)))),
    )
}

pub fn draw_history(ui: &mut egui::Ui, history: &History) {
    let now = history::timestamp();
    let start = now.saturating_sub(history::WINDOW_SECONDS);
    let samples = history
        .samples
        .iter()
        .filter(|sample| (start..=now).contains(&sample.time));
    let charging_color = egui::Color32::from_rgb(50, 180, 110);

    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        ui.strong("Akkuverlauf · 24 Stunden");
        if samples.clone().any(|sample| sample.charging) {
            ui.colored_label(charging_color, "● Ladephasen im Verlauf");
        }
    });
    if samples.clone().next().is_none() {
        ui.weak("Noch keine Messwerte im Verlauf");
        return;
    }

    let (response, painter) =
        ui.allocate_painter(egui::vec2(ui.available_width(), 88.0), egui::Sense::hover());
    let rect = response.rect.shrink(4.0);
    for level in [0.0, 0.5, 1.0] {
        let y = egui::lerp(rect.y_range(), level);
        painter.hline(
            rect.x_range(),
            y,
            ui.visuals().widgets.noninteractive.bg_stroke,
        );
    }
    let mut previous = None;
    for sample in samples {
        let point = egui::pos2(
            egui::lerp(
                rect.x_range(),
                (sample.time - start) as f32 / history::WINDOW_SECONDS as f32,
            ),
            egui::lerp(rect.y_range(), 1.0 - f32::from(sample.percentage) / 100.0),
        );
        let color = if sample.charging {
            charging_color
        } else {
            ui.visuals().text_color()
        };
        if let Some((last_point, last_charging)) = previous
            && sample.continues
            && last_charging == sample.charging
        {
            painter.line_segment([last_point, point], egui::Stroke::new(1.5, color));
        }
        painter.circle_filled(point, 1.5, color);
        previous = Some((point, sample.charging));
    }
    ui.horizontal(|ui| {
        ui.weak("Vor 24 Std.");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.weak("Jetzt");
        });
    });
    ui.ctx().request_repaint_after(Duration::from_secs(60));
}

pub struct SettingsPanel {
    draft: Settings,
    error: Option<String>,
}

impl SettingsPanel {
    pub fn new(current: Settings, error: Option<String>) -> Self {
        Self {
            draft: current,
            error,
        }
    }

    pub fn draw(&mut self, ui: &mut egui::Ui, current: Settings) -> Option<Settings> {
        ui.separator();
        ui.strong("Einstellungen");
        ui.horizontal_wrapped(|ui| {
            ui.label("Akkuwarnung");
            ui.add(
                egui::DragValue::new(&mut self.draft.warning_percent)
                    .range(0..=100)
                    .suffix(" %"),
            );
            ui.weak("0 % deaktiviert die Warnung");
        });
        ui.horizontal(|ui| {
            ui.label("Abfrageintervall");
            ui.add(
                egui::DragValue::new(&mut self.draft.interval_seconds)
                    .range(settings::INTERVAL_SECONDS)
                    .suffix(" s"),
            );
        });
        if ui
            .add_enabled(self.draft != current, egui::Button::new("Speichern"))
            .clicked()
        {
            match self.draft.save() {
                Ok(()) => {
                    self.error = None;
                    return Some(self.draft);
                }
                Err(error) => self.error = Some(format!("Speichern fehlgeschlagen: {error}")),
            }
        }
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        None
    }
}
