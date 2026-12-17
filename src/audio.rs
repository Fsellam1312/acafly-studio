//! Flux audio temps réel (WASAPI via cpal). Le callback ne fait que : vider les commandes,
//! appeler `Engine::process`, entrelacer. Aucune allocation, aucun verrou.

use crate::seq::engine::{Cmd, Engine, RecNote, Shared, Song};
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use crossbeam_channel::{bounded, Receiver, Sender};
use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct Audio {
    _stream: cpal::Stream,
    /// Levé par le callback d'erreur quand la sortie disparaît (débranchée, Bluetooth coupé…).
    pub lost: Arc<AtomicBool>,
    pub sr: f32,
    pub tx: Sender<Cmd>,
    pub garbage: Receiver<Box<dyn Any + Send>>,
    pub rec: Receiver<RecNote>,
    pub shared: Arc<Shared>,
    pub device: String,
    pub buffer: Option<u32>,
}

pub fn output_devices() -> Vec<String> {
    let host = cpal::default_host();
    host.output_devices().map(|it| it.filter_map(|d| d.name().ok()).collect()).unwrap_or_default()
}

#[inline]
fn denormals_off() {
    #[cfg(target_arch = "x86_64")]
    #[allow(deprecated)]
    unsafe {
        use std::arch::x86_64::{_mm_getcsr, _mm_setcsr};
        _mm_setcsr(_mm_getcsr() | 0x8040); // FTZ + DAZ
    }
}

pub fn start(song: Arc<Song>, device: Option<&str>, buffer: Option<u32>) -> Result<Audio, String> {
    let host = cpal::default_host();
    let dev = match device {
        Some(name) => host
            .output_devices()
            .map_err(|e| e.to_string())?
            .find(|d| d.name().map(|n| n == name).unwrap_or(false))
            .or_else(|| host.default_output_device()),
        None => host.default_output_device(),
    }
    .ok_or("aucune sortie audio")?;
    let name = dev.name().unwrap_or_else(|_| "?".into());
    let def = dev.default_output_config().map_err(|e| e.to_string())?;
    let sr = def.sample_rate().0 as f32;
    let channels = def.channels() as usize;
    let mut cfg: cpal::StreamConfig = def.config();
    if let Some(b) = buffer {
        cfg.buffer_size = cpal::BufferSize::Fixed(b);
    }
    let shared = Shared::new();
    let (tx, rx) = bounded::<Cmd>(1024);
    let (gtx, grx) = bounded::<Box<dyn Any + Send>>(1024);
    let (rtx, rrx) = bounded::<RecNote>(1024);
    let mut engine = Engine::new(sr, song, shared.clone());
    engine.set_channels(gtx, rtx);
    let mut bl = vec![0.0f32; 16384];
    let mut br = vec![0.0f32; 16384];
    let mut first = true;

    let mut run = move |out: &mut dyn FnMut(usize, f32, f32), frames: usize| {
        if first {
            denormals_off();
            first = false;
        }
        for _ in 0..256 {
            match rx.try_recv() {
                Ok(c) => engine.handle(c),
                Err(_) => break,
            }
        }
        let mut done = 0;
        while done < frames {
            let n = (frames - done).min(bl.len());
            engine.process(&mut bl[..n], &mut br[..n]);
            for i in 0..n {
                out(done + i, bl[i], br[i]);
            }
            done += n;
        }
    };

    let lost = Arc::new(AtomicBool::new(false));
    let flag = lost.clone();
    let err = move |e: cpal::StreamError| {
        crate::util::log(&format!("erreur audio : {e}"));
        if matches!(e, cpal::StreamError::DeviceNotAvailable) {
            flag.store(true, Ordering::Relaxed);
        }
    };
    let stream = match def.sample_format() {
        cpal::SampleFormat::F32 => dev.build_output_stream(
            &cfg,
            move |data: &mut [f32], _| {
                let frames = data.len() / channels;
                run(
                    &mut |i, l, r| {
                        let f = &mut data[i * channels..(i + 1) * channels];
                        f[0] = l;
                        if channels > 1 {
                            f[1] = r;
                        }
                        for x in f.iter_mut().skip(2) {
                            *x = 0.0;
                        }
                    },
                    frames,
                )
            },
            err,
            None,
        ),
        cpal::SampleFormat::I16 => dev.build_output_stream(
            &cfg,
            move |data: &mut [i16], _| {
                let frames = data.len() / channels;
                run(
                    &mut |i, l, r| {
                        let f = &mut data[i * channels..(i + 1) * channels];
                        f[0] = (l.clamp(-1.0, 1.0) * 32767.0) as i16;
                        if channels > 1 {
                            f[1] = (r.clamp(-1.0, 1.0) * 32767.0) as i16;
                        }
                        for x in f.iter_mut().skip(2) {
                            *x = 0;
                        }
                    },
                    frames,
                )
            },
            err,
            None,
        ),
        f => return Err(format!("format audio non géré : {f:?}")),
    }
    .map_err(|e| format!("ouverture de « {name} » : {e}"))?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(Audio { _stream: stream, lost, sr, tx, garbage: grx, rec: rrx, shared, device: name, buffer })
}
