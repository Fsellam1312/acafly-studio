"""Tri des sons rendus par le test trier_bibliotheque. Usage : python analyse.py <dossier_tri>"""
import json, struct, sys, os
import numpy as np

def lire_wav(p):
    with open(p, "rb") as f:
        d = f.read()
    i, fmt, data = 12, None, None
    while i + 8 <= len(d):
        cid, sz = d[i:i+4], struct.unpack("<I", d[i+4:i+8])[0]
        body = d[i+8:i+8+sz]
        if cid == b"fmt ":
            tag, ch, sr, _, _, bits = struct.unpack("<HHIIHH", body[:16])
            if tag == 0xFFFE and len(body) >= 26:
                tag = struct.unpack("<H", body[24:26])[0]
            fmt = (tag, ch, sr, bits)
        elif cid == b"data":
            data = body
        i += 8 + sz + (sz & 1)
    tag, ch, sr, bits = fmt
    if tag == 3 and bits == 32:
        x = np.frombuffer(data[: len(data) // 4 * 4], dtype="<f4")
    elif tag == 3 and bits == 64:
        x = np.frombuffer(data[: len(data) // 8 * 8], dtype="<f8")
    elif bits == 16:
        x = np.frombuffer(data[: len(data) // 2 * 2], dtype="<i2") / 32768.0
    elif bits == 24:
        b = np.frombuffer(data[: len(data) // 3 * 3], dtype=np.uint8).reshape(-1, 3).astype(np.int32)
        v = b[:, 0] | (b[:, 1] << 8) | (b[:, 2] << 16)
        x = np.where(v >= 1 << 23, v - (1 << 24), v) / 8388608.0
    elif bits == 32:
        x = np.frombuffer(data[: len(data) // 4 * 4], dtype="<i4") / 2147483648.0
    else:
        raise ValueError(f"format {tag}/{bits} bits")
    x = np.asarray(x, dtype=np.float32)
    return x[: len(x) // ch * ch].reshape(-1, ch), sr

LIBS = {"v1": "C:/Users/Fay/Music/acaFly Studio/Library",
        "fl": "C:/Users/Fay/Desktop/acafly-studio-serum/data/Library.original-freelance"}

def db(v):
    return 20 * np.log10(max(float(v), 1e-12))

def mesures(x, sr):
    m = x.mean(axis=1)
    if not np.all(np.isfinite(x)):
        return {"nan": True}
    pk = np.abs(x).max()
    env = np.sqrt(np.convolve(m * m, np.ones(441) / 441, mode="same"))
    act = env > 10 ** (-60 / 20)
    dur = act.sum() / sr
    rms = np.sqrt((m[act] ** 2).mean()) if act.any() else 0.0
    dc = abs(m.mean()) / (np.sqrt((m * m).mean()) + 1e-12)
    l, r = x[:, 0], x[:, -1]
    corr = float((l * r).sum() / (np.sqrt((l * l).sum() * (r * r).sum()) + 1e-12))
    # empreinte : spectre moyen en 48 bandes log + enveloppe en 32 points
    n = 4096
    seg = m[: min(len(m), sr * 3)]
    if len(seg) < n:
        seg = np.pad(seg, (0, n - len(seg)))
    fr = np.lib.stride_tricks.sliding_window_view(seg, n)[:: n // 2] * np.hanning(n)
    sp = (np.abs(np.fft.rfft(fr, axis=1)) ** 2).mean(axis=0)
    f = np.fft.rfftfreq(n, 1 / sr)
    edges = np.geomspace(30, 18000, 49)
    bands = np.array([sp[(f >= a) & (f < b)].sum() + 1e-12 for a, b in zip(edges[:-1], edges[1:])])
    spec = 10 * np.log10(bands / bands.sum())
    cent = float((sp * f).sum() / (sp.sum() + 1e-12))
    ev = np.interp(np.linspace(0, len(env) - 1, 32), np.arange(len(env)), env)
    return {"peak_db": db(pk), "rms_db": db(rms), "dur": float(dur), "dc": float(dc), "corr": corr,
            "centroid": cent, "_spec": spec, "_env": ev / (ev.max() + 1e-12), "len": len(m) / sr}

def main(base):
    out = {}
    for lib in (sys.argv[2:] or ["v1", "fl"]):
        rap = json.load(open(os.path.join(base, lib, "rapport.json"), encoding="utf-8"))
        for e in rap:
            key = f"{lib}/{e['dir']}"
            res = {"lib": lib, "dir": e["dir"], "name": e.get("name"), "category": e.get("category"),
                   "kind": e.get("kind"), "raisons": [], "alertes": []}
            if "erreur" in e:
                res["raisons"].append(e["erreur"])
                out[key] = res
                continue
            if e["warn"]:
                res["raisons"].append("fichiers manquants : " + "; ".join(e["warn"])[:150])
            ms = {}
            for r in e["rendus"]:
                if r.get("panique"):
                    ms[r["tag"]] = {"panique": True}
                elif r["wav"] is None:
                    ms[r["tag"]] = {"vide": True}
                else:
                    x, sr = lire_wav(os.path.join(base, lib, r["wav"]))
                    ms[r["tag"]] = mesures(x, sr)
            # son.wav : ce que l'appli joue pour un one-shot ; pour un instrument, preuve
            # qu'il est audible en note longue (montées)
            sw = None
            try:
                xs, srs = lire_wav(os.path.join(LIBS[lib], e["dir"], "son.wav"))
                sw = mesures(xs, srs)
            except Exception as ex:
                res["alertes"].append(f"son.wav illisible ({ex})")
            if res["kind"] == "OneShot":
                if sw is None:
                    res["raisons"].append("one-shot sans son.wav lisible")
                    out[key] = res
                    continue
                ms["0"] = sw
            elif sw is not None and not sw.get("nan") and ms["0"].get("peak_db", -999) < -40 and sw["peak_db"] > -40:
                res["alertes"].append("audible seulement en note longue")
                ms["0"] = sw
            m0 = ms["0"]
            if m0.get("panique"): res["raisons"].append("plante le moteur")
            elif m0.get("vide"): res["raisons"].append("silencieux")
            elif m0.get("nan"): res["raisons"].append("produit des valeurs invalides (NaN)")
            else:
                if m0["peak_db"] < -40: res["raisons"].append(f"inaudible (crête {m0['peak_db']:.0f} dBFS)")
                elif m0["dur"] < 0.008: res["raisons"].append(f"quasi muet ({m0['dur']*1000:.0f} ms audibles)")
                if m0["peak_db"] > 12: res["raisons"].append(f"explose (crête +{m0['peak_db']:.0f} dBFS)")
                elif m0["peak_db"] > 3: res["alertes"].append(f"très fort (+{m0['peak_db']:.0f} dBFS)")
                if m0["dc"] > 0.5: res["raisons"].append("décalage DC massif")
                if m0["corr"] < -0.5: res["raisons"].append("s'annule en mono")
                if res["kind"] == "Instrument":
                    for t in ("m12", "p12"):
                        mt = ms[t]
                        if mt.get("panique") or mt.get("nan"):
                            res["raisons"].append(f"casse à l'octave {'-' if t=='m12' else '+'}1")
                        elif mt.get("vide") or mt["peak_db"] < -50:
                            res["alertes"].append(f"muet à l'octave {'-' if t=='m12' else '+'}1")
                        elif mt["peak_db"] - m0["peak_db"] > 18:
                            res["raisons"].append(f"explose à l'octave {'-' if t=='m12' else '+'}1")
                res.update({k: v for k, v in m0.items() if not k.startswith("_")})
                res["_spec"], res["_env"] = m0["_spec"], m0["_env"]
            out[key] = res
    # doublons : même spectre et même enveloppe
    keys = [k for k, v in out.items() if "_spec" in v and not v["raisons"]]
    S = np.array([out[k]["_spec"] for k in keys]); E = np.array([out[k]["_env"] for k in keys])
    for i in range(len(keys)):
        for j in range(i):
            a, b = out[keys[i]], out[keys[j]]
            if "doublon_de" in b: continue
            ds = np.abs(S[i] - S[j]).mean(); de = np.abs(E[i] - E[j]).mean()
            if ds < 0.6 and de < 0.03 and abs(a["dur"] - b["dur"]) < 0.1:
                a.setdefault("doublon_de", out[keys[j]]["name"])
                a["raisons"].append(f"doublon de « {b['name']} »")
                break
    for v in out.values():
        v.pop("_spec", None); v.pop("_env", None)
    json.dump(out, open(os.path.join(base, "tri.json"), "w", encoding="utf-8"), ensure_ascii=False, indent=1)
    rej = [v for v in out.values() if v["raisons"]]
    print("total", len(out), "écartés", len(rej), "alertes", sum(1 for v in out.values() if v["alertes"] and not v["raisons"]))
    from collections import Counter
    print(Counter(v["raisons"][0].split(" (")[0].split(" «")[0].split(" :")[0] for v in rej))

if __name__ == "__main__":
    main(sys.argv[1])
