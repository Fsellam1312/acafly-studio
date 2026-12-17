//! acaFly Forge en plugin (CLAP + VST3) : le moteur de la Forge, piloté par le DAW.
//! v1 : on choisit un son de la bibliothèque acaFly (ou un preset d'usine), 8 macros + volume
//! automatisables. Le son se conçoit dans l'appli acaFly Studio, puis se joue ici.
//! Le patch complet est sauvé dans le projet du DAW (chemins des tables/samples absolus).

use acafly_studio::dsp::patch::{factory_presets, Patch, PatchFile};
use acafly_studio::dsp::synth::{PreparedPatch, Synth};
use acafly_studio::dsp::Profil;
use acafly_studio::params::{IX, NUM_MACRO};
use acafly_studio::util;
use atomic_float::AtomicF32;
use crossbeam_channel::{bounded, Receiver, Sender};
use nih_plug::prelude::*;
use nih_plug_egui::{create_egui_editor, egui, widgets, EguiState};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, RwLock};

/// Tranche maximale rendue d'un coup (les événements découpent aussi le tampon).
const MAX_BLOCK: usize = 256;

#[derive(Params)]
pub struct ForgeParams {
    #[persist = "editor"]
    editor_state: Arc<EguiState>,
    /// patch complet (format preset acaFly)
    #[persist = "patch"]
    patch: Arc<RwLock<Option<PatchFile>>>,
    #[persist = "nom"]
    nom: Arc<RwLock<String>>,

    #[id = "volume"]
    volume: FloatParam,
    #[id = "macro1"]
    m1: FloatParam,
    #[id = "macro2"]
    m2: FloatParam,
    #[id = "macro3"]
    m3: FloatParam,
    #[id = "macro4"]
    m4: FloatParam,
    #[id = "macro5"]
    m5: FloatParam,
    #[id = "macro6"]
    m6: FloatParam,
    #[id = "macro7"]
    m7: FloatParam,
    #[id = "macro8"]
    m8: FloatParam,
}

impl ForgeParams {
    fn macros(&self) -> [&FloatParam; NUM_MACRO] {
        [&self.m1, &self.m2, &self.m3, &self.m4, &self.m5, &self.m6, &self.m7, &self.m8]
    }
}

fn macro_param(i: usize) -> FloatParam {
    FloatParam::new(format!("Macro {i}"), 0.0, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_value_to_string(formatters::v2s_f32_percentage(0))
        .with_string_to_value(formatters::s2v_f32_percentage())
        .with_unit(" %")
}

impl Default for ForgeParams {
    fn default() -> Self {
        Self {
            editor_state: EguiState::from_size(460, 520),
            patch: Arc::new(RwLock::new(None)),
            nom: Arc::new(RwLock::new(String::new())),
            volume: FloatParam::new(
                "Volume",
                util_gain(0.0),
                FloatRange::Skewed { min: util_gain(-36.0), max: util_gain(6.0), factor: FloatRange::gain_skew_factor(-36.0, 6.0) },
            )
            .with_smoother(SmoothingStyle::Logarithmic(30.0))
            .with_unit(" dB")
            .with_value_to_string(formatters::v2s_f32_gain_to_db(1))
            .with_string_to_value(formatters::s2v_f32_gain_to_db()),
            m1: macro_param(1),
            m2: macro_param(2),
            m3: macro_param(3),
            m4: macro_param(4),
            m5: macro_param(5),
            m6: macro_param(6),
            m7: macro_param(7),
            m8: macro_param(8),
        }
    }
}

fn util_gain(db: f32) -> f32 {
    nih_plug::util::db_to_gain(db)
}

/// Partagé entre l'interface et l'audio.
struct Shared {
    /// patchs préparés par l'interface, à poser par le thread audio
    to_audio: Sender<Box<PreparedPatch>>,
    /// anciens patchs renvoyés par le thread audio, libérés côté interface
    trash: Receiver<Box<PreparedPatch>>,
    sr: AtomicF32,
}

pub struct Forge {
    params: Arc<ForgeParams>,
    shared: Arc<Shared>,
    from_gui: Receiver<Box<PreparedPatch>>,
    to_trash: Sender<Box<PreparedPatch>>,
    synth: Option<Box<Synth>>,
    tmp_l: Vec<f32>,
    tmp_r: Vec<f32>,
}

impl Default for Forge {
    fn default() -> Self {
        let (to_audio, from_gui) = bounded(8);
        let (to_trash, trash) = bounded(32);
        Self {
            params: Arc::new(ForgeParams::default()),
            shared: Arc::new(Shared { to_audio, trash, sr: AtomicF32::new(48000.0) }),
            from_gui,
            to_trash,
            synth: None,
            tmp_l: Vec::new(),
            tmp_r: Vec::new(),
        }
    }
}

/// Patch sauvé dans le projet, ou le premier preset d'usine.
fn current_patch(params: &ForgeParams) -> Patch {
    if let Some(f) = params.patch.read().ok().and_then(|g| g.clone()) {
        return Patch::from_file(&f, None).0;
    }
    factory_presets().into_iter().next().unwrap_or_default()
}

/// Un son de la bibliothèque acaFly (un dossier avec preset.json).
#[derive(Clone)]
struct LibEntry {
    name: String,
    preset: PathBuf,
}

fn list_library() -> Vec<LibEntry> {
    let mut v = Vec::new();
    let Ok(rd) = std::fs::read_dir(util::library_dir()) else { return v };
    for e in rd.flatten() {
        let dir = e.path();
        let fname = e.file_name().to_string_lossy().to_string();
        if fname.starts_with('_') || !dir.join("preset.json").is_file() {
            continue;
        }
        let name = std::fs::read_to_string(dir.join("meta.json"))
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .and_then(|j| j.get("name").and_then(|n| n.as_str()).map(String::from))
            .unwrap_or(fname);
        v.push(LibEntry { name, preset: dir.join("preset.json") });
    }
    v.sort_by_key(|e| e.name.to_lowercase());
    v
}

struct GuiState {
    lib: Vec<LibEntry>,
    factory: Vec<Patch>,
    filtre: String,
    msg: String,
}

/// Pose un patch : préparé ici (hors thread audio), envoyé à l'audio, sauvé dans l'état,
/// macros du DAW calées sur celles du patch.
fn apply_patch(patch: Patch, nom: &str, params: &ForgeParams, shared: &Shared, setter: &ParamSetter) -> Result<(), String> {
    let sr = shared.sr.load(Ordering::Relaxed);
    let file = patch.to_file();
    let macros: Vec<f32> = (0..NUM_MACRO).map(|i| patch.p[IX.macros[i]]).collect();
    let pp = PreparedPatch::new(patch, sr, true);
    shared.to_audio.try_send(pp).map_err(|_| "moteur occupé, réessaie".to_string())?;
    if let Ok(mut g) = params.patch.write() {
        *g = Some(file);
    }
    if let Ok(mut g) = params.nom.write() {
        *g = nom.to_string();
    }
    for (p, v) in params.macros().iter().zip(macros) {
        setter.begin_set_parameter(*p);
        setter.set_parameter(*p, v);
        setter.end_set_parameter(*p);
    }
    Ok(())
}

impl Plugin for Forge {
    const NAME: &'static str = "acaFly Forge";
    const VENDOR: &'static str = "acaFly";
    const URL: &'static str = "";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[AudioIOLayout {
        main_input_channels: None,
        main_output_channels: NonZeroU32::new(2),
        ..AudioIOLayout::const_default()
    }];

    const MIDI_INPUT: MidiConfig = MidiConfig::MidiCCs;
    const SAMPLE_ACCURATE_AUTOMATION: bool = false;

    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn editor(&mut self, _async_executor: AsyncExecutor<Self>) -> Option<Box<dyn Editor>> {
        let params = self.params.clone();
        let shared = self.shared.clone();
        let state = GuiState { lib: list_library(), factory: factory_presets(), filtre: String::new(), msg: String::new() };
        create_egui_editor(
            self.params.editor_state.clone(),
            state,
            |_, _| {},
            move |ctx, setter, st| {
                while shared.trash.try_recv().is_ok() {}
                egui::CentralPanel::default().show(ctx, |ui| {
                    ui.heading("acaFly Forge");
                    let nom = params.nom.read().map(|g| g.clone()).unwrap_or_default();
                    ui.label(format!("Son : {}", if nom.is_empty() { "(preset d'usine)" } else { &nom }));
                    ui.separator();

                    egui::Grid::new("knobs").num_columns(2).show(ui, |ui| {
                        ui.label("Volume");
                        ui.add(widgets::ParamSlider::for_param(&params.volume, setter));
                        ui.end_row();
                        for (i, p) in params.macros().iter().enumerate() {
                            ui.label(format!("Macro {}", i + 1));
                            ui.add(widgets::ParamSlider::for_param(*p, setter));
                            ui.end_row();
                        }
                    });
                    ui.separator();

                    ui.horizontal(|ui| {
                        ui.label("Chercher");
                        ui.text_edit_singleline(&mut st.filtre);
                        if ui.button("Rafraîchir").on_hover_text("Relire la bibliothèque acaFly").clicked() {
                            st.lib = list_library();
                        }
                        if ui.button("Ouvrir acaFly Studio").on_hover_text("Concevoir un son dans la Forge, l'enregistrer dans la bibliothèque, puis Rafraîchir ici").clicked() {
                            let exe = dirs_local().join("Programs").join("acaFly Studio").join("acaFly Studio.exe");
                            if let Err(e) = std::process::Command::new(&exe).spawn() {
                                st.msg = format!("Impossible d'ouvrir {} : {e}", exe.display());
                            }
                        }
                    });
                    let f = st.filtre.to_lowercase();
                    let mut choix: Option<Result<(Patch, String), String>> = None;
                    egui::ScrollArea::vertical().max_height(ui.available_height() - 24.0).show(ui, |ui| {
                        ui.label(egui::RichText::new("Bibliothèque").strong());
                        for e in st.lib.iter().filter(|e| f.is_empty() || e.name.to_lowercase().contains(&f)) {
                            if ui.selectable_label(e.name == nom, &e.name).clicked() {
                                choix = Some(Patch::load(&e.preset).map(|(p, _)| (p, e.name.clone())));
                            }
                        }
                        ui.label(egui::RichText::new("Presets d'usine").strong());
                        for p in st.factory.iter().filter(|p| f.is_empty() || p.name.to_lowercase().contains(&f)) {
                            if ui.selectable_label(false, &p.name).clicked() {
                                choix = Some(Ok((p.clone(), String::new())));
                            }
                        }
                    });
                    match choix {
                        Some(Ok((patch, n))) => {
                            st.msg = match apply_patch(patch, &n, &params, &shared, setter) {
                                Ok(()) => String::new(),
                                Err(e) => e,
                            }
                        }
                        Some(Err(e)) => st.msg = e,
                        None => {}
                    }
                    if !st.msg.is_empty() {
                        ui.colored_label(egui::Color32::from_rgb(230, 120, 90), &st.msg);
                    }
                });
            },
        )
    }

    fn initialize(&mut self, _layout: &AudioIOLayout, cfg: &BufferConfig, _ctx: &mut impl InitContext<Self>) -> bool {
        let sr = cfg.sample_rate;
        self.shared.sr.store(sr, Ordering::Relaxed);
        // patchs préparés à l'ancienne fréquence : jetés
        while self.from_gui.try_recv().is_ok() {}
        let patch = current_patch(&self.params);
        let mut s = Box::new(Synth::new(sr, PreparedPatch::new(patch, sr, true)));
        s.set_profil(Profil::MAXIMALE);
        self.synth = Some(s);
        let n = cfg.max_buffer_size.max(MAX_BLOCK as u32) as usize;
        self.tmp_l = vec![0.0; n];
        self.tmp_r = vec![0.0; n];
        true
    }

    fn reset(&mut self) {
        if let Some(s) = self.synth.as_mut() {
            s.reset();
        }
    }

    fn process(&mut self, buffer: &mut Buffer, _aux: &mut AuxiliaryBuffers, ctx: &mut impl ProcessContext<Self>) -> ProcessStatus {
        let Some(synth) = self.synth.as_mut() else { return ProcessStatus::Normal };
        while let Ok(pp) = self.from_gui.try_recv() {
            let old = synth.set_patch(pp);
            // libéré côté interface ; si la file est pleine, tant pis : libéré ici
            let _ = self.to_trash.try_send(old);
        }
        if let Some(bpm) = ctx.transport().tempo {
            synth.set_bpm(bpm as f32);
        }
        for (i, p) in self.params.macros().iter().enumerate() {
            synth.set_macro_override(i, Some(p.value()));
        }

        let n = buffer.samples();
        let out = buffer.as_slice();
        let (a, b) = out.split_at_mut(1);
        let (l, r) = (&mut *a[0], &mut *b[0]);
        let mut ev = ctx.next_event();
        let mut start = 0usize;
        while start < n {
            // événements dus maintenant
            while let Some(e) = ev {
                if e.timing() as usize > start {
                    break;
                }
                match e {
                    NoteEvent::NoteOn { note, velocity, .. } => {
                        if velocity > 0.0 {
                            synth.note_on(note, velocity)
                        } else {
                            synth.note_off(note)
                        }
                    }
                    NoteEvent::NoteOff { note, .. } | NoteEvent::Choke { note, .. } => synth.note_off(note),
                    NoteEvent::MidiPitchBend { value, .. } => synth.set_pitch_bend(value * 2.0 - 1.0),
                    NoteEvent::MidiChannelPressure { pressure, .. } => synth.set_aftertouch(pressure),
                    NoteEvent::MidiCC { cc, value, .. } => match cc {
                        1 => synth.set_mod_wheel(value),
                        120 => synth.panic(),
                        123 => synth.all_notes_off(),
                        _ => {}
                    },
                    _ => {}
                }
                ev = ctx.next_event();
            }
            let mut end = (start + MAX_BLOCK).min(n);
            if let Some(e) = &ev {
                end = end.min((e.timing() as usize).max(start + 1));
            }
            synth.process(&mut l[start..end], &mut r[start..end]);
            start = end;
        }
        // volume (lissé)
        for i in 0..n {
            let g = self.params.volume.smoothed.next();
            l[i] *= g;
            r[i] *= g;
        }
        ProcessStatus::KeepAlive
    }
}

fn dirs_local() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default()
}

impl ClapPlugin for Forge {
    const CLAP_ID: &'static str = "com.acafly.forge";
    const CLAP_DESCRIPTION: Option<&'static str> = Some("Synthé wavetable/sample d'acaFly Studio");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[ClapFeature::Instrument, ClapFeature::Synthesizer, ClapFeature::Stereo];
}

impl Vst3Plugin for Forge {
    const VST3_CLASS_ID: [u8; 16] = *b"acaFlyForgeSynth";
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[Vst3SubCategory::Instrument, Vst3SubCategory::Synth];
}

nih_export_clap!(Forge);
nih_export_vst3!(Forge);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bibliotheque_lisible() {
        // chaque son listé doit se charger
        for e in list_library() {
            Patch::load(&e.preset).unwrap_or_else(|err| panic!("{} : {err}", e.name));
        }
    }

    #[test]
    fn etat_aller_retour() {
        // le patch sauvé dans le projet du DAW redonne le même patch
        let p = factory_presets().into_iter().nth(1).unwrap();
        let json = serde_json::to_string(&p.to_file()).unwrap();
        let f: PatchFile = serde_json::from_str(&json).unwrap();
        let q = Patch::from_file(&f, None).0;
        assert_eq!(p.p, q.p);
        assert_eq!(p.name, q.name);
    }
}
