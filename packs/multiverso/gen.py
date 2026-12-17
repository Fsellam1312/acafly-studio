"""Kit « MV » (MULTIVERSØ de GIØ, 166 BPM, do) : presets Forge + jobs de rendu + spec d'import.
Usage : python gen.py [réglages.json]  (les réglages surchargent les valeurs par défaut, pour itérer)."""
import json, os, sys, copy

BPM = 166.0
OUT = os.path.dirname(os.path.abspath(__file__))
os.makedirs(os.path.join(OUT, 'presets'), exist_ok=True)
os.makedirs(os.path.join(OUT, 'rendus'), exist_ok=True)
TABLES = [{"Builtin": "Basic Shapes"}] * 3


def mod(src, dst, amt, curve=0.0):
    return {"src": src, "dst": dst, "amt": amt, "bipolar": False, "aux": None, "curve": curve, "bypass": False}


def fx(i, kind, **p):
    return {"id": i, "kind": kind, "on": True, "p": p}


def dist(i, drive, mix=1.0, out=0.0, mode=1.0):
    return fx(i, "Distortion", mode=mode, drive=drive, bias=0.0, fmode=0.0, ftype=0.0, ffreq=2000.0, fq=0.2, mix=mix, out=out)


def verb(i, mix, size=0.5, decay=1.2, lowcut=300.0, typ=1.0, damp=0.5, width=1.0):
    return fx(i, "Reverb", type=typ, size=size, decay=decay, predelay=0.0, damp=damp, lowcut=lowcut, width=width, mod=0.2, mix=mix)


S = {}

# 1. Kick : sinus 110 → 57 Hz en ~90 ms, corps court (laisse la place au sub sur la 2e double-croche)
S['MV Kick Multiverso'] = dict(cat='Kick', kind='OneShot', note=33, hold=120, p={
    "A.wtpos": 0.0, "A.phase": 0.25, "A.rand": 0.0, "A.route": 3.0, "A.level": 0.92,
    "env1.attack": 0.0, "env1.hold": 0.045, "env1.decay": 0.07, "env1.dcurve": -0.35, "env1.sustain": 0.0, "env1.release": 0.006,
    "env2.attack": 0.0, "env2.decay": 0.005, "env2.dcurve": 0.3,
    "env3.attack": 0.0, "env3.decay": 0.11, "env3.dcurve": -0.2,
    "env4.attack": 0.0, "env4.decay": 0.007, "env4.dcurve": 0.6,
    "noise.on": 1.0, "noise.level": 0.0, "filt.routing": 0.0,
    "filt1.type": 3.0, "filt1.cutoff": 4500.0, "filt1.res": 0.05, "filt2.on": 1.0, "filt2.type": 1.0, "filt2.cutoff": 11000.0, "filt2.res": 0.0,
    "voice.poly": 1.0, "voice.velAmp": 0.3},
    mods=[mod({"Env": 1}, "A.coarse", 0.22), mod({"Env": 2}, "A.coarse", 0.135), mod({"Env": 3}, "noise.level", 0.22)],
    fx=[dist(1, 0.12)])

# 2. Sub : do grave tenu ~1 double-croche, presque sinus, un peu de grain
S['MV Sub Multiverso'] = dict(cat='Bass', kind='Instrument', note=36, hold=110, p={
    "A.wtpos": 0.08, "A.route": 3.0, "A.level": 0.9, "A.rand": 0.0,
    "env1.attack": 0.002, "env1.hold": 0.0, "env1.decay": 0.25, "env1.sustain": 0.85, "env1.release": 0.025,
    "voice.poly": 1.0, "voice.mono": 1.0, "voice.velAmp": 0.2},
    mods=[], fx=[dist(1, 0.18, mix=0.5)])

# 3. Bounce : coup de basse en do3 qui tombe d'un octave et demi en ~50 ms, saturé
S['MV Bounce Multiverso'] = dict(cat='Bass', kind='Instrument', note=48, hold=140, p={
    "A.wtpos": 0.5, "A.route": 0.0, "A.level": 0.85, "A.rand": 0.0, "A.uni": 1.0,
    "sub.on": 1.0, "sub.oct": -1.0, "sub.level": 0.35, "sub.route": 3.0,
    "env1.attack": 0.0, "env1.hold": 0.05, "env1.decay": 0.12, "env1.dcurve": -0.3, "env1.sustain": 0.0, "env1.release": 0.02,
    "env3.attack": 0.0, "env3.decay": 0.06, "env3.dcurve": -0.3,
    "filt1.type": 1.0, "filt1.cutoff": 1800.0, "filt1.res": 0.2,
    "voice.poly": 1.0, "voice.mono": 1.0, "voice.velAmp": 0.4},
    mods=[mod({"Env": 2}, "A.coarse", 0.19), mod({"Env": 2}, "filt1.cutoff", 0.2)],
    fx=[dist(1, 0.4, mix=0.8, out=-3.0)])

# 4-5. Hats : bruit 6-10 kHz, ~70 ms (fermé) et ~130 ms (ouvert)
for name, dec in (('MV Hat Multiverso', 0.05), ('MV Hat Ouvert Multiverso', 0.11)):
    S[name] = dict(cat='Hat', kind='OneShot', note=60, hold=40 if dec < 0.08 else 90, p={
        "A.on": 0.0, "noise.on": 1.0, "noise.level": 1.0, "noise.type": 0.0,
        "env1.attack": 0.0, "env1.hold": 0.003, "env1.decay": dec, "env1.dcurve": -0.4, "env1.sustain": 0.0, "env1.release": 0.01,
        "filt.routing": 0.0, "filt1.type": 3.0, "filt1.cutoff": 6200.0, "filt1.res": 0.15,
        "filt2.on": 1.0, "filt2.type": 1.0, "filt2.cutoff": 13000.0, "filt2.res": 0.0,
        "voice.poly": 4.0, "voice.velAmp": 0.6},
        mods=[], fx=[])

# 6. Perc métal : ~720 Hz inharmonique (FM), clic aigu, 50 ms
S['MV Perc Metal Multiverso'] = dict(cat='Perc', kind='OneShot', note=78, hold=40, p={
    "A.wtpos": 0.0, "A.warp1": 13.0, "A.warp1amt": 0.35, "A.rand": 0.0, "A.level": 0.8,
    "B.on": 1.0, "B.level": 0.0, "B.semi": 6.0, "B.fine": 20.0, "B.wtpos": 0.0, "B.rand": 0.0,
    "noise.on": 1.0, "noise.level": 0.0,
    "env1.attack": 0.0, "env1.hold": 0.004, "env1.decay": 0.05, "env1.dcurve": -0.4, "env1.sustain": 0.0, "env1.release": 0.01,
    "env4.attack": 0.0, "env4.decay": 0.006,
    "filt1.type": 2.0, "filt1.cutoff": 450.0, "filt1.res": 0.1,
    "voice.poly": 4.0, "voice.velAmp": 0.5},
    mods=[mod({"Env": 3}, "noise.level", 0.4)], fx=[])

# 7. Perc tonale (bongo) : ~570 Hz, petit coup de hauteur, 60 ms
S['MV Perc Bongo Multiverso'] = dict(cat='Perc', kind='OneShot', note=74, hold=50, p={
    "A.wtpos": 0.2, "A.fine": -45.0, "A.rand": 0.0, "A.level": 0.85, "A.route": 3.0,
    "env1.attack": 0.0, "env1.hold": 0.006, "env1.decay": 0.06, "env1.dcurve": -0.4, "env1.sustain": 0.0, "env1.release": 0.01,
    "env3.attack": 0.0, "env3.decay": 0.012,
    "voice.poly": 4.0, "voice.velAmp": 0.5},
    mods=[mod({"Env": 2}, "A.coarse", 0.06)], fx=[dist(1, 0.15, mix=0.4)])

# 8. Stab : accord de do majeur (fondamentale, tierce, quinte), scies, étroit, brillant
S['MV Stab Majeur Multiverso'] = dict(cat='Pluck', kind='Instrument', note=60, hold=300, p={
    "A.wtpos": 0.6667, "A.uni": 5.0, "A.detune": 0.22, "A.width": 0.25, "A.level": 0.6,
    "B.on": 1.0, "B.wtpos": 0.6667, "B.semi": 4.0, "B.uni": 3.0, "B.detune": 0.2, "B.width": 0.25, "B.level": 0.45,
    "C.on": 1.0, "C.wtpos": 0.6667, "C.semi": 7.0, "C.uni": 3.0, "C.detune": 0.2, "C.width": 0.25, "C.level": 0.45,
    "env1.attack": 0.002, "env1.hold": 0.03, "env1.decay": 0.4, "env1.sustain": 0.35, "env1.release": 0.18,
    "env2.attack": 0.0, "env2.decay": 0.25, "env2.sustain": 0.0,
    "filt1.type": 1.0, "filt1.cutoff": 1400.0, "filt1.res": 0.2,
    "voice.poly": 8.0, "voice.velAmp": 0.5},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.22)],
    fx=[dist(1, 0.2, mix=0.5, out=-2.0), verb(2, 0.18, size=0.45, decay=1.0, width=0.5)])

# 9. Lead glissant : scie mono, portamento, réso
S['MV Lead Glisse Multiverso'] = dict(cat='Lead', kind='Instrument', note=55, hold=400, p={
    "A.wtpos": 0.6667, "A.uni": 2.0, "A.detune": 0.12, "A.width": 0.2, "A.level": 0.75,
    "sub.on": 1.0, "sub.oct": -1.0, "sub.level": 0.25, "sub.route": 0.0,
    "env1.attack": 0.004, "env1.decay": 0.3, "env1.sustain": 0.8, "env1.release": 0.08,
    "filt1.type": 1.0, "filt1.cutoff": 1700.0, "filt1.res": 0.35, "filt1.drive": 0.3,
    "lfo1.rate": 5.5, "lfo1.sync": 0.0, "lfo1.delay": 0.15, "lfo1.rise": 0.2,
    "voice.poly": 1.0, "voice.mono": 1.0, "voice.legato": 1.0, "voice.porta": 0.07, "voice.portaMode": 1.0, "voice.velAmp": 0.3},
    mods=[mod({"Lfo": 0}, "A.fine", 0.06)],
    fx=[dist(1, 0.25, mix=0.6, out=-2.0), fx(2, "Delay", mode=0.0, sync=11.0, timeL=250.0, timeR=375.0, feedback=0.3, mix=0.15)])

# 10. Montée : bruit sur 2 mesures à 166 BPM, filtre qui s'ouvre, volume qui monte
RISE = 2 * 4 * 60 / BPM
S['MV Montee 2 mesures'] = dict(cat='FX', kind='OneShot', note=60, hold=RISE * 1000, p={
    "A.on": 0.0, "noise.on": 1.0, "noise.level": 1.0,
    "env1.attack": RISE * 0.97, "env1.acurve": -0.5, "env1.hold": 0.0, "env1.decay": 0.05, "env1.sustain": 1.0, "env1.release": 0.06,
    "env2.attack": RISE, "env2.acurve": -0.2, "env2.sustain": 1.0,
    "filt1.type": 5.0, "filt1.cutoff": 500.0, "filt1.res": 0.45,
    "voice.poly": 1.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.33)],
    fx=[fx(1, "Phaser", depth=0.5, feedback=0.5, freq=900.0, mix=0.3, phase=0.25, rate=0.3, stages=6.0), verb(2, 0.3, size=0.8, decay=2.5, lowcut=400.0, typ=0.0)])

# 11. Impact : boum grave qui chute + souffle qui descend, grande réverb
S['MV Impact Multiverso'] = dict(cat='FX', kind='OneShot', note=33, hold=300, p={
    "A.wtpos": 0.0, "A.rand": 0.0, "A.phase": 0.25, "A.route": 3.0, "A.level": 0.9,
    "noise.on": 1.0, "noise.level": 0.55, "noise.route": 0.0,
    "env1.attack": 0.0, "env1.hold": 0.02, "env1.decay": 1.4, "env1.dcurve": -0.6, "env1.sustain": 0.0, "env1.release": 0.3,
    "env2.attack": 0.0, "env2.decay": 1.2, "env2.dcurve": -0.5,
    "env3.attack": 0.0, "env3.decay": 0.5, "env3.dcurve": -0.4,
    "filt1.type": 5.0, "filt1.cutoff": 300.0, "filt1.res": 0.3,
    "voice.poly": 1.0},
    mods=[mod({"Env": 1}, "filt1.cutoff", 0.5), mod({"Env": 2}, "A.coarse", 0.2)],
    fx=[dist(1, 0.2, mix=0.5), verb(2, 0.35, size=0.9, decay=4.0, lowcut=200.0, typ=0.0)])

# surcharges d'itération
if len(sys.argv) > 1:
    over = json.load(open(sys.argv[1], encoding='utf-8'))
    for name, o in over.items():
        for k, v in o.get('p', {}).items():
            S[name]['p'][k] = v
        for i, a in o.get('mods', {}).items():
            S[name]['mods'][int(i)]['amt'] = a
        for k in ('note', 'hold'):
            if k in o:
                S[name][k] = o[k]
        for i, p in o.get('fx', {}).items():
            S[name]['fx'][int(i)]['p'].update(p)

jobs, spec = [], []
for name, s in S.items():
    pf = {"format": "acafly-forge", "version": 1, "name": name, "category": s['cat'], "p": s['p'], "tables": TABLES,
          "samples": [None, None, None], "mods": s['mods'], "fx": s['fx']}
    fn = 'presets/%s.json' % name
    json.dump(pf, open(os.path.join(OUT, fn), 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
    jobs.append({"preset": fn, "out": 'rendus/%s.wav' % name, "note": s['note'], "hold_ms": s['hold'], "bpm": BPM})
    spec.append({"name": name, "category": s['cat'], "kind": s['kind'], "note": s['note'], "preset": pf, "hold_ms": s['hold'], "bpm": BPM})
json.dump(jobs, open(os.path.join(OUT, 'jobs.json'), 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
json.dump(spec, open(os.path.join(OUT, 'spec.json'), 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
print(len(S), 'sons')
