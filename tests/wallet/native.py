#!/usr/bin/env python3
"""Isolated public-vector checks. No funds, accounts, remote nodes or broadcasts."""
import argparse,json,os,pathlib,select,ssl,subprocess,tempfile,threading,socket,time
parser=argparse.ArgumentParser();parser.add_argument('helper');parser.add_argument('--sandbox');args=parser.parse_args()
args.helper=str(pathlib.Path(args.helper).resolve())
# Monero's BSD-licensed tests/functional_tests/wallet.py, pinned mobile engine revision.
seed='velvet lymph giddy number token physics poetry unquoted nibs useful sabotage limits benches lifestyle eden nitrogen anvil fewest avoid batch vials washing fences goat unquoted'
expected='42ey1afDFnn4886T7196doS9GPMzexD9gXpsZJDwVjeRVdFCSoHnv7KPbBeGpzJBzHRCAs9UxqeoyFQMYbqSWYTfJJQAWDm'
with tempfile.TemporaryDirectory(prefix='monogram-wallet-',dir='/tmp') as tmp:
 root=pathlib.Path(tmp);os.chmod(root,0o700);env=os.environ.copy()
 for key,sub in [('HOME','home'),('XDG_CACHE_HOME','cache'),('XDG_CONFIG_HOME','config'),('XDG_STATE_HOME','state'),('XDG_RUNTIME_DIR','run')]:
  folder=root/sub;folder.mkdir(mode=0o700);env[key]=str(folder)
 command=[args.helper]
 if args.sandbox:
  command=[args.sandbox,'--unshare-all','--share-net','--new-session','--clearenv','--ro-bind','/nix/store','/nix/store','--proc','/proc','--dev','/dev','--tmpfs','/tmp','--ro-bind','/etc/resolv.conf','/etc/resolv.conf','--ro-bind','/etc/hosts','/etc/hosts','--bind',str(root),str(root),'--chdir',str(root),'--setenv','HOME','/tmp','--setenv','LANG','C.UTF-8','--',args.helper]
 child=subprocess.Popen(command,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,env=env,cwd=root,bufsize=1)
 serial=0
 def request(op,**fields):
  global serial
  serial+=1;child.stdin.write(json.dumps(dict(id=serial,op=op,**fields))+'\n');child.stdin.flush()
  deadline=time.monotonic()+35
  while time.monotonic()<deadline:
   if not select.select([child.stdout],[],[],1)[0]:continue
   line=child.stdout.readline();assert line,'Native wallet exited: '+child.stderr.read(4096);value=json.loads(line)
   if value.get('event'):continue
   assert value['id']==serial
   return value
  raise AssertionError('Wallet operation timed out')
 password='throwaway-fixture-password'
 try:
  restored=request('restore',path=str(root/'wallet'),password=password,network=0,seed=seed,passphrase='',polyseed=False,restore_height=0)
  assert 'error' not in restored,restored;assert restored['result']['address']==expected
  assert restored['result']['scanned'] is False
  assert request('seed')['result']['seed']==seed
  first=request('receive')['result'];second=request('receive')['result'];assert first['address']!=second['address']!=expected
  assert request('commit',quote=1)['result']['status']=='not_sent'
  assert request('prepare',destination=expected,amount='1').get('error') # No spend without scan/readiness.
  assert 'error' not in request('close')
  reopened=request('open',path=str(root/'wallet'),password=password,network=0,max_index=2,expected_address=expected)
  assert 'error' not in reopened,reopened;assert reopened['result']['max_index']>=2
  assert request('receive')['result']['max_index']>=3
  assert 'error' not in request('close')
  wrong=request('open',path=str(root/'wallet'),password='wrong',network=0,max_index=0,expected_address=expected)
  assert wrong.get('error');assert (root/'wallet.keys').is_file()
  assert 'error' not in request('open',path=str(root/'wallet'),password=password,network=0,max_index=0,expected_address=expected)
  # Self-signed local HTTPS must fail before any HTTP request reaches the server.
  cert=root/'cert.pem';key=root/'key.pem'
  subprocess.run(['openssl','req','-x509','-newkey','rsa:2048','-nodes','-keyout',str(key),'-out',str(cert),'-days','1','-subj','/CN=localhost','-addext','subjectAltName=DNS:localhost'],env=env,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,check=True)
  context=ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER);context.load_cert_chain(cert,key)
  listener=socket.socket();listener.bind(('127.0.0.1',0));listener.listen();listener.settimeout(.5);port=listener.getsockname()[1];done=threading.Event();http=[];tls_failures=[]
  def serve():
   while not done.is_set():
    try:connection,_=listener.accept()
    except socket.timeout:continue
    except OSError:return
    try:
     connection.settimeout(3)
     with context.wrap_socket(connection,server_side=True) as secure:
      data=secure.recv(1024);http.append(bool(data));secure.sendall(b'HTTP/1.1 500 Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n')
    except ssl.SSLError as error:tls_failures.append(str(error))
    except OSError:pass
    finally:connection.close()
  server=threading.Thread(target=serve,daemon=True);server.start()
  rejected=request('connect',node=f'https://localhost:{port}',username='',node_password='')
  done.set();listener.close();server.join(timeout=3)
  assert rejected.get('error'),rejected
  assert not any(http),'Untrusted TLS reached HTTP'
  assert any('UNKNOWN_CA' in error.upper() for error in tls_failures),tls_failures
  assert 'error' not in request('close')
  # Public Polyseed vector from tevador/polyseed tests/tests.c at the pinned revision.
  polyseed='raven tail swear infant grief assist regular lamp duck valid someone little harsh puppy airport language'
  restored=request('restore',path=str(root/'polyseed-wallet'),password=password,network=0,seed=polyseed,passphrase='',polyseed=True,restore_height=0)
  assert 'error' not in restored,restored
  assert request('seed')['result']['seed']==polyseed
  assert 'error' not in request('close')
  # Independent Legacy claim wallet: never reuse the main wallet seed or depend on a node.
  created=request('create',path=str(root/'claim-wallet'),password=password,network=0,legacy=True,restore_height=12345)
  assert 'error' not in created,created
  claim_address=created['result']['address'];claim_seed=request('seed')['result']
  protected=(root/'claim-wallet.keys').read_bytes()
  assert request('create',path=str(root/'claim-wallet'),password=password,network=0,legacy=True,restore_height=12345).get('error')
  assert (root/'claim-wallet.keys').read_bytes()==protected
  assert 'error' not in request('open',path=str(root/'claim-wallet'),password=password,network=0,max_index=0,expected_address=claim_address)
  assert claim_seed['polyseed'] is False and len(claim_seed['seed'].split())==25
  assert claim_seed['seed']!=seed and claim_address!=expected
  deposit=request('receive')['result']['address'];assert deposit!=claim_address
  assert request('sweep',destination=expected).get('error')
  assert 'error' not in request('close')
  recovered=request('restore',path=str(root/'claim-restore'),password=password,network=0,seed=claim_seed['seed'],passphrase='',polyseed=False,restore_height=12345,expected_address=claim_address,max_index=1)
  assert 'error' not in recovered,recovered
  assert recovered['result']['address']==claim_address and recovered['result']['restore_height']==12345
  assert 'error' not in request('close')
  raw=(root/'wallet.keys').read_bytes();assert seed.encode() not in raw and password.encode() not in raw
  assert (root/'wallet.keys').stat().st_mode & 0o077==0
  print(json.dumps({'public_25_word_vector':True,'public_16_word_polyseed_vector':True,'exact_primary_address':True,'fresh_subaddresses_persist':True,'wrong_password_preserves_keys':True,'unscanned_spend_rejected':True,'commit_without_review_rejected':True,'untrusted_https_rejected_before_http':True,'encrypted_keys_private':True,'existing_claim_keys_not_overwritten':True,'independent_legacy_claim_restore':True,'unscanned_sweep_rejected':True,'broadcasts':0}))
 finally:
  child.stdin.close()
  try:child.wait(timeout=10)
  except subprocess.TimeoutExpired:child.terminate();child.wait(timeout=5)
