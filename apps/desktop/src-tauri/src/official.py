import fcntl, http.client, json, os, re, shlex, socket, subprocess, sys, threading, time
from pathlib import Path
from urllib.parse import urlencode

os.umask(0o077)
alias = sys.argv[1]
assert re.fullmatch(r'cd-[a-z0-9-]+', alias)


def resolve_ssh_dir(raw_dir: str) -> Path:
    if not raw_dir or any(ord(ch) < 32 or ch in ('\n', '\r', '"') for ch in raw_dir):
        raise RuntimeError('invalid isolated SSH directory')
    p = Path(raw_dir).resolve()
    p.mkdir(parents=True, exist_ok=True)
    os.chmod(p, 0o700)
    return p


def tunnel(ssh_dir: Path):
    port, token = json.loads((ssh_dir / 'endpoint').read_text())
    s = socket.create_connection(('127.0.0.1', port), 10)
    s.sendall(
        f'GET /v1/ssh HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: ssh\r\nAuthorization: Bearer {token}\r\n\r\n'.encode()
    )
    header = b''
    while not header.endswith(b'\r\n\r\n'):
        c = s.recv(1)
        if not c or len(header) > 4096:
            raise RuntimeError('SSH tunnel unavailable')
        header += c
    if not header.startswith(b'HTTP/1.1 101 '):
        raise RuntimeError('SSH refused')
    s.settimeout(None)

    def upload():
        while True:
            data = os.read(0, 65536)
            if not data:
                break
            s.sendall(data)
        s.shutdown(socket.SHUT_WR)

    threading.Thread(target=upload, daemon=True).start()
    while True:
        data = s.recv(65536)
        if not data:
            break
        sys.stdout.buffer.write(data)
        sys.stdout.buffer.flush()


def save(path: Path, data: str):
    import tempfile

    with tempfile.NamedTemporaryFile(dir=path.parent, delete=False) as tmp:
        tmp.write(data.encode())
    os.chmod(tmp.name, 0o600)
    os.replace(tmp.name, path)


def prepare(ssh_dir: Path):
    lock = (ssh_dir / 'lock').open('a')
    fcntl.flock(lock, fcntl.LOCK_EX)
    port, token = json.load(sys.stdin)
    if not token:
        raise RuntimeError('missing VM authentication')
    key_path = ssh_dir / 'key'
    if not key_path.exists():
        subprocess.run(['ssh-keygen', '-q', '-t', 'ed25519', '-N', '', '-f', str(key_path)], check=True)
    headers = {'Authorization': 'Bearer ' + token}
    for _ in range(60):
        try:
            conn = http.client.HTTPConnection('127.0.0.1', port, timeout=2)
            conn.request('GET', '/v1/metrics', headers=headers)
            if conn.getresponse().status == 200:
                break
        except (OSError, http.client.HTTPException):
            pass
        time.sleep(1)
    else:
        raise RuntimeError('VM agent timeout')
    conn = http.client.HTTPConnection('127.0.0.1', port, timeout=200)
    key = ' '.join((ssh_dir / 'key.pub').read_text().split()[:2])
    conn.request('POST', '/v1/ssh', json.dumps(dict(key=key)), headers)
    res = conn.getresponse()
    obj = json.load(res)
    if res.status != 200:
        raise RuntimeError(str(obj) + ' 请检查网络或重启 VM')
    folder = sys.argv[3]
    if folder not in [p['guest_path'] for p in obj['projects']]:
        raise RuntimeError('目录未挂载，请重启 VM')
    host = ' '.join(obj['host'].split()[:2])
    if not re.fullmatch('ssh-ed25519 [A-Za-z0-9+/]{68}', host):
        raise RuntimeError('invalid host key')
    pin = alias + ' ' + host + '\n'
    hosts_path = ssh_dir / 'hosts'
    if hosts_path.exists() and hosts_path.read_text() != pin:
        raise RuntimeError('VM 主机密钥已变化，拒绝连接')
    save(hosts_path, pin)
    save(ssh_dir / 'endpoint', json.dumps([port, token]))
    proxy_py = ssh_dir / 'proxy.py'
    save(proxy_py, Path(__file__).read_text())
    config_path = ssh_dir / 'config'
    proxy_cmd = f'/usr/bin/python3 {shlex.quote(str(proxy_py))} {shlex.quote(alias)} {shlex.quote(str(ssh_dir))}'
    save(
        config_path,
        f"""Host {alias}
  HostName {alias}
  ServerAliveInterval 20
  ConnectTimeout 15
  User root
  Port 22
  HostKeyAlias {alias}
  IdentityFile "{key_path}"
  IdentitiesOnly yes
  UserKnownHostsFile "{hosts_path}"
  GlobalKnownHostsFile /dev/null
  StrictHostKeyChecking yes
  ControlPath none
  ProxyCommand {proxy_cmd}
Host *
""",
    )
    subprocess.run(
        [
            '/usr/bin/ssh',
            '-F',
            str(config_path),
            '-oBatchMode=yes',
            alias,
            'mountpoint -q /workspace && test -d ' + shlex.quote(folder),
        ],
        check=True,
        timeout=20,
    )
    url = 'claude://code/new?' + urlencode(dict(cwd=folder))
    if len(sys.argv) == 5 and sys.argv[4] != 'test':
        command = shlex.join(['bash', '-s', '--', folder, url, str(os.getuid())])
        subprocess.run(
            ['/usr/bin/ssh', '-F', str(config_path), '-oBatchMode=yes', alias, command],
            input=Path(sys.argv[4]).read_bytes(),
            check=True,
            timeout=1200,
        )
    else:
        print(url)


try:
    if len(sys.argv) == 3:
        tunnel(resolve_ssh_dir(sys.argv[2]))
    elif len(sys.argv) in (4, 5):
        prepare(resolve_ssh_dir(sys.argv[2]))
    else:
        raise RuntimeError('usage: official.py <alias> <ssh_dir> [folder [guest_script]]')
except Exception as error:
    sys.exit(str(error))
