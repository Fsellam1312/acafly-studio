"""Choisit les Essentiels : par catégorie, 8 sons aussi différents que possible (le plus typique d'abord,
puis à chaque fois le plus éloigné des déjà choisis). Lit les son.wav (aperçus rendus par le moteur).
Usage : python -I essentiels.py  ->  essentiels.json (liste de dossiers)"""
import glob, json, os, sys, collections
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyse import lire_wav, mesures
import numpy as np

HERE = os.path.dirname(os.path.abspath(__file__))
LIBS = [os.path.join(HERE, "Library"), "C:/Users/Fay/Music/acaFly Studio/Library"]
PAR_CAT = 8
CATS = ["Kick", "Snare", "Clap", "Hat", "Perc", "Bass", "Lead", "Synth", "Pad", "Pluck", "Keys", "Arp", "Acoustique", "Loop", "FX"]

def main():
    groups = collections.defaultdict(list)
    for lib in LIBS:
        for m in glob.glob(os.path.join(lib, "*", "meta.json")):
            d = os.path.dirname(m)
            it = json.load(open(m, encoding="utf-8"))
            try:
                x, sr = lire_wav(os.path.join(d, "son.wav"))
            except Exception:
                continue
            ms = mesures(x, sr)
            if ms.get("nan"):
                continue
            f = np.concatenate([ms["_spec"] / 3.0, ms["_env"] * 4.0, [np.log(ms["dur"] + 0.05) * 2.0]])
            cat = it["category"] if it["category"] in CATS else "Autre"
            groups[cat].append((d, it["name"], f))
    choix = []
    for cat, g in groups.items():
        F = np.array([x[2] for x in g])
        k = min(PAR_CAT, len(g))
        # k-moyennes (8 familles de timbre), puis le son le plus typique de chaque famille :
        # variété sans prendre les cas extrêmes
        first = int(np.argmin(((F - F.mean(0)) ** 2).sum(1)))
        cent = [first]
        dist = ((F - F[first]) ** 2).sum(1)
        while len(cent) < k:
            j = int(np.argmax(dist))
            cent.append(j)
            dist = np.minimum(dist, ((F - F[j]) ** 2).sum(1))
        C = F[cent].copy()
        for _ in range(30):
            lab = np.argmin(((F[:, None, :] - C[None]) ** 2).sum(2), 1)
            for c in range(k):
                if (lab == c).any():
                    C[c] = F[lab == c].mean(0)
        pick = []
        for c in range(k):
            m = np.where(lab == c)[0]
            if len(m):
                pick.append(int(m[np.argmin(((F[m] - C[c]) ** 2).sum(1))]))
        # sons déjà validés par Fayçal : toujours dans la sélection
        imp = [j for j, x in enumerate(g) if cat == "Kick" and x[1].startswith("NW Kick") and "v3" in x[1]]
        pick = (imp + [j for j in pick if j not in imp])[: max(k, len(imp))]
        print(f"{cat} ({len(g)}) :", ", ".join(g[j][1] for j in pick))
        choix += [g[j][0].replace("\\", "/") for j in pick]
    json.dump(choix, open(os.path.join(HERE, "essentiels.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print("total", len(choix))

main()
