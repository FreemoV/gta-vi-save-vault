//! Conservative read-only discovery for explicitly documented runner directories.
//! No game execution, recursive drive scans, custom data-root following, or save writes.
//! Layout evidence: AmericasLauncher docs/known-issues.md, RunnerService.cs,
//! MainWindow.SaveMods.cs; LarpCity docs/setup-and-quickstart.md; LootGoblinTracker
//! v1.7.0 README (VIctory / Suspect shared default data directory).
//! Facts are independently implemented; a discovered root is not a loader guarantee.
use crate::stats;
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const TITLE_ID: &str = "7952987A";
const LARP_ROOT: &str = "CNF-Larp-Community";
const RDNA_ROOT: &str = "app.vglalala.vodka-rdna";
const VICTORY_ROOT: &str = "victory";

fn ordinary_here(path: &Path, dir: bool) -> bool {
    stats::local_volume(path) && stats::ordinary(path, dir).is_ok()
}
fn same_path(a:&Path,b:&Path)->bool{stats::same_path(a,b)}
fn is_absent(path: &Path) -> bool {
    // Refuse the leaf probe unless every ancestor is ordinary. On Windows,
    // symlink_metadata alone can still follow a junction in an ancestor.
    path.parent().is_some_and(|p|ordinary_here(p,true)) &&
        matches!(fs::symlink_metadata(path), Err(e) if e.kind()==io::ErrorKind::NotFound)
}
fn config_at(base: &Path)->Option<Value> {
    stats::json_file(&base.join("AmericasLauncher/config.json"), 256*1024)
}
fn title_image(config: Option<&Value>) -> Option<PathBuf> {
    let path=PathBuf::from(config?.get("GameExe")?.as_str()?);
    if !path.file_name().and_then(|v|v.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("game_scarlett_master.exe")) ||
        !ordinary_here(&path,false) || !stats::ordinary_file_identity(&path) {return None}
    // This is the current configured title image, not the build stored in a save.
    // Hashing and source-save authentication happen only during explicit preflight.
    Some(path)
}
fn path_override(cfg:&Value, key:&str, expected:&Path)->bool {
    match cfg.get(key) {
        None|Some(Value::Null)=>false,
        Some(Value::String(s))=>!s.is_empty()&&!same_path(Path::new(s),expected),
        _=>true,
    }
}
fn linked(cfg:&Value,id:&str)->bool{
    match cfg.get("LinkedRunners") {
        None|Some(Value::Null)=>false,
        Some(Value::Object(m))=>m.keys().any(|k|k.eq_ignore_ascii_case(id)),
        _=>true,
    }
}
fn nonempty(cfg:&Value,key:&str)->bool {
    match cfg.get(key) {
        None|Some(Value::Null)=>false,
        Some(Value::String(s))=>!s.trim().is_empty(),
        Some(Value::Bool(v))=>*v,
        Some(Value::Array(v))=>!v.is_empty(),
        Some(Value::Object(v))=>!v.is_empty(),
        _=>true,
    }
}
fn selected(cfg:&Value,id:&str)->bool {
    cfg.get("SelectedRunnerId").and_then(Value::as_str)==Some(id)
}
fn historic(cfg:&Value,id:&str)->bool {
    cfg.get("PlayTime").and_then(|v|v.get(id)).and_then(|v|v.get("Seconds"))
        .and_then(Value::as_u64).is_some_and(|n|n>0&&n<=(1u64<<53)-1)
}
fn referenced(cfg:&Value,id:&str)->bool {
    selected(cfg,id)||historic(cfg,id)||
        cfg.get("InstalledVersions").and_then(|v|v.get(id)).and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty())
}
fn override_env(name:&str)->bool {
    let upper=name.to_ascii_uppercase();
    ["LOCALAPPDATA","APPDATA","USERPROFILE","LARP_DATA_DIR","LARP_GAME_DIR","LARP_HOME",
      "VICTORY_HOME","VICTORY_DATA_DIR","VICTORY_GAME_DIR","VICTORY_CONFIG","DARNER_DATA_DIR"]
       .contains(&upper.as_str())||
       ["SAVE_DIR","SAVES_DIR","DATA_DIR","STORAGE_DIR","SAVE_ROOT","DATA_ROOT","XUID","USER_PROFILE","SAVE_PROFILE","GAME_EXE","GAME_PATH"]
           .iter().any(|n|upper.contains(n))
}
/// AmericasLauncher keeps its shared mapping in a separate sharing.json
/// record (MainWindow.SharedSaves.cs). A lock file alone is not the mapping.
/// Missing record only; previous/shared/unknown state stays fail-closed.
pub(crate) fn shared_saves_clear(base:&Path)->bool{
    let shared=base.join("AmericasLauncher/shared-saves");
    if is_absent(&shared){return true}
    ordinary_here(&shared,true)&&is_absent(&shared.join("sharing.json"))
}
fn default_launch(base:&Path,ids:&[&str],cfg:Option<&Value>)->bool {
    let Some(cfg)=cfg else{return false};
    if !shared_saves_clear(base){return false}
    // Refuse ambiguous shared/custom installation layouts. No following paths
    // from linked runners, moved roots, or launcher option placeholders.
    if cfg.as_object().is_none() || nonempty(cfg,"CustomRunnersDir") ||
       nonempty(cfg,"SharedSavesEnabled") || nonempty(cfg,"SharedSaveRoot") ||
       nonempty(cfg,"SharedSavesRoot") || nonempty(cfg,"PlayerRunnerFolders") ||
       ids.iter().any(|id|linked(cfg,id)) {return false}
    if std::env::vars_os().any(|(k,_)|k.to_str().is_some_and(|n|
        !["LOCALAPPDATA","APPDATA","USERPROFILE"].iter().any(|s|n.eq_ignore_ascii_case(s))&&override_env(n))) {
        return false
    }
    let opt=base.join("AmericasLauncher/launch-options.json");
    if is_absent(&opt) {
        // A missing file, not inaccessible ancestor or reparse point.
        return ordinary_here(opt.parent().unwrap(),true)
    }
    let Some(doc)=stats::json_file(&opt,256*1024) else{return false};
    let Some(entries)=doc.get("runners").and_then(Value::as_object) else{return false};
    for (id,entry) in entries {
        if !ids.iter().any(|expected|expected.eq_ignore_ascii_case(id)){continue}
        let Some(row)=entry.as_object() else{return false};
        if row.keys().any(|k|!matches!(k.as_str(),"env"|"extraArgs")){return false}
        match row.get("env") {
            None=>{},
            Some(Value::Object(m))=>if m.keys().any(|n|override_env(n)){return false},
            _=>return false,
        }
        // Only a narrow known renderer option may coexist with the default
        // source. Unrecognized or path-bearing extra args are unresolved.
        if let Some(args)=row.get("extraArgs"){
            let Some(args)=args.as_str() else{return false};
            let mut items=args.split_ascii_whitespace();
            while let Some(arg)=items.next() {
                // LarpCity/Vodka's documented title intro-skip option has
                // no storage/path argument. Stream budget is numeric only.
                if arg=="-skipToIIS"{continue}
                if arg!="--stream-budget" || !items.next().is_some_and(|s|s.parse::<u32>().is_ok()){return false}
            }
        }
    }
    true
}
fn exact_exe(path:&Path)->bool{
    ordinary_here(path,false)&&stats::ordinary_file_identity(path)
}
fn title_root(root:&Path)->PathBuf{root.join("data").join(TITLE_ID)}
fn save_root(root:&Path)->PathBuf{title_root(root).join("saves")}
fn protected_root_matches(save:&Path,known:&Path)->bool{
    if same_path(save,known){return true}
    // An ordinary Windows 8.3 name, SUBST path or other physical alias is
    // not a new unrelated profile. Identity matching is protection only:
    // candidate_for_path remains exact and never admits an alias to writes.
    if !ordinary_here(save,true)||!ordinary_here(known,true){return false}
    crate::vault_core::directory_identity(save).ok().zip(crate::vault_core::directory_identity(known).ok())
        .is_some_and(|(a,b)|a==b)
}
fn recognized_extended(base:&Path,roaming:Option<&Path>,save:&Path)->bool{
    [base.join(LARP_ROOT),base.join(VICTORY_ROOT)].iter().any(|r|protected_root_matches(save,&save_root(r)))||
        roaming.is_some_and(|r|protected_root_matches(save,&save_root(&r.join(RDNA_ROOT))))
}
pub(crate) fn is_documented_vodka_alias(save:&Path)->bool{
    stats::local_bases().iter().any(|b|["vodka","larp"].iter()
        .any(|id|protected_root_matches(save,&save_root(&b.join(id)))))
}
pub(crate) fn has_alternate_root(bases:&[PathBuf],roaming:Option<&Path>)->bool {
    fn present(root:&Path)->bool{
        for p in [root.to_path_buf(),root.join("data"),title_root(root),save_root(root)]{
            if ordinary_here(&p,true){continue}
            // Missing ancestor means normal absence; unsafe existing root
            // remains an unresolved alternative.
            return !is_absent(&p)
        }
        crate::vault_core::empty_restore_root(&save_root(root)).is_err()
    }
    bases.iter().take(2).any(|b|present(&b.join(LARP_ROOT))||present(&b.join(VICTORY_ROOT)))||
        roaming.is_some_and(|r|present(&r.join(RDNA_ROOT)))
}
/// Retain the old explicit Vodka watcher only when all additional roots
/// are distinct ordinary trees, never linked/shared/ambiguous. No new
/// runner is inferred to be an actual tracked game host.
pub(crate) fn can_keep_dedicated_watch(base:&Path,save:&Path,exe:&Path,cfg:Option<&Value>,
    bases:&[PathBuf],roaming:Option<&Path>)->bool {
    let current_root=base.join("vodka");
    if !same_path(save,&save_root(&current_root))||
        ![current_root.join("vodka.exe"),base.join("AmericasLauncher/sources/vodka/target/release/vodka.exe")]
            .iter().any(|p|same_path(p,exe))||
        !exact_exe(exe)||!default_launch(base,&["vodka"],cfg){return false}
    let Some(current_identity)=crate::vault_core::directory_identity(save).ok() else{return false};
    // Check bounded metadata only; three-member VIctory groups are accepted
    // as distinct data roots here, not as the standard restore format.
    fn ordinary_tree(root:&Path)->bool{
        let mut todo=vec![(root.to_path_buf(),0usize)];
        let mut visits=0usize;
        while let Some((path,depth))=todo.pop(){
            if depth>4||!ordinary_here(&path,true){return false}
            let Ok(entries)=fs::read_dir(&path)else{return false};
            for entry in entries{
                visits+=1;if visits>4096{return false}
                let Ok(entry)=entry else{return false};
                let child=entry.path();
                let Ok(meta)=fs::symlink_metadata(&child)else{return false};
                if meta.is_dir(){if !ordinary_here(&child,true){return false}todo.push((child,depth+1))}
                else if !meta.is_file()||!ordinary_here(&child,false)||!stats::ordinary_file_identity(&child){return false}
            }
        }
        true
    }
    let mut roots=Vec::new();
    for b in bases.iter().take(2){roots.push(b.join(LARP_ROOT));roots.push(b.join(VICTORY_ROOT));}
    if let Some(r)=roaming{roots.push(r.join(RDNA_ROOT))}
    for root in roots{
        let alternate=save_root(&root);
        let mut missing=false;
        for p in [root.clone(),root.join("data"),title_root(&root),alternate.clone()]{
            if ordinary_here(&p,true){continue}
            if is_absent(&p){missing=true;break}
            return false
        }
        if missing{continue}
        let Some(identity)=crate::vault_core::directory_identity(&alternate).ok() else{return false};
        if identity==current_identity{return false}
        match stats::profile_count(&alternate){
            Some(0) if crate::vault_core::empty_restore_root(&alternate).is_ok()=>{},
            Some(1) if ordinary_tree(&alternate)=>{},
            _=>return false,
        }
    }
    true
}
pub(crate) fn is_extended_path(save:&Path)->bool{
    let roaming=stats::roaming_data();
    stats::local_bases().iter().any(|b|recognized_extended(b,roaming.as_deref(),save))
}
fn enrich_row(row:&mut Value,id:&str,name:&str,family:&str,root:&Path,exe:Option<&Path>,
    physical:&Value,read_only:bool,migration:bool,img:Option<&Path>,reason:&str){
    row["runnerId"]=json!(id);
    row["runnerName"]=json!(name);
    row["runnerFamily"]=json!(family);
    row["runnerRoot"]=json!(root);
    row["titleRoot"]=json!(title_root(root));
    row["executablePath"]=json!(exe);
    row["executableVerified"]=json!(exe.is_some());
    row["buildFingerprint"]=Value::Null;
    row["titleImage"]=json!(img);
    row["titleImageEvidence"]=if img.is_some(){json!("current_configured_title_only")}else{Value::Null};
    row["sourceSaveBuildVerified"]=json!(false);
    row["readOnlyEligible"]=json!(read_only);
    row["migrationEligible"]=json!(migration);
    row["format"]=if read_only {physical["progress_source"].clone()}else{Value::Null};
    row["progressSlotCount"]=physical["progress_slot_count"].clone();
    row["unreadableSlotCount"]=physical["progress_unreadable_slot_count"].clone();
    row["reason"]=json!(reason);
}

/// Augment the legacy Vodka row without changing its discovery or watcher
/// semantics. Legacy shared data folder is deliberately not called LarpCity.
pub(crate) fn enrich_vodka(row:&mut Value,base:&Path,path:&Path,exe:Option<&Path>,cfg:Option<&Value>){
    let legacy=path.parent().and_then(Path::parent).and_then(Path::parent)
        .and_then(Path::file_name).and_then(|n|n.to_str()).is_some_and(|v|v.eq_ignore_ascii_case("larp"));
    let root=base.join(if legacy{"larp"}else{"vodka"});
    let (id,name)=if legacy{("vodka-legacy","Vodka (legacy shared LARP root)")}else{
        ("vodka","Vodka")
    };
    let physical=if row["autoEligible"]==true&&row["restoreOnly"]!=true{stats::story_inner(path).unwrap_or(Value::Null)}else{Value::Null};
    let read_only=ordinary_here(path,true)&&physical["progress_slot_count"].as_u64().is_some_and(|v|v>0);
    // Source paths may be validated for ordinary backup without proving the
    // currently installed runner. Never declare a legacy shared path safe for
    // cross-runner writes merely because it was historically Vodka.
    let verified=exe.filter(|p|exact_exe(p));
    // RDNA now has its own registered Roaming data root. A historical
    // launcher selection pointing at its compiled executable is not proof
    // that the ordinary LocalAppData/vodka root is a dedicated Vodka target.
    let dedicated=verified.is_some_and(|p|[
        base.join("vodka/vodka.exe"),
        base.join("AmericasLauncher/sources/vodka/target/release/vodka.exe")
    ].iter().any(|q|same_path(p,q)));
    let image=verified.and_then(|_|title_image(cfg)).filter(|_|dedicated&&!legacy&&default_launch(base,&["vodka"],cfg));
    let regular=ordinary_here(path,true);
    let complete=read_only&&physical["progress_unreadable_slot_count"]==0&&physical["progress_status"]=="valid";
    let clean=row["restoreOnly"]==true&&row["createOnFinish"]==false&&regular;
    let migration=image.is_some()&&(complete||clean);
    enrich_row(row,id,name,"vodka",&root,verified,&physical,read_only,migration,image.as_deref(),
        if migration {"preflight_required"}else if legacy{"shared_legacy_root"}else if image.is_none(){"runner_or_build_unverified"}else{"save_structure_unverified"});
    if row["restoreOnly"].is_null(){row["restoreOnly"]=json!(false)}
    if row["createOnFinish"].is_null(){row["createOnFinish"]=json!(false)}
}

fn candidate(root:&Path,id:&str,name:&str,family:&str,exe:Option<PathBuf>,
    image:Option<PathBuf>,exact:bool)->Option<Value>{
    let save=save_root(root);
    let title=title_root(root);
    // Probe each ancestor separately before descending. A junction or
    // inaccessible runner/data/title folder is reported, not followed.
    if !stats::local_volume(root) {return None}
    let mut unsafe_root=false;
    for ancestor in [root.to_path_buf(),root.join("data"),title.clone()]{
        if ordinary_here(&ancestor,true){continue}
        if is_absent(&ancestor){return None}
        unsafe_root=true;break
    }
    if unsafe_root{
        let mut row=json!({"path":save,"label":name,"source":name,"profileCount":null,
          "autoEligible":false,"restoreOnly":false,"createOnFinish":false,
          "processName":null,"processVerified":false,"processSuggestion":null,"ambiguous":true});
        enrich_row(&mut row,id,name,family,root,None,&Value::Null,false,false,None,"unsafe_root");
        return Some(row)
    }
    let missing=is_absent(&save);
    // Missing final leaf: report only for a corroborated installation, do not
    // create it here or expose a normal migration target.
    if missing&&!exact{return None}
    let ordinary=ordinary_here(&save,true);
    let count=if ordinary{stats::profile_count(&save)}else if missing{Some(0)}else{None};
    let clean=ordinary&&crate::vault_core::empty_restore_root(&save).is_ok();
    let physical=if count==Some(1)&&ordinary{stats::story_inner(&save).unwrap_or(Value::Null)}else{Value::Null};
    let read_only=ordinary&&count==Some(1)&&physical["progress_slot_count"].as_u64().is_some_and(|v|v>0);
    let complete=read_only&&physical["progress_status"]=="valid"&&physical["progress_unreadable_slot_count"]==0;
    // Explicit, populated native source only. The bounded metadata scan
    // verifies four-file container completeness and ordinary identity but
    // does not hash full payloads; the transfer/restore check is separate.
    let native=exact&&complete&&crate::vault_core::scan(&save).ok().is_some_and(|rows|
        crate::vault_core::validate_set(rows.keys().map(String::as_str)).ok().flatten()==Some(crate::vault_core::Family::Native));
    let migration=exact&&image.is_some()&&(native||clean);
    let selectable=migration&&native;
    let ambiguous=!ordinary&&!missing || count.is_none() || count.is_some_and(|n|n>1);
    let reason=if migration {"preflight_required"}else if ambiguous{"unsafe_or_multiple_profiles"}else if missing{"saves_not_created"}
        else if id=="victory-family"{"shared_runner_root"}else if !exact{"runner_unverified"}else if image.is_none(){"build_unverified"}
        else{"save_structure_unverified"};
    let mut row=json!({"path":save,"label":name,"source":name,"profileCount":count,
      // Existing complete source may be selected in setup, never an
      // uninitialized destination or an unverified runner. Watch remains off.
      "autoEligible":selectable,"restoreOnly":clean||missing,"createOnFinish":false,
      "processName":null,"processVerified":false,"processSuggestion":null,"ambiguous":ambiguous});
    enrich_row(&mut row,id,name,family,root,exe.as_deref(),&physical,read_only,migration,image.as_deref(),reason);
    Some(row)
}

/// Bounded enumeration of the new fixed roots. No launch, config changes,
/// writing, or recursive search. Unknown family roots remain read-only.
pub(crate) fn extended_at(bases:&[PathBuf],roaming:Option<&Path>)->Vec<Value>{
    let mut out=Vec::new();
    for base in bases.iter().take(2){
        if !ordinary_here(base,true){continue}
        let cfg=config_at(base);
        let doc=cfg.as_ref();
        let launch=default_launch(base,&["cnf-community"],doc);
        let larp=base.join(LARP_ROOT);
        let larp_exe=larp.join("bin/larp.exe");
        let executable=exact_exe(&larp_exe);
        let exact=executable&&launch&&doc.is_some_and(|c|
            !path_override(c,"CnfCommunityFolder",&larp)&&
            (c.get("CnfCommunityTag").and_then(Value::as_str).is_some_and(|s|!s.is_empty())||
             referenced(c,"cnf-community")));
        if let Some(row)=candidate(&larp,"larpcity-community","LarpCity Community","larp",
            executable.then_some(larp_exe),exact.then(||title_image(doc)).flatten(),exact){out.push(row)}
        // This directory is used by multiple VIctory forks including Suspect.
        // We may validate a save header, but cannot select one executable by
        // basename or infer which fork owns a shared data root.
        let victory=base.join(VICTORY_ROOT);
        if let Some(row)=candidate(&victory,"victory-family","VIctory / Suspect (shared data)","victory",
            None,None,false){out.push(row)}
        // RDNA data root is Roaming AppData, not a legacy Vodka LARP folder.
        if let Some(roaming)=roaming.filter(|r|ordinary_here(r,true)){
            let rdna=roaming.join(RDNA_ROOT);
            let host=base.join("AmericasLauncher/sources/vodka-rdna/target/release/vodka.exe");
            let executable=exact_exe(&host);
            let exact=executable&&default_launch(base,&["vodka-rdna"],doc)&&doc.is_some_and(|c|
                referenced(c,"vodka-rdna"));
            if let Some(row)=candidate(&rdna,"vodka-rdna","Vodka-RDNA","vodka",
                executable.then_some(host),exact.then(||title_image(doc)).flatten(),exact){
                // If two registered launcher roots point to one physical save
                // directory, keep one explicit ambiguous row, not a guess.
                if let Some(previous)=out.iter_mut().find(|r|r["path"].as_str().zip(row["path"].as_str())
                    .is_some_and(|(a,b)|same_path(Path::new(a),Path::new(b)))){
                    previous["ambiguous"]=json!(true);
                    previous["migrationEligible"]=json!(false);
                    previous["autoEligible"]=json!(false);
                    previous["executablePath"]=Value::Null;
                    previous["executableVerified"]=json!(false);
                    previous["titleImage"]=Value::Null;
                    previous["reason"]=json!("multiple_launcher_roots");
                }else{out.push(row)}
            }
        }
    }
    out
}

pub fn candidates()->Vec<Value> {
    stats::discovery()["candidates"].as_array().cloned().unwrap_or_default()
}
pub fn candidate_for_path(save:&Path)->Option<Value>{
    // Exact local paths only; all data is rebuilt, never deserialized from
    // a UI-supplied candidate object. IDs are display, not authorization.
    if !stats::local_volume(save){return None}
    candidates().into_iter().find(|r|r["path"].as_str().is_some_and(|p|same_path(Path::new(p),save)))
}
