import json, os, sys, glob
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyse import lire_wav
import numpy as np
pk = []
bad = []
for m in glob.glob("Library/*/meta.json"):
    d = os.path.dirname(m)
    x, sr = lire_wav(os.path.join(d, "son.wav"))
    p = 20 * np.log10(max(float(np.abs(x).max()), 1e-12))
    pk.append(p)
    if p < -12 or p > 0:
        bad.append((json.load(open(m, encoding="utf-8"))["name"], round(p, 1)))
pk = np.array(pk)
print("sons", len(pk), "crête médiane", round(float(np.median(pk)), 1), "p5", round(float(np.percentile(pk, 5)), 1), "p95", round(float(np.percentile(pk, 95)), 1))
print("hors -12..0 dBFS :", len(bad), bad[:15])
