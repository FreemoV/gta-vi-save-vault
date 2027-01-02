
"""Synthetic runner wizard browser contract. No real saves, accounts, or cloud."""
import json, os, subprocess, tempfile, time, threading
from http.server import ThreadingHTTPServer, SimpleHTTPRequestHandler
from pathlib import Path
ROOT=Path(__file__).resolve().parents[1]
A=r"C:\Demo\Vodka\data\7952987A\saves"
B=r"C:\Demo\LarpCity\data\7952987A\saves"
C=r"C:\Demo\VIctory\data\7952987A\saves"
rows=[dict(path=A,runnerId="vodka",runnerName="Vodka",readOnlyEligible=True,migrationEligible=True),dict(path=B,runnerId="larpcity-community",runnerName="LarpCity Community",readOnlyEligible=True,migrationEligible=True),dict(path=C,runnerId="victory-family",runnerName="VIctory / Suspect",readOnlyEligible=True,migrationEligible=False)]
D=r"C:\Demo\Moved LMB\data\7952987A\saves"
E=r"C:\Demo\Tequila\data\7952987A\profiles\p2\saves"
F=r"C:\Demo\Previous\data\7952987A\saves"
rows.extend([dict(path=D,runnerId="lmb-moved",runnerName="LMB",reason="relocated_archive_only",readOnlyEligible=True,migrationEligible=False),
             dict(path=E,runnerId="tequila-recompdev",runnerName="Tequila (p2)",runnerPlayerId="p2",readOnlyEligible=True,migrationEligible=False),
             dict(path=F,runnerId="vodka-continued",runnerName="Vodka Continued",reason="previous_install_location",readOnlyEligible=True,migrationEligible=False)])
summary=dict(hash="a"*64,files=12,bytes=351412,createdAt="2026-12-24T11:00:00Z",latestSaveAt="2026-12-24T11:00:00Z")
state=dict(appVersion="0.9.2",recoveryAvailable=True,config=dict(saveDir=A,vaultDir=r"C:\Demo\Vault",provider="local",watchEnabled=False,historyEnabled=False,processName="",setupComplete=True),onboarding=dict(required=False,canCancel=True,paths=[A],candidates=[],status="unique",defaultVaultDir=r"C:\Demo\Vault"),files=[],snapshots=[],warnings=[],watchSupported=False,watcher=dict(status="off"),sync=dict(state="same",local=summary,cloud=summary,canPull=True,canPush=True,candidates=[],canResolve=False,restorePending=False),auth=dict(provider="local",connected=False,configured=False))
# A connected mock Yandex account with runner verification failures, not auth failures.
verification_cases=["save_structure_unverified","standalone_config","standalone_core_path",
                    "standalone_data_path","standalone_game_path","standalone_launch_override",
                    "standalone_shared_state","multiple_launcher_roots"]
recovery_path=r"C:\Demo\AmericasLauncher\save-backups\backup-20261226-140438.zip"
recovery=dict(path=recovery_path,sourceLayout="launcher-three",converted=True,latestSaveAt="2026-12-26T13:58:26Z",revision=336,files=12,bytes=367124)
# Unsorted: same-time revisions, an older date with a higher revision, and nine earlier choices.
earlier=[dict(recovery,path=rf"C:\Demo\AmericasLauncher\save-backups\older-{i}.zip",
              latestSaveAt=recovery["latestSaveAt"] if i==0 else f"2026-12-25T13:{59-i}:00Z",
              revision=335 if i==0 else 990 if i==1 else 331-i,
              files=9,converted=False) for i in range(9)]
chosen_earlier=earlier[2]
requests=[]
class Handler(SimpleHTTPRequestHandler):
    def __init__(self,*args,**kw):super().__init__(*args,directory=str(ROOT/"web"),**kw)
    def log_message(self,*a):pass
    def answer(self,obj,code=200):
        b=json.dumps(obj).encode();self.send_response(code);self.send_header("Content-Type","application/json");self.send_header("Content-Length",str(len(b)));self.end_headers();self.wfile.write(b)
    def do_GET(self):
        if self.path.startswith('/api/'):
            requests.append(("GET",self.path))
            if self.path=='/api/state-lite':
                self.answer(dict(state,partial=True,sync=dict(state="checking",canPush=False,canPull=False,canResolve=False,candidates=[])))
            elif self.path=='/api/state':
                i=requests.count(("GET",self.path))-1
                if 0<=i<len(verification_cases):
                    sync=dict(state="blocked",canPush=False,canPull=False,canResolve=False,candidates=[],runnerVerification=verification_cases[i])
                    # The diagnostic code must work even without the raw backend message.
                    if i==0:sync["reason"]="Runner profile unverified"
                    self.answer(dict(state,config=dict(state["config"],provider="yandex",vaultDir=""),
                                     auth=dict(provider="yandex",connected=True,configured=True),sync=sync))
                else:self.answer(state)
            elif self.path=='/api/runner-list':self.answer(dict(candidates=rows,selectedSource=A))
            elif self.path=='/api/recovery-list':
                scan=requests.count(("GET",self.path))
                items=[*reversed(earlier),recovery] if scan==1 else [recovery] if scan==2 else []
                self.answer(dict(backups=items,unavailable=0))
            else:self.answer({},400)
        else:super().do_GET()
    def do_POST(self):
        raw=json.loads(self.rfile.read(int(self.headers['Content-Length'])));requests.append(("POST",self.path,raw))
        if self.path=='/api/pick-archive':
            assert raw=={};self.answer(dict(path=r"C:\Demo\Vault\old.zip"))
        elif self.path=='/api/recovery-preflight':
            item=next(v for v in (recovery,chosen_earlier) if raw==dict(path=v["path"]))
            self.answer(dict(item,canRestore=True,fingerprint=("c" if item is recovery else "d")*64))
        elif self.path=='/api/recovery-restore':
            assert raw==dict(path=recovery_path,fingerprint="c"*64,confirm=True)
            self.answer(dict(recovery,action="recovered",verifiedMembers=True,cloudUnchanged=True))
        elif self.path=='/api/runner-convert':
            assert raw.get('path')==r"C:\Demo\Vault\old.zip" and raw.get('confirm') is True
            if raw.get('target')=='three':
                self.answer(dict(id='demo-three',files=9,archivePath=r"C:\Demo\Vault\legacy.zip"))
            elif raw.get('target')=='four':
                self.answer(dict(id='demo-four',files=12,archivePath=r"C:\Demo\Vault\normalized.zip"))
            else:raise AssertionError('unexpected conversion target')
        elif self.path=='/api/runner-publish':
            assert raw==dict(id='demo-four',confirm=True);self.answer(dict(id='demo-cloud',archivePath=r"C:\Demo\Vault\cloud.zip"))
        elif self.path=='/api/runner-preflight':
            if raw['source']==C:
                assert raw['destination']==A
                self.answer(dict(state='unknown',code='source_preservation_only',canTransfer=False,canBackup=True,fingerprint=None))
                return
            assert raw['source']==A
            if raw['destination']==B:self.answer(dict(state='compatible',code='structural_match',canTransfer=True,canBackup=True,fingerprint="b"*64,source=summary,destination=summary,build="1.0.2.1",payloadAuthenticated=True,actualGameLoadVerified=False))
            else:self.answer(dict(state='unknown',code='build_unverified',canTransfer=False,canBackup=True,fingerprint=None))
        elif self.path=='/api/runner-backup':
            if raw==dict(source=C,confirm=True):
                self.answer(dict(id='demo-preservation',files=9,bytes=351000,preservationOnly=True,archivePath=r"C:\Demo\Vault\runner-migration\raw-victory-demo.zip",backupDir=r"C:\Demo\Vault\runner-migration"))
            else:
                assert raw==dict(source=A,confirm=True);self.answer(dict(id='demo-recovery',files=12,bytes=351412,backupDir=r"C:\Demo\Vault\runner-migration"))
        elif self.path=='/api/runner-transfer':
            assert raw==dict(source=A,destination=B,fingerprint='b'*64,confirm=True);self.answer(dict(action='copied',unchanged=False,sourceBackupId='demo-recovery',sourceArchivePath=r"C:\Demo\Vault\runner-migration\demo-recovery.zip",backupDir=r"C:\Demo\Vault\runner-migration"))
        else:self.answer({},400)
def main():
    s=ThreadingHTTPServer(("127.0.0.1",0),Handler)
    threading.Thread(target=s.serve_forever,daemon=True).start()
    # Packaged CI uses Windows Edge. A local Chromium binary can run the same contract elsewhere.
    edge=os.environ.get("VAULT_TEST_BROWSER") or str(Path(os.environ["ProgramFiles(x86)"])/"Microsoft/Edge/Application/msedge.exe")
    with tempfile.TemporaryDirectory(prefix="vault-migration-ui-") as raw:
        t=Path(raw);profile=t/'profile'
        proc=subprocess.Popen([str(edge),"--headless=new","--remote-debugging-port=0","--disable-background-networking","--disable-sync","--no-first-run","--no-default-browser-check","--disable-component-update","--disable-extensions","--disable-features=OptimizationHints,MediaRouter,EdgeShoppingAssistant",f"--user-data-dir={profile}","about:blank"],stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL,creationflags=getattr(subprocess,"CREATE_NO_WINDOW",0))
        try:
            f=profile/"DevToolsActivePort"
            for _ in range(150):
                if f.exists():break
                if proc.poll() is not None:raise AssertionError("headless Edge exited")
                time.sleep(.1)
            args=dict(port=int(f.read_text().splitlines()[0]),origin=f"http://127.0.0.1:{s.server_port}",a=A,b=B,c=C,d=D,e=E,f=F,previous=chosen_earlier["path"],screenshot=os.environ.get("VAULT_MIGRATION_SCREENSHOT",str(t/"migration-demo.png")))
            result=subprocess.run(["node",str(Path(__file__).with_suffix('.mjs'))],input=json.dumps(args),encoding="utf-8",capture_output=True,timeout=80)
            print(result.stdout.strip());print(result.stderr.strip())
            if result.returncode:raise AssertionError("wizard UI test failed; mock requests "+str(requests))
            posts=[v[1] for v in requests if v[0]=="POST"]
            assert posts==['/api/recovery-preflight','/api/recovery-preflight','/api/recovery-preflight','/api/recovery-restore','/api/pick-archive','/api/runner-convert','/api/pick-archive','/api/runner-convert','/api/runner-publish','/api/runner-preflight','/api/runner-backup','/api/runner-preflight','/api/runner-backup','/api/runner-preflight','/api/runner-transfer'],posts
            assert [v[2]["path"] for v in requests if v[1]=="/api/recovery-preflight"]==[chosen_earlier["path"],recovery_path,recovery_path]
            assert not any(v[1] in ("/api/stats","/api/push","/api/pull","/api/config") for v in requests)
            print("15 explicit mock POSTs only; browsing or closing backup history made no writes.")
        finally:
            proc.terminate()
            try:proc.wait(timeout=10)
            except subprocess.TimeoutExpired:proc.kill();proc.wait()
            s.shutdown()
if __name__=="__main__":main()
