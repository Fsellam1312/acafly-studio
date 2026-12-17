"""Étape 2 : catégories, noms, étiquettes, gain. Sort prep.json (sons du freelance retenus),
v1_tags.json (étiquettes des sons v1) et ecartes.json. Usage : python -I classer.py"""
import json, os, sys, collections
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from analyse import lire_wav, LIBS
import numpy as np

BASE = os.path.dirname(os.path.abspath(__file__))
CIBLE = -4.0  # crête visée à la note de référence (médiane v1 ≈ -4,7 dBFS)

PREFIXES = {
    "BA": "Bass", "808": "Bass", "MDL": "Bass",
    "LD": "Lead", "SY": "Synth", "CH": "Synth",
    "PD": "Pad", "PAD": "Pad", "PL": "Pluck",
    "KY": "Keys", "EP": "Keys", "PN": "Keys", "OR": "Keys", "MAL": "Keys", "BL": "Keys",
    "ARP": "Arp", "SEQ": "Arp",
    "GTR": "Acoustique", "GT": "Acoustique", "BR": "Acoustique", "STR": "Acoustique", "ORCH": "Acoustique",
    "WIND": "Acoustique", "VOX": "Acoustique", "INST": "Acoustique", "INIT": "Acoustique",
    "LOOP": "Loop", "FX": "FX", "HIT": "FX", "SC": "FX", "KIT": "Perc",
}
EXTRA_TAGS = {"KIT": "kit", "808": "808", "SC": "ambiance", "HIT": "impact", "CH": "accord", "VOX": "voix",
              "GTR": "guitare", "GT": "guitare", "BR": "cuivres", "STR": "cordes", "ORCH": "orchestre", "WIND": "vents",
              "EP": "piano électrique", "PN": "piano", "OR": "orgue", "MAL": "mallet", "BL": "cloche", "SEQ": "séquence"}

def split(name):
    if " - " in name:
        p, n = name.split(" - ", 1)
        return p.strip(), n.strip()
    if name.startswith("PD "):
        return "PD", name[3:].strip()
    return "", name.strip()

def cat_dr(n):
    l = n.lower()
    for k, c in (("kick", "Kick"), ("snare", "Snare"), ("clap", "Clap"), ("hat", "Hat")):
        if k in l:
            return c
    if "beat" in l:
        return "Loop"
    return "Perc"

def main():
    d = json.load(open(os.path.join(BASE, "tri.json"), encoding="utf-8"))
    rap = {e["dir"]: e for e in json.load(open(os.path.join(BASE, "fl", "rapport.json"), encoding="utf-8"))}
    prep, ecartes, v1 = [], [], {}
    # centroïde médian par catégorie (pour sombre / brillant)
    rows = []
    for k, v in d.items():
        if v["lib"] == "fl":
            p, n = split(v["name"])
            if p == "SerumFX":
                v["raisons"].append("effet sur entrée audio (aucun son seul)")
            cat = cat_dr(n) if p == "DR" else PREFIXES.get(p, v["category"] if v["category"] != "Autre" else "Autre")
            if p == "HV":
                cat = "Bass" if "reese" in n.lower() else "Lead"
        else:
            p, n, cat = "", v["name"], v["category"]
        v["_p"], v["_n"], v["_cat"] = p, n, cat
        if v["raisons"]:
            ecartes.append({"lib": v["lib"], "name": v["name"], "raisons": v["raisons"]})
            continue
        rows.append(v)
    med = collections.defaultdict(list)
    for v in rows:
        if v.get("centroid"):
            med[v["_cat"]].append(v["centroid"])
    med = {c: float(np.median(x)) for c, x in med.items()}
    noms = collections.Counter()
    for v in rows:
        tags = []
        dur = v.get("dur", 0)
        if dur < 0.5:
            tags.append("court")
        elif dur > 4.0:
            tags.append("long")
        c = v.get("centroid")
        if c and med.get(v["_cat"]):
            r = c / med[v["_cat"]]
            if r < 0.6:
                tags.append("sombre")
            elif r > 1.6:
                tags.append("brillant")
        if v["_p"] in EXTRA_TAGS:
            tags.append(EXTRA_TAGS[v["_p"]])
        if v["lib"] == "v1":
            v1[v["dir"]] = tags
            continue
        # gain : d'après le rendu moteur à la note de référence (pas l'aperçu du freelance)
        e = rap[v["dir"]]
        x, _ = lire_wav(os.path.join(BASE, "fl", e["rendus"][0]["wav"]))
        pk = 20 * np.log10(max(float(np.abs(x).max()), 1e-12))
        g = CIBLE - pk
        if g > 96:
            ecartes.append({"lib": "fl", "name": v["name"], "raisons": [f"trop faible dans le moteur (crête {pk:.0f} dBFS)"]})
            continue
        nom = v["_n"]
        noms[(v["_cat"], nom)] += 1
        if noms[(v["_cat"], nom)] > 1:
            nom = f"{nom} {noms[(v['_cat'], nom)]}"
        prep.append({"src": os.path.join(LIBS["fl"], v["dir"]).replace("\\", "/"), "name": nom, "category": v["_cat"],
                     "tags": tags, "gain_db": round(float(g), 1), "orig": v["name"]})
    for f, o in (("prep.json", prep), ("v1_tags.json", v1), ("ecartes.json", ecartes)):
        json.dump(o, open(os.path.join(BASE, f), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    print("retenus freelance", len(prep), "| écartés", len(ecartes), "| v1", len(v1))
    tot = collections.Counter(x["category"] for x in prep)
    for k, v in d.items():
        if v["lib"] == "v1" and not v["raisons"]:
            tot[v["_cat"]] += 1
    print("par catégorie (v1 + freelance) :", dict(sorted(tot.items(), key=lambda t: -t[1])))
    g = np.array([x["gain_db"] for x in prep])
    print("gain : médiane", np.median(g), "min", g.min(), "max", g.max(), "> 24 dB :", (g > 24).sum())
    t = collections.Counter(t for x in prep for t in x["tags"])
    print("étiquettes :", dict(t.most_common(12)))

main()
