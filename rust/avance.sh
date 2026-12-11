#!/usr/bin/env bash
# Barra de avance de la migración a Rust. Lee avance.json y MIDE el proyecto:
#   hecho = número 0..1 | lista de pasos [texto, 0|1]
#         | {"lineas":[base, objetivo], "capturas": regex, "archivos": [globs], "verificado": bool}
#   automático: 60 % líneas nuevas en src/ui, 40 % capturas de referencia/ui/capturas ya generadas
#   en referencia/ui/rust; tope 95 % hasta "verificado".
#   ./avance.sh | ./avance.sh corta | ./avance.sh marca "6.2" "paso"
cd "$(dirname "$0")" && python3 - "$@" <<'PY'
import json, sys, os, re, time, glob
a = sys.argv[1:] or [""]
d = json.load(open("avance.json"))
if a[0] == "marca":
    for f in d["fases"]:
        if f[0].startswith(a[1] + " "):
            if isinstance(f[2], dict): f[2]["verificado"] = True
            else:
                for p in f[2]:
                    if p[0] == a[2]: p[1] = 1
    json.dump(d, open("avance.json", "w"), ensure_ascii=False, indent=1); sys.exit()
ui = [p for p in glob.glob("src/ui/**/*", recursive=True) if p.endswith((".rs", ".slint"))]
lineas = sum(sum(1 for _ in open(p, errors="ignore")) for p in ui)
reciente = max((os.path.getmtime(p) for p in glob.glob("src/**/*", recursive=True) + glob.glob("tests/*") if os.path.isfile(p)), default=0)
ref, hechas = os.listdir("referencia/ui/capturas"), set(os.listdir("referencia/ui/rust"))
def frac(h):
    if isinstance(h, list): return sum(p[1] for p in h) / len(h)
    if not isinstance(h, dict): return h
    if h.get("verificado"): return 1.0
    partes = []
    if "lineas" in h:
        base, obj = h["lineas"]
        partes.append((0.6, 0 if base is None else min(1, max(0, lineas - base) / obj)))
    if "capturas" in h:
        r = [c for c in ref if re.match(h["capturas"], c)]
        partes.append((0.4, sum(c in hechas for c in r) / len(r)))
    if "archivos" in h:
        partes.append((1, sum(bool(glob.glob(g)) for g in h["archivos"]) / len(h["archivos"])))
    return min(0.95, sum(w * v for w, v in partes) / sum(w for w, _ in partes))
f = d["fases"]
total = sum(p for _, p, _ in f); pct = 100 * sum(p * frac(h) for _, p, h in f) / total
def barra(x, n=30):
    llenos = round(x * n); return "█" * llenos + "░" * (n - llenos)
act = next((x for x in f if frac(x[2]) < 1), None)
if a[0] == "corta":
    print(f"Migración a Rust {barra(pct / 100, 20)} {pct:.1f}% · {act[0] if act else 'terminado'}")
else:
    print(f"\nMigración de PartituraLibre a Rust\n{barra(pct / 100)} {pct:.1f}%\n")
    for n, p, h in f:
        x = frac(h); marca = "✔" if x >= 1 else ("…" if x > 0 else " ")
        print(f" {marca} {barra(x, 10)} {x*100:3.0f}%  {n}")
        if x < 1 and isinstance(h, list) and act and h is act[2]:
            for t, ok in h: print(f"        {'✔' if ok else '·'} {t}")
    m = int((time.time() - reciente) // 60)
    print(f"\nSe calcula solo midiendo el código ({lineas} líneas de interfaz) y las capturas.")
    print(f"Último cambio en el código: hace {m} min" if m else "Último cambio en el código: ahora mismo")
PY
