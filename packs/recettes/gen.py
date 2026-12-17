"""Presets « Recette » : recettes publiées (Syntorial, MusicRadar) transcrites dans Forge.
Sources (lues le 2026-11-22) :
  Acid Phuture   https://syntorial.com/preset-recipe/phuture-acid-tracks-bass
  Rolling Reset  https://www.syntorial.com/preset-recipe/boris-brejcha-reset-bass/
  Reese          https://www.musicradar.com/how-to/classic-reese-bass-renegade-terrorist
  Minimoog       https://musicradar.com/how-to/minimoog-analogue-bass
  Kick analogue  https://musicradar.com/how-to/make-analogue-style-kick
Conversions : % Syntorial = position du bouton ; coupure Syntorial supposée logarithmique 20 Hz-20 kHz
(40 % -> 320 Hz). Modulation Forge = fraction de la plage normalisée (coupure : 0,1 ~ 1 octave).
Table « Basic Shapes » : wtpos 0 sinus, 1/3 triangle, 2/3 scie, 1 carré. Env 0 = ampli, Env 1 = filtre.
Usage : python gen.py  ->  presets/, jobs.json (rendre_presets), spec.json (importer_pack)."""
import json, os

OUT = os.path.dirname(os.path.abspath(__file__))
os.makedirs(os.path.join(OUT, 'presets'), exist_ok=True)
os.makedirs(os.path.join(OUT, 'rendus'), exist_ok=True)
TABLES = [{"Builtin": "Basic Shapes"}] * 3
SAW, SQUARE, SINE = 2 / 3, 1.0, 0.0
BPM = 125.0


def syn_cut(pct):
    return round(20.0 * 1000.0 ** (pct / 100.0), 1)


def mod(src, dst, amt):
    return {"src": src, "dst": dst, "amt": amt, "bipolar": False, "aux": None, "curve": 0.0, "bypass": False}


def fx(i, kind, **p):
    return {"id": i, "kind": kind, "on": True, "p": p}


def dist(i, drive, mix=1.0, out=0.0):
    return fx(i, "Distortion", mode=1.0, drive=drive, bias=0.0, fmode=0.0, ftype=0.0, ffreq=2000.0, fq=0.2, mix=mix, out=out)


def verb(i, mix, size=0.5, decay=1.2):
    return fx(i, "Reverb", type=1.0, size=size, decay=decay, predelay=0.0, damp=0.5, lowcut=300.0, width=1.0, mod=0.2, mix=mix)


def delay(i, mix, feedback, sync=11.0):  # 11 = 1/8
    return fx(i, "Delay", mode=0.0, sync=sync, timeL=240.0, timeR=242.0, feedback=feedback, mix=mix)


MONO = {"voice.poly": 1.0, "voice.mono": 1.0}
S = {}

# Acid (Syntorial « Acid Tracks ») : pulse, LP réso 95 %, env filtre 0/450 ms/0 %, drive 39 %, reverb 10 %.
# Filtre Diode (le 303 est un filtre à diodes) ; glide legato ajouté pour les slides.
S['Recette Acid Phuture'] = dict(cat='Bass', kind='Instrument', note=36, hold=400, p={
    **MONO, "voice.legato": 1.0, "voice.porta": 0.06, "voice.portaMode": 1.0, "voice.velAmp": 0.3,
    "A.wtpos": SQUARE, "A.level": 1.0, "A.rand": 0.0,
    "filt1.type": 11.0, "filt1.cutoff": syn_cut(40), "filt1.res": 0.95, "filt1.kt": 0.2,
    "env1.attack": 0.0, "env1.decay": 1.0, "env1.sustain": 1.0, "env1.release": 0.02,
    "env2.attack": 0.0, "env2.decay": 0.45, "env2.sustain": 0.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.15), mod("ModWheel", "filt1.cutoff", 0.2), mod("Vel", "filt1.cutoff", 0.08)],
    fx=[dist(1, 0.39), verb(2, 0.10, size=0.5)])

# Rolling (Syntorial « Reset ») : scie 80 % + scie +1 oct 20 %, bruit 70 %, phase remise à zéro,
# LP 30 %, env filtre 0/170 ms/0 %/10 s quantité 35 %, ampli 0/1050 ms/70 %/150 ms, delay 1/8, reverb 20 %.
S['Recette Rolling Reset'] = dict(cat='Bass', kind='Instrument', note=36, hold=400, p={
    **MONO, "voice.velAmp": 0.3,
    "A.wtpos": SAW, "A.level": 0.8, "A.rand": 0.0, "A.phase": 0.0,
    "B.on": 1.0, "B.wtpos": SAW, "B.oct": 1.0, "B.level": 0.2, "B.rand": 0.0, "B.phase": 0.0,
    "noise.on": 1.0, "noise.level": 0.7,
    "filt1.type": 1.0, "filt1.cutoff": syn_cut(30), "filt1.res": 0.1,
    "env1.attack": 0.0, "env1.decay": 1.05, "env1.sustain": 0.7, "env1.release": 0.15,
    "env2.attack": 0.0, "env2.decay": 0.17, "env2.sustain": 0.0, "env2.release": 10.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.35), mod("ModWheel", "filt1.cutoff", 0.55)],
    fx=[delay(1, 0.15, 0.25), verb(2, 0.20, size=0.5)])

# Reese (MusicRadar) : 2 scies même octave, ±55 cents, phase remise à zéro, unison 2 (étendue 65 %, désaccord 50 %),
# LP 24 vers 4 kHz, un peu de réso, env filtre courte ~15 %, legato + portamento, sub dessous, souffle léger.
S['Recette Reese'] = dict(cat='Bass', kind='Instrument', note=36, hold=800, p={
    **MONO, "voice.legato": 1.0, "voice.porta": 0.04, "voice.portaMode": 1.0, "voice.velAmp": 0.2,
    "A.wtpos": SAW, "A.fine": 55.0, "A.uni": 2.0, "A.detune": 0.5, "A.width": 0.65, "A.level": 0.35, "A.rand": 0.0, "A.phase": 0.0,
    "B.on": 1.0, "B.wtpos": SAW, "B.fine": -55.0, "B.uni": 2.0, "B.detune": 0.5, "B.width": 0.65, "B.level": 0.35, "B.rand": 0.0, "B.phase": 0.0,
    "sub.on": 1.0, "sub.oct": 0.0, "sub.level": 0.35, "sub.route": 3.0,
    "noise.on": 1.0, "noise.level": 0.06,
    "filt1.type": 1.0, "filt1.cutoff": 4000.0, "filt1.res": 0.15,
    "env1.attack": 0.0, "env1.decay": 1.0, "env1.sustain": 1.0, "env1.release": 0.08,
    "env2.attack": 0.0, "env2.decay": 0.15, "env2.sustain": 0.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.15)],
    fx=[])

# Minimoog (MusicRadar, Alchemy) : scie 32' + 2 carrés 16' désaccordés ±10 cents, LP 24 ladder 120 Hz réso 25 %,
# env filtre D 0,20 s S 0 profondeur 60 %, ampli A 0 S plein R 1 s, mono retrig, un peu de glide.
S['Recette Minimoog'] = dict(cat='Bass', kind='Instrument', note=36, hold=500, p={
    **MONO, "voice.porta": 0.03, "voice.portaMode": 0.0, "voice.velAmp": 0.3,
    "A.wtpos": SAW, "A.oct": -1.0, "A.level": 0.85, "A.rand": 0.0,
    "B.on": 1.0, "B.wtpos": SQUARE, "B.fine": 10.0, "B.level": 0.55,
    "C.on": 1.0, "C.wtpos": SQUARE, "C.fine": -10.0, "C.level": 0.55,
    "filt1.type": 9.0, "filt1.cutoff": 120.0, "filt1.res": 0.25, "filt1.kt": 0.5,
    "env1.attack": 0.0, "env1.decay": 1.0, "env1.sustain": 1.0, "env1.release": 1.0,
    "env2.attack": 0.0, "env2.decay": 0.2, "env2.sustain": 0.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.6)],
    fx=[])

# Kick analogique (MusicRadar) : sinus vers 56 Hz (la grave), env de hauteur courte positive,
# ampli attaque mini, decay court, un peu de sustain, release longue, saturation.
S['Recette Kick Analogique'] = dict(cat='Kick', kind='OneShot', note=33, hold=150, p={
    "voice.poly": 1.0, "voice.velAmp": 0.3, "global.tune": 32.0,
    "A.wtpos": SINE, "A.level": 0.95, "A.rand": 0.0, "A.phase": 0.25, "A.route": 3.0,
    "env1.attack": 0.0, "env1.decay": 0.25, "env1.sustain": 0.15, "env1.release": 0.4,
    "env2.attack": 0.0, "env2.decay": 0.045, "env2.sustain": 0.0, "env2.dcurve": -0.4},
    mods=[mod({"Env": 1}, "A.coarse", 0.25)],
    fx=[dist(1, 0.2, mix=0.6)])

jobs, spec = [], []
for name, s in S.items():
    pf = {"format": "acafly-forge", "version": 1, "name": name, "category": s['cat'], "p": s['p'], "tables": TABLES,
          "samples": [None, None, None], "mods": s['mods'], "fx": s['fx'], "lfo_draw": []}
    fn = 'presets/%s.json' % name
    with open(os.path.join(OUT, fn), 'w', encoding='utf-8', newline='\n') as fh:
        json.dump(pf, fh, ensure_ascii=False, indent=1)
    jobs.append({"preset": fn, "out": 'rendus/%s.wav' % name, "note": s['note'], "hold_ms": s['hold'], "bpm": BPM})
    spec.append({"name": name, "category": s['cat'], "kind": s['kind'], "note": s['note'], "preset": pf, "hold_ms": s['hold'], "bpm": BPM})
for f, d in (('jobs.json', jobs), ('spec.json', spec)):
    with open(os.path.join(OUT, f), 'w', encoding='utf-8', newline='\n') as fh:
        json.dump(d, fh, ensure_ascii=False, indent=1)
print(len(spec), "presets")
