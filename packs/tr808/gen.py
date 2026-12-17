"""Kit « 808 » : vraie TR-808 (Michael Fischer / Technopolis, 1994, CC0 1.0).
Source : https://github.com/tidalcycles/sounds-tr808-fischer (copie dans src/, licence dans src/LICENSE).
Noms d'origine : BDttdd = Tone tt, Decay dd (00, 10 = max, 25, 50, 75).
Chaque son = sample dans l'oscillateur A de Forge (modifiable), son.wav = fichier d'origine intact.
Usage : python gen.py  ->  spec.json (importer_pack)."""
import json, os, wave
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, 'src')

# (nom, dossier/fichier, catégorie, type, accordé ?)
SONS = [
    ("808 Kick Court Sourd", "bd8/BD0025.WAV", "Kick", "OneShot", True),
    ("808 Kick Rond", "bd8/BD2550.WAV", "Kick", "OneShot", True),
    ("808 Kick Long Sourd", "bd8/BD0075.WAV", "Kick", "OneShot", True),
    ("808 Kick Claquant Court", "bd8/BD7525.WAV", "Kick", "OneShot", True),
    ("808 Kick Claquant", "bd8/BD7550.WAV", "Kick", "OneShot", True),
    ("808 Kick Boom", "bd8/BD5010.WAV", "Kick", "OneShot", True),
    ("808 Sub Long", "bd8/BD0010.WAV", "Bass", "Instrument", True),
    ("808 Sub Attaque", "bd8/BD5075.WAV", "Bass", "Instrument", True),
    ("808 Snare Sourde", "sd8/SD0050.WAV", "Snare", "OneShot", False),
    ("808 Snare", "sd8/SD5050.WAV", "Snare", "OneShot", False),
    ("808 Snare Claquante", "sd8/SD7525.WAV", "Snare", "OneShot", False),
    ("808 Clap", "cp8/CP.WAV", "Clap", "OneShot", False),
    ("808 Rim", "rs8/RS.WAV", "Perc", "OneShot", False),
    ("808 Cowbell", "cb8/CB.WAV", "Perc", "OneShot", False),
    ("808 Claves", "cl8/CL.WAV", "Perc", "OneShot", False),
    ("808 Maracas", "ma8/MA.WAV", "Perc", "OneShot", False),
    ("808 Hat Fermé", "ch8/CH.WAV", "Hat", "OneShot", False),
    ("808 Hat Ouvert Court", "oh8/OH25.WAV", "Hat", "OneShot", False),
    ("808 Hat Ouvert Long", "oh8/OH75.WAV", "Hat", "OneShot", False),
    ("808 Cymbale", "cy8/CY5050.WAV", "Hat", "OneShot", False),
    ("808 Cymbale Longue", "cy8/CY7510.WAV", "Hat", "OneShot", False),
    ("808 Tom Grave", "lt8/LT50.WAV", "Perc", "OneShot", True),
    ("808 Tom Medium", "mt8/MT50.WAV", "Perc", "OneShot", True),
    ("808 Tom Aigu", "ht8/HT50.WAV", "Perc", "OneShot", True),
    ("808 Conga Grave", "lc8/LC50.WAV", "Perc", "OneShot", True),
    ("808 Conga Medium", "mc8/MC50.WAV", "Perc", "OneShot", True),
    ("808 Conga Aigu", "hc8/HC50.WAV", "Perc", "OneShot", True),
]


def lire(path):
    w = wave.open(path)
    assert w.getsampwidth() == 2, path
    x = np.frombuffer(w.readframes(w.getnframes()), dtype='<i2').astype(np.float64) / 32768.0
    x = x.reshape(-1, w.getnchannels()).mean(axis=1)
    return x, w.getframerate()


def note_fondamentale(x, sr):
    """Pic spectral entre 30 et 1000 Hz, sur la queue (après 40 ms de transitoire)."""
    a, b = int(0.04 * sr), int(0.04 * sr) + int(0.4 * sr)
    seg = x[a:b]
    seg = seg * np.hanning(len(seg))
    n = 1 << 17
    s = np.abs(np.fft.rfft(seg, n))
    f = np.fft.rfftfreq(n, 1 / sr)
    m = (f > 30) & (f < 1000)
    f0 = f[m][np.argmax(s[m])]
    return int(round(69 + 12 * np.log2(f0 / 440.0))), f0


spec = []
for nom, rel, cat, kind, accorde in SONS:
    path = os.path.join(SRC, rel)
    x, sr = lire(path)
    dur_ms = 1000.0 * len(x) / sr
    if accorde:
        note, f0 = note_fondamentale(x, sr)
    else:
        note, f0 = 60, 0.0
    p = {
        "A.type": 1.0, "A.level": 1.0, "A.route": 3.0, "A.sroot": float(note),
        "filt1.on": 0.0,
        "env1.attack": 0.0, "env1.decay": 1.0, "env1.sustain": 1.0,
        "env1.release": 0.06 if kind == "Instrument" else 0.005,
    }
    if accorde:
        # justesse : la note racine est entière, le reste en cents
        p["A.fine"] = round(1200 * np.log2(440.0 * 2 ** ((note - 69) / 12) / f0), 1)
    pf = {"format": "acafly-forge", "version": 1, "name": nom, "category": cat, "p": p,
          "tables": [{"Builtin": "Basic Shapes"}] * 3,
          "samples": ["src/" + rel, None, None], "mods": [], "fx": [], "lfo_draw": []}
    e = {"name": nom, "category": cat, "kind": kind, "note": note, "preset": pf,
         "hold_ms": round(dur_ms + 10.0, 1), "bpm": 125.0}
    if kind == "OneShot":
        e["wav"] = "src/" + rel
    spec.append(e)
    print("%-26s %-16s %5.0f ms  note %3d  %6.1f Hz" % (nom, rel, dur_ms, note, f0))

with open(os.path.join(HERE, 'spec.json'), 'w', encoding='utf-8', newline='\n') as fh:
    json.dump(spec, fh, ensure_ascii=False, indent=1)
print(len(spec), "sons -> spec.json")
