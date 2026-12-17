//! Export MIDI (fichier Standard MIDI, format 1, 960 PPQ) : une piste MIDI par piste Grid,
//! scènes dans l'ordre du morceau avec leurs répétitions, swing appliqué aux positions.
//! - Pistes synthé / sample mélodique : canaux 1 à 16 (le 10 est sauté), notes telles quelles.
//! - Pistes kit : canal 10 (batterie GM), pad n → note 36 + n (pad 1 = C1 = 36).
//! - Marqueur au début de chaque scène ; tempo et mesure 4/4 dans la piste 0.
//! L'automation n'est pas exportée.

use crate::export::Range;
use crate::seq::engine::swing_offset;
use crate::seq::model::{Project, BAR, PPQ};
use std::path::Path;

/// Note la plus basse des pads de kit (pad 1).
pub const KIT_BASE_NOTE: u8 = 36;

struct Ev {
    tick: i64,
    /// 0 = note off, 1 = note on (les off passent avant les on au même instant)
    order: u8,
    bytes: [u8; 3],
}

fn vlq(out: &mut Vec<u8>, mut v: u32) {
    let mut buf = [0u8; 5];
    let mut i = 4;
    buf[i] = (v & 0x7F) as u8;
    v >>= 7;
    while v > 0 {
        i -= 1;
        buf[i] = (v & 0x7F) as u8 | 0x80;
        v >>= 7;
    }
    out.extend_from_slice(&buf[i..]);
}

fn meta(out: &mut Vec<u8>, delta: u32, kind: u8, data: &[u8]) {
    vlq(out, delta);
    out.push(0xFF);
    out.push(kind);
    vlq(out, data.len() as u32);
    out.extend_from_slice(data);
}

fn chunk(out: &mut Vec<u8>, id: &[u8; 4], body: &[u8]) {
    out.extend_from_slice(id);
    out.extend_from_slice(&(body.len() as u32).to_be_bytes());
    out.extend_from_slice(body);
}

/// Scènes jouées, dans l'ordre : (index de scène, début en ticks, longueur en ticks).
fn timeline(p: &Project, range: Range) -> Vec<(usize, i64, i64)> {
    let mut v = Vec::new();
    let mut t = 0i64;
    let mut push = |i: usize, n: u32, v: &mut Vec<(usize, i64, i64)>| {
        let len = p.scenes[i].len_bars(&p.tracks) as i64 * BAR;
        for _ in 0..n.max(1) {
            v.push((i, t, len));
            t += len;
        }
    };
    match range {
        Range::Song => {
            for (i, s) in p.scenes.iter().enumerate() {
                push(i, s.repeats, &mut v);
            }
        }
        Range::Scene(i, n) => {
            if !p.scenes.is_empty() {
                push(i.min(p.scenes.len() - 1), n, &mut v);
            }
        }
    }
    v
}

/// Construit le fichier MIDI en mémoire.
pub fn build(p: &Project, range: Range) -> Result<Vec<u8>, String> {
    if p.scenes.is_empty() {
        return Err("aucune scène à exporter".into());
    }
    let tl = timeline(p, range);
    let swing = p.swing.clamp(0.0, 1.0);
    let mut tracks_out: Vec<Vec<u8>> = Vec::new();

    // piste 0 : nom, tempo, mesure, marqueurs de scène
    let mut t0 = Vec::new();
    meta(&mut t0, 0, 0x03, p.name.as_bytes());
    let us = (60_000_000.0 / p.bpm.clamp(20.0, 300.0) as f64).round() as u32;
    meta(&mut t0, 0, 0x51, &us.to_be_bytes()[1..]);
    meta(&mut t0, 0, 0x58, &[4, 2, 24, 8]);
    let mut last = 0i64;
    for &(si, start, _) in &tl {
        meta(&mut t0, (start - last) as u32, 0x06, p.scenes[si].name.as_bytes());
        last = start;
    }
    let end = tl.last().map(|&(_, s, l)| s + l).unwrap_or(0);
    meta(&mut t0, (end - last).max(0) as u32, 0x2F, &[]);
    tracks_out.push(t0);

    let mut next_ch = 0u8;
    for t in p.tracks.iter().filter(|t| !t.is_bus()) {
        let ch = if t.is_kit() {
            9
        } else {
            let c = next_ch;
            next_ch = (next_ch + 1) % 16;
            if next_ch == 9 {
                next_ch = 10;
            }
            c
        };
        let mut evs: Vec<Ev> = Vec::new();
        for &(si, start, len) in &tl {
            let Some(pi) = p.scenes[si].pattern_for(t.id) else { continue };
            let Some(pat) = t.patterns.get(pi) else { continue };
            let plen = pat.len_ticks().max(1);
            // départ décalé (mesure `start` de la scène), puis le pattern boucle
            let sh = p.scenes[si].start_ticks();
            let mut base = (sh / plen) * plen - sh;
            while base < len {
                for nt in &pat.notes {
                    let st = base + nt.start + swing_offset(nt.start, swing, p.swing8);
                    if st < 0 || st >= len {
                        continue;
                    }
                    let key = if t.is_kit() { KIT_BASE_NOTE as i32 + nt.key as i32 } else { nt.key as i32 };
                    if !(0..=127).contains(&key) {
                        continue;
                    }
                    let vel = (nt.vel * 127.0).round().clamp(1.0, 127.0) as u8;
                    let on = start + st;
                    let off = on + nt.len.max(1);
                    evs.push(Ev { tick: on, order: 1, bytes: [0x90 | ch, key as u8, vel] });
                    evs.push(Ev { tick: off, order: 0, bytes: [0x80 | ch, key as u8, 0] });
                }
                base += plen;
            }
        }
        evs.sort_by_key(|e| (e.tick, e.order));
        let mut tr = Vec::new();
        meta(&mut tr, 0, 0x03, t.name.as_bytes());
        let mut last = 0i64;
        for e in &evs {
            vlq(&mut tr, (e.tick - last) as u32);
            tr.extend_from_slice(&e.bytes);
            last = e.tick;
        }
        meta(&mut tr, (end - last).max(0) as u32, 0x2F, &[]);
        tracks_out.push(tr);
    }

    let mut out = Vec::new();
    let mut hd = Vec::new();
    hd.extend_from_slice(&1u16.to_be_bytes());
    hd.extend_from_slice(&(tracks_out.len() as u16).to_be_bytes());
    hd.extend_from_slice(&(PPQ as u16).to_be_bytes());
    chunk(&mut out, b"MThd", &hd);
    for tr in &tracks_out {
        chunk(&mut out, b"MTrk", tr);
    }
    Ok(out)
}

pub fn write(p: &Project, range: Range, path: &Path) -> Result<(), String> {
    let data = build(p, range)?;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, data).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scene_qui_commence_a_la_mesure_n() {
        // pattern de 8 mesures : une note au début de chaque mesure, hauteur = 40 + n° de mesure
        let mut p = Project::demo();
        p.swing = 0.0;
        let kid = p.tracks[1].id;
        p.tracks[1].patterns[0].set_bars(8);
        p.tracks[1].patterns[0].notes = (0..8).map(|m| crate::seq::model::Note { start: m * BAR, len: PPQ, key: 41 + m as u8, vel: 1.0 }).collect();
        let mut sc = p.scenes[0].clone();
        sc.slots = vec![(kid, Some(0))];
        sc.bars = Some(1);
        sc.repeats = 1;
        sc.start = 7;
        p.scenes = vec![sc.clone()];
        let ons = |p: &Project| -> Vec<(i64, u8)> {
            let (_, _, tr) = parse(&build(p, Range::Song).unwrap());
            tr.iter().flatten().filter(|(_, e)| e[0] & 0xF0 == 0x90).map(|(t, e)| (*t, e[1])).collect()
        };
        // 1 mesure dès la 8e : la note de la mesure 8, jouée au temps 0 de la scène
        assert_eq!(ons(&p), vec![(0, 48)]);
        // 2 mesures dès la 8e : mesure 8 puis le pattern reboucle sur sa mesure 1
        p.scenes[0].bars = Some(2);
        assert_eq!(ons(&p), vec![(0, 48), (BAR, 41)]);
        // départ au-delà du pattern : il boucle (dès la 10e d'un pattern de 8 = sa mesure 2)
        p.scenes[0].bars = Some(1);
        p.scenes[0].start = 9;
        assert_eq!(ons(&p), vec![(0, 42)]);
    }

    /// Lecteur minimal : (nombre de pistes, PPQ, par piste la liste (tick absolu, octets)).
    fn parse(b: &[u8]) -> (u16, u16, Vec<Vec<(i64, Vec<u8>)>>) {
        assert_eq!(&b[0..4], b"MThd");
        assert_eq!(u32::from_be_bytes(b[4..8].try_into().unwrap()), 6);
        assert_eq!(u16::from_be_bytes([b[8], b[9]]), 1);
        let ntr = u16::from_be_bytes([b[10], b[11]]);
        let ppq = u16::from_be_bytes([b[12], b[13]]);
        let mut pos = 14;
        let mut tracks = Vec::new();
        for _ in 0..ntr {
            assert_eq!(&b[pos..pos + 4], b"MTrk");
            let len = u32::from_be_bytes(b[pos + 4..pos + 8].try_into().unwrap()) as usize;
            let body = &b[pos + 8..pos + 8 + len];
            pos += 8 + len;
            let mut i = 0;
            let mut tick = 0i64;
            let mut evs = Vec::new();
            let rd = |i: &mut usize| {
                let mut v = 0u32;
                loop {
                    let c = body[*i];
                    *i += 1;
                    v = (v << 7) | (c & 0x7F) as u32;
                    if c & 0x80 == 0 {
                        return v;
                    }
                }
            };
            loop {
                tick += rd(&mut i) as i64;
                let s = body[i];
                if s == 0xFF {
                    let k = body[i + 1];
                    i += 2;
                    let l = rd(&mut i) as usize;
                    evs.push((tick, vec![0xFF, k]));
                    i += l;
                    if k == 0x2F {
                        break;
                    }
                } else {
                    evs.push((tick, body[i..i + 3].to_vec()));
                    i += 3;
                }
            }
            assert_eq!(i, body.len(), "fin de piste au bon endroit");
            tracks.push(evs);
        }
        assert_eq!(pos, b.len());
        (ntr, ppq, tracks)
    }

    #[test]
    fn midi_demo_relu() {
        let p = Project::demo();
        let b = build(&p, Range::Song).unwrap();
        let (ntr, ppq, tracks) = parse(&b);
        assert_eq!(ntr as usize, p.tracks.len() + 1);
        assert_eq!(ppq as i64, PPQ);
        let song_end: i64 = p.scenes.iter().map(|s| s.len_bars(&p.tracks) as i64 * BAR * s.repeats.max(1) as i64).sum();
        // nombre de notes attendu, calculé indépendamment (sans swing)
        for (ti, t) in p.tracks.iter().enumerate() {
            let mut attendu = 0;
            for s in &p.scenes {
                let len = s.len_bars(&p.tracks) as i64 * BAR;
                if let Some(pat) = s.pattern_for(t.id).and_then(|i| t.patterns.get(i)) {
                    let boucles = (len + pat.len_ticks() - 1) / pat.len_ticks();
                    let mut n = 0;
                    for k in 0..boucles {
                        n += pat.notes.iter().filter(|nt| k * pat.len_ticks() + nt.start < len).count();
                    }
                    attendu += n * s.repeats.max(1) as usize;
                }
            }
            let evs = &tracks[ti + 1];
            let ons = evs.iter().filter(|(_, e)| e[0] & 0xF0 == 0x90).count();
            let offs = evs.iter().filter(|(_, e)| e[0] & 0xF0 == 0x80).count();
            assert_eq!(ons, attendu, "piste {}", t.name);
            assert_eq!(offs, attendu);
            if t.is_kit() {
                assert!(evs.iter().filter(|(_, e)| e[0] != 0xFF).all(|(_, e)| e[0] & 0x0F == 9));
            }
            assert!(evs.last().unwrap().0 >= song_end, "fin de piste avant la fin du morceau");
        }
        // tempo
        let tempo = tracks[0].iter().find(|(_, e)| e == &vec![0xFF, 0x51]).is_some();
        assert!(tempo);
    }

    #[test]
    fn midi_swing_et_scene() {
        let mut p = Project::demo();
        p.swing = 1.0;
        p.swing8 = false;
        let b = build(&p, Range::Scene(0, 2)).unwrap();
        let (_, _, tracks) = parse(&b);
        // avec swing max, aucune note ne tombe sur une double-croche impaire exacte
        let unit = PPQ / 4;
        for tr in &tracks[1..] {
            for (tick, e) in tr {
                if e[0] & 0xF0 == 0x90 {
                    assert!(tick.rem_euclid(2 * unit) != unit, "note non swinguée à {tick}");
                }
            }
        }
        // deux passages de la scène 0 = deux marqueurs
        assert_eq!(tracks[0].iter().filter(|(_, e)| e == &vec![0xFF, 0x06]).count(), 2);
    }
}
