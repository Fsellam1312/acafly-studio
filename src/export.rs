//! Export hors-ligne : même moteur que la lecture, plus rapide que le temps réel.

use crate::dsp::patch::Patch;
use crate::seq::engine::{make_track_synth, Engine, Shared, Song, StereoSample, SUB};
use crate::seq::model::{Project, TrackKind, MAX_TRACKS, PPQ};
use crate::wav::{self, Depth};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Range {
    Song,
    /// scène, nombre de passages
    Scene(usize, u32),
}

#[derive(Clone)]
pub struct ExportOptions {
    pub range: Range,
    pub sr: u32,
    pub depth: Depth,
    pub tail: bool,
    pub normalize: bool,
    pub stems: bool,
    /// stems : seulement ce qui sort au master (bus et pistes non routées) ; la somme = le mix
    pub stems_bus: bool,
    pub path: PathBuf,
}

pub struct ExportReport {
    pub files: Vec<PathBuf>,
    pub seconds: f32,
    pub peak_db: f32,
    pub clipped: bool,
}

pub fn run(project: &Project, opt: &ExportOptions, progress: &AtomicU32, cancel: &AtomicBool) -> Result<ExportReport, String> {
    crate::dsp::sans_denormaux(|| run_ftz(project, opt, progress, cancel))
}

fn run_ftz(project: &Project, opt: &ExportOptions, progress: &AtomicU32, cancel: &AtomicBool) -> Result<ExportReport, String> {
    let sr = opt.sr as f32;
    let mut cache: HashMap<String, Arc<StereoSample>> = HashMap::new();
    let song = Arc::new(Song::build(project, &mut |p: &str| {
        if let Some(s) = cache.get(p) {
            return Some(s.clone());
        }
        let s = Arc::new(StereoSample::load(Path::new(p)).ok()?);
        cache.insert(p.to_string(), s.clone());
        Some(s)
    }));
    if song.scenes.is_empty() {
        return Err("aucune scène à exporter".into());
    }
    let mut eng = Engine::new(sr, song.clone(), Shared::new());
    eng.export_mode = true;
    for t in &project.tracks {
        if let TrackKind::Synth { preset, .. } = &t.kind {
            let (patch, _) = Patch::from_file(&preset.0, None);
            eng.attach_synth(t.id, make_track_synth(&patch, sr));
        }
    }
    let tps = song.bpm as f64 / 60.0 * PPQ as f64 / sr as f64;
    let (start_scene, song_mode, fixed_len) = match opt.range {
        Range::Song => (0, true, None),
        Range::Scene(i, n) => {
            let i = i.min(song.scenes.len() - 1);
            (i, false, Some(((song.scenes[i].len * n.max(1) as i64) as f64 / tps).round() as usize))
        }
    };
    let body = fixed_len.unwrap_or_else(|| (song.song_len() as f64 / tps).ceil() as usize);
    // limiteur : la sortie du master est retardée ; on rend `lat` échantillons de plus et on les
    // retire au début (les stems, pris avant le master, ne sont pas retardés)
    let lat = eng.out_latency();
    eng.play(start_scene, song_mode);

    let ntr = project.tracks.len().min(MAX_TRACKS);
    let mut l: Vec<f32> = Vec::with_capacity(body + sr as usize * 10);
    let mut r: Vec<f32> = Vec::with_capacity(body + sr as usize * 10);
    let mut stems: Vec<(Vec<f32>, Vec<f32>)> = if opt.stems { (0..ntr + 2).map(|_| (Vec::new(), Vec::new())).collect() } else { Vec::new() };
    let max_tail = if opt.tail { (sr * 10.0) as usize } else { 0 };
    let thresh = 10f32.powf(-90.0 / 20.0);
    let mut quiet = 0usize;
    let mut rendered = 0usize;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("export annulé".into());
        }
        if rendered >= body && fixed_len.is_some() && eng.is_playing() {
            eng.stop();
        }
        if rendered >= body + lat {
            if rendered >= body + lat + max_tail || (!eng.is_playing() && quiet > (sr * 0.1) as usize) || max_tail == 0 {
                break;
            }
        }
        eng.render_block();
        let mut loud = false;
        for k in 0..SUB {
            if eng.out_l[k].abs() > thresh || eng.out_r[k].abs() > thresh {
                loud = true;
            }
        }
        l.extend_from_slice(&eng.out_l);
        r.extend_from_slice(&eng.out_r);
        if opt.stems {
            for (i, st) in stems.iter_mut().enumerate() {
                let src = if i < ntr { &eng.stems[i] } else { &eng.stems[MAX_TRACKS + (i - ntr)] };
                st.0.extend_from_slice(&src[..SUB]);
                st.1.extend_from_slice(&src[SUB..]);
            }
        }
        rendered += SUB;
        quiet = if loud { 0 } else { quiet + SUB };
        let total = (body + max_tail / 4).max(1);
        progress.store(((rendered as f64 / total as f64).min(0.99) * 1000.0) as u32, Ordering::Relaxed);
    }
    l.drain(..lat.min(l.len()));
    r.drain(..lat.min(r.len()));
    // coupe à la longueur exacte sans queue, ou retire le silence final
    let cut = if max_tail == 0 {
        body.min(l.len())
    } else {
        let mut end = l.len();
        while end > body && l[end - 1].abs() <= thresh && r[end - 1].abs() <= thresh {
            end -= 1;
        }
        end
    };
    l.truncate(cut);
    r.truncate(cut);
    for st in stems.iter_mut() {
        st.0.truncate(cut);
        st.1.truncate(cut);
    }

    // crête réelle (entre les échantillons) : normalisation et rapport
    let pk = crate::dsp::master::true_peak(&l, &r);
    let mut gain = 1.0;
    if opt.normalize && pk > 1e-6 {
        gain = 10f32.powf(-0.3 / 20.0) / pk;
    }
    let clipped = wav::peak(&l, &r) * gain > 1.0 && opt.depth != Depth::F32;
    if gain != 1.0 {
        l.iter_mut().for_each(|x| *x *= gain);
        r.iter_mut().for_each(|x| *x *= gain);
    }
    let mut files = Vec::new();
    wav::write(&opt.path, &l, &r, opt.sr, opt.depth)?;
    files.push(opt.path.clone());
    if opt.stems {
        let stem_dir = opt.path.with_extension("").to_string_lossy().to_string() + " - stems";
        let stem_dir = PathBuf::from(stem_dir);
        for (i, st) in stems.iter_mut().enumerate() {
            if opt.stems_bus && i < ntr && project.parent_of(i).is_some() {
                continue;
            }
            let name = if i < ntr && project.tracks[i].is_bus() {
                format!("{:02} {} (bus)", i + 1, crate::util::safe_name(&project.tracks[i].name))
            } else if i < ntr { format!("{:02} {}", i + 1, crate::util::safe_name(&project.tracks[i].name)) } else if i == ntr { "Retour A (reverb)".into() } else { "Retour B (delay)".into() };
            if gain != 1.0 {
                st.0.iter_mut().for_each(|x| *x *= gain);
                st.1.iter_mut().for_each(|x| *x *= gain);
            }
            let p = stem_dir.join(format!("{name}.wav"));
            wav::write(&p, &st.0, &st.1, opt.sr, opt.depth)?;
            files.push(p);
        }
    }
    progress.store(1000, Ordering::Relaxed);
    Ok(ExportReport { files, seconds: cut as f32 / sr, peak_db: 20.0 * (pk * gain).max(1e-9).log10(), clipped })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_demo() {
        let p = Project::demo();
        let dir = std::env::temp_dir().join("acafly-test-export");
        let opt = ExportOptions { range: Range::Song, sr: 44100, depth: Depth::I24, tail: true, normalize: false, stems: true, stems_bus: false, path: dir.join("demo.wav") };
        let prog = AtomicU32::new(0);
        let rep = run(&p, &opt, &prog, &AtomicBool::new(false)).unwrap();
        // 4 scènes-mesures × 2 répétitions … : la durée doit couvrir le morceau
        let song_s = (2 * 2 + 2 * 2) as f32 * 4.0 * 60.0 / p.bpm;
        assert!(rep.seconds >= song_s - 0.01, "{} < {song_s}", rep.seconds);
        assert!(rep.seconds < song_s + 10.5);
        assert_eq!(rep.files.len(), 1 + p.tracks.len() + 2);
        for f in &rep.files {
            assert!(f.exists());
        }
        // la somme des stems égale le mix (rack master vide)
        let (mix, _) = crate::dsp::wavetable::read_wav(&rep.files[0]).unwrap();
        let mut sum = vec![0.0f32; mix[0].len()];
        for f in &rep.files[1..] {
            let (ch, _) = crate::dsp::wavetable::read_wav(f).unwrap();
            for (s, x) in sum.iter_mut().zip(&ch[0]) {
                *s += x;
            }
        }
        let err = mix[0].iter().zip(&sum).fold(0.0f32, |a, (m, s)| a.max((m - s).abs()));
        assert!(err < 1e-4, "écart stems/mix {err}");
    }

    #[test]
    fn stems_par_bus() {
        let mut p = Project::demo();
        let b = p.new_bus("Bus");
        let n = p.tracks.len() - 1;
        for t in p.tracks.iter_mut().take(n) {
            t.out = Some(b);
        }
        p.tracks[n].add_insert(crate::params::FxType::TrackLp, &[("freq", 800.0)]);
        let dir = std::env::temp_dir().join("acafly-test-export-bus");
        let opt = ExportOptions { range: Range::Song, sr: 44100, depth: Depth::F32, tail: true, normalize: false, stems: true, stems_bus: true, path: dir.join("bus.wav") };
        let rep = run(&p, &opt, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        // mix + le bus + 2 retours
        assert_eq!(rep.files.len(), 4, "{:?}", rep.files);
        let (mix, _) = crate::dsp::wavetable::read_wav(&rep.files[0]).unwrap();
        let mut sum = vec![0.0f32; mix[0].len()];
        for f in &rep.files[1..] {
            let (ch, _) = crate::dsp::wavetable::read_wav(f).unwrap();
            for (s, x) in sum.iter_mut().zip(&ch[0]) {
                *s += x;
            }
        }
        let err = mix[0].iter().zip(&sum).fold(0.0f32, |a, (m, s)| a.max((m - s).abs()));
        assert!(err < 1e-4, "écart stems/mix {err}");
    }

    #[test]
    fn export_limiteur_cale() {
        // limiteur sans action (mix bas) : export identique à l'échantillon près, même longueur
        let dir = std::env::temp_dir().join("acafly-test-export-lim");
        let mut p = Project::demo();
        p.master_db = -24.0;
        let lire = |p: &Project, tail: bool, nom: &str| {
            let opt = ExportOptions { range: Range::Scene(0, 1), sr: 48000, depth: Depth::F32, tail, normalize: false, stems: false, stems_bus: false, path: dir.join(nom) };
            run(p, &opt, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
            crate::dsp::wavetable::read_wav(&dir.join(nom)).unwrap().0
        };
        for tail in [false, true] {
            p.master_limit = false;
            let a = lire(&p, tail, "a.wav");
            p.master_limit = true;
            p.master_ceiling_db = 0.0;
            let b = lire(&p, tail, "b.wav");
            assert_eq!(a[0].len(), b[0].len(), "longueur (queue {tail})");
            assert!(a[0].iter().zip(&b[0]).all(|(x, y)| x == y), "décalage (queue {tail})");
        }
        // mix trop fort : la crête réelle reste sous le plafond
        p.master_db = 12.0;
        p.master_limit = true;
        p.master_ceiling_db = -1.0;
        let c = lire(&p, true, "c.wav");
        let tp = 20.0 * crate::dsp::master::true_peak(&c[0], &c[1]).log10();
        println!("export limité : crête réelle {tp:.3} dBTP");
        assert!(tp <= -0.99, "crête réelle {tp:.3} dBTP");
    }

    /// Export d'un projet sur disque, hors appli (contrôle du mix) :
    /// `ACAFLY_PROJECT=dossier ACAFLY_OUT=fichier.wav cargo test --release exporter_projet -- --ignored`
    #[test]
    #[ignore]
    fn exporter_projet() {
        let dir = std::env::var("ACAFLY_PROJECT").expect("ACAFLY_PROJECT");
        let out = std::env::var("ACAFLY_OUT").expect("ACAFLY_OUT");
        let p = Project::load(Path::new(&dir)).unwrap();
        let opt = ExportOptions { range: Range::Song, sr: 44100, depth: Depth::F32, tail: true, normalize: false, stems: true, stems_bus: false, path: PathBuf::from(out) };
        let rep = run(&p, &opt, &AtomicU32::new(0), &AtomicBool::new(false)).unwrap();
        println!("durée {:.1} s, crête {:.1} dB, saturé {}", rep.seconds, rep.peak_db, rep.clipped);
    }
}
