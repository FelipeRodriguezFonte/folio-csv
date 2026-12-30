import subprocess, json, time, pathlib, os, tempfile, glob

BIN = 'src-tauri/target/release/examples/bridge'
A_PATH = str(pathlib.Path('datos-prueba/Pedidos-5GB.csv').resolve())
B_PATH = str(pathlib.Path('.build/keytest/shuffle.csv').resolve())
TMPDIR = tempfile.gettempdir()

def tmp_snapshot():
    entries = set()
    for p in glob.glob(os.path.join(TMPDIR, '.tmp*')):
        entries.add(p)
    return entries

def rss_mib(pid):
    out = subprocess.run(['ps', '-o', 'rss=', '-p', str(pid)], capture_output=True, text=True).stdout.strip()
    return int(out) / 1024 if out else 0.0

before_tmp = tmp_snapshot()
p = subprocess.Popen([BIN], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

def run(action, **kw):
    print(json.dumps(dict(action=action, **kw)), file=p.stdin, flush=True)
    r = json.loads(p.stdout.readline())
    if 'error' in r:
        raise RuntimeError(r)
    return r['data']

def wait_ready(doc_id):
    while True:
        st = run('status', id=doc_id)
        assert not st['error'], st
        if st['ready']:
            return st['total']
        time.sleep(0.05)

print(f'PID={p.pid} TMPDIR={TMPDIR} baseline_rss={rss_mib(p.pid):.1f} MiB baseline_tmp={len(before_tmp)}')

for cycle in range(1, 11):
    t0 = time.monotonic()
    a = run('open', path=A_PATH, format={})['id']
    b = run('open', path=B_PATH, format={})['id']
    ta, tb = wait_ready(a), wait_ready(b)
    assert ta == tb == 34379765
    r_open = rss_mib(p.pid)

    key = run('detect_diff_key', id=a, other=b)
    assert key == 0
    r_det = rss_mib(p.pid)

    d1 = run('compare', id=a, other=b, disk=True, options={'caseSensitive': True}, rules={'keys': [0], 'pairs': [[0,0],[2,2],[3,3]]})
    assert (d1['summary']['added'], d1['summary']['removed'], d1['summary']['modified'], d1['summary']['unchanged']) == (0, 0, 10000, 34369765)
    run('close_diff', report=d1['report'])

    d2 = run('compare', id=a, other=b, disk=True, options={'caseSensitive': True}, rules={'keys': [0], 'pairs': [[0,0],[2,2]]})
    assert d2['summary']['modified'] == 0
    run('close_diff', report=d2['report'])

    d3 = run('compare', id=a, other=b, disk=True, options={'caseSensitive': True}, rules={'keys': [0], 'pairs': [[0,0],[3,3]]})
    assert d3['summary']['modified'] == 10000
    run('close_diff', report=d3['report'])
    r_cmp = rss_mib(p.pid)

    run('close', id=b)
    r_close_b = rss_mib(p.pid)
    run('close', id=a)
    time.sleep(0.1)
    r_close_all = rss_mib(p.pid)
    leaked_tmp = tmp_snapshot() - before_tmp
    elapsed = time.monotonic() - t0
    print(
        f'cycle={cycle} elapsed={elapsed:.2f}s '
        f'rss_open={r_open:.1f} rss_det={r_det:.1f} rss_cmp={r_cmp:.1f} '
        f'rss_closeB={r_close_b:.1f} rss_closeAll={r_close_all:.1f} MiB '
        f'new_tmp={len(leaked_tmp)}'
    )

p.stdin.close()
p.wait()
after_tmp = tmp_snapshot() - before_tmp
print(f'EXIT code={p.returncode} persistent_new_tmp={len(after_tmp)} sample={list(after_tmp)[:5]}')
