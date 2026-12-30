import subprocess,json,time,pathlib,threading,sys
if not __debug__:
 raise SystemExit("Ejecuta Python sin -O para habilitar las comprobaciones")
p=subprocess.Popen(['src-tauri/target/release/examples/bridge'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,text=True)
def run(action,**kw):
 print(json.dumps(dict(action=action,**kw)),file=p.stdin,flush=True)
 r=json.loads(p.stdout.readline())
 if 'error' in r:raise Exception(r)
 return r['data']
ids=[]
start=time.monotonic()
for path in ['datos-prueba/Pedidos-5GB.csv','.build/keytest/shuffle.csv']:
 d=run('open',path=str(pathlib.Path(path).resolve()),format={})
 ids.append(d['id'])
for id in ids:
 while True:
  st=run('status',id=id)
  assert not st['error'],st
  if st['ready']:break
  time.sleep(.05)
 print(id,st['total'])
 assert st['total']==34379765
print('indexed',time.monotonic()-start)
peak=0
def monitor():
 global peak
 while p.poll() is None:
  rss=subprocess.run(['ps','-o','rss=','-p',str(p.pid)],capture_output=True,text=True).stdout.strip()
  if rss:peak=max(peak,int(rss))
  time.sleep(.2)
threading.Thread(target=monitor,daemon=True).start()
start=time.monotonic()
key=run('detect_diff_key',id=ids[0],other=ids[1])
print('detected',key,'seconds',time.monotonic()-start,'rssMiB',peak/1024)
assert key==0
if len(sys.argv)>1:
 start=time.monotonic()
 d=run('compare',id=ids[0],other=ids[1],disk=True,options={'caseSensitive':True},rules={'keys':[0],'pairs':[[0,0],[2,2],[3,3]]})
 r=d['summary']
 print('compared',time.monotonic()-start,'rssMiB',peak/1024,[(x['rowA'],x['changes'][0]['column']) for x in d['rows'][:2]])
 print({k:r[k] for k in ['added','removed','modified','unchanged']})
 assert (r['added'],r['removed'],r['modified'],r['unchanged'])==(0,0,10000,34369765)
 expected={tuple(map(int,l.split())) for l in open('.build/keytest/edits.txt')}
 seen=set()
 while len(seen)<10000:
  rows=run('diff_page',report=d['report'],filter='all',start=len(seen))
  assert rows
  for x in rows:
   pair=x['rowA'],x['rowB']
   assert pair in expected and pair not in seen and [c['column'] for c in x['changes']]==['Estado'],x
   seen.add(pair)
 assert seen==expected
 print('verified',len(seen))
 run('close_diff',report=d['report'])
p.stdin.close()
p.wait()
