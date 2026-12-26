"""Regression test for explicit restore on a fresh PC. Uses synthetic fixtures only.

Usage: python scripts/smoke_fresh_restore.py path/to/Vice-City-Save-Vault.exe
The executable is launched with --synthetic-smoke and a temporary config.
No launcher discovery, provider authentication, real save or cloud access occurs.
"""
import argparse, hashlib, json, os, re, socket, stat, subprocess, sys, tempfile, threading
from pathlib import Path
from collections import Counter
from queue import Queue
from urllib.request import ProxyHandler, Request, build_opener
from urllib.error import HTTPError

OPENER = build_opener(ProxyHandler({}))
CHECKS = []
def ck(name, condition):
    if not condition: raise AssertionError(name)
    CHECKS.append(name)
def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()
def stamp(path):
    st=path.stat()
    return digest(path),st.st_size,st.st_mtime_ns,st.st_ino,st.st_dev
def inventory(root):
    """Bounded, ordinary-read-only snapshot; never follow links or inspect unrelated roots."""
    result = {}
    seen = 0
    total=0
    for parent,dirs,files in os.walk(root,followlinks=False):
        for name in dirs + files:
            p=Path(parent)/name
            st=p.lstat()
            seen+=1
            if seen>4096: raise AssertionError("bounded snapshot: too many entries")
            if p.is_symlink() or getattr(st,"st_file_attributes",0)&getattr(stat,"FILE_ATTRIBUTE_REPARSE_POINT",0x400):
                raise AssertionError("snapshot encountered reparse point")
            if p.is_file():
                if st.st_nlink!=1: raise AssertionError("snapshot encountered hardlink")
                total+=st.st_size
                if total>128*1024*1024: raise AssertionError("bounded snapshot: too many bytes")
                result[p.relative_to(root).as_posix()]=stamp(p)
    return result

class Session:
    def __init__(self, exe, config):
        self.exe,self.config=exe,config
    def __enter__(self):
        args=[str(self.exe),"--no-browser","--synthetic-smoke","--config-path",str(self.config),"--idle-timeout","120"]
        self.proc=subprocess.Popen(args,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
        q=Queue()
        threading.Thread(target=lambda:q.put(self.proc.stdout.readline()),daemon=True).start()
        try:line=q.get(timeout=30).strip()
        except BaseException:
            if self.proc.poll() is None:self.proc.kill()
            self.proc.wait(timeout=10)
            raise
        match=re.fullmatch(r"(http://127\.0\.0\.1:[0-9]{1,5})/#token=([A-Za-z0-9_-]{43})",line)
        if not match:
            self.proc.kill();self.proc.wait(timeout=10)
            raise AssertionError("private loopback session not ready")
        self.origin,self.token=match.groups()
        return self
    def __exit__(self,typ,val,tb):
        if self.proc.poll() is None:
            try: self.api("/api/quit",{})
            except Exception:
                self.proc.kill()
        try:rc=self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill();self.proc.wait(timeout=10)
            if typ is None:raise AssertionError("isolated process failed graceful Quit") from None
            return
        if typ is None:
            ck("Quit exact process clean",rc==0)
            try:
                s=socket.create_connection(("127.0.0.1",int(self.origin.rsplit(":",1)[1])),timeout=1)
            except OSError: pass
            else:
                s.close();raise AssertionError("listener still reachable after Quit")
    def api(self,path,data=None,reject=False):
        headers={"Authorization":"Bearer "+self.token}
        if data is not None: headers.update({"Origin":self.origin,"Content-Type":"application/json"})
        payload=None if data is None else json.dumps(data).encode()
        try:
            with OPENER.open(Request(self.origin+path,data=payload,headers=headers),timeout=30) as resp:
                if reject: raise AssertionError("unexpected accepted blocked action: "+path)
                if resp.status!=200:raise AssertionError("unexpected HTTP status")
                return json.load(resp)
        except HTTPError as e:
            if not reject or e.code not in (400,409): raise
            return {"status":e.code}
    def state(self):return self.api("/api/state")
    def stage(self, save, vault, *, finish=False):
        return self.api("/api/config", {"saveDir":str(save),"vaultDir":str(vault),"provider":"local",
            "watchEnabled":False,"processName":"","historyEnabled":False,"setupComplete":finish})
def expected(state,confirm):
    s=state["sync"] if "sync" in state else state
    return {"expectedLocalHash": (s.get("local") or {}).get("hash"),
            "expectedCloudHash": (s.get("cloud") or {}).get("hash"),
            "expectedCloudRevision":s.get("cloudRevision"),"confirm":confirm}
def transfer(s,action,confirm,view=None, reject=False):
    return s.api("/api/"+action,expected(view or s.state(),confirm),reject=reject)
def setup(s,save,vault):
    stage=s.stage(save,vault)
    ck("isolated wizard stage",stage["config"]["setupComplete"] is False and stage["partial"] is True)
    ck("staged config not yet persisted",not s.config.exists())
    finish=s.stage(save,vault,finish=True)
    ck("explicit wizard Finish",finish["config"]["setupComplete"] is True and s.config.is_file())

def roundtrip(exe):
    with tempfile.TemporaryDirectory(prefix="vault-084-qa-synthetic-") as raw:
        temp=Path(raw)
        older=temp/"old-pc";newer=temp/"new-pc"
        oldsave=older/"save";newsave=newer/"save";vault=temp/"shared-vault"
        for p in (oldsave,newsave,vault):p.mkdir(parents=True)
        (oldsave/"slot-a.sav").write_bytes(b"synthetic A v1")
        (oldsave/"slot-b.sav").write_bytes(b"synthetic B v1")
        with Session(exe,older/"settings.json") as old:
            setup(old,oldsave,vault)
            ck("old PC source available",old.state()["sync"]["state"]=="local_only")
            push1=transfer(old,"push",False)
            current=vault/"vice-city-current.zip"
            ck("old PC pushed one separate verified archive",push1["state"]=="same" and push1["action"]=="pushed" and current.is_file() and len(list(vault.glob("*.zip")))==1)
            archive0=stamp(current)
            with Session(exe,newer/"settings.json") as new:
                init=new.api("/api/state-lite")
                ck("new PC starts unconfigured",init["config"]["setupComplete"] is False and init["sync"]["state"]=="unconfigured")
                setup(new,newsave,vault)
                first=new.state()
                ck("fresh target explicitly cloud-only",first["sync"]["state"]=="cloud_only" and first["sync"]["canPull"] is True and first["sync"]["canPush"] is False)
                ck("new PC starts manual, no auto push",first["config"]["watchEnabled"] is False and (first["sync"]["local"] or {}).get("hash") is None)
                ck("new PC status does not install or upload",inventory(newsave)=={} and stamp(current)==archive0)
                transfer(new,"push",True,first,reject=True)
                transfer(new,"pull",False,first,reject=True)
                ck("empty target push and unconfirmed restore blocked",inventory(newsave)=={} and stamp(current)==archive0)
                # Change the genuine synthetic old-PC source, then publish the new revision.
                (oldsave/"slot-a.sav").write_bytes(b"synthetic A v2")
                second=transfer(old,"push",False)
                archive1=stamp(current)
                ck("old PC produced different verified revision",second["state"]=="same" and archive1[0]!=archive0[0])
                transfer(new,"pull",True,first,reject=True)
                ck("stale cloud observation rejected",inventory(newsave)=={} and stamp(current)==archive1)
                fresh=new.state()
                # Target gains an independent slot after preview; stale local observation must reject.
                intruder=newsave/"extra.sav";intruder.write_bytes(b"disposable independent target data")
                transfer(new,"pull",True,fresh,reject=True)
                ck("stale target observation rejected",intruder.read_bytes()==b"disposable independent target data" and not (newsave/"slot-a.sav").exists() and stamp(current)==archive1)
                intruder.unlink() # exact disposable file created immediately above
                cloudonly=new.state()
                result=transfer(new,"pull",True,cloudonly)
                imported=inventory(newsave)
                ck("explicit restore returns verified same",result["state"]=="same" and result["action"]=="pulled")
                ck("fresh import exact old PC bytes",set(imported)=={"slot-a.sav","slot-b.sav"} and all((newsave/k).read_bytes()==(oldsave/k).read_bytes() for k in imported))
                ck("fresh restore leaves source archive unchanged",stamp(current)==archive1 and not (newer/"recovery").exists())
                identical=transfer(new,"pull",True)
                ck("same-version restore no writes",identical["action"]=="unchanged" and identical["changedFiles"]==0 and inventory(newsave)==imported and stamp(current)==archive1)
                # An existing nonidentical target requires explicit pull and preserves independent recovery.
                (newsave/"slot-a.sav").write_bytes(b"disposable modified local progress")
                (newsave/"extra.sav").write_bytes(b"independent extra slot")
                conflict=new.state()
                ck("existing divergent target is conflict",conflict["sync"]["state"]=="conflict")
                conflict_before=inventory(newsave)
                transfer(new,"pull",False,conflict,reject=True)
                ck("declined conflict leaves local untouched",inventory(newsave)==conflict_before)
                restored=transfer(new,"pull",True)
                ck("confirmed overwrite exact desired slot", (newsave/"slot-a.sav").read_bytes()==(oldsave/"slot-a.sav").read_bytes())
                ck("unrelated target slot preserved", (newsave/"extra.sav").read_bytes()==b"independent extra slot")
                ck("independent local recovery created", isinstance(restored.get("safetySnapshot"),str) and list((newer/"recovery").glob("*.zip"))!=[])
                ck("conflict pull leaves archive unchanged",stamp(current)==archive1)
                # Corrupt duplicate blocks all mutation, not automatic retry.
                duplicate=vault/"vice-city-current (conflict).zip";duplicate.write_bytes(b"disposable conflict")
                blocked=new.state()
                ck("ambiguous archive blocked",blocked["sync"]["state"]=="blocked" and blocked["sync"]["canPull"] is False and blocked["sync"]["canPush"] is False)
                baseline=inventory(newsave)
                transfer(new,"pull",True,blocked,reject=True)
                ck("blocked archive leaves all data untouched",inventory(newsave)==baseline and stamp(current)==archive1 and duplicate.read_bytes()==b"disposable conflict")
                duplicate.unlink()
        cfgpath=newer/"settings.json"
        # Existing committed settings (including prior-version migration) remain untouched.
        original=json.loads(cfgpath.read_bytes())
        for legacy in (False,True):
            if legacy:
                migrated=dict(original);migrated.pop("setupComplete",None)
                cfgpath.write_text(json.dumps(migrated),encoding="utf-8")
            prior=cfgpath.read_bytes()
            with Session(exe,cfgpath) as restart:
                lite=restart.api("/api/state-lite")
                ck("migrated configuration remains committed" if legacy else "configured restart skips wizard",
                   lite["config"]["setupComplete"] is True and lite["onboarding"]["required"] is False
                   and Path(lite["config"]["saveDir"])==newsave and Path(lite["config"]["vaultDir"])==vault)
                ck("migration startup leaves persisted config unchanged",cfgpath.read_bytes()==prior)
                ck("restart only presentation state",lite["partial"] is True and lite["sync"]["state"]=="checking" and lite["sync"]["canPush"] is False and lite["sync"]["canPull"] is False)
                ck("restart does not touch source archive",stamp(current)==archive1)
def restore_pending(exe):
    """Model the exact persisted clean-target latch without spoofing a real launcher."""
    with tempfile.TemporaryDirectory(prefix="vault-084-qa-pending-") as raw:
        t=Path(raw);old=t/"old";new=t/"new";source=old/"save";target=new/"save";vault=t/"vault"
        for p in (source,target,vault):p.mkdir(parents=True)
        (source/"slot.sav").write_bytes(b"synthetic verified previous progress")
        with Session(exe,old/"settings.json") as old_session:
            setup(old_session,source,vault);transfer(old_session,"push",False)
        current=vault/"vice-city-current.zip";before=stamp(current)
        # Exact completed-config latch produced by the real detected empty-target wizard.
        # Synthetic mode intentionally suppresses real launcher discovery; Rust unit covers real candidate stage/Finish.
        cfg={"saveDir":str(target),"vaultDir":str(vault),"provider":"local","watchEnabled":False,
             "processName":"","historyEnabled":False,"setupComplete":True,"restorePending":True}
        cfgpath=new/"settings.json";cfgpath.write_text(json.dumps(cfg),encoding="utf-8")
        with Session(exe,cfgpath) as pending:
            lite=pending.api("/api/state-lite")
            ck("persisted restore-only latch visible on restart",lite["config"].get("restorePending") is True
               and lite["sync"].get("restorePending") is True and lite["config"]["watchEnabled"] is False)
            state=pending.state()
            ck("pending latch permits only cloud restore on empty target",state["sync"]["state"]=="cloud_only" and state["sync"]["canPull"] is True and state["sync"]["canPush"] is False)
            # Config API cannot directly write restorePending; attempt only watcher change.
            public={k:v for k,v in cfg.items() if k!="restorePending"}
            pending.api("/api/config",dict(public,watchEnabled=True),reject=True)
            ck("automatic mode rejected while restore pending",pending.api("/api/state-lite")["config"]["watchEnabled"] is False)
            transfer(pending,"pull",False,state,reject=True)
            ck("unconfirmed restore does not clear pending",pending.api("/api/state-lite")["config"].get("restorePending") is True)
            # Starter save produced by a new game after first detection: stale observation cannot import.
            starter=target/"starter.sav";starter.write_bytes(b"disposable newly initialized game save")
            transfer(pending,"pull",True,state,reject=True)
            ck("stale empty-target import rejected and latch survives",pending.api("/api/state-lite")["config"].get("restorePending") is True and starter.read_bytes()==b"disposable newly initialized game save" and stamp(current)==before)
        with Session(exe,cfgpath) as pending:
            restarted=pending.api("/api/state-lite")
            ck("latch survived relaunch with existing starter data",restarted["config"].get("restorePending") is True and restarted["config"]["watchEnabled"] is False)
            starter.unlink()
            result=transfer(pending,"pull",True)
            ck("explicit verified import clears pending latch",result["state"]=="same" and result.get("restorePending") is False
               and not pending.api("/api/state-lite")["config"].get("restorePending") and pending.api("/api/state-lite")["config"]["watchEnabled"] is False)
            ck("verified import bytes and unchanged archive",(target/"slot.sav").read_bytes()==(source/"slot.sav").read_bytes() and stamp(current)==before)
        with Session(exe,cfgpath) as restored:
            lite=restored.api("/api/state-lite")
            ck("cleared latch durable across restart",not lite["config"].get("restorePending") and lite["sync"].get("restorePending") is False and lite["config"]["watchEnabled"] is False)
if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("entry",type=Path,help="Verified Windows EXE")
    exe=parser.parse_args().entry.resolve()
    if not exe.is_file() or exe.suffix.lower()!=".exe":
        parser.error("Provide a verified Windows executable.")
    try:
        roundtrip(exe)
        restore_pending(exe)
        with tempfile.TemporaryDirectory(prefix="vault-converter-smoke-") as raw:
            root=Path(raw)
            with Session(exe,root/"options.json") as session:
                session.api("/api/runner-convert",{"path":str(root/"missing.zip"),"target":"four","confirm":True},reject=True)
                ck("native-only converter rejects synthetic mode",True)
                session.api("/api/runner-publish",{"id":"invalid","confirm":True},reject=True)
                ck("native-only publish rejects synthetic mode",True)
        print(json.dumps({"checks_passed":len(CHECKS),"checks":dict(Counter(CHECKS)),"sha256":digest(exe)}))
    except BaseException as ex:
        # Keep output free of private session links, local paths and raw response bodies.
        if isinstance(ex, AssertionError): print(json.dumps({"checks_passed":len(CHECKS),"failure":str(ex)}))
        else: print(json.dumps({"checks_passed":len(CHECKS),"failure_type":type(ex).__name__,"http_code":getattr(ex,"code",None)}))
        sys.exit(1)

