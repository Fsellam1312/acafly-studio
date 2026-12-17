"""Étape 4 : déplace les sons préparés dans la vraie bibliothèque, écrit étiquettes et Essentiels.
Usage : python -I importer.py"""
import json, os, shutil

HERE = os.path.dirname(os.path.abspath(__file__)).replace("\\", "/")
STAGE = HERE + "/Library"
LIB = "C:/Users/Fay/Music/acaFly Studio/Library"

ess = set(json.load(open(HERE + "/essentiels.json", encoding="utf-8")))
v1_tags = json.load(open(HERE + "/v1_tags.json", encoding="utf-8"))

def ecrire(path, it):
    tmp = path + ".tmp"
    with open(tmp, "w", encoding="utf-8", newline="\n") as f:
        json.dump(it, f, ensure_ascii=False, indent=2)
    os.replace(tmp, path)

def marquer(d, essential, tags=None):
    p = d + "/meta.json"
    it = json.load(open(p, encoding="utf-8"))
    if tags is not None:
        if tags:
            it["tags"] = tags
        else:
            it.pop("tags", None)
    if essential:
        it["essential"] = True
    else:
        it.pop("essential", None)
    ecrire(p, it)

# v1 : étiquettes et sélection
n1 = 0
for name in os.listdir(LIB):
    d = LIB + "/" + name
    if not os.path.isfile(d + "/meta.json"):
        continue
    marquer(d, d in ess, v1_tags.get(name, []))
    n1 += 1

# freelance : marquer puis déplacer
n2 = 0
for name in sorted(os.listdir(STAGE)):
    d = STAGE + "/" + name
    if not os.path.isfile(d + "/meta.json"):
        continue
    marquer(d, d in ess)
    dst = LIB + "/" + name
    if os.path.exists(dst):
        raise SystemExit(f"existe déjà : {dst}")
    shutil.move(d, dst)
    n2 += 1

tot = sum(1 for n in os.listdir(LIB) if os.path.isfile(LIB + "/" + n + "/meta.json"))
es = sum(1 for n in os.listdir(LIB) if os.path.isfile(LIB + "/" + n + "/meta.json")
         and json.load(open(LIB + "/" + n + "/meta.json", encoding="utf-8")).get("essential"))
print("v1 marqués", n1, "| importés", n2, "| bibliothèque", tot, "| essentiels", es)
