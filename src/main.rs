#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod engine;
mod music;
mod sound;
mod wav;

use audio::Shared;
use eframe::egui::{self, Color32, Popup, PopupCloseBehavior, RichText, SetOpenCommand, Slider};
use engine::{CHANNELS, MAX_FREQ, MIN_FREQ, STEPS, Song};
use music::{NOTE_NAMES, SCALES, euclid, freq_to_midi, midi_to_freq, next_random, note_name};
use sound::{PRESETS, Waveform, preset_name};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COLORS: [Color32; CHANNELS] = [
    Color32::from_rgb(239, 131, 84),
    Color32::from_rgb(92, 184, 214),
    Color32::from_rgb(232, 196, 90),
    Color32::from_rgb(128, 200, 120),
    Color32::from_rgb(220, 120, 170),
    Color32::from_rgb(160, 140, 230),
];

const RHYTHMS: [(&str, &[usize]); 6] = [
    ("Quarter notes (4/4)", &[0, 4, 8, 12]),
    ("Offbeat", &[2, 6, 10, 14]),
    ("Eighth notes", &[0, 2, 4, 6, 8, 10, 12, 14]),
    ("Sixteenth notes", &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15]),
    ("Tresillo", &[0, 3, 6, 8, 11, 14]),
    ("Clave", &[0, 3, 6, 10, 12]),
];

/// How many scale degrees a step can move away from the base note.
const MAX_DEGREE: i32 = 14;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1000.0, 800.0])
            .with_min_inner_size([940.0, 400.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Oscilator",
        options,
        Box::new(|cc| {
            cc.egui_ctx.set_theme(egui::Theme::Dark);
            let mut app = App::new();
            app.connect_audio();
            Ok(Box::new(app))
        }),
    )
}

enum Export {
    Idle,
    Running,
    Done(String),
    Failed(String),
}

/// Steps marked with Ctrl+click or Shift+click, to be changed together. All in one channel.
#[derive(Default)]
struct Selection {
    channel: usize,
    steps: [bool; STEPS],
    /// Where a Shift+click range starts.
    anchor: usize,
}

impl Selection {
    fn contains(&self, ch: usize, i: usize) -> bool {
        self.channel == ch && self.steps[i]
    }

    fn count(&self, ch: usize) -> usize {
        (0..STEPS).filter(|i| self.contains(ch, *i)).count()
    }

    fn clear(&mut self) {
        self.steps = [false; STEPS];
    }

    fn click(&mut self, ch: usize, i: usize, range: bool) {
        if self.count(ch) == 0 {
            (self.channel, self.anchor) = (ch, i);
            self.clear();
        }
        if range {
            self.steps[self.anchor.min(i)..=self.anchor.max(i)].fill(true);
        } else {
            self.steps[i] = !self.steps[i];
            self.anchor = i;
        }
    }
}

/// A change picked from a step's menu.
enum Edit {
    Tone(i32),
    Remove,
    Join(bool),
}

struct App {
    song: Song,
    shared: Arc<Shared>,
    stream: Option<cpal::Stream>,
    taps: Vec<Instant>,
    /// Pixels dragged since the last note change while dragging a step.
    drag: f32,
    selection: Selection,
    random: u32,
    export_bars: u32,
    /// Channels ticked for export; `None` follows whatever is playing.
    export_channels: Option<[bool; CHANNELS]>,
    export: Arc<Mutex<Export>>,
}

impl App {
    fn new() -> Self {
        let song = Song::default();
        let seed = std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.subsec_nanos());
        App {
            song,
            shared: Arc::new(Shared {
                song: Mutex::new(song),
                step: AtomicUsize::new(0),
                error: Mutex::new(None),
            }),
            stream: None,
            taps: Vec::new(),
            drag: 0.0,
            selection: Selection::default(),
            random: seed | 1,
            export_bars: 4,
            export_channels: None,
            export: Arc::new(Mutex::new(Export::Idle)),
        }
    }

    fn connect_audio(&mut self) {
        self.stream = None;
        *self.shared.error.lock().unwrap() = None;
        match audio::start(self.shared.clone()) {
            Ok(stream) => self.stream = Some(stream),
            Err(e) => *self.shared.error.lock().unwrap() = Some(e),
        }
    }

    fn tap_tempo(&mut self) {
        let now = Instant::now();
        if self.taps.last().is_some_and(|t| now - *t > Duration::from_secs(2)) {
            self.taps.clear();
        }
        self.taps.push(now);
        if self.taps.len() > 5 {
            self.taps.remove(0);
        }
        if self.taps.len() >= 2 {
            let total = (now - self.taps[0]).as_secs_f32();
            let beat = total / (self.taps.len() - 1) as f32;
            self.song.bpm = (60.0 / beat).round().clamp(40.0, 220.0);
        }
    }

    /// Asks where to save and renders in the background, so playback and the GUI keep running.
    fn start_export(
        &self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        channels: [bool; CHANNELS],
    ) {
        let dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title("Export WAV")
            .add_filter("WAV audio", &["wav"])
            .set_file_name("song.wav");
        let (song, bars) = (self.song, self.export_bars);
        let (status, ctx) = (self.export.clone(), ctx.clone());
        *status.lock().unwrap() = Export::Running;
        std::thread::spawn(move || {
            let result = match dialog.save_file() {
                None => Export::Idle,
                Some(path) => match wav::export(&path, song, channels, bars) {
                    Ok(()) => Export::Done(format!("Saved {}", path.display())),
                    Err(e) => Export::Failed(format!("Export failed: {e}")),
                },
            };
            *status.lock().unwrap() = result;
            ctx.request_repaint();
        });
    }

    fn export_menu(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let running = matches!(*self.export.lock().unwrap(), Export::Running);
        let button = ui.add_enabled(!running, egui::Button::new("💾 Export WAV…"));
        // Stays open while ticking channels.
        let popup = Popup::menu(&button).close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        popup.show(|ui| {
            ui.strong("Channels to export");
            let playing = std::array::from_fn(|ch| self.song.audible(ch));
            let mut selected = self.export_channels.unwrap_or(playing);
            let mut changed = false;
            for (ch, on) in selected.iter_mut().enumerate() {
                let name = preset_name(&self.song.channels[ch].sound);
                let text = RichText::new(format!("{}: {name}", ch + 1)).color(COLORS[ch]);
                changed |= ui.checkbox(on, text).changed();
            }
            if changed {
                self.export_channels = Some(selected);
            }
            ui.horizontal(|ui| {
                if ui.button("All").clicked() {
                    self.export_channels = Some([true; CHANNELS]);
                }
                let follow = ui.button("Same as playing");
                if follow.on_hover_text("Follow the On and Solo buttons").clicked() {
                    self.export_channels = None;
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                ui.label("Bars");
                ui.add(egui::DragValue::new(&mut self.export_bars).range(1..=64).speed(0.1));
            });
            let any = selected.contains(&true);
            if ui.add_enabled(any, egui::Button::new("Save as…")).clicked() {
                self.start_export(ui.ctx(), frame, selected);
                ui.close();
            }
        });
    }

    fn transport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let (label, color) = if self.song.playing {
                ("⏹ Stop", Color32::from_rgb(170, 60, 60))
            } else {
                ("▶ Play", Color32::from_rgb(45, 125, 75))
            };
            let text = RichText::new(label).size(18.0).color(Color32::WHITE);
            let play = egui::Button::new(text).fill(color).min_size(egui::vec2(110.0, 34.0));
            if ui.add(play).on_hover_text("Key: Space").clicked() {
                self.song.playing = !self.song.playing;
            }
            ui.separator();
            ui.label("Tempo");
            ui.add(Slider::new(&mut self.song.bpm, 40.0..=220.0).integer().suffix(" BPM"));
            if ui.button("Tap").on_hover_text("Click in rhythm to set the tempo").clicked() {
                self.tap_tempo();
            }
            ui.separator();
            ui.label("Swing");
            percent(ui, &mut self.song.swing, 0.0..=0.6);
            ui.separator();
            ui.label("Master volume");
            percent(ui, &mut self.song.master, 0.0..=1.0);
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut self.song.snap, "Stay in key")
                .on_hover_text("Always round the frequency to a note of the chosen scale");
            egui::ComboBox::from_id_salt("root")
                .width(50.0)
                .selected_text(NOTE_NAMES[self.song.root])
                .show_ui(ui, |ui| {
                    for (i, name) in NOTE_NAMES.iter().enumerate() {
                        ui.selectable_value(&mut self.song.root, i, *name);
                    }
                });
            egui::ComboBox::from_id_salt("scale")
                .width(140.0)
                .selected_text(SCALES[self.song.scale].name)
                .show_ui(ui, |ui| {
                    for (i, scale) in SCALES.iter().enumerate() {
                        ui.selectable_value(&mut self.song.scale, i, scale.name);
                    }
                });
            ui.separator();
            self.export_menu(ui, frame);
            match &*self.export.lock().unwrap() {
                Export::Idle => {}
                Export::Running => {
                    ui.spinner();
                }
                Export::Done(text) => {
                    ui.add(egui::Label::new(RichText::new(text).color(Color32::LIGHT_GREEN)).truncate());
                }
                Export::Failed(text) => {
                    ui.add(egui::Label::new(RichText::new(text).color(Color32::LIGHT_RED)).truncate());
                }
            }
        });
        ui.weak(
            "Steps: click = add a note or choose its tone, drag = change it, right-click = remove, \
             Ctrl/Shift+click = select several",
        );
        let error = self.shared.error.lock().unwrap().clone();
        if let Some(error) = error {
            ui.horizontal(|ui| {
                ui.colored_label(Color32::LIGHT_RED, format!("Audio is not working: {error}"));
                if ui.button("Reconnect").clicked() {
                    self.connect_audio();
                }
            });
        }
        ui.add_space(6.0);
    }

    fn channel(&mut self, ui: &mut egui::Ui, ch: usize) {
        ui.horizontal(|ui| {
            let c = &mut self.song.channels[ch];
            let text = RichText::new(format!("{} {}", ch + 1, if c.on { "ON" } else { "OFF" }))
                .strong()
                .color(if c.on { Color32::BLACK } else { Color32::GRAY });
            let mut power = egui::Button::new(text).min_size(egui::vec2(56.0, 24.0));
            if c.on {
                power = power.fill(COLORS[ch]);
            }
            if ui.add(power).on_hover_text(format!("Key: {}", ch + 1)).clicked() {
                c.on = !c.on;
            }
            ui.toggle_value(&mut c.solo, "Solo");
            ui.separator();
            egui::ComboBox::from_id_salt("instrument")
                .width(120.0)
                .height(400.0)
                .selected_text(preset_name(&c.sound))
                .show_ui(ui, |ui| {
                    for (name, preset) in PRESETS {
                        ui.selectable_value(&mut c.sound, preset, name);
                    }
                });
            for (waveform, name) in Waveform::ALL {
                ui.selectable_value(&mut c.sound.waveform, waveform, name);
            }
            ui.separator();
            ui.label("Volume");
            percent(ui, &mut c.volume, 0.0..=1.0);
        });

        ui.horizontal(|ui| self.frequency(ui, ch));

        ui.horizontal(|ui| {
            let c = &mut self.song.channels[ch];
            ui.selectable_value(&mut c.hold, false, "Rhythm");
            ui.selectable_value(&mut c.hold, true, "Continuous tone");
            if c.hold {
                return;
            }
            ui.separator();
            ui.menu_button("Rhythms…", |ui| {
                for (name, hits) in RHYTHMS {
                    if ui.button(name).clicked() {
                        c.separate_notes();
                        for (i, step) in c.steps.iter_mut().enumerate() {
                            step.on = hits.contains(&i);
                        }
                        ui.close();
                    }
                }
            });
            ui.label("Hits");
            let mut hits = c.steps.iter().filter(|s| s.on).count();
            let count = egui::DragValue::new(&mut hits).range(0..=STEPS).speed(0.1);
            if ui
                .add(count)
                .on_hover_text("Drag: spreads this many hits evenly over the bar")
                .changed()
            {
                c.separate_notes();
                for (step, on) in c.steps.iter_mut().zip(euclid::<STEPS>(hits)) {
                    step.on = on;
                }
            }
            ui.separator();
            let join = ui.button("Join same notes");
            if join.on_hover_text("Neighbouring equal notes become one long note").clicked() {
                c.join_same_notes();
            }
            let any_joined = (0..STEPS).any(|i| c.joined(i));
            if ui.add_enabled(any_joined, egui::Button::new("Separate")).clicked() {
                c.separate_notes();
            }
            ui.separator();
            if ui.button("🎲 Melody").on_hover_text("Random notes from the scale").clicked() {
                // The bar still starts on the base note, to give the melody an anchor.
                c.separate_notes();
                c.steps[0].degree = 0;
                for i in 1..STEPS {
                    self.song.channels[ch].steps[i].degree = (next_random(&mut self.random) % 8) as i32;
                }
            }
            ui.separator();
            let count = self.selection.count(ch);
            if count == 0 {
                if ui.button("Select all").clicked() {
                    self.selection = Selection { channel: ch, steps: [true; STEPS], anchor: 0 };
                }
            } else {
                let mut edit = None;
                ui.menu_button(format!("Set note ({count})…"), |ui| edit = self.step_menu(ui, ch, None));
                self.apply(ch, None, edit);
                if ui.button("Deselect").on_hover_text("Key: Esc").clicked() {
                    self.selection.clear();
                }
            }
        });

        if !self.song.channels[ch].hold {
            self.steps(ui, ch);
        }
        ui.collapsing("Sound settings", |ui| self.sound_settings(ui, ch));
    }

    fn frequency(&mut self, ui: &mut egui::Ui, ch: usize) {
        ui.label("Frequency");
        let snap = self.song.snap;
        // In key, the buttons move to the next note of the scale; otherwise by a semitone.
        let (down, up) = if snap {
            (self.song.freq(ch, -1), self.song.freq(ch, 1))
        } else {
            let semitone = 2f32.powf(1.0 / 12.0);
            let freq = self.song.channels[ch].freq;
            (freq / semitone, freq * semitone)
        };
        let freq = &mut self.song.channels[ch].freq;
        if ui.button("−").on_hover_text("Lower note").clicked() && down >= MIN_FREQ {
            *freq = down;
        }
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = 220.0;
            ui.add(Slider::new(freq, MIN_FREQ..=MAX_FREQ).logarithmic(true).show_value(false));
        });
        if ui.button("+").on_hover_text("Higher note").clicked() && up <= MAX_FREQ {
            *freq = up;
        }
        if !snap {
            ui.add(
                egui::DragValue::new(freq)
                    .range(MIN_FREQ..=MAX_FREQ)
                    .speed(1.0)
                    .max_decimals(1)
                    .suffix(" Hz"),
            );
        }

        let heard = self.song.freq(ch, 0);
        let current = freq_to_midi(heard).round() as i32;
        let (scale, root) = (&SCALES[self.song.scale], self.song.root as i32);
        ui.label("Note");
        egui::ComboBox::from_id_salt("note")
            .width(70.0)
            .height(300.0)
            .selected_text(RichText::new(note_name(heard)).strong().color(COLORS[ch]))
            .show_ui(ui, |ui| {
                let lowest = freq_to_midi(MIN_FREQ).ceil() as i32;
                let highest = freq_to_midi(MAX_FREQ).floor() as i32;
                for midi in (lowest..=highest).rev() {
                    if snap && !scale.contains(root, midi) {
                        continue;
                    }
                    let freq = midi_to_freq(midi as f32);
                    let text = format!("{}  ({freq:.0} Hz)", note_name(freq));
                    let item = ui.selectable_label(midi == current, text);
                    if midi == current && ui.is_sizing_pass() {
                        item.scroll_to_me(Some(egui::Align::Center));
                    }
                    if item.clicked() {
                        self.song.channels[ch].freq = freq;
                    }
                }
            });
        if snap {
            ui.label(format!("{heard:.1} Hz"));
        }
    }

    fn sound_settings(&mut self, ui: &mut egui::Ui, ch: usize) {
        let s = &mut self.song.channels[ch].sound;
        let seconds = |value, max| {
            Slider::new(value, 0.01..=max).logarithmic(true).max_decimals(2).suffix(" s")
        };
        egui::Grid::new("sound").num_columns(8).show(ui, |ui| {
            ui.label("Attack").on_hover_text("How slowly a note fades in");
            ui.add(seconds(&mut s.attack, 1.0));
            ui.label("Decay").on_hover_text("How long it takes to drop to the sustain level");
            ui.add(seconds(&mut s.decay, 5.0));
            ui.label("Sustain").on_hover_text("Level while the note is held (not used by Pluck)");
            percent(ui, &mut s.sustain, 0.0..=1.0);
            ui.label("Release").on_hover_text("How long a note rings after it ends");
            ui.add(seconds(&mut s.release, 3.0));
            ui.end_row();
            ui.label("Tone").on_hover_text("Dark to bright");
            percent(ui, &mut s.tone, 0.0..=1.0);
            ui.label("Vibrato");
            percent(ui, &mut s.vibrato, 0.0..=1.0);
            ui.label("Length").on_hover_text("Note length within its step");
            percent(ui, &mut s.length, 0.05..=1.0);
        });
    }

    /// The steps an action applies to: one step, or for `None` all the selected ones.
    fn targets(&self, ch: usize, single: Option<usize>) -> Vec<usize> {
        match single {
            Some(i) => vec![i],
            None => (0..STEPS).filter(|i| self.selection.contains(ch, *i)).collect(),
        }
    }

    /// The targets that "Join" affects. In a selection, notes join only to each other.
    fn joinable(&self, ch: usize, single: Option<usize>) -> Vec<usize> {
        let steps = &self.song.channels[ch].steps;
        let mut targets = self.targets(ch, single);
        targets.retain(|&i| {
            let next = (i + 1) % STEPS;
            let allowed = single.is_some() || (next > i && self.selection.contains(ch, next));
            allowed && steps[i].on && steps[next].on
        });
        targets
    }

    fn step_menu(&self, ui: &mut egui::Ui, ch: usize, single: Option<usize>) -> Option<Edit> {
        let steps = &self.song.channels[ch].steps;
        let targets = self.targets(ch, single);
        let joinable = self.joinable(ch, single);
        let first = steps[*targets.first()?].degree;
        let current = targets.iter().all(|i| steps[*i].degree == first).then_some(first);
        let mut edit = None;

        ui.set_min_width(90.0);
        let (remove, join) = if single.is_some() {
            ("Remove note", "Join with next note")
        } else {
            ("Remove selected notes", "Join selected notes")
        };
        if ui.button(remove).clicked() {
            edit = Some(Edit::Remove);
        }
        ui.add_enabled_ui(!joinable.is_empty(), |ui| {
            let mut joined = !joinable.is_empty() && joinable.iter().all(|i| steps[*i].join);
            let checkbox = ui
                .checkbox(&mut joined, join)
                .on_hover_text("Hold without a break into the next step")
                .on_disabled_hover_text("Needs notes on neighbouring steps");
            if checkbox.changed() {
                edit = Some(Edit::Join(joined));
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().max_height(260.0).show(ui, |ui| {
            for degree in (-MAX_DEGREE..=MAX_DEGREE).rev() {
                let name = note_name(self.song.freq(ch, degree));
                let item = ui.selectable_label(current == Some(degree), name);
                if degree == current.unwrap_or(0) && ui.is_sizing_pass() {
                    item.scroll_to_me(Some(egui::Align::Center));
                }
                if item.clicked() {
                    edit = Some(Edit::Tone(degree));
                }
            }
        });
        edit
    }

    fn apply(&mut self, ch: usize, single: Option<usize>, edit: Option<Edit>) {
        let Some(edit) = edit else { return };
        let targets = match edit {
            Edit::Join(_) => self.joinable(ch, single),
            _ => self.targets(ch, single),
        };
        for i in targets {
            let step = &mut self.song.channels[ch].steps[i];
            match edit {
                Edit::Tone(degree) => (step.on, step.degree) = (true, degree),
                Edit::Remove => (step.on, step.join) = (false, false),
                Edit::Join(join) => step.join = join,
            }
        }
    }

    fn steps(&mut self, ui: &mut egui::Ui, ch: usize) {
        let playhead = self.song.playing.then(|| self.shared.step.load(Ordering::Relaxed));
        let audible = self.song.audible(ch);
        ui.horizontal(|ui| {
            const GAP: f32 = 4.0;
            const BEAT_GAP: f32 = 6.0;
            ui.spacing_mut().item_spacing.x = GAP;
            let gaps = 18.0 * GAP + 3.0 * BEAT_GAP;
            let width = ((ui.available_width() - gaps) / STEPS as f32).clamp(36.0, 70.0);
            for i in 0..STEPS {
                if i > 0 && i % 4 == 0 {
                    ui.add_space(BEAT_GAP);
                }
                let (rect, response) =
                    ui.allocate_exact_size(egui::vec2(width, 32.0), egui::Sense::click_and_drag());
                let selected = self.selection.contains(ch, i);
                // A selected step stands for the whole selection.
                let single = (!selected).then_some(i);
                let mut toggle_list = None;
                if response.clicked() {
                    let modifiers = ui.input(|input| input.modifiers);
                    if modifiers.command || modifiers.shift {
                        self.selection.click(ch, i, modifiers.shift);
                    } else {
                        let step = &mut self.song.channels[ch].steps[i];
                        if selected || step.on {
                            toggle_list = Some(SetOpenCommand::Toggle);
                        } else {
                            step.on = true;
                        }
                        if !selected {
                            self.selection.clear();
                        }
                    }
                }
                if response.secondary_clicked() {
                    self.apply(ch, single, Some(Edit::Remove));
                    toggle_list = Some(SetOpenCommand::Bool(false));
                }
                if response.drag_started_by(egui::PointerButton::Primary) {
                    self.drag = 0.0;
                    self.song.channels[ch].steps[i].on = true;
                }
                if response.dragged_by(egui::PointerButton::Primary) {
                    self.drag -= response.drag_delta().y;
                    let moved = (self.drag / 10.0).trunc();
                    self.drag -= moved * 10.0;
                    for target in self.targets(ch, single) {
                        let degree = &mut self.song.channels[ch].steps[target].degree;
                        *degree = (*degree + moved as i32).clamp(-MAX_DEGREE, MAX_DEGREE);
                    }
                }
                let mut edit = None;
                Popup::menu(&response)
                    .open_memory(toggle_list)
                    .show(|ui| edit = self.step_menu(ui, ch, single));
                self.apply(ch, single, edit);
                let picked = self.song.channels[ch].steps[i];

                let fill = match (picked.on, audible) {
                    (true, true) => COLORS[ch],
                    (true, false) => COLORS[ch].gamma_multiply(0.45),
                    _ => Color32::from_gray(if (i / 4) % 2 == 0 { 55 } else { 42 }),
                };
                let painter = ui.painter();
                painter.rect_filled(rect, 4.0, fill);
                if self.song.channels[ch].joined(i) {
                    // A bridge to the next step; the next step is drawn over its far end.
                    let gap = if i % 4 == 3 { GAP + BEAT_GAP } else { GAP };
                    let reach = if i + 1 < STEPS { gap + 4.0 } else { 6.0 };
                    let bridge = egui::Rect::from_x_y_ranges(
                        rect.right() - 4.0..=rect.right() + reach,
                        rect.shrink2(egui::vec2(0.0, 7.0)).y_range(),
                    );
                    painter.rect_filled(bridge, 0.0, fill);
                }
                let stroke = if playhead == Some(i) {
                    egui::Stroke::new(2.5, Color32::WHITE)
                } else if response.hovered() {
                    egui::Stroke::new(1.0, Color32::GRAY)
                } else {
                    egui::Stroke::NONE
                };
                painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Inside);
                if self.selection.contains(ch, i) {
                    let stroke = egui::Stroke::new(2.0, Color32::YELLOW);
                    painter.rect_stroke(rect, 4.0, stroke, egui::StrokeKind::Outside);
                }
                if picked.on {
                    painter.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        note_name(self.song.freq(ch, picked.degree)),
                        egui::FontId::proportional(13.0),
                        if audible { Color32::BLACK } else { Color32::LIGHT_GRAY },
                    );
                }
            }
        });
    }

    fn shortcuts(&mut self, ui: &egui::Ui) {
        use egui::Key;
        const NUMBERS: [Key; CHANNELS] =
            [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6];
        // While a number is being typed into a field, the keys belong to that field.
        if ui.ctx().text_edit_focused() {
            return;
        }
        // An open menu uses Esc to close itself.
        if !Popup::is_any_open(ui.ctx()) && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.selection.clear();
        }
        ui.input_mut(|input| {
            // Handled keys are removed, so Space doesn't also press a focused button.
            input.events.retain(|event| {
                let egui::Event::Key { key, pressed: true, repeat, modifiers, .. } = event else {
                    return true;
                };
                if modifiers.any() {
                    return true;
                }
                let toggled = if *key == Key::Space {
                    &mut self.song.playing
                } else if let Some(ch) = NUMBERS.iter().position(|k| k == key) {
                    &mut self.song.channels[ch].on
                } else {
                    return true;
                };
                // A key that is held down keeps repeating, but should toggle only once.
                *toggled ^= !repeat;
                false
            });
        });
    }
}

fn percent(ui: &mut egui::Ui, value: &mut f32, range: std::ops::RangeInclusive<f32>) {
    ui.add(
        Slider::new(value, range)
            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
            .custom_parser(|s| {
                let number = s.trim().trim_end_matches('%').parse::<f64>().ok()?;
                Some(number / 100.0)
            }),
    );
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.shortcuts(ui);
        egui::Panel::top("transport").show(ui, |ui| self.transport(ui, frame));
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                for ch in 0..CHANNELS {
                    ui.push_id(ch, |ui| {
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            self.channel(ui, ch);
                        });
                    });
                }
            });
        });

        *self.shared.song.lock().unwrap() = self.song;
        // While playing, repaint for the playhead; otherwise now and then, for device errors.
        let refresh = if self.song.playing { 16 } else { 500 };
        ui.ctx().request_repaint_after(Duration::from_millis(refresh));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::App as _;
    use egui::{Event, PointerButton, Pos2, Shape};

    /// Drives the real interface without a window, finding things by their visible text.
    struct Gui {
        app: App,
        ctx: egui::Context,
        texts: Vec<(String, Pos2)>,
        time: f64,
    }

    impl Gui {
        fn new() -> Self {
            let mut gui = Gui {
                app: App::new(),
                ctx: egui::Context::default(),
                texts: Vec::new(),
                time: 0.0,
            };
            gui.settle();
            gui
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 1100.0))),
                time: Some(self.time),
                events,
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let output = self.ctx.run_ui(input, |ui| self.app.ui(ui, &mut frame));
            self.texts.clear();
            for clipped in &output.shapes {
                collect_texts(&clipped.shape, clipped.clip_rect, &mut self.texts);
            }
            output.drop_without_applying_deltas(); // there is no GPU to send them to
        }

        fn settle(&mut self) {
            for _ in 0..6 {
                self.frame(vec![]);
            }
        }

        fn find(&self, text: &str) -> Pos2 {
            let found = self.texts.iter().find(|(t, _)| t == text);
            found.unwrap_or_else(|| panic!("no {text:?} in {:?}", self.texts)).1
        }

        fn shows(&self, text: &str) -> bool {
            self.texts.iter().any(|(t, _)| t == text)
        }

        fn click_at(&mut self, pos: Pos2, button: PointerButton) {
            self.click_with(pos, button, egui::Modifiers::NONE);
        }

        fn click_with(&mut self, pos: Pos2, button: PointerButton, modifiers: egui::Modifiers) {
            self.frame(vec![Event::ModifiersChanged(modifiers), Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                self.frame(vec![Event::PointerButton { pos, button, pressed, modifiers }]);
            }
            self.frame(vec![Event::ModifiersChanged(egui::Modifiers::NONE)]);
            self.settle();
        }

        fn click(&mut self, text: &str) {
            self.click_at(self.find(text), PointerButton::Primary);
        }
    }

    fn collect_texts(shape: &Shape, clip: egui::Rect, out: &mut Vec<(String, Pos2)>) {
        match shape {
            Shape::Text(t) => {
                let center = t.visual_bounding_rect().center();
                if clip.contains(center) {
                    out.push((t.galley.text().to_owned(), center));
                }
            }
            Shape::Vec(shapes) => shapes.iter().for_each(|s| collect_texts(s, clip, out)),
            _ => {}
        }
    }

    #[test]
    fn clicking_a_step_lists_tones_and_picks_one() {
        let mut gui = Gui::new();
        // Step 7 of the bass is the only D2 on screen.
        let step = gui.find("D2");
        gui.click("D2");
        assert!(gui.shows("Remove note"));
        gui.click("G2"); // only in the list
        assert_eq!(gui.app.song.channels[0].steps[6].degree, 4);
        assert!(!gui.shows("Remove note"), "the list closes after picking");

        gui.click_at(step, PointerButton::Secondary);
        assert!(!gui.app.song.channels[0].steps[6].on);
        gui.click_at(step, PointerButton::Primary);
        assert!(gui.app.song.channels[0].steps[6].on);
        assert!(!gui.shows("Remove note"), "adding a note does not open the list");
        gui.click_at(step, PointerButton::Primary);
        gui.click("Remove note");
        assert!(!gui.app.song.channels[0].steps[6].on);
    }

    #[test]
    fn several_steps_can_be_changed_together() {
        const PRIMARY: PointerButton = PointerButton::Primary;
        let mut gui = Gui::new();
        // The bass has notes on steps 7 (D2) and 12 (E2); steps 8-11 lie between them.
        let (from, to) = (gui.find("D2"), gui.find("E2"));
        gui.click_with(from, PRIMARY, egui::Modifiers::COMMAND);
        gui.click_with(to, PRIMARY, egui::Modifiers::SHIFT);
        assert_eq!(gui.app.targets(0, None), [6, 7, 8, 9, 10, 11]);
        gui.click_with(to, PRIMARY, egui::Modifiers::COMMAND);
        assert_eq!(gui.app.targets(0, None), [6, 7, 8, 9, 10]);

        // A plain click on a selected step opens the list for all of them.
        gui.click_at(from, PRIMARY);
        gui.click("G2");
        let steps = gui.app.song.channels[0].steps;
        assert!(steps[6..=10].iter().all(|s| s.on && s.degree == 4));
        assert_eq!((steps[11].on, steps[11].degree), (true, 3), "not selected, so unchanged");

        // The selection stays, and its notes join to each other but not to step 12.
        gui.click("Set note (5)…");
        gui.click("Join selected notes");
        let joined: Vec<_> = (0..STEPS).filter(|i| gui.app.song.channels[0].joined(*i)).collect();
        assert_eq!(joined, [6, 7, 8, 9]);

        gui.click_at(from, PointerButton::Secondary);
        assert!(gui.app.song.channels[0].steps[6..=10].iter().all(|s| !s.on));
        gui.click("Deselect");
        assert_eq!(gui.app.selection.count(0), 0);
    }

    #[test]
    fn holding_a_key_toggles_once() {
        let mut gui = Gui::new();
        for (key, repeats) in [(egui::Key::Space, 4), (egui::Key::Num3, 3)] {
            for i in 0..=repeats {
                gui.frame(vec![Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: i > 0,
                    modifiers: egui::Modifiers::NONE,
                }]);
            }
        }
        assert!(gui.app.song.playing);
        assert!(gui.app.song.channels[2].on);
    }

    #[test]
    fn neighbouring_notes_can_be_joined() {
        let mut gui = Gui::new();
        gui.app.song.channels[0].steps[7] = gui.app.song.channels[0].steps[6];
        gui.settle();
        gui.click("D2");
        gui.click("Join with next note");
        assert!(gui.app.song.channels[0].joined(6));
        gui.click("Separate");
        assert!(!gui.app.song.channels[0].joined(6));
        gui.click("Join same notes");
        assert!(gui.app.song.channels[0].joined(6) && !gui.app.song.channels[0].joined(7));
    }

    #[test]
    fn export_menu_selects_channels() {
        let mut gui = Gui::new();
        gui.click("💾 Export WAV…");
        gui.click("3: Trumpet");
        gui.click("1: Bass guitar"); // still open after the first tick
        assert_eq!(gui.app.export_channels, Some([false, true, true, false, false, false]));
        gui.click("Same as playing");
        assert_eq!(gui.app.export_channels, None);
        assert!(gui.shows("Save as…"));
    }

    #[test]
    fn choosing_an_instrument_changes_the_sound() {
        let mut gui = Gui::new();
        gui.click("Bass guitar");
        gui.click("Electric piano");
        assert_eq!(preset_name(&gui.app.song.channels[0].sound), "Electric piano");
        gui.click("Saw");
        assert!(gui.shows("Custom"));
    }

    #[test]
    fn base_note_list_sets_the_frequency() {
        let mut gui = Gui::new();
        let y = gui.find("55.0 Hz").y;
        let note = |(t, p): &&(String, Pos2)| t == "A1" && (p.y - y).abs() < 5.0;
        let button = gui.texts.iter().find(note).unwrap().1;
        gui.click_at(button, PointerButton::Primary);
        assert!(gui.shows("A1  (55 Hz)"));
        assert!(!gui.texts.iter().any(|(t, _)| t.starts_with("B1  (")), "B is not in the scale");
        gui.click("C2  (65 Hz)");
        assert!((gui.app.song.channels[0].freq - 65.4).abs() < 0.1);
    }
}
