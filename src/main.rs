#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod effects;
mod engine;
mod music;
mod record;
mod sound;
mod wav;

use audio::Shared;
use effects::{DELAY_TIMES, Drive, Effects};
use eframe::egui::style::ScrollStyle;
use eframe::egui::{self, Color32, Popup, PopupCloseBehavior, RichText, SetOpenCommand, Slider};
use engine::{
    KEYS, MAX_CHANNELS, MAX_FREQ, MAX_PARTS, MAX_STEPS, MIN_FREQ, Part, STEPS, Song,
};
use music::{NOTE_NAMES, SCALES, euclid, freq_to_midi, midi_to_freq, next_random, note_name};
use record::{Recorder, Take};
use sound::{PRESETS, Sound, Waveform, preset_name};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const COLORS: [Color32; 8] = [
    Color32::from_rgb(239, 131, 84),
    Color32::from_rgb(92, 184, 214),
    Color32::from_rgb(232, 196, 90),
    Color32::from_rgb(128, 200, 120),
    Color32::from_rgb(220, 120, 170),
    Color32::from_rgb(160, 140, 230),
    Color32::from_rgb(100, 200, 180),
    Color32::from_rgb(200, 160, 130),
];

const KEYBOARD_COLOR: Color32 = Color32::from_rgb(120, 180, 255);
const EFFECTS_COLOR: Color32 = Color32::from_rgb(240, 170, 70);
const SEQUENCER_COLOR: Color32 = Color32::from_rgb(130, 210, 150);

/// Keys that turn the first channels on and off.
const NUMBERS: [egui::Key; 9] = {
    use egui::Key::*;
    [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9]
};

/// The computer keys that play the piano, from its leftmost key. They are laid out like a piano:
/// white keys on the row of A, black ones above. Shift reaches the rest, an octave higher.
const PIANO_KEYS: [egui::Key; 20] = {
    use egui::Key::*;
    [A, W, S, E, D, F, T, G, Y, H, U, J, K, O, L, P, Semicolon, Quote, CloseBracket, Backslash]
};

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
            .with_min_inner_size([940.0, 500.0]),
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

/// What the file window and the writing of a file are up to.
enum Saving {
    Idle,
    Running,
    Done(String),
    Failed(String),
}

/// Steps marked with Ctrl+click or Shift+click, to be changed together. All in one channel.
struct Selection {
    channel: usize,
    steps: [bool; MAX_STEPS],
    /// Where a Shift+click range starts.
    anchor: usize,
}

impl Default for Selection {
    fn default() -> Self {
        Selection { channel: 0, steps: [false; MAX_STEPS], anchor: 0 }
    }
}

impl Selection {
    fn contains(&self, ch: usize, i: usize) -> bool {
        self.channel == ch && self.steps[i]
    }

    fn count(&self, ch: usize) -> usize {
        (0..MAX_STEPS).filter(|i| self.contains(ch, *i)).count()
    }

    fn clear(&mut self) {
        self.steps = [false; MAX_STEPS];
    }

    /// Keeps the selection on its channel when another one is removed.
    fn channel_removed(&mut self, ch: usize) {
        if self.channel == ch {
            self.clear();
        } else if self.channel > ch {
            self.channel -= 1;
        }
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

/// How the piano keyboard is being played. Bits stand for keys, as in `Keyboard::held`.
#[derive(Default)]
struct Playing {
    /// The key under the pressed mouse button.
    mouse: Option<usize>,
    /// Keys held on the computer keyboard.
    typed: u32,
    /// Notes stay until their key is pressed again; `latched` are the ones that do.
    hold: bool,
    latched: u32,
}

struct App {
    song: Song,
    shared: Arc<Shared>,
    stream: Option<cpal::Stream>,
    taps: Vec<Instant>,
    /// Pixels dragged since the last note change while dragging a step.
    drag: f32,
    selection: Selection,
    show_keyboard: bool,
    playing: Playing,
    /// The effects window is open.
    show_effects: bool,
    /// Whose effects the window shows: a channel, by its id, or `None` for the keyboard.
    effects_for: Option<usize>,
    show_sequencer: bool,
    /// A channel was just added, so scroll to it.
    channel_added: bool,
    /// How wide a step is drawn, so that a bar fits the window.
    step_width: f32,
    /// How far the rows of steps are scrolled sideways.
    steps_scroll: f32,
    random: u32,
    export_bars: u32,
    /// Channels ticked for export; `None` follows whatever is playing.
    export_channels: Option<[bool; MAX_CHANNELS]>,
    saving: Arc<Mutex<Saving>>,
    recorder: Option<Recorder>,
    /// The last recording, until it is saved or discarded.
    take: Option<Arc<Take>>,
}

impl App {
    fn new() -> Self {
        let song = Song::default();
        let seed = std::time::UNIX_EPOCH.elapsed().map_or(1, |d| d.subsec_nanos());
        App {
            song,
            shared: Arc::new(Shared::new(song)),
            stream: None,
            taps: Vec::new(),
            drag: 0.0,
            selection: Selection::default(),
            show_keyboard: true,
            playing: Playing::default(),
            show_effects: false,
            effects_for: Some(song.channels[0].id),
            show_sequencer: false,
            channel_added: false,
            step_width: 36.0,
            steps_scroll: 0.0,
            random: seed | 1,
            export_bars: 4,
            export_channels: None,
            saving: Arc::new(Mutex::new(Saving::Idle)),
            recorder: None,
            take: None,
        }
    }

    fn connect_audio(&mut self) {
        // The new sound card may run at another sample rate, so a recording ends here.
        self.stop_recording();
        self.stream = None;
        self.shared.tap.sample_rate.store(0, Ordering::Relaxed);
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

    /// Follows the channel itself, so it keeps its color when others are removed.
    fn color(&self, ch: usize) -> Color32 {
        COLORS[self.song.channels[ch].id % COLORS.len()]
    }

    fn remove_channel(&mut self, ch: usize) {
        if let Some(selected) = &mut self.export_channels {
            selected[ch] = false;
            selected[ch..self.song.count].rotate_left(1);
        }
        self.selection.channel_removed(ch);
        self.song.remove_channel(ch);
    }

    /// Asks where to save and does it in the background, so playback and the GUI keep running.
    fn save_file(
        &self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        (title, file_name): (&str, &str),
        write: impl FnOnce(&Path) -> std::io::Result<()> + Send + 'static,
    ) {
        let dialog = rfd::FileDialog::new()
            .set_parent(frame)
            .set_title(title)
            .add_filter("WAV audio", &["wav"])
            .set_file_name(file_name);
        let (status, ctx) = (self.saving.clone(), ctx.clone());
        *status.lock().unwrap() = Saving::Running;
        std::thread::spawn(move || {
            let result = match dialog.save_file() {
                None => Saving::Idle,
                Some(path) => match write(&path) {
                    Ok(()) => Saving::Done(format!("Saved {}", path.display())),
                    Err(e) => Saving::Failed(format!("Saving failed: {e}")),
                },
            };
            *status.lock().unwrap() = result;
            ctx.request_repaint();
        });
    }

    fn is_saving(&self) -> bool {
        matches!(*self.saving.lock().unwrap(), Saving::Running)
    }

    fn stop_recording(&mut self) {
        if let Some(recorder) = self.recorder.take() {
            self.take = Some(Arc::new(recorder.stop()));
        }
    }

    fn save_take(&self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(take) = self.take.clone() {
            let names = ("Save recording", "recording.wav");
            self.save_file(ctx, frame, names, move |path| take.save(path));
        }
    }

    /// Records everything that is heard, as it is played and changed.
    fn recording(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        const RED: Color32 = Color32::from_rgb(170, 60, 60);
        if let Some(recorder) = &self.recorder {
            let time = recorder.seconds();
            let text = format!("⏹ Stop recording  {}:{:02}", time / 60, time % 60);
            let stop = egui::Button::new(RichText::new(text).color(Color32::WHITE)).fill(RED);
            if ui.add(stop).clicked() {
                self.stop_recording();
                if !self.is_saving() {
                    self.save_take(ui.ctx(), frame);
                }
            }
        } else if self.take.as_ref().is_some_and(|take| !take.saved.load(Ordering::Relaxed)) {
            // Still here after closing the file window without saving.
            ui.add_enabled_ui(!self.is_saving(), |ui| {
                if ui.button("Save recording…").clicked() {
                    self.save_take(ui.ctx(), frame);
                }
                if ui.button("Discard").on_hover_text("Throw this recording away").clicked() {
                    self.take = None;
                }
            });
        } else {
            self.take = None; // saved
            let connected = self.shared.tap.sample_rate.load(Ordering::Relaxed) > 0;
            let record = RichText::new("● Record").color(Color32::from_rgb(240, 110, 110));
            let record = ui
                .add_enabled(connected, egui::Button::new(record))
                .on_hover_text("Record everything you hear, including the keyboard and changes")
                .on_disabled_hover_text("Audio is not working");
            if record.clicked() {
                self.recorder = Some(Recorder::start(self.shared.tap.clone()));
            }
        }
    }

    fn export_menu(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        let running = self.is_saving();
        let button = ui.add_enabled(!running, egui::Button::new("💾 Export WAV…"));
        // Stays open while ticking channels.
        let popup = Popup::menu(&button).close_behavior(PopupCloseBehavior::CloseOnClickOutside);
        popup.show(|ui| {
            ui.strong("Channels to export");
            let playing = std::array::from_fn(|ch| self.song.audible(ch));
            let mut selected = self.export_channels.unwrap_or(playing);
            let mut changed = false;
            for (ch, on) in selected.iter_mut().enumerate().take(self.song.count) {
                let name = preset_name(&self.song.channels[ch].sound);
                let text = RichText::new(format!("{}: {name}", ch + 1)).color(self.color(ch));
                changed |= ui.checkbox(on, text).changed();
            }
            if changed {
                self.export_channels = Some(selected);
            }
            ui.horizontal(|ui| {
                if ui.button("All").clicked() {
                    self.export_channels = Some(std::array::from_fn(|ch| ch < self.song.count));
                }
                let follow = ui.button("Same as playing");
                if follow.on_hover_text("Follow the On and Solo buttons").clicked() {
                    self.export_channels = None;
                }
            });
            ui.separator();
            ui.horizontal(|ui| {
                if self.song.sequence.is_active() {
                    ui.label(format!("The whole sequence, {}", self.sequence_time()));
                    return;
                }
                ui.label("Bars");
                ui.add(egui::DragValue::new(&mut self.export_bars).range(1..=64).speed(0.1));
            });
            let any = selected.contains(&true);
            if ui.add_enabled(any, egui::Button::new("Save as…")).clicked() {
                let (song, bars) = (self.song, self.export_bars);
                self.save_file(ui.ctx(), frame, ("Export WAV", "song.wav"), move |path| {
                    wav::export(path, song, selected, bars)
                });
                ui.close();
            }
        });
    }

    fn transport(&mut self, ui: &mut egui::Ui, frame: &eframe::Frame) {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            play_button(ui, &mut self.song.playing).on_hover_text("Key: Space");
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
            self.recording(ui, frame);
            // The buttons of the other windows sit at the far right, the message about saving
            // left of them.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.effects_button(ui);
                self.sequencer_button(ui);
                let message = |ui: &mut egui::Ui, text: &str, color| {
                    ui.add(egui::Label::new(RichText::new(text).color(color)).truncate());
                };
                match &*self.saving.lock().unwrap() {
                    Saving::Idle => {}
                    Saving::Running => {
                        ui.spinner();
                    }
                    Saving::Done(text) => message(ui, text, Color32::LIGHT_GREEN),
                    Saving::Failed(text) => message(ui, text, Color32::LIGHT_RED),
                }
            });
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

    /// Returns true if the channel should be removed.
    fn channel(&mut self, ui: &mut egui::Ui, ch: usize) -> bool {
        let color = self.color(ch);
        let mut remove = false;
        ui.horizontal(|ui| {
            let c = &mut self.song.channels[ch];
            let text = RichText::new(format!("{} {}", ch + 1, if c.on { "ON" } else { "OFF" }))
                .strong()
                .color(if c.on { Color32::BLACK } else { Color32::GRAY });
            let mut power = egui::Button::new(text).min_size(egui::vec2(56.0, 24.0));
            if c.on {
                power = power.fill(color);
            }
            let mut power = ui.add(power);
            if ch < NUMBERS.len() {
                power = power.on_hover_text(format!("Key: {}", ch + 1));
            }
            if power.clicked() {
                c.on = !c.on;
            }
            ui.toggle_value(&mut c.solo, "Solo");
            ui.separator();
            instrument(ui, &mut c.sound);
            ui.separator();
            ui.label("Volume");
            percent(ui, &mut c.volume, 0.0..=1.0);
            ui.separator();
            // Asks first, because a removed channel cannot be brought back.
            ui.add_enabled_ui(self.song.count > 1, |ui| {
                ui.menu_button("Remove…", |ui| {
                    remove = ui.button(format!("Remove channel {}", ch + 1)).clicked();
                });
            });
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
            ui.label("Steps");
            let steps = egui::DragValue::new(&mut c.length).range(1..=MAX_STEPS).speed(0.1);
            let hover = "How long this channel's pattern is. Channels of different lengths \
                         drift against each other and meet again.";
            if ui.add(steps).on_hover_text(hover).changed() && self.selection.channel == ch {
                self.selection.clear();
            }
            let length = c.length;
            ui.menu_button("Rhythms…", |ui| {
                for (name, hits) in RHYTHMS {
                    if ui.button(name).clicked() {
                        c.separate_notes();
                        // Repeated every bar.
                        for (i, step) in c.steps[..length].iter_mut().enumerate() {
                            step.on = hits.contains(&(i % STEPS));
                        }
                        ui.close();
                    }
                }
            });
            ui.label("Hits");
            let mut hits = c.steps[..length].iter().filter(|s| s.on).count();
            let count = egui::DragValue::new(&mut hits).range(0..=length).speed(0.1);
            if ui
                .add(count)
                .on_hover_text("Drag: spreads this many hits evenly over the pattern")
                .changed()
            {
                c.separate_notes();
                for (i, step) in c.steps[..length].iter_mut().enumerate() {
                    step.on = euclid(hits, length, i);
                }
            }
            ui.separator();
            let join = ui.button("Join same notes");
            if join.on_hover_text("Neighbouring equal notes become one long note").clicked() {
                c.join_same_notes();
            }
            let any_joined = (0..length).any(|i| c.joined(i));
            if ui.add_enabled(any_joined, egui::Button::new("Separate")).clicked() {
                c.separate_notes();
            }
            ui.separator();
            if ui.button("🎲 Melody").on_hover_text("Random notes from the scale").clicked() {
                // The pattern still starts on the base note, to give the melody an anchor.
                c.separate_notes();
                c.steps[0].degree = 0;
                for step in &mut c.steps[1..length] {
                    step.degree = (next_random(&mut self.random) % 8) as i32;
                }
            }
            ui.separator();
            let count = self.selection.count(ch);
            if count == 0 {
                if ui.button("Select all").clicked() {
                    let steps = std::array::from_fn(|i| i < length);
                    self.selection = Selection { channel: ch, steps, anchor: 0 };
                }
            } else {
                let mut edit = None;
                let menu = format!("Set note ({count})…");
                ui.menu_button(menu, |ui| edit = self.step_menu(ui, ch, None));
                self.apply(ch, None, edit);
                if ui.button("Deselect").on_hover_text("Key: Esc").clicked() {
                    self.selection.clear();
                }
            }
        });

        if !self.song.channels[ch].hold {
            self.steps(ui, ch);
        }
        ui.collapsing("Sound settings", |ui| {
            let sound = &mut self.song.channels[ch].sound;
            sound_settings(ui, sound, true);
        });
        remove
    }

    /// How wide the longest pattern on screen is drawn.
    fn widest_row(&self) -> f32 {
        let channels = &self.song.channels[..self.song.count];
        let shown = channels.iter().filter(|c| !c.hold);
        shown.map(|c| row_width(c.length, self.step_width)).fold(0.0, f32::max)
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
            .selected_text(RichText::new(note_name(heard)).strong().color(self.color(ch)))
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

    /// The steps an action applies to: one step, or for `None` all the selected ones.
    fn targets(&self, ch: usize, single: Option<usize>) -> Vec<usize> {
        match single {
            Some(i) => vec![i],
            None => (0..MAX_STEPS).filter(|i| self.selection.contains(ch, *i)).collect(),
        }
    }

    /// The targets that "Join" affects. In a selection, notes join only to each other.
    fn joinable(&self, ch: usize, single: Option<usize>) -> Vec<usize> {
        let steps = &self.song.channels[ch].steps;
        let mut targets = self.targets(ch, single);
        targets.retain(|&i| {
            let next = (i + 1) % self.song.channels[ch].length;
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

    /// The steps of a channel's pattern, in one row. Long patterns scroll sideways, all channels
    /// together, so that steps stay lined up; the channel's controls stay where they are.
    fn steps(&mut self, ui: &mut egui::Ui, ch: usize) {
        // Every row is as wide as the longest, so that they all scroll the same distance.
        let width = self.widest_row();
        // A solid scroll bar takes up room below the steps; egui's usual one covers them.
        ui.spacing_mut().scroll = ScrollStyle { bar_width: SCROLL_BAR, ..ScrollStyle::solid() };
        let scrolled = egui::ScrollArea::horizontal()
            .id_salt("steps")
            .horizontal_scroll_offset(self.steps_scroll)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.set_min_width(width);
                    self.row_of_steps(ui, ch);
                });
            });
        let offset = scrolled.state.clamped_offset().x;
        if (offset - self.steps_scroll).abs() > 0.01 {
            self.steps_scroll = offset;
            ui.ctx().request_repaint(); // for the rows above, drawn already
        }
    }

    fn row_of_steps(&mut self, ui: &mut egui::Ui, ch: usize) {
        let length = self.song.channels[ch].length;
        let part = self.current_part().map(|part| self.song.sequence.parts[part]);
        let waiting = part.is_some_and(|part| !part.has(self.song.channels[ch].id));
        let playing = self.song.playing && !waiting;
        let playhead = playing.then(|| self.shared.step.load(Ordering::Relaxed) % length);
        let audible = self.song.audible(ch);
        let color = self.color(ch);
        ui.spacing_mut().item_spacing.x = GAP;
        ui.add_space(EDGE);
        let width = self.step_width;
        for i in 0..length {
            ui.add_space(gap_before(i));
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
                    let step = &mut self.song.channels[ch].steps[target];
                    // Selected steps without a note stay as they are.
                    if step.on {
                        step.degree = (step.degree + moved as i32).clamp(-MAX_DEGREE, MAX_DEGREE);
                    }
                }
            }
            let mut edit = None;
            Popup::menu(&response)
                .open_memory(toggle_list)
                .show(|ui| edit = self.step_menu(ui, ch, single));
            self.apply(ch, single, edit);
            let picked = self.song.channels[ch].steps[i];

            let fill = match (picked.on, audible) {
                (true, true) => color,
                (true, false) => color.gamma_multiply(0.45),
                _ => Color32::from_gray(if (i / 4) % 2 == 0 { 55 } else { 42 }),
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 4.0, fill);
            if self.song.channels[ch].joined(i) {
                // A bridge to the next step; the next step is drawn over its far end.
                // Only a stub on the last step, where the join goes back to the first.
                let reach = if i + 1 < length { GAP + gap_before(i + 1) + 4.0 } else { 6.0 };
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
    }

    fn effects_button(&mut self, ui: &mut egui::Ui) {
        let channels = &self.song.channels[..self.song.count];
        let any = channels.iter().map(|c| &c.effects).chain([&self.song.keyboard.effects]);
        let on = any.filter(|effects| effects.count_on() > 0).count() > 0;
        let hover = "Distortion, wah, chorus, delay and reverb, for each channel and the keyboard";
        let button = window_button(ui, "Effects", on.then_some(EFFECTS_COLOR));
        self.show_effects ^= button.on_hover_text(hover).clicked();
    }

    fn sequencer_button(&mut self, ui: &mut egui::Ui) {
        let on = self.song.sequence.is_active();
        let button = window_button(ui, "Sequencer", on.then_some(SEQUENCER_COLOR));
        let hover = "Play channels one after another, each part as many times as you like";
        self.show_sequencer ^= button.on_hover_text(hover).clicked();
    }

    /// The part of the sequence that is playing now, if any.
    fn current_part(&self) -> Option<usize> {
        let part = self.shared.part.load(Ordering::Relaxed);
        let sequence = &self.song.sequence;
        (self.song.playing && sequence.is_active() && part < sequence.count).then_some(part)
    }

    /// How long the sequence takes, as minutes and seconds.
    fn sequence_time(&self) -> String {
        let seconds = (self.song.sequence_steps() as f32 * 15.0 / self.song.bpm).round() as u32;
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }

    /// The sequencer in a window of its own.
    fn sequencer_window(&mut self, ctx: &egui::Context) {
        if self.show_sequencer {
            let size = [720.0, 460.0];
            let open = own_window(ctx, "Oscilator sequencer", size, |ui| self.sequencer(ui));
            self.show_sequencer = open;
        }
    }

    fn sequencer(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            play_button(ui, &mut self.song.playing);
            ui.separator();
            let time = self.sequence_time();
            let sequence = &mut self.song.sequence;
            ui.checkbox(&mut sequence.on, "Use the sequence")
                .on_hover_text("When off, all channels play together");
            ui.checkbox(&mut sequence.repeat, "Start over at the end");
            if sequence.count > 0 {
                ui.separator();
                ui.label(format!("Total {time}"));
            }
        });
        ui.weak(
            "Parts play from top to bottom. Click the channels that play in each part; \
             several can play together.",
        );
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let count = self.song.sequence.count;
            let mut removed = None;
            let mut swapped = None;
            for i in 0..count {
                ui.push_id(i, |ui| self.part(ui, i, &mut removed, &mut swapped));
            }
            if let Some(i) = swapped {
                self.song.sequence.parts.swap(i, i + 1);
            }
            if let Some(i) = removed {
                self.song.sequence.remove(i);
            }
            let add = ui
                .add_enabled(count < MAX_PARTS, egui::Button::new("+ Add part"))
                .on_disabled_hover_text(format!("{MAX_PARTS} parts is the most"));
            if add.clicked() {
                // Each new part starts with the next channel, so that it isn't silent.
                let id = self.song.channels[count % self.song.count].id;
                self.song.sequence.add(Part { channels: 1 << id, repeats: 1 });
                self.song.sequence.on |= count == 0;
            }
        });
    }

    /// One part of the sequence. `swapped` is the first of two parts to trade places.
    fn part(
        &mut self,
        ui: &mut egui::Ui,
        i: usize,
        removed: &mut Option<usize>,
        swapped: &mut Option<usize>,
    ) {
        let playing = self.current_part() == Some(i);
        let count = self.song.sequence.count;
        let steps = self.song.repeat_steps(&self.song.sequence.parts[i]);
        let mut group = egui::Frame::group(ui.style());
        if playing {
            group = group.fill(SEQUENCER_COLOR.gamma_multiply(0.15));
        }
        group.show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.strong(format!("Part {}", i + 1));
                ui.separator();
                let part = &mut self.song.sequence.parts[i];
                ui.label("Repeats");
                ui.add(egui::DragValue::new(&mut part.repeats).range(1..=64).speed(0.1))
                    .on_hover_text("How many times this part plays before the next one");
                ui.weak(format!("× {steps} steps"));
                if playing {
                    let step = self.shared.step.load(Ordering::Relaxed);
                    let now = (step / steps + 1).min(part.repeats as usize);
                    let text = format!("Playing {now} of {}", part.repeats);
                    ui.colored_label(SEQUENCER_COLOR, text);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Remove").clicked() {
                        *removed = Some(i);
                    }
                    let down = ui.add_enabled(i + 1 < count, egui::Button::new("⬇"));
                    if down.on_hover_text("Play later").clicked() {
                        *swapped = Some(i);
                    }
                    let up = ui.add_enabled(i > 0, egui::Button::new("⬆"));
                    if up.on_hover_text("Play earlier").clicked() {
                        *swapped = Some(i - 1);
                    }
                });
            });
            ui.horizontal_wrapped(|ui| {
                for ch in 0..self.song.count {
                    let c = &self.song.channels[ch];
                    let off = if c.on { "" } else { " (off)" };
                    let text = format!("{} {}{off}", ch + 1, preset_name(&c.sound));
                    let picked = self.song.sequence.parts[i].has(c.id);
                    if choice(ui, text, self.color(ch), picked).clicked() {
                        self.song.sequence.parts[i].channels ^= 1 << c.id;
                    }
                }
                if self.song.sequence.parts[i].channels == 0 {
                    ui.weak("a pause");
                }
            });
        });
    }

    /// The effects in a window of their own.
    fn effects_window(&mut self, ctx: &egui::Context) {
        if self.show_effects {
            let size = [960.0, 330.0];
            self.show_effects = own_window(ctx, "Oscilator effects", size, |ui| self.effects(ui));
        }
    }

    fn effects(&mut self, ui: &mut egui::Ui) {
        let channels = &self.song.channels[..self.song.count];
        let mut index = self.effects_for.map(|id| channels.iter().position(|c| c.id == id));
        if index == Some(None) {
            // That channel was removed.
            self.effects_for = Some(channels[0].id);
            index = Some(Some(0));
        }
        // Each choice shows how many effects are on, if any.
        let named = |name: String, effects: &Effects| match effects.count_on() {
            0 => name,
            on => format!("{name} ({on})"),
        };
        let mut choices: Vec<_> = (0..self.song.count)
            .map(|ch| {
                let c = &self.song.channels[ch];
                let name = format!("{} {}", ch + 1, preset_name(&c.sound));
                (named(name, &c.effects), self.color(ch), Some(c.id))
            })
            .collect();
        let keyboard = named("Piano keyboard".into(), &self.song.keyboard.effects);
        choices.push((keyboard, KEYBOARD_COLOR, None));
        ui.horizontal_wrapped(|ui| {
            ui.label("Effects for");
            for (text, color, pick) in choices {
                let picked = self.effects_for == pick;
                if choice(ui, text, color, picked).clicked() {
                    self.effects_for = pick;
                }
            }
        });
        ui.separator();
        let effects = match index {
            Some(Some(ch)) => &mut self.song.channels[ch].effects,
            _ => &mut self.song.keyboard.effects,
        };
        pedals(ui, effects);
    }

    fn press(&mut self, key: usize) {
        if self.playing.hold {
            self.playing.latched ^= 1 << key;
            if self.playing.latched & (1 << key) == 0 {
                return;
            }
        }
        let strikes = &mut self.song.keyboard.strikes[key];
        *strikes = strikes.wrapping_add(1);
    }

    fn keyboard(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.toggle_value(&mut self.show_keyboard, RichText::new("Keyboard").strong())
                .on_hover_text("Show or hide the piano keyboard");
            if self.show_keyboard {
                let keyboard = &mut self.song.keyboard;
                ui.separator();
                instrument(ui, &mut keyboard.sound);
                ui.separator();
                ui.label("Volume");
                percent(ui, &mut keyboard.volume, 0.0..=1.0);
            }
        });
        if !self.show_keyboard {
            self.playing.latched = 0;
            self.playing.mouse = None;
            self.song.keyboard.held = 0;
            ui.add_space(4.0);
            return;
        }
        ui.horizontal(|ui| {
            let keyboard = &mut self.song.keyboard;
            ui.label("Octave");
            let mut octave = keyboard.lowest;
            if ui.add_enabled(octave > 24, egui::Button::new("−")).clicked() {
                octave -= 12;
            }
            let name = |midi| note_name(midi_to_freq(midi as f32));
            ui.strong(format!("{} to {}", name(octave), name(octave + KEYS as i32 - 1)));
            if ui.add_enabled(octave < 84, egui::Button::new("+")).clicked() {
                octave += 12;
            }
            if octave != keyboard.lowest {
                keyboard.lowest = octave;
                self.playing.latched = 0;
            }
            ui.separator();
            let hold = ui.toggle_value(&mut self.playing.hold, "Hold notes");
            if hold.on_hover_text("Notes sound until you press their key again").changed() {
                self.playing.latched = 0;
            }
            ui.separator();
            ui.weak(
                "Play with the mouse, or with the letters shown on the keys \
                 (Shift = an octave higher)",
            );
        });
        ui.collapsing("Sound settings", |ui| {
            sound_settings(ui, &mut self.song.keyboard.sound, false);
        });
        self.piano(ui);
        ui.add_space(4.0);
    }

    fn piano(&mut self, ui: &mut egui::Ui) {
        let size = egui::vec2(ui.available_width().min(1000.0), 96.0);
        let (piano, response) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());
        let white = (0..KEYS).filter(|key| !is_black(*key));
        let black = (0..KEYS).filter(|key| is_black(*key));
        // Drawn from back to front: black keys lie on top of the white ones.
        let keys: [usize; KEYS] = {
            let mut keys = white.chain(black);
            std::array::from_fn(|_| keys.next().unwrap())
        };
        let down = response.is_pointer_button_down_on();
        // A click can begin and end within one frame, and must still play.
        let mouse = (down || response.clicked())
            .then(|| response.interact_pointer_pos())
            .flatten()
            .and_then(|pos| keys.into_iter().rfind(|key| key_rect(piano, *key).contains(pos)));
        if mouse != self.playing.mouse {
            self.playing.mouse = mouse;
            if let Some(key) = mouse {
                self.press(key);
            }
        }
        if mouse.is_some() && !down {
            ui.ctx().request_repaint(); // to let go of the key
        }
        let held = if self.playing.hold {
            self.playing.latched
        } else {
            self.playing.typed | mouse.map_or(0, |key| 1 << key)
        };
        self.song.keyboard.held = held;

        let keyboard = &self.song.keyboard;
        let painter = ui.painter();
        for key in keys {
            let rect = key_rect(piano, key);
            let black = is_black(key);
            let (fill, text) = match (keyboard.is_held(key), black) {
                (true, _) => (KEYBOARD_COLOR, Color32::BLACK),
                (false, true) => (Color32::from_gray(25), Color32::LIGHT_GRAY),
                (false, false) => (Color32::from_gray(225), Color32::from_gray(60)),
            };
            painter.rect_filled(rect, 3.0, fill);
            let edge = egui::Stroke::new(1.0, Color32::from_gray(90));
            painter.rect_stroke(rect, 3.0, edge, egui::StrokeKind::Inside);
            let write = |up: f32, text: &str, color| {
                let pos = rect.center_bottom() - egui::vec2(0.0, up);
                let font = egui::FontId::proportional(12.0);
                painter.text(pos, egui::Align2::CENTER_CENTER, text, font, color);
            };
            if !black {
                write(10.0, &note_name(keyboard.freq(key)), text);
            }
            if let Some(letter) = PIANO_KEYS.get(key) {
                let letter = match letter {
                    egui::Key::Quote => "'", // egui has only a name for it
                    _ => letter.symbol_or_name(),
                };
                write(if black { 10.0 } else { 26.0 }, letter, text);
            }
            let midi = keyboard.lowest + key as i32;
            if self.song.snap && SCALES[self.song.scale].contains(self.song.root as i32, midi) {
                let dot = rect.center_top() + egui::vec2(0.0, if black { 8.0 } else { 52.0 });
                painter.circle_filled(dot, 3.0, Color32::from_rgb(60, 170, 90));
            }
        }
        response.on_hover_text_at_pointer("Green dots mark the notes of the chosen key");
    }

    fn shortcuts(&mut self, ui: &egui::Ui) {
        use egui::Key;
        let typing = ui.ctx().text_edit_focused();
        // In another window, letting go of a key would go unnoticed.
        if typing || !self.show_keyboard || !ui.input(|input| input.focused) {
            self.playing.typed = 0;
        }
        // While a number is being typed into a field, the keys belong to that field.
        if typing {
            return;
        }
        // An open menu uses Esc to close itself.
        if !Popup::is_any_open(ui.ctx()) && ui.input(|input| input.key_pressed(Key::Escape)) {
            self.selection.clear();
        }
        ui.input_mut(|input| {
            // Handled keys are removed, so Space doesn't also press a focused button.
            input.events.retain(|event| {
                let egui::Event::Key { key, physical_key, pressed, repeat, modifiers } = event
                else {
                    return true;
                };
                // By position, so that it is a piano on every keyboard layout.
                let place = physical_key.unwrap_or(*key);
                let piano = PIANO_KEYS.iter().position(|k| *k == place);
                if !pressed {
                    if let Some(note) = piano {
                        // Shift may have changed since the key was pressed.
                        self.playing.typed &= !(1 << note | 1 << (note + 12));
                    }
                    return true;
                }
                if modifiers.ctrl || modifiers.alt || modifiers.command {
                    return true;
                }
                if let Some(note) = piano
                    && self.show_keyboard
                {
                    let note = if modifiers.shift { note + 12 } else { note };
                    if !repeat && note < KEYS {
                        self.playing.typed |= 1 << note;
                        self.press(note);
                    }
                    return false;
                }
                if modifiers.any() {
                    return true;
                }
                let toggled = if *key == Key::Space {
                    &mut self.song.playing
                } else if let Some(ch) =
                    NUMBERS.iter().take(self.song.count).position(|k| k == key)
                {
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

/// Shows a separate window. Returns false when it is being closed.
fn own_window(
    ctx: &egui::Context,
    title: &str,
    size: [f32; 2],
    mut add: impl FnMut(&mut egui::Ui),
) -> bool {
    let window = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size([420.0, 250.0]);
    let mut open = true;
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(title), window, |ui, class| {
        open &= !ui.input(|input| input.viewport().close_requested());
        if class == egui::ViewportClass::EmbeddedWindow {
            add(ui); // where there are no separate windows, as in the tests
        } else {
            egui::CentralPanel::default().show(ui, |ui| add(ui));
        }
    });
    open
}

/// A big button that opens a window; `lit` is its color while something in there is on.
fn window_button(ui: &mut egui::Ui, text: &str, lit: Option<Color32>) -> egui::Response {
    let color = if lit.is_some() { Color32::BLACK } else { Color32::WHITE };
    let text = RichText::new(text).size(18.0).color(color);
    let mut button = egui::Button::new(text).min_size(egui::vec2(120.0, 30.0));
    if let Some(fill) = lit {
        button = button.fill(fill);
    }
    ui.add(button)
}

fn play_button(ui: &mut egui::Ui, playing: &mut bool) -> egui::Response {
    let (label, color) = if *playing {
        ("⏹ Stop", Color32::from_rgb(170, 60, 60))
    } else {
        ("▶ Play", Color32::from_rgb(45, 125, 75))
    };
    let text = RichText::new(label).size(18.0).color(Color32::WHITE);
    let button = ui.add(egui::Button::new(text).fill(color).min_size(egui::vec2(110.0, 34.0)));
    *playing ^= button.clicked();
    button
}

/// A button in a channel's color, filled when picked.
fn choice(ui: &mut egui::Ui, text: String, color: Color32, picked: bool) -> egui::Response {
    let text = RichText::new(text).color(if picked { Color32::BLACK } else { color });
    let mut button = egui::Button::new(text);
    if picked {
        button = button.fill(color);
    }
    ui.add(button)
}

/// Instrument list and waveform buttons.
fn instrument(ui: &mut egui::Ui, sound: &mut Sound) {
    egui::ComboBox::from_id_salt("instrument")
        .width(120.0)
        .height(400.0)
        .selected_text(preset_name(sound))
        .show_ui(ui, |ui| {
            for (name, preset) in PRESETS {
                ui.selectable_value(sound, preset, name);
            }
        });
    for (waveform, name) in Waveform::ALL {
        ui.selectable_value(&mut sound.waveform, waveform, name);
    }
}

/// The effects side by side, like guitar pedals, in the order the sound goes through them.
fn pedals(ui: &mut egui::Ui, fx: &mut Effects) {
    let layout = egui::Layout::left_to_right(egui::Align::TOP).with_main_wrap(true);
    ui.with_layout(layout, |ui| {
        let d = &mut fx.distortion;
        pedal(ui, "Distortion", &mut d.on, |ui| {
            ui.label("Type");
            egui::ComboBox::from_id_salt("distortion type")
                .width(100.0)
                .selected_text(d.kind.name())
                .show_ui(ui, |ui| {
                    for (kind, name) in Drive::ALL {
                        ui.selectable_value(&mut d.kind, kind, name);
                    }
                });
            ui.end_row();
            setting(ui, "Drive", "How hard the sound is pushed", |ui| {
                percent(ui, &mut d.drive, 0.0..=1.0)
            });
            setting(ui, "Tone", "Dark to bright", |ui| percent(ui, &mut d.tone, 0.0..=1.0));
            setting(ui, "Mix", "How much of the distorted sound is heard", |ui| {
                percent(ui, &mut d.mix, 0.0..=1.0)
            });
        });
        let w = &mut fx.wah;
        pedal(ui, "Wah", &mut w.on, |ui| {
            ui.label("Pedal");
            ui.horizontal(|ui| {
                ui.selectable_value(&mut w.touch, false, "Auto")
                    .on_hover_text("Sweeps up and down by itself");
                ui.selectable_value(&mut w.touch, true, "Touch")
                    .on_hover_text("Opens up the louder you play");
            });
            ui.end_row();
            ui.label("Speed");
            let speed = Slider::new(&mut w.speed, 0.2..=8.0)
                .logarithmic(true)
                .max_decimals(1)
                .suffix(" Hz");
            ui.add_enabled(!w.touch, speed).on_hover_text("Sweeps per second");
            ui.end_row();
            setting(ui, "Mix", "How much of the wah is heard", |ui| {
                percent(ui, &mut w.mix, 0.0..=1.0)
            });
        });
        let c = &mut fx.chorus;
        pedal(ui, "Chorus", &mut c.on, |ui| {
            setting(ui, "Depth", "How much the copy wobbles", |ui| {
                percent(ui, &mut c.depth, 0.0..=1.0)
            });
            setting(ui, "Mix", "How loud the copy is", |ui| percent(ui, &mut c.mix, 0.0..=1.0));
        });
        let d = &mut fx.delay;
        pedal(ui, "Delay", &mut d.on, |ui| {
            ui.label("Time").on_hover_text("Time between echoes, in time with the tempo");
            let current = DELAY_TIMES.iter().find(|(_, steps)| *steps == d.steps);
            egui::ComboBox::from_id_salt("delay time")
                .width(100.0)
                .selected_text(current.map_or("", |(name, _)| name))
                .show_ui(ui, |ui| {
                    for (name, steps) in DELAY_TIMES {
                        ui.selectable_value(&mut d.steps, steps, name);
                    }
                });
            ui.end_row();
            setting(ui, "Repeats", "How much of each echo comes back again", |ui| {
                percent(ui, &mut d.feedback, 0.0..=0.9)
            });
            setting(ui, "Mix", "How loud the echoes are", |ui| {
                percent(ui, &mut d.mix, 0.0..=1.0)
            });
        });
        let r = &mut fx.reverb;
        pedal(ui, "Reverb", &mut r.on, |ui| {
            setting(ui, "Size", "Small room to large hall", |ui| {
                percent(ui, &mut r.size, 0.0..=1.0)
            });
            setting(ui, "Mix", "How loud the room is", |ui| percent(ui, &mut r.mix, 0.0..=1.0));
        });
    });
}

/// One effect: a button that turns it on and off, with its settings below.
fn pedal(ui: &mut egui::Ui, name: &str, on: &mut bool, settings: impl FnOnce(&mut egui::Ui)) {
    let fill = if *on { EFFECTS_COLOR.gamma_multiply(0.15) } else { ui.visuals().faint_bg_color };
    egui::Frame::group(ui.style()).fill(fill).show(ui, |ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().slider_width = 90.0;
            let color = if *on { Color32::BLACK } else { Color32::LIGHT_GRAY };
            let text = RichText::new(name).strong().size(16.0).color(color);
            let mut button = egui::Button::new(text).min_size(egui::vec2(170.0, 28.0));
            if *on {
                button = button.fill(EFFECTS_COLOR);
            }
            if ui.add(button).on_hover_text("Turn on or off").clicked() {
                *on = !*on;
            }
            egui::Grid::new(name).num_columns(2).show(ui, settings);
        });
    });
}

/// A labelled row of a pedal's settings.
fn setting(ui: &mut egui::Ui, label: &str, hover: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(label).on_hover_text(hover);
    add(ui);
    ui.end_row();
}

/// `steps`: whether notes are played by steps, which gives them a length.
fn sound_settings(ui: &mut egui::Ui, s: &mut Sound, steps: bool) {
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
        if steps {
            ui.label("Length").on_hover_text("Note length within its step");
            percent(ui, &mut s.length, 0.05..=1.0);
        }
    });
}

fn is_black(key: usize) -> bool {
    matches!(key % 12, 1 | 3 | 6 | 8 | 10)
}

/// Where a piano key is drawn. Black keys lie on top of the white ones.
fn key_rect(piano: egui::Rect, key: usize) -> egui::Rect {
    let whites = |keys: usize| (0..keys).filter(|k| !is_black(*k)).count() as f32;
    let width = piano.width() / whites(KEYS);
    let left = piano.left() + whites(key) * width;
    if is_black(key) {
        let size = egui::vec2(width * 0.6, piano.height() * 0.6);
        // The last key is black: cut off at the edge, as on a piano that ends on A#.
        egui::Rect::from_min_size(egui::pos2(left - size.x / 2.0, piano.top()), size)
            .intersect(piano)
    } else {
        egui::Rect::from_min_size(egui::pos2(left, piano.top()), egui::vec2(width, piano.height()))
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

/// Space between steps; beats and bars get a little more.
const GAP: f32 = 4.0;
const BEAT_GAP: f32 = 6.0;
const BAR_GAP: f32 = 16.0;
/// Space at both ends of a row, so that the outline of a selected step isn't cut off.
const EDGE: f32 = 2.0;
/// How thick the scroll bar below the steps is.
const SCROLL_BAR: f32 = 8.0;

/// The extra space before step `i` of a pattern.
fn gap_before(i: usize) -> f32 {
    match i {
        0 => 0.0,
        _ if i.is_multiple_of(STEPS) => BAR_GAP,
        _ if i.is_multiple_of(4) => BEAT_GAP,
        _ => 0.0,
    }
}

/// The step width at which one bar fills `available` points.
fn step_width(available: f32) -> f32 {
    // One point is left over, so that rounding never makes a single bar scroll.
    let rest = row_width(STEPS, 0.0) + 1.0;
    ((available - rest) / STEPS as f32).clamp(36.0, 70.0)
}

/// How wide a pattern of `length` steps is drawn.
fn row_width(length: usize, step: f32) -> f32 {
    let gaps: f32 = (0..length).map(gap_before).sum();
    length as f32 * step + length.saturating_sub(1) as f32 * GAP + gaps + 2.0 * EDGE
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if self.shared.finished.load(Ordering::Relaxed) {
            self.song.playing = false; // the sequence has reached its end
        }
        self.shortcuts(ui);
        egui::Panel::top("transport").show(ui, |ui| self.transport(ui, frame));
        egui::Panel::bottom("keyboard").show(ui, |ui| self.keyboard(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                let mut removed = None;
                // A bar of steps fits the window.
                let group = egui::Frame::group(ui.style());
                let inside = ui.available_width() - group.total_margin().sum().x;
                self.step_width = step_width(inside);
                for ch in 0..self.song.count {
                    ui.push_id(self.song.channels[ch].id, |ui| {
                        group.show(ui, |ui| {
                            ui.set_min_width(inside);
                            if self.channel(ui, ch) {
                                removed = Some(ch);
                            }
                        });
                    });
                }
                if let Some(ch) = removed {
                    self.remove_channel(ch);
                }
                let room = self.song.count < MAX_CHANNELS;
                let add = ui
                    .add_enabled(room, egui::Button::new("+ Add channel"))
                    .on_disabled_hover_text(format!("{MAX_CHANNELS} channels is the most"));
                if std::mem::take(&mut self.channel_added) {
                    add.scroll_to_me(None);
                }
                if add.clicked() {
                    self.song.add_channel();
                    self.channel_added = true;
                }
            });
        });

        self.effects_window(&ui.ctx().clone());
        self.sequencer_window(&ui.ctx().clone());
        *self.shared.song.lock().unwrap() = self.song;
        // While playing, repaint for the playhead; otherwise now and then, for device errors.
        let refresh = match (self.song.playing, &self.recorder) {
            (true, _) => 16,
            (false, Some(_)) => 200, // for the recording time
            (false, None) => 500,
        };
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
        /// The visible part of every filled rectangle.
        rects: Vec<egui::Rect>,
        time: f64,
        focused: bool,
    }

    impl Gui {
        fn new() -> Self {
            let mut gui = Gui {
                app: App::new(),
                ctx: egui::Context::default(),
                texts: Vec::new(),
                rects: Vec::new(),
                time: 0.0,
                focused: true,
            };
            gui.settle();
            gui
        }

        fn frame(&mut self, events: Vec<Event>) {
            self.time += 0.05;
            let screen = egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(1000.0, 1100.0));
            let input = egui::RawInput {
                screen_rect: Some(screen),
                time: Some(self.time),
                events,
                focused: self.focused,
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let output = self.ctx.run_ui(input, |ui| self.app.ui(ui, &mut frame));
            self.texts.clear();
            self.rects.clear();
            for clipped in &output.shapes {
                if let Shape::Rect(r) = &clipped.shape {
                    self.rects.push(r.rect.intersect(clipped.clip_rect));
                }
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

    fn key_event(key: egui::Key, pressed: bool) -> Event {
        key_with(key, None, pressed, false)
    }

    fn key_with(
        key: egui::Key,
        physical_key: Option<egui::Key>,
        pressed: bool,
        repeat: bool,
    ) -> Event {
        Event::Key { key, physical_key, pressed, repeat, modifiers: egui::Modifiers::NONE }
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
        let bass = gui.app.song.channels[0];
        let joined: Vec<_> = (0..MAX_STEPS).filter(|i| bass.joined(*i)).collect();
        assert_eq!(joined, [6, 7, 8, 9]);

        gui.click_at(from, PointerButton::Secondary);
        assert!(gui.app.song.channels[0].steps[6..=10].iter().all(|s| !s.on));
        gui.click("Deselect");
        assert_eq!(gui.app.selection.count(0), 0);
    }

    #[test]
    fn dragging_a_selection_moves_only_its_notes() {
        const PRIMARY: PointerButton = PointerButton::Primary;
        let modifiers = egui::Modifiers::NONE;
        let mut gui = Gui::new();
        // The bass has notes on steps 7 (D2), 9 and 12 (E2). Without 9, those between are empty.
        let (from, to) = (gui.find("D2"), gui.find("E2"));
        gui.click_with(from, PRIMARY, egui::Modifiers::COMMAND);
        gui.click_with(to, PRIMARY, egui::Modifiers::SHIFT);
        gui.app.song.channels[0].steps[8].on = false;
        let before = gui.app.song.channels[0].steps;
        gui.frame(vec![Event::PointerMoved(from)]);
        let button =
            |pos, pressed| Event::PointerButton { pos, button: PRIMARY, pressed, modifiers };
        gui.frame(vec![button(from, true)]);
        let up = from - egui::vec2(0.0, 25.0);
        gui.frame(vec![Event::PointerMoved(up)]);
        gui.frame(vec![button(up, false)]);
        let after = gui.app.song.channels[0].steps;
        let moved = after[6].degree - before[6].degree;
        assert!(moved > 0);
        assert_eq!(after[11].degree - before[11].degree, moved);
        assert!(after[7..11] == before[7..11], "empty steps don't change");
    }

    #[test]
    fn holding_a_key_toggles_once() {
        let mut gui = Gui::new();
        for (key, repeats) in [(egui::Key::Space, 4), (egui::Key::Num2, 2)] {
            for i in 0..=repeats {
                gui.frame(vec![key_with(key, None, true, i > 0)]);
            }
        }
        assert!(gui.app.song.playing);
        assert!(!gui.app.song.channels[1].on);
        gui.frame(vec![key_event(egui::Key::Num3, true)]);
        assert!(!gui.app.song.channels[2].on, "there is no channel 3");
    }

    #[test]
    fn channels_can_be_added_and_removed() {
        let mut gui = Gui::new();
        assert!(gui.shows("2 ON") && !gui.shows("3 ON"));
        gui.click("+ Add channel");
        assert!(gui.shows("3 ON") && gui.shows("Trumpet"));
        assert!(gui.app.song.channels[2].steps.iter().all(|s| !s.on), "starts empty");
        let steps = std::array::from_fn(|i| i < STEPS);
        gui.app.selection = Selection { channel: 2, steps, anchor: 0 };

        gui.click("Remove…"); // the first one on screen
        gui.click("Remove channel 1");
        assert_eq!(gui.app.song.count, 2);
        assert!(gui.shows("Guitar") && gui.shows("Trumpet") && !gui.shows("Bass guitar"));
        assert_eq!(gui.app.selection.count(1), STEPS, "the selection follows its channel");

        for _ in 0..20 {
            gui.app.song.add_channel();
        }
        gui.settle();
        assert_eq!(gui.app.song.count, MAX_CHANNELS);
    }

    #[test]
    fn piano_plays_with_the_mouse_and_the_computer_keys() {
        let mut gui = Gui::new();
        let held = |gui: &Gui| gui.app.song.keyboard.held;
        let strikes = |gui: &Gui| gui.app.song.keyboard.strikes;

        // F4 and A4 appear only on the piano: F is outside the scale, and no step plays A4.
        let f4 = gui.find("F4");
        assert!(gui.shows("'") && !gui.shows("Quote"));
        gui.click("F4");
        assert_eq!((strikes(&gui)[17], held(&gui)), (1, 0));
        // Pressed and released within a single frame.
        let button = |pressed| Event::PointerButton {
            pos: f4,
            button: PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        gui.frame(vec![button(true), button(false)]);
        gui.settle();
        assert_eq!((strikes(&gui)[17], held(&gui)), (2, 0));

        // A chord; Y (G#) is the key between T and U wherever the layout puts the letter.
        let y = key_with(egui::Key::Z, Some(egui::Key::Y), true, false);
        gui.frame(vec![key_event(egui::Key::A, true), y]);
        assert_eq!(held(&gui), 1 | 1 << 8);
        gui.frame(vec![key_event(egui::Key::A, false)]);
        assert_eq!(held(&gui), 1 << 8);
        // With Shift an octave higher; letting go of Shift first must not leave it stuck.
        let shifted = Event::Key {
            key: egui::Key::H,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        };
        gui.frame(vec![shifted]);
        assert_eq!(held(&gui), 1 << 8 | 1 << 21);
        gui.frame(vec![key_event(egui::Key::H, false)]);
        assert_eq!(held(&gui), 1 << 8);
        // The keys right of L continue the upper octave: E, F, F# and G.
        let right = {
            use egui::Key::*;
            [Semicolon, Quote, CloseBracket, Backslash]
        };
        gui.frame(right.iter().map(|key| key_event(*key, true)).collect());
        assert_eq!(held(&gui), 1 << 8 | 0b1111 << 16);
        gui.frame(right.iter().map(|key| key_event(*key, false)).collect());
        assert_eq!(held(&gui), 1 << 8);
        gui.focused = false;
        gui.settle();
        assert_eq!(held(&gui), 0, "no note gets stuck when the window loses focus");
        gui.focused = true;

        gui.click("Hold notes");
        gui.click("F4");
        gui.click("A4");
        assert_eq!(held(&gui), 1 << 17 | 1 << 21);
        gui.click("F4");
        assert_eq!(held(&gui), 1 << 21);
        gui.click("Hold notes");
        assert_eq!(held(&gui), 0);
    }

    #[test]
    fn a_recording_is_kept_until_saved_or_discarded() {
        let mut gui = Gui::new();
        gui.click("● Record");
        assert!(gui.app.recorder.is_none(), "disabled without a sound card");
        gui.app.shared.tap.sample_rate.store(48000, Ordering::Relaxed);
        gui.settle();
        gui.click("● Record");
        for _ in 0..100 {
            gui.app.shared.tap.push(0.5);
        }
        gui.app.stop_recording(); // the button would also open the file window
        gui.settle();
        assert!(gui.shows("Save recording…") && !gui.shows("● Record"));
        let take = gui.app.take.clone().unwrap();
        assert_eq!(take.samples, [16384; 100]);

        let path = std::env::temp_dir().join(format!("oscilator_take_{}.wav", std::process::id()));
        take.save(&path).unwrap();
        let size = std::fs::metadata(&path).unwrap().len();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(size, 44 + 200);
        gui.settle();
        assert!(gui.shows("● Record"));

        gui.click("● Record");
        gui.app.stop_recording();
        gui.settle();
        gui.click("Discard");
        assert!(gui.app.take.is_none() && gui.shows("● Record"));
    }

    #[test]
    fn piano_has_its_own_sound_and_can_be_hidden() {
        let mut gui = Gui::new();
        gui.click("Electric piano");
        gui.click("Trumpet");
        assert_eq!(preset_name(&gui.app.song.keyboard.sound), "Trumpet");
        assert_eq!(preset_name(&gui.app.song.channels[0].sound), "Bass guitar");
        gui.click("Keyboard");
        assert!(!gui.shows("Hold notes"));
        gui.frame(vec![key_event(egui::Key::A, true)]);
        assert_eq!(gui.app.song.keyboard.strikes, [0; KEYS]);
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
        gui.click("+ Add channel");
        gui.click("💾 Export WAV…");
        gui.click("3: Trumpet");
        gui.click("1: Bass guitar"); // still open after the first tick
        let ticked = |gui: &Gui| gui.app.export_channels.map(|c| c[..4].to_vec());
        assert_eq!(ticked(&gui), Some(vec![false, true, false, false]));
        gui.app.remove_channel(0);
        assert_eq!(ticked(&gui), Some(vec![true, false, false, false]), "ticks follow channels");
        gui.settle();
        gui.click("All");
        assert_eq!(ticked(&gui), Some(vec![true, true, false, false]));
        gui.click("Same as playing");
        assert_eq!(gui.app.export_channels, None);
        assert!(gui.shows("Save as…"));
    }

    #[test]
    fn each_channel_has_its_own_effects_in_a_window() {
        let mut gui = Gui::new();
        assert!(!gui.shows("Reverb"));
        gui.click("Effects");
        gui.click("Reverb");
        assert!(gui.app.song.channels[0].effects.reverb.on, "the first channel to begin with");
        assert!(gui.shows("1 Bass guitar (1)"));
        gui.click("2 Guitar");
        gui.click("Delay");
        let channels = gui.app.song.channels;
        assert!(channels[1].effects.delay.on && !channels[1].effects.reverb.on);
        assert!(!channels[0].effects.delay.on);
        gui.click("Piano keyboard");
        gui.click("Distortion");
        gui.click("Overdrive");
        gui.click("Fuzz");
        let keyboard = gui.app.song.keyboard.effects;
        assert!(keyboard.distortion.on && keyboard.distortion.kind == Drive::Fuzz);
        assert_eq!(channels[0].effects.distortion.kind, Drive::Overdrive);

        // The window follows its channel when another is removed.
        gui.click("2 Guitar (1)");
        gui.app.remove_channel(0);
        gui.settle();
        assert!(gui.shows("1 Guitar (1)") && gui.app.song.channels[0].effects.delay.on);
    }

    #[test]
    fn a_sequence_is_put_together_in_its_window() {
        let mut gui = Gui::new();
        assert!(!gui.shows("+ Add part"), "the window opens only when asked for");
        gui.click("Sequencer");
        assert!(!gui.app.song.sequence.is_active(), "opening it changes nothing yet");
        gui.click("+ Add part");
        gui.click("+ Add part");
        let parts = |gui: &Gui| {
            let sequence = gui.app.song.sequence;
            sequence.parts[..sequence.count].iter().map(|p| p.channels).collect::<Vec<_>>()
        };
        assert!(gui.app.song.sequence.is_active());
        assert_eq!(parts(&gui), [0b01, 0b10]);
        gui.click("2 Guitar"); // in the first part
        assert_eq!(parts(&gui), [0b11, 0b10]);
        gui.click("⬇");
        assert_eq!(parts(&gui), [0b10, 0b11]);
        gui.app.song.sequence.parts[1].repeats = 3;

        gui.app.song.playing = true;
        gui.app.shared.part.store(1, Ordering::Relaxed);
        gui.app.shared.step.store(20, Ordering::Relaxed);
        gui.settle();
        assert!(gui.shows("Playing 2 of 3"));
        gui.app.shared.finished.store(true, Ordering::Relaxed);
        gui.settle();
        assert!(!gui.app.song.playing, "stops at the end");

        gui.click("Remove");
        assert_eq!(parts(&gui), [0b11]);
        gui.click("1 Bass guitar");
        gui.click("2 Guitar");
        assert!(gui.shows("a pause"));
        gui.app.show_sequencer = false;
        gui.settle();
        assert!(!gui.shows("a pause") && gui.app.song.sequence.is_active(), "goes on");
        gui.app.show_sequencer = true;
        gui.settle();
        gui.click("Use the sequence");
        assert!(!gui.app.song.sequence.is_active());
    }

    #[test]
    fn longer_patterns_scroll_sideways() {
        let mut gui = Gui::new();
        let bass = &mut gui.app.song.channels[0];
        bass.length = 40;
        bass.steps[38] = bass.steps[0];
        bass.steps[38].degree = 4; // G2, otherwise only in the list
        bass.steps[1] = bass.steps[38];
        gui.settle();
        let start = gui.find("G2");
        let visible = gui.texts.iter().filter(|(t, _)| t == "G2").count();
        assert_eq!(visible, 1, "step 38 is past the right edge of the window");
        let middle = Pos2::new(500.0, start.y);
        gui.frame(vec![Event::PointerMoved(middle)]);
        gui.frame(vec![Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(-3000.0, 0.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        }]);
        gui.settle();
        let g2 = gui.find("G2");
        assert!(g2.x > start.x + 100.0 && (g2.y - start.y).abs() < 5.0, "step 38, same row");
        assert!(gui.shows("Select all"), "the controls stay");
        gui.click("G2");
        gui.click("Remove note");
        assert!(!gui.app.song.channels[0].steps[38].on);

        gui.click("Select all");
        assert_eq!(gui.app.selection.count(0), 40);
        gui.app.song.channels[0].length = 4;
        gui.settle();
        assert!(!gui.shows("E2"), "step 12 is past the end now");
        gui.app.song.channels[0].length = 16;
        gui.settle();
        assert!(gui.shows("E2"), "and comes back");
    }

    #[test]
    fn the_scroll_bar_is_below_the_steps() {
        let mut gui = Gui::new();
        let bars = |gui: &Gui| -> Vec<egui::Rect> {
            let is_bar = |r: &&egui::Rect| (r.height() - SCROLL_BAR).abs() < 0.1;
            gui.rects.iter().filter(is_bar).filter(|r| r.width() > 500.0).copied().collect()
        };
        assert!(bars(&gui).is_empty(), "a single bar fits");
        gui.app.song.channels[0].length = 40;
        gui.settle();
        let step = gui.find("D2");
        gui.frame(vec![Event::PointerMoved(step)]); // a floating bar would show up now
        gui.settle();
        let row = gui.rects.iter().find(|r| r.height() == 32.0 && r.contains(step)).unwrap();
        let below = bars(&gui).into_iter().filter(|r| r.top() < row.bottom() + 20.0);
        let tops: Vec<_> = below.map(|r| r.top()).collect();
        assert!(!tops.is_empty() && tops.iter().all(|top| *top >= row.bottom()), "{tops:?}");
    }

    #[test]
    fn a_selection_reaches_past_the_first_bar() {
        let mut gui = Gui::new();
        gui.app.song.channels[0].length = 40;
        gui.app.song.channels[0].steps[38].on = true;
        gui.settle();
        gui.click("Select all"); // the first one on screen
        gui.click("Set note (40)…");
        gui.click("Remove selected notes");
        assert!(gui.app.song.channels[0].steps.iter().all(|s| !s.on));
    }

    #[test]
    fn choosing_an_instrument_changes_the_sound() {
        let mut gui = Gui::new();
        gui.click("Bass guitar");
        gui.click("Violin");
        assert_eq!(preset_name(&gui.app.song.channels[0].sound), "Violin");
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
