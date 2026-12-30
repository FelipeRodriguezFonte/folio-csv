"""Casos 37–42. Ejecutar desde la raíz de Visor-Csv con el bridge de la versión auditada."""
import json
from pathlib import Path
import subprocess
import time

CASES = Path(__file__).resolve().parent / "casos"
BIN = Path("src-tauri/target/release/examples/bridge").resolve()


def check(condition, details):
    if not condition:
        raise RuntimeError(details)


def call(action, **args):
    print(json.dumps(dict(action=action, **args)), file=engine.stdin, flush=True)
    reply = json.loads(engine.stdout.readline())
    check("error" not in reply, reply)
    return reply["data"]


def load(name):
    doc = call("open", path=str(CASES / name), format={})["id"]
    deadline = time.monotonic() + 10
    while True:
        status = call("status", id=doc)
        check(not status["error"] and time.monotonic() < deadline, status)
        if status["ready"]:
            return doc
        time.sleep(0.01)


def compare(a, b, name, pairs, same, modified=0, explicit=False):
    for sensitive in [False, True]:
        for disk in [False, True]:
            args = dict(id=a, other=b, disk=disk,
                        options=dict(caseSensitive=sensitive, keyColumn=name))
            if explicit == "empty":
                args["rules"] = {}
            elif explicit:
                args["rules"] = dict(pairs=pairs)
            report = call("compare", **args)
            summary = report["summary"] if disk else report
            check(summary["columnPairs"] == pairs, (args,summary))
            check([summary[k] for k in ("added","removed","modified","unchanged")] ==
                  [0,0,modified,same], (args,summary))
            if disk:
                call("close_diff", report=report["report"])


with subprocess.Popen([str(BIN)], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                      text=True) as engine:
    for first, second in [("a","b"),("b","a")]:
        a, b = [load(f"adv_col_{s}.csv") for s in (first,second)]
        check(call("detect_diff_key",id=a,other=b)==0, "37: clave incorrecta")
        for key in ["id","ID"]:
            compare(a,b,key,[[0,1],[1,0],[2,2]],2)
        print("37 OK · id e ID en sentido", first, second)
        a,b = [load(f"adv_d_{s}.csv") for s in (first,second)]
        check(call("detect_diff_key",id=a,other=b)==0, "38: clave incorrecta")
        compare(a,b,"Pedido",[[0,0],[1,1]],3)
        compare(a,b,"Pedido",[[0,0],[1,1]],3,explicit="empty")
        compare(a,b,"Pedido",[[0,0],[1,1]],3,explicit=True)
        print("38 OK · pedido y PEDIDO en sentido", first, second)
    a,b = load("prioridad-A.csv"),load("prioridad-B.csv")
    compare(a,b,"id",[[0,2],[1,0],[2,1],[3,3]],2)
    print("39 OK · Se reservaron las coincidencias exactas posteriores")
    a,b = load("adv_rep_a.csv"),load("adv_rep_b.csv")
    compare(a,b,"Pedido",[[0,0],[1,1],[2,2]],1,1)
    print("40 OK · Cabeceras repetidas")
    a,b = load("unicode-A.csv"),load("unicode-B.csv")
    compare(a,b,"CÓDIGO",[[0,1],[1,0]],2)
    print("41 OK · Mayúsculas Unicode y columnas reordenadas")
    a,b = load("manual-A.csv"),load("manual-B.csv")
    compare(a,b,"Pedido",[[0,0],[1,2],[2,1]],2,explicit=True)
    compare(a,b,"Pedido",[[0,0],[1,1],[2,2]],0,2)
    print("42 OK · Las parejas manuales tienen prioridad")
