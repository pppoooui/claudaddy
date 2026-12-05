import fcntl, http.client, json, os, re, socket, subprocess, sys, threading, time
from pathlib import Path
from urllib.parse import urlencode
os.umask(0o077)
base = Path.home()/'.ssh'
alias = sys.argv[1]
assert re.fullmatch(r'cd-[a-z0-9-]+',alias)
d = base/alias

def tunnel():
    port,token=json.loads((d/'endpoint').read_text())
    s=socket.create_connection(('127.0.0.1',port),10)
    s.sendall(f'GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: ssh\r\nAuthorization: Bearer {token}\r\n\r\n'.encode())
    header=b''
    while not header.endswith(b'\r\n\r\n'):
        c=s.recv(1)
        if not c or len(header)>4096: raise RuntimeError('SSH tunnel unavailable')
        header+=c
    if not header.startswith(b'HTTP/1.1 101 '): raise RuntimeError('SSH refused')
    s.settimeout(None)
    def upload():
        while True:
            data=os.read(0,65536)
            if not data: break
            s.sendall(data)
        s.shutdown(socket.SHUT_WR)
    threading.Thread(target=upload,daemon=True).start()
    while True:
        data=s.recv(65536)
        if not data: break
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()

def save(path,data):
    import tempfile
    with tempfile.NamedTemporaryFile(dir=path.parent,delete=False) as tmp:
        tmp.write(data.encode())
    os.replace(tmp.name,path)

def prepare():
    d.mkdir(parents=True,exist_ok=True)
    lock=(d/'lock').open('a')
    fcntl.flock(lock,fcntl.LOCK_EX)
    port,token=json.load(sys.stdin)
    if not token: raise RuntimeError('missing VM authentication')
    if not (d/'key').exists():
        subprocess.run(['ssh-keygen','-q','-t','ed25519','-N','','-f',str(d/'key')],check=True)
    headers={'Authorization':'Bearer '+token}
    for i in range(60):
        try:
            conn=http.client.HTTPConnection('127.0.0.1',port,timeout=2)
            conn.request('GET','/v1/metrics',headers=headers)
            if conn.getresponse().status==200: break
        except (OSError,http.client.HTTPException): pass
        time.sleep(1)
    else: raise RuntimeError('VM agent timeout')
    conn=http.client.HTTPConnection('127.0.0.1',port,timeout=200)
    key=' '.join((d/'key.pub').read_text().split()[:2])
    conn.request('POST','/v1/ssh',json.dumps(dict(key=key)),headers)
    res=conn.getresponse()
    obj=json.load(res)
    if res.status!=200: raise RuntimeError(str(obj)+' 请检查网络或重启 VM')
    folder=sys.argv[2]
    if folder not in [p['guest_path'] for p in obj['projects']]: raise RuntimeError('目录未挂载，请重启 VM')
    host=' '.join(obj['host'].split()[:2])
    if not re.fullmatch('ssh-ed25519 [A-Za-z0-9+/]{68}',host): raise RuntimeError('invalid host key')
    pin=alias+' '+host+'\n'
    if (d/'hosts').exists() and (d/'hosts').read_text()!=pin: raise RuntimeError('VM 主机密钥已变化，拒绝连接')
    save(d/'hosts',pin)
    save(d/'endpoint',json.dumps([port,token]))
    save(d/'proxy.py',Path(__file__).read_text())
    save(d/'config',f"""Host {alias}
  HostName {alias}
  ServerAliveInterval 20
  ConnectTimeout 15
  User root
  Port 22
  HostKeyAlias {alias}
  IdentityFile ~/.ssh/{alias}/key
  IdentitiesOnly yes
  UserKnownHostsFile ~/.ssh/{alias}/hosts
  GlobalKnownHostsFile /dev/null
  StrictHostKeyChecking yes
  ControlPath none
  ProxyCommand /usr/bin/python3 ~/.ssh/{alias}/proxy.py {alias}
Host *
""")
    with (base/'cd-config.lock').open('a') as guard:
        fcntl.flock(guard,fcntl.LOCK_EX)
        config=(base/'config').resolve()
        old=config.read_text() if config.exists() else ''
        line=f'Include {alias}/config\n'
        if line not in old.splitlines(True): save(config,line+old)
    import shlex
    subprocess.run(['/usr/bin/ssh','-oBatchMode=yes',alias,'mountpoint -q /workspace && test -d '+shlex.quote(folder)],check=True,timeout=20)
    url='claude://code/new?'+urlencode(dict(cwd=folder))
    if len(sys.argv)==4 and sys.argv[3] != 'test':
        command=shlex.join(['bash','-s','--',folder,url,str(os.getuid())])
        subprocess.run(['/usr/bin/ssh','-oBatchMode=yes',alias,command],
                       input=Path(sys.argv[3]).read_bytes(),check=True,timeout=1200)
    else: print(url)

try:
    if len(sys.argv)==2: tunnel()
    else: prepare()
except Exception as error:
    sys.exit(str(error))
