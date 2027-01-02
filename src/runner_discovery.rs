//! Conservative read-only discovery for explicitly documented runner directories.
//! No game execution, recursive drive scans, custom data-root following, or save writes.
//! Layout evidence: AmericasLauncher docs/known-issues.md, RunnerService.cs,
//! MainWindow.SaveMods.cs; LarpCity docs/setup-and-quickstart.md; LootGoblinTracker
//! v1.7.0 README (VIctory / Suspect shared default data directory).
//! Facts are independently implemented; a discovered root is not a loader guarantee.
use crate::{americas_latest::{self,InstallHint,InstallKind},stats,tequila_latest};
use serde_json::{json, Value};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const TITLE_ID: &str = "7952987A";
const LARP_ROOT: &str = "CNF-Larp-Community";
const RDNA_ROOT: &str = "app.vglalala.vodka-rdna";
const VICTORY_ROOT: &str = "victory";
const CONTINUED_ROOT: &str = "vodka-continued";
const CONTINUED_EXE: &str = "vodka-continued.exe";
const CONTINUED_LAUNCHER: &str = "vodka-continued-launcher.exe";
const VODKA_ROAMING_ROOT: &str = "app.skuza.vodka";
const KOVAK_ROOT: &str = "app.kovak";

// Facts from the published AmericasLauncher RunnerSaveSources and service
// definitions, XSEmu's Paths + catalog + RunnerDetect, and the explicitly
// reported paths in the two independent public save-manager catalogs.
// No installation is inferred from a folder name. Reported-only roots get
// structural inspection/preservation, not an authorized destination.
#[derive(Clone,Copy)]
struct CatalogRoot { path:&'static str, id:&'static str, name:&'static str, family:&'static str, evidence:&'static str }
const LOCAL_CATALOG:&[CatalogRoot]=&[
    CatalogRoot{path:"darner",id:"darner-family",name:"Darner",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"VIctoryBogdy",id:"victory-bogdy",name:"VIctory Bogdy",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"larp-more-better",id:"lmb",name:"Larp More Better (LMB)",family:"larp",evidence:"launcher_default"},
    // Americas Launcher v3.6.9 recognizes both dedicated Suspect installations.
    CatalogRoot{path:"suspect-classic",id:"suspect-classic",name:"Suspect Classic",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"suspect-native",id:"suspect-native",name:"Suspect Native",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"Suspect/classic",id:"suspect-package-classic",name:"Suspect Classic (package)",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"Suspect/native",id:"suspect-package-native",name:"Suspect Native (package)",family:"victory",evidence:"launcher_default"},
    // Standalone Suspect 3.1.1 uses different homes than Americas-managed copies.
    CatalogRoot{path:"Suspect",id:"suspect-standalone-classic",name:"Suspect Classic (standalone)",family:"victory",evidence:"documented_standalone"},
    CatalogRoot{path:"Suspect/native/home",id:"suspect-standalone-native",name:"Suspect Native (standalone)",family:"victory",evidence:"documented_standalone"},
    CatalogRoot{path:"revictory",id:"revictory",name:"ReVIctory",family:"victory",evidence:"launcher_default"},
    // Current CNF v2 uses LocalAppData/cnf and a different GameSave
    // format. Preserve any independently validated legacy native tree here
    // as an archive hint only; never confuse it with the old CNF-Larp root.
    CatalogRoot{path:"cnf",id:"cnf-original-current",name:"Original CNF (current, archive only)",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"CNF-Larp",id:"cnf-original",name:"Original CNF (legacy)",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"CNF-Larp-AMD",id:"cnf-amd",name:"CNF-Larp AMD",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"gimzzylarp",id:"gimzzy-americas",name:"GIMZZY (Americas)",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"minixs",id:"minixs",name:"MiniXS",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:tequila_latest::LEGACY.relative,id:tequila_latest::LEGACY.id,name:tequila_latest::LEGACY.label,family:"larp",evidence:tequila_latest::LEGACY.evidence},
    CatalogRoot{path:tequila_latest::NATIVE.relative,id:tequila_latest::NATIVE.id,name:tequila_latest::NATIVE.label,family:"larp",evidence:tequila_latest::NATIVE.evidence},
    CatalogRoot{path:"coroq",id:"coroq",name:"Coroq",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"jaxe",id:"jaxe",name:"JAXE",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"clancy",id:"clancy",name:"Clancy (reported root)",family:"larp",evidence:"reported_catalog"},
    CatalogRoot{path:"JustCity",id:"justcity",name:"JustCity",family:"victory",evidence:"reported_catalog"},
    CatalogRoot{path:"Leila",id:"leila",name:"Leila",family:"victory",evidence:"reported_catalog"},
    CatalogRoot{path:"kestrel-next",id:"kestrel-next",name:"Kestrel Next",family:"victory",evidence:"reported_catalog"},
    CatalogRoot{path:"Leonida/d3d12",id:"mandy",name:"Mandy / Leonida",family:"victory",evidence:"reported_catalog"},
    CatalogRoot{path:"VictoryX/game",id:"revive",name:"ReVive / VictoryX",family:"victory",evidence:"reported_catalog"},
    CatalogRoot{path:"Kelvaroq",id:"kelvaroq",name:"Kelvaroq",family:"larp",evidence:"reported_catalog"},
    CatalogRoot{path:"DarlingLucia",id:"darlinglucia",name:"DarlingLucia (reported root)",family:"unknown",evidence:"reported_catalog"},
    CatalogRoot{path:"palmline",id:"palmline",name:"Palmline (reported root)",family:"larp",evidence:"reported_catalog"},
    CatalogRoot{path:"tequila",id:"tequila-default",name:"TEQUILA (reported root)",family:"larp",evidence:"reported_catalog"},
    CatalogRoot{path:"vice-tay",id:"vice-tay",name:"Vice-Tay (reported root)",family:"unknown",evidence:"reported_catalog"},
    CatalogRoot{path:"VILauncher",id:"vil-launcher",name:"VILauncher (reported root)",family:"unknown",evidence:"reported_catalog"},
    CatalogRoot{path:"XSEmu/runners/larp",id:"xsemu-larp",name:"XSEmu · larp",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/larp-gimzzy",id:"xsemu-larp-gimzzy",name:"XSEmu · GIMZZY",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/larp-community",id:"xsemu-larp-community",name:"XSEmu · Larp Community",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/larp-community-amd",id:"xsemu-larp-community-amd",name:"XSEmu · Larp Community AMD",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/larp-amd",id:"xsemu-larp-amd",name:"XSEmu · Larp AMD",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/clancy",id:"xsemu-clancy",name:"XSEmu · Clancy",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/vodka",id:"xsemu-vodka",name:"XSEmu · VODKA",family:"vodka",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/vodka-rdna",id:"xsemu-vodka-rdna",name:"XSEmu · Vodka RDNA",family:"vodka",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/vodka-continued",id:"xsemu-vodka-continued",name:"XSEmu · Vodka Continued",family:"vodka",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/jaxe",id:"xsemu-jaxe",name:"XSEmu · JAXE",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/larp-more-better",id:"xsemu-larp-more-better",name:"XSEmu · LMB",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/sandbar",id:"xsemu-sandbar",name:"XSEmu · VIctory SandBar",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/darner",id:"xsemu-darner",name:"XSEmu · Darner",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/victory-lite",id:"xsemu-victory-lite",name:"XSEmu · VIctory Lite",family:"victory",evidence:"launcher_default"},
    CatalogRoot{path:"XSEmu/runners/xsemu-core",id:"xsemu-xsemu-core",name:"XSEmu · XSEmu removed native core",family:"victory",evidence:"launcher_default"},
];
const ROAMING_CATALOG:&[CatalogRoot]=&[
    CatalogRoot{path:"app.tequila.launcher",id:"tequila-recompdev",name:"Tequila · recompdev (roaming)",family:"larp",evidence:"launcher_default"},
    CatalogRoot{path:"GimzzyLarp",id:"gimzzy-roaming",name:"GIMZZY (roaming data)",family:"larp",evidence:"launcher_default"},
];
// A three-member archive is accepted only from a named catalog adapter
// after complete native manifest and paired ASAV validation. The label
// remains a routing hint rather than evidence of actual executable ownership.
pub(crate) fn preservation_family(id:&str)->Option<&'static str>{
    match id{
        "victory-family"=>Some("victory"),
        "vodka"|"vodka-legacy"|"vodka-rdna"|"vodka-continued"|"vodka-continued-in-place"|"vodka-continued-roaming"=>Some("vodka"),
        "larpcity-community"|"larpcity-community-moved"|"lmb-moved"=>Some("larp"),
        "vodka-continued-moved"|"vodka-continued-explicit"=>Some("vodka"),
        "kovak-family"=>Some("kovak"),
        "tequila-neon-default"|"tequila-userdata"|"merlin-default"=>Some("larp"),
        _=>LOCAL_CATALOG.iter().chain(ROAMING_CATALOG).find(|r|r.id==id).map(|r|r.family)
    }
}
fn ordinary_here(path: &Path, dir: bool) -> bool {
    stats::local_volume(path) && stats::ordinary(path, dir).is_ok()
}
fn same_path(a:&Path,b:&Path)->bool{stats::same_path(a,b)}
// A registered install path is only a negative guard: this never verifies
// the executable or save tree and never grants write access by itself.
fn managed_install_ok(cfg:Option<&Value>,id:&str,root:&Path)->bool{
    !americas_latest::install_folder(cfg,id,InstallKind::Managed).blocks_expected(root)&&
        !americas_latest::conflicting_registration(cfg,id,InstallKind::Managed,root)
}
// CNF v2 uses a different GameSave format. Old native SARC data beside a
// new CNF executable is not proof of the active save destination.
fn legacy_cnf_layout(root:&Path)->bool{
    is_absent(&root.join("bin/cnf.exe"))&&is_absent(&root.join("GameSave"))
}
fn is_absent(path: &Path) -> bool {
    // Refuse the leaf probe unless every ancestor is ordinary. On Windows,
    // symlink_metadata alone can still follow a junction in an ancestor.
    path.parent().is_some_and(|p|ordinary_here(p,true)) &&
        matches!(fs::symlink_metadata(path), Err(e) if e.kind()==io::ErrorKind::NotFound)
}
fn config_at(base: &Path)->Option<Value> {
    stats::json_file(&base.join("AmericasLauncher/config.json"), 256*1024)
}

// Americas Launcher designates three movable runner installations.
// The explicit destination is an archive source, never a new proof of title,
// account, save format, or active game. Never search drives or run binaries.
struct MoveSpec {
    key: &'static str, fixed: &'static str, id: &'static str,
    label: &'static str, family: &'static str, binaries: &'static [&'static str],
}
const MOVES: [MoveSpec; 3] = [
    MoveSpec {key:"vodka-continued",fixed:CONTINUED_ROOT,id:"vodka-continued-moved",
        label:"Vodka Continued",family:"vodka",binaries:&[CONTINUED_EXE,"bin/vodka-continued.exe"]},
    MoveSpec {key:"lmb",fixed:"larp-more-better",id:"lmb-moved",
        label:"Larp More Better (LMB)",family:"larp",binaries:&["larp-launcher.exe","larp.exe","bin/larp.exe"]},
    MoveSpec {key:"cnf-community",fixed:LARP_ROOT,id:"larpcity-community-moved",
        label:"LarpCity Community",family:"larp",binaries:&["bin/larp.exe"]},
];
fn moved_path(base:&Path, cfg:Option<&Value>, spec:&MoveSpec)->Option<PathBuf>{
    let InstallHint::Folder(p)=americas_latest::install_folder(cfg,spec.key,InstallKind::Managed) else{return None};
    if !stats::local_volume(p)||p.parent().is_none()||same_path(p,&base.join(spec.fixed)){return None}
    Some(p.to_owned())
}
fn stale_default(base:&Path, cfg:Option<&Value>, spec:&MoveSpec)->bool{
    americas_latest::install_folder(cfg,spec.key,InstallKind::Managed).blocks_expected(&base.join(spec.fixed))
}
fn restrict_row(row:&mut Value,reason:&str){
    row["migrationEligible"]=json!(false);row["autoEligible"]=json!(false);
    row["processVerified"]=json!(false);row["processName"]=Value::Null;
    row["processSuggestion"]=Value::Null;row["titleImage"]=Value::Null;
    row["titleImageEvidence"]=Value::Null;row["reason"]=json!(reason);
    row["restoreOnly"]=json!(false);row["createOnFinish"]=json!(false);
}
pub(crate) fn restrict_moved_rows(rows:&mut Vec<Value>,bases:&[PathBuf]){
    for base in bases.iter().take(2){
        let cfg=config_at(base);let doc=cfg.as_ref();
        for spec in &MOVES{
            if !stale_default(base,doc,spec){continue}
            let fixed=save_root(&base.join(spec.fixed));
            let moved=moved_path(base,doc,spec).map(|p|save_root(&p));
            for row in rows.iter_mut(){
                let Some(p)=row["path"].as_str().map(PathBuf::from) else {continue};
                if protected_root_matches(&p,&fixed){restrict_row(row,"previous_install_location");}
                else if moved.as_ref().is_some_and(|new|protected_root_matches(&p,new)){
                    restrict_row(row,"relocated_archive_only");
                }
            }
        }
    }
    // Multiple registrations for the same moved tree do not make separate
    // destinations. Leave one ambiguous entry without actionable controls.
    let mut rolled:Vec<Value>=Vec::with_capacity(rows.len());
    for r in rows.drain(..){
        let collision=r.get("path").and_then(Value::as_str).and_then(|p|rolled.iter_mut().find(|old|
            (r["reason"]=="relocated_archive_only"||old["reason"]=="relocated_archive_only"||
             old["reason"]=="overlapping_registrations")&&old["path"].as_str().is_some_and(|q|
             protected_root_matches(Path::new(p),Path::new(q)))));
        if let Some(old)=collision {
            restrict_row(old,"overlapping_registrations");old["ambiguous"]=json!(true);
            old["archiveEligible"]=json!(false);old["readOnlyEligible"]=json!(false);
        }else{rolled.push(r)}
    }
    *rows=rolled;
}

fn title_image(config: Option<&Value>) -> Option<PathBuf> {
    let path=PathBuf::from(config?.get("GameExe")?.as_str()?);
    if !path.file_name().and_then(|v|v.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("game_scarlett_master.exe")) ||
        !ordinary_here(&path,false) || !stats::ordinary_file_identity(&path) {return None}
    // This is the current configured title image, not the build stored in a save.
    // Hashing and source-save authentication happen only during explicit preflight.
    Some(path)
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
    ["LOCALAPPDATA","APPDATA","USERPROFILE","LARP_DATA_DIR","LARP_GAME_DIR","LARP_HOME","LARP_PROFILE",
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
    default_launch_with_data(base,ids,cfg,None)
}
fn no_ambient_overrides()->bool{
    !std::env::vars_os().any(|(k,_)|k.to_str().is_some_and(|n|
        !["LOCALAPPDATA","APPDATA","USERPROFILE"].iter().any(|s|n.eq_ignore_ascii_case(s))&&override_env(n)))
}
fn default_launch_with_data(base:&Path,ids:&[&str],cfg:Option<&Value>,fixed_data:Option<&Path>)->bool {
    let Some(cfg)=cfg else{return false};
    if !shared_saves_clear(base){return false}
    // Refuse ambiguous shared/custom installation layouts. No following paths
    // from linked runners, moved roots, or launcher option placeholders.
    if cfg.as_object().is_none() || nonempty(cfg,"CustomRunnersDir") ||
       nonempty(cfg,"SharedSavesEnabled") || nonempty(cfg,"SharedSaveRoot") ||
       nonempty(cfg,"SharedSavesRoot") || nonempty(cfg,"PlayerRunnerFolders") ||
       ids.iter().any(|id|linked(cfg,id)) {return false}
    if !no_ambient_overrides(){return false}
    if let Some(root)=fixed_data.and_then(Path::parent){
        if ids.iter().any(|id|!managed_install_ok(Some(cfg),id,root)){return false}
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
            Some(Value::Object(m))=>{
                let mut seen=std::collections::BTreeSet::new();
                for (n,value) in m{
                    if !seen.insert(n.to_ascii_uppercase()){return false}
                    if !override_env(n){continue}
                    // AmericasLauncher resolves this exact placeholder under
                    // the registered Continued release directory. Never
                    // expand or follow arbitrary user-provided data paths.
                    if n.eq_ignore_ascii_case("LARP_DATA_DIR")&&fixed_data.is_some_and(|data|
                        value.as_str().is_some_and(|s|s==r"{sourceDir}\data"||same_path(Path::new(s),data))){continue}
                    return false
                }
            },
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
// Source facts: AmericasLauncher's runners.json / RunnerService.cs declare
// LocalAppData/vodka-continued and use the exact continued executable. The
// standalone fork's README, launcher config/paths documentation and SAVES.md
// retain old data folders, including portable and roaming configurations.
fn continued_here(root:&Path)->bool{
    ordinary_here(root,true)&&[CONTINUED_EXE,CONTINUED_LAUNCHER].iter()
        .any(|name|!is_absent(&root.join(name)))
}
// VODKA's Windows release uses an existing portable configuration first,
// then a single historical UserData config location, then its roaming config
// (platform/windows/paths.rs::base_dir and main.rs::use_legacy_directory).
// Never search F: or enumerate other possible installations.
fn legacy_config_directory()->Result<Option<PathBuf>,&'static str>{
    #[cfg(all(windows,not(test)))]{
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        let root=[b'F' as u16,b':' as u16,92,0];
        // SAFETY: NUL terminated fixed drive-root WCHAR buffer.
        return match unsafe{GetDriveTypeW(root.as_ptr())}{
            1=>Ok(None), // no root directory, ordinary absence on most PCs
            2|3|6=>Ok(Some(PathBuf::from("F:/UserData/larp-launcher"))),
            // Unknown/network/nonlocal F: must not be followed or silently
            // bypass an unresolved potentially active legacy configuration.
            _=>Err("standalone_config")
        }
    }
    #[cfg(any(not(windows),test))]{Ok(None)}
}
fn legacy_config_file(dir:&Path)->Result<Option<PathBuf>,&'static str>{
    // Missing ancestors are normal absence. Check each component in
    // order, never follow unsafe/unavailable ancestors to test a file.
    if !stats::local_volume(dir){return Err("standalone_config")}
    let file=dir.join("launcher-config.json");
    for p in file.ancestors().collect::<Vec<_>>().into_iter().rev(){
        match fs::symlink_metadata(p){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),
            Err(_)=>return Err("standalone_config"),
            Ok(_)=>if !ordinary_here(p,p!=file){return Err("standalone_config")},
        }
    }
    Ok(Some(file))
}
fn fallback_config_file(roaming:Option<&Path>,legacy:impl FnOnce()->Result<Option<PathBuf>,&'static str>)->Result<PathBuf,&'static str>{
    if let Some(dir)=legacy()?{if let Some(file)=legacy_config_file(&dir)?{return Ok(file)}}
    Ok(roaming.ok_or("standalone_config")?.join(VODKA_ROAMING_ROOT).join("launcher-config.json"))
}
// An explicit ordinary fallback launcher config may name a standalone
// core outside LocalAppData. It must bind the exact continued executable
// basename to an already supported data root; it is not a custom data
// directory or an invitation to scan arbitrary installations.
fn configured_roaming_core(data_root:&Path,roaming:Option<&Path>)->Option<PathBuf>{
    configured_fallback_core_at(data_root,roaming,legacy_config_directory)
}
fn configured_fallback_core_at(data_root:&Path,roaming:Option<&Path>,legacy:impl FnOnce()->Result<Option<PathBuf>,&'static str>)->Option<PathBuf>{
    let cfg=stats::vodka_config_file(&fallback_config_file(roaming,legacy).ok()?)?;
    let paths=cfg.get("paths")?.as_object()?;
    let data=Path::new(paths.get("dataDir")?.as_str()?);
    let exe=PathBuf::from(paths.get("larpExe")?.as_str()?);
    if !stats::local_volume(data)||!stats::local_volume(&exe)||
       !same_path(data,&data_root.join("data"))||
       !exe.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case(CONTINUED_EXE)){
        return None
    }
    Some(exe)
}
// Windows VODKA 1.1.4/1.1.5 platform/windows/paths.rs: the bundled core
// can be beside the launcher or one level below it in bin/. Do not walk up
// other paths or assume the first executable on disk is the active one.
fn add_configured_hosts(roots:&mut Vec<PathBuf>,core:&Path){
    let Some(dir)=core.parent() else{return};
    let above=dir.file_name().filter(|n|n.eq_ignore_ascii_case("bin")).and_then(|_|dir.parent());
    for candidate in [Some(dir),above].into_iter().flatten(){
        if !roots.iter().any(|r|same_path(r,candidate)){roots.push(candidate.to_owned())}
    }
}
fn continued_host_roots(base:&Path,data_root:&Path,roaming:Option<&Path>)->Vec<PathBuf>{
    let mut roots=vec![base.join("vodka"),base.join(CONTINUED_ROOT)];
    if let Some(core)=configured_roaming_core(data_root,roaming){add_configured_hosts(&mut roots,&core)}
    roots
}
pub(crate) fn continued_in_place_at(base:&Path,roaming:Option<&Path>,save:&Path)->bool{
    let root=base.join("vodka");
    protected_root_matches(save,&save_root(&root))&&(continued_here(&root)||
        standalone_record(&base.join(CONTINUED_ROOT),&root,roaming).is_ok()||
        configured_roaming_core(&root,roaming).is_some())
}
struct StandaloneRecord { cfg:Value, file:PathBuf, core:PathBuf }
fn standalone_record(host_root:&Path,data_root:&Path,roaming:Option<&Path>)->Result<StandaloneRecord,&'static str>{
    standalone_record_at(host_root,data_root,roaming,legacy_config_directory)
}
fn standalone_record_at(host_root:&Path,data_root:&Path,roaming:Option<&Path>,legacy:impl FnOnce()->Result<Option<PathBuf>,&'static str>)->Result<StandaloneRecord,&'static str>{
    if !exact_exe(&host_root.join(CONTINUED_LAUNCHER)){return Err("standalone_core_path")}
    let beside=host_root.join("launcher-config.json");
    let portable=host_root.join("vodka-portable.txt");
    // A readable config by the launcher or its portable marker takes
    // precedence. An unsafe existing local record never falls back to roaming.
    let file=if !is_absent(&beside)||!is_absent(&portable){
        if !is_absent(&portable)&&!exact_exe(&portable){return Err("standalone_config")}
        beside
    }else{
        fallback_config_file(roaming,legacy)?
    };
    let cfg=stats::vodka_config_file(&file).ok_or("standalone_config")?;
    let paths=cfg.get("paths").and_then(Value::as_object).ok_or("standalone_config")?;
    let core=PathBuf::from(paths.get("larpExe").and_then(Value::as_str).ok_or("standalone_core_path")?);
    if ![host_root.join(CONTINUED_EXE),host_root.join("bin").join(CONTINUED_EXE)].iter()
        .any(|expected|same_path(&core,expected))||!exact_exe(&core){return Err("standalone_core_path")}
    let data=Path::new(paths.get("dataDir").and_then(Value::as_str).ok_or("standalone_data_path")?);
    if !stats::local_volume(data)||!same_path(data,&data_root.join("data")){return Err("standalone_data_path")}
    Ok(StandaloneRecord{cfg,file,core})
}
fn standalone_options_clear(cfg:&Value)->bool{
    let opts=match cfg.get("launch"){None=>return true,Some(Value::Object(m))=>m,_=>return false};
    let Some(value)=opts.get("customEnv") else{return true};
    let Some(text)=value.as_str() else{return false};
    // Same semicolon/case rules as the launcher. Allow only the documented
    // TAA display flag with a literal boolean; all other overrides and
    // duplicates remain blocked, even if they look harmless.
    let mut taa=false;
    for part in text.split(';').map(str::trim).filter(|s|!s.is_empty()){
        let Some((key,value))=part.split_once('=') else{return false};
        if taa||!key.trim().eq_ignore_ascii_case("LARP_ALLOW_TAA_OFF")||!matches!(value.trim(),"0"|"1"){return false}
        taa=true;
    }
    true
}
// Source attribution, not elapsed story time. Only one already verified
// host and data root; never merge different launchers' or players' clocks.
pub(crate) fn launcher_counter(row:&Value,roaming:Option<&Path>)->Option<u64>{
    if !matches!(row["runnerId"].as_str(),Some("vodka-continued"|"vodka-continued-in-place"|"vodka-continued-roaming"|"vodka-continued-explicit"))
        || !row["titleImage"].is_string() || row["readOnlyEligible"]!=true{return None}
    let core=Path::new(row["executablePath"].as_str()?);
    let data_root=Path::new(row["runnerRoot"].as_str()?);
    let mut hosts=Vec::new();add_configured_hosts(&mut hosts,core);
    let mut records=hosts.iter().filter_map(|host|standalone_record(host,data_root,roaming).ok());
    // Count all bound records before filtering for usable settings. A second
    // launcher with unresolved options is not evidence that the first runs.
    let record=records.next()?;
    if records.next().is_some()||!same_path(&record.core,core)||!standalone_options_clear(&record.cfg){return None}
    let time=stats::json_file(&record.file.parent()?.join("playtime.json"),16*1024)?;
    let total=time.get("totalSeconds")?.as_u64()?;
    let last=time.get("lastSessionSeconds")?.as_u64()?;
    (time.get("version")?.as_u64()==Some(1)&&total<=((1u64<<53)-1)&&last<=total).then_some(total)
}
fn standalone_title(base:&Path,record:StandaloneRecord)->Result<(PathBuf,PathBuf),&'static str>{
    if !no_ambient_overrides(){return Err("standalone_launch_override")}
    if !is_absent(&base.join("AmericasLauncher"))&&!shared_saves_clear(base){return Err("standalone_shared_state")}
    if !standalone_options_clear(&record.cfg){return Err("standalone_launch_override")}
    let game=Path::new(record.cfg.get("paths").and_then(|p|p.get("gameDir")).and_then(Value::as_str).ok_or("standalone_game_path")?);
    if !ordinary_here(game,true){return Err("standalone_game_path")}
    let image=game.join("game_scarlett_master.exe");
    if !exact_exe(&image){return Err("standalone_game_path")}
    Ok((record.core,image))
}
struct StandaloneProofs { matches:Vec<(PathBuf,PathBuf)>, issue:Option<&'static str>, bound_unverified:bool }
impl StandaloneProofs{
    fn gather(base:&Path,hosts:&[PathBuf],root:&Path,roaming:Option<&Path>)->Self{
        let mut matches=Vec::new();let mut issue=None;let mut bound_unverified=false;
        for host in hosts{
            // A parsed, independently bound launcher is a competing claim
            // on this data even if its options or game image are not usable.
            // Do not discard it merely to obtain a single successful proof.
            let proof=match standalone_record(host,root,roaming){
                Ok(record)=>{
                    let result=standalone_title(base,record);
                    bound_unverified|=result.is_err();
                    result
                },
                Err(e)=>Err(e)
            };
            match proof{
                Ok(pair)=>matches.push(pair),
                // Explain only an evidenced launcher, never an absent default
                // path guessed from the catalog. No path, token or setting
                // value is returned through a reason code.
                Err(e) if exact_exe(&host.join(CONTINUED_LAUNCHER))=>{
                    if issue.is_none(){issue=Some(e)}else if issue!=Some(e){issue=Some("runner_unverified")}
                },_=>{}
            }
        }
        Self{matches,issue,bound_unverified}
    }
    fn finish(mut self)->(Option<PathBuf>,Option<PathBuf>,Option<&'static str>){
        match self.matches.len(){
            1 if !self.bound_unverified=>{let (core,image)=self.matches.pop().unwrap();(Some(core),Some(image),None)},
            0=>(None,None,self.issue),_=>(None,None,Some("multiple_launcher_roots"))
        }
    }
}

#[cfg(test)]
mod standalone_competition_tests{
    use super::*;
    #[test]fn legacy_config_is_authoritative_only_after_portable_and_before_roaming(){
        let t=tempfile::tempdir().unwrap();
        let base=t.path();
        let host=base.join("external");
        let core=host.join(CONTINUED_EXE);
        let root=base.join("selected");
        let roam=base.join("Roaming");
        let legacy=base.join("UserData/larp-launcher");
        let put=|p:&Path,bytes:&[u8]|{fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,bytes).unwrap()};
        put(&core,b"synthetic core");put(&host.join(CONTINUED_LAUNCHER),b"synthetic launcher");
        fs::create_dir_all(root.join("data")).unwrap();
        let good=json!({"paths":{"larpExe":core,"gameDir":base.join("Game"),"dataDir":root.join("data")}});
        let other=base.join("other");
        let mut different=good.clone();different["paths"]["dataDir"]=json!(other.join("data"));
        let fallback=roam.join(VODKA_ROAMING_ROOT).join("launcher-config.json");
        let old=legacy.join("launcher-config.json");
        let portable=host.join("launcher-config.json");
        put(&fallback,&serde_json::to_vec(&good).unwrap());
        let record=||standalone_record_at(&host,&root,Some(&roam),||Ok(Some(legacy.clone())));
        let bound=||configured_fallback_core_at(&root,Some(&roam),||Ok(Some(legacy.clone())));
        assert_eq!(record().unwrap().file,fallback);
        assert_eq!(bound(),Some(core.clone()));
        fs::create_dir_all(&legacy).unwrap();
        assert_eq!(record().unwrap().file,fallback); // empty directory is not a config
        put(&old,b"{");
        assert_eq!(record().err(),Some("standalone_config"));assert_eq!(bound(),None);
        put(&old,&serde_json::to_vec(&different).unwrap());
        assert_eq!(record().err(),Some("standalone_data_path"));assert_eq!(bound(),None);
        put(&old,&serde_json::to_vec(&good).unwrap());
        assert_eq!(record().unwrap().file,old);assert_eq!(bound(),Some(core.clone()));
        put(&portable,&serde_json::to_vec(&good).unwrap());
        // A portable record must not even consult the lower priority source.
        let result=standalone_record_at(&host,&root,Some(&roam),||panic!("portable was ignored"));
        assert_eq!(result.unwrap().file,portable);
        put(&portable,&serde_json::to_vec(&different).unwrap());
        assert_eq!(record().err(),Some("standalone_data_path"));
        fs::remove_file(&portable).unwrap();
        put(&host.join("vodka-portable.txt"),b"");
        assert_eq!(record().err(),Some("standalone_config"));
        fs::remove_file(host.join("vodka-portable.txt")).unwrap();
        fs::remove_file(&old).unwrap();
        assert_eq!(record().unwrap().file,fallback);
        assert!(standalone_record_at(&host,&root,Some(&roam),||Err("standalone_config")).is_err());
    }
    #[test]fn valid_proof_cannot_ignore_bound_but_unverified_competing_launcher(){
        let t=tempfile::tempdir().unwrap();
        let base=t.path();
        let host=base.join("external");
        let competitor=host.join("bin");
        let core=competitor.join(CONTINUED_EXE);
        let root=base.join("selected");
        let game=base.join("game");
        let put=|p:&Path,bytes:&[u8]|{fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(p,bytes).unwrap()};
        put(&core,b"synthetic core");put(&host.join(CONTINUED_LAUNCHER),b"synthetic launcher");
        put(&competitor.join(CONTINUED_LAUNCHER),b"second synthetic launcher");
        put(&game.join("game_scarlett_master.exe"),b"synthetic title");
        fs::create_dir_all(root.join("data")).unwrap();
        let good=json!({"paths":{"larpExe":core,"gameDir":game,"dataDir":root.join("data")}});
        let conf=host.join("launcher-config.json");
        let other=competitor.join("launcher-config.json");
        put(&conf,&serde_json::to_vec(&good).unwrap());
        let counter=host.join("playtime.json");
        put(&counter,&serde_json::to_vec(&json!({"version":1,"totalSeconds":300,"lastSessionSeconds":1})).unwrap());
        let candidate=json!({"runnerId":"vodka-continued-explicit","executablePath":core,"runnerRoot":root,
                            "titleImage":game.join("game_scarlett_master.exe"),"readOnlyEligible":true});
        let get=||StandaloneProofs::gather(base,&[host.clone(),competitor.clone()],&root,None).finish();
        let mut bad=good.clone();bad["launch"]=json!({"customEnv":"LARP_DATA_DIR=other"});
        put(&other,&serde_json::to_vec(&bad).unwrap());
        let (found,image,issue)=get();
        assert!(found.is_none()&&image.is_none());assert_eq!(issue,Some("multiple_launcher_roots"));
        assert_eq!(launcher_counter(&candidate,None),None);
        // An unrelated data path cannot claim ownership of this selected
        // directory; it should not disable the independent valid launcher.
        bad["paths"]["dataDir"]=json!(base.join("unrelated/data"));
        put(&other,&serde_json::to_vec(&bad).unwrap());
        assert_eq!(get(),(Some(core.clone()),Some(game.join("game_scarlett_master.exe")),None));
        assert_eq!(launcher_counter(&candidate,None),Some(300));
        // Even with a valid second record, independent launcher configs are
        // ambiguous; do not merge them by their shared core/title paths.
        put(&other,&serde_json::to_vec(&good).unwrap());
        assert_eq!(get(),(None,None,Some("multiple_launcher_roots")));
        assert_eq!(launcher_counter(&candidate,None),None);
    }
}
fn explain_unverified(row:&mut Value,issue:Option<&str>){
    if row["reason"]=="runner_unverified" {if let Some(reason)=issue{row["reason"]=json!(reason)}}
}
fn continued_markers_default(root:&Path)->bool{
    // RunnerService may use alternate exe names from either marker. If
    // present, check their bounded content rather than following such paths.
    let marker=root.join(".al-exe.txt");
    if !is_absent(&marker){
        let Some(raw)=stats::checked_read(&marker,4096).ok()else{return false};
        if std::str::from_utf8(&raw).ok().is_none_or(|s|!s.trim().eq_ignore_ascii_case(CONTINUED_EXE)){return false}
    }
    let release=root.join(".al-release.txt");
    if !is_absent(&release){
        let Some(raw)=stats::checked_read(&release,16384).ok()else{return false};
        let Ok(raw)=std::str::from_utf8(&raw)else{return false};
        let mut fields=std::collections::BTreeMap::new();
        for line in raw.lines().filter(|l|!l.trim().is_empty()){
            let Some((key,value))=line.split_once('=')else{return false};
            if fields.insert(key.trim().to_ascii_lowercase(),value.trim()).is_some(){return false}
        }
        if fields.get("exe").is_none_or(|s|!s.eq_ignore_ascii_case(CONTINUED_EXE)){return false}
    }
    true
}
fn title_root(root:&Path)->PathBuf{root.join("data").join(TITLE_ID)}
fn save_root(root:&Path)->PathBuf{title_root(root).join("saves")}
fn protected_root_matches(save:&Path,known:&Path)->bool{
    if same_path(save,known){return true}
    // An ordinary Windows 8.3 name, SUBST path or other physical alias is
    // not a new unrelated profile. Identity matching is protection only:
    // candidate_for_path remains exact and never admits an alias to writes.
    if !ordinary_here(known,true)||!ordinary_here(save,true){return false}
    crate::vault_core::directory_identity(save).ok().zip(crate::vault_core::directory_identity(known).ok())
        .is_some_and(|(a,b)|a==b)
}
// A missing nested parent is normal absence, not an unsafe root. Probe
// components separately and never traverse an existing reparse point.
fn catalog_present(base:&Path,relative:&str)->bool{
    let mut path=base.to_owned();
    for component in Path::new(relative).components(){
        path.push(component);
        if ordinary_here(&path,true){continue}
        return !is_absent(&path)
    }
    true
}
// Exact vendor defaults, not a drive scan. Other portable and configured
// locations remain unverified; never infer identity from their names.
fn fixed_package_roots()->Vec<(PathBuf,&'static str,&'static str)>{
    #[cfg(windows)]
    {vec![(PathBuf::from(r"C:\Games\TEQUILA\runner"),"tequila-neon-default","TEQUILA · neon-agi (default installation)"),
          (PathBuf::from(r"F:\UserData\tequila-launcher"),"tequila-userdata","Tequila · recompdev (UserData)"),
          (PathBuf::from(r"C:\Games\MERLIN\runner"),"merlin-default","MERLIN · neon-agi")]}
    #[cfg(not(windows))]
    {Vec::new()}
}
fn alternate_roots(bases:&[PathBuf],roaming:Option<&Path>)->Vec<PathBuf>{
    let mut roots=Vec::new();
    for b in bases.iter().take(2){
        for n in [LARP_ROOT,VICTORY_ROOT,CONTINUED_ROOT].into_iter().chain(LOCAL_CATALOG.iter().map(|r|r.path)){
            if catalog_present(b,n){roots.push(b.join(n))}
        }
    }
    if let Some(r)=roaming{
        for n in [RDNA_ROOT,VODKA_ROAMING_ROOT,KOVAK_ROOT].into_iter().chain(ROAMING_CATALOG.iter().map(|r|r.path)){
            if catalog_present(r,n){roots.push(r.join(n))}
        }
    }
    for (root,_,_) in fixed_package_roots(){if ordinary_here(&root,true){roots.push(root)}}
    roots
}
fn recognized_extended(base:&Path,roaming:Option<&Path>,save:&Path)->bool{
    [LARP_ROOT,VICTORY_ROOT,CONTINUED_ROOT].into_iter().chain(LOCAL_CATALOG.iter().map(|r|r.path))
        .any(|n|protected_root_matches(save,&save_root(&base.join(n))))||
        continued_in_place_at(base,roaming,save)||
        roaming.is_some_and(|r|[RDNA_ROOT,VODKA_ROAMING_ROOT,KOVAK_ROOT].into_iter().chain(ROAMING_CATALOG.iter().map(|x|x.path))
            .any(|n|protected_root_matches(save,&save_root(&r.join(n)))))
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
    alternate_roots(bases,roaming).iter().any(|r|present(r))
}
/// Retain the old explicit Vodka watcher only when all additional roots
/// are distinct ordinary trees, never linked/shared/ambiguous. No new
/// runner is inferred to be an actual tracked game host.
pub(crate) fn can_keep_dedicated_watch(base:&Path,save:&Path,exe:&Path,cfg:Option<&Value>,
    bases:&[PathBuf],roaming:Option<&Path>)->bool {
    let current_root=base.join("vodka");
    if MOVES.iter().any(|spec|stale_default(base,cfg,spec))||
        continued_in_place_at(base,roaming,save)||!same_path(save,&save_root(&current_root))||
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
    for root in alternate_roots(bases,roaming){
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
    // A formerly moved data tree must never fall back to generic import if
    // the launcher later moves again or forgets its registration.
    let title_tree=save.file_name().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("saves"))&&
        save.parent().and_then(Path::file_name).and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case(TITLE_ID))&&
        save.parent().and_then(Path::parent).and_then(Path::file_name).and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("data"));
    stats::local_bases().iter().any(|b|recognized_extended(b,roaming.as_deref(),save)||{
        let cfg=config_at(b);MOVES.iter().any(|spec|moved_path(b,cfg.as_ref(),spec).is_some_and(|p|protected_root_matches(save,&save_root(&p))))
    })||(title_tree&&!is_documented_vodka_alias(save))||tequila_player_tree(save)||
        fixed_package_roots().iter().any(|(r,_,_)|protected_root_matches(save,&save_root(r)))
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
    let (id,name)=if legacy{("vodka-legacy","LARP / Vodka (shared legacy data)")}else{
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
    let dedicated=verified.is_some_and(|p|{
        let direct=base.join("vodka");
        let source=base.join("AmericasLauncher/sources/vodka");
        let (kind,root)=if same_path(p,&direct.join("vodka.exe")){(InstallKind::Release,direct)}
            else if same_path(p,&source.join("target/release/vodka.exe")){(InstallKind::Source,source)}
            else{return false};
        !americas_latest::install_folder(cfg,"vodka",kind).blocks_expected(&root)&&
            !americas_latest::conflicting_registration(cfg,"vodka",kind,&root)
    });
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
    candidate_at(root,save_root(root),id,name,family,exe,image,exact)
}
fn candidate_at(root:&Path,save:PathBuf,id:&str,name:&str,family:&str,exe:Option<PathBuf>,
    image:Option<PathBuf>,exact:bool)->Option<Value>{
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
    let empty_profile=ordinary.then(||crate::vault_core::empty_restore_profile(&save).ok()).flatten();
    let clean=empty_profile.is_some();
    let initialized=empty_profile.flatten().is_some();
    let physical=if count==Some(1)&&ordinary{stats::story_inner(&save).unwrap_or(Value::Null)}else{Value::Null};
    let read_only=ordinary&&count==Some(1)&&physical["progress_slot_count"].as_u64().is_some_and(|v|v>0);
    let complete=read_only&&physical["progress_status"]=="valid"&&physical["progress_unreadable_slot_count"]==0;
    // Explicit, populated native source only. The bounded metadata scan
    // verifies four-file container completeness and ordinary identity but
    // does not hash full payloads; the transfer/restore check is separate.
    let native=complete&&crate::vault_core::scan(&save).ok().is_some_and(|rows|
        crate::vault_core::validate_set(rows.keys().map(String::as_str)).ok().flatten()==Some(crate::vault_core::Family::Native));
    let three=complete&&!native&&crate::vault_core::scan_three(&save).ok().is_some_and(|rows|
        crate::vault_core::validate_three_set(rows.keys().map(String::as_str)).ok().flatten()==Some(crate::vault_core::Family::Native));
    let migration=exact&&image.is_some()&&(native||clean);
    let selectable=migration&&(native||initialized);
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
    row["archiveLayout"]=if native{json!("native_four")}else if three{json!("native_three")}else{Value::Null};
    row["archiveEligible"]=json!(native||three);
    Some(row)
}

// Tequila 0.8.2 (recompdev): main is the same saves tree for both renderers.
// Only IDs explicitly registered in the bounded, ordinary profiles.txt are
// considered. Display the ID, never treat a display name as a filesystem path.
fn extra_tequila_players(root:&Path)->Vec<String>{
    let list=title_root(root).join("profiles.txt");
    if !ordinary_here(&list,false){return Vec::new()}
    let Ok(bytes)=stats::checked_read(&list,tequila_latest::MAX_REGISTRY_BYTES) else{return Vec::new()};
    tequila_latest::registered_extra_players(&bytes)
}
fn add_tequila_players(rows:&mut Vec<Value>,root:&Path,id:&str){
    for player in extra_tequila_players(root){
        let save=title_root(root).join("profiles").join(&player).join("saves");
        // ordinary() checks each ancestor, including the registry and player folder.
        if !ordinary_here(&save,true){continue}
        let label=format!("Tequila · {player}");
        if let Some(mut row)=candidate_at(root,save,id,&label,"larp",None,None,false){
            row["runnerPlayerId"]=json!(player);row["rootEvidence"]=json!("tequila_registered_player");
            if row["archiveEligible"]!=true{row["readOnlyEligible"]=json!(false);}
            if !rows.iter().any(|r|r["path"]==row["path"]){rows.push(row)}
        }
    }
}
fn tequila_player_tree(save:&Path)->bool{
    // Match the protected subtree even after a profile is removed/renamed;
    // an unlisted or benchmark folder is never offered or imported manually.
    let mut parts=save.ancestors().filter_map(Path::file_name);
    let list:Vec<_>=parts.by_ref().take(5).collect();
    list.len()==5&&list[0].eq_ignore_ascii_case("saves")&&
        list[2].eq_ignore_ascii_case("profiles")&&list[3].eq_ignore_ascii_case(TITLE_ID)&&
        list[4].eq_ignore_ascii_case("data")
}

fn catalog_row(base:&Path,spec:&CatalogRoot,cfg:Option<&Value>)->Option<Value>{
    if !catalog_present(base,spec.path){return None}
    let root=base.join(spec.path);
    // CNF's original and AMD installs use exact default data folders and
    // bin/larp.exe, just like the already supported community adapter.
    // Other catalog families are not independently proven to be active.
    let verified=match spec.id{
        // Current upstream defaults to LocalAppData/cnf, not CNF-Larp.
        // An explicitly registered legacy folder can still be checked.
        "cnf-original" if matches!(americas_latest::install_folder(cfg,"cnf-original",InstallKind::Managed),
            InstallHint::Folder(p) if same_path(p,&root))=>Some("CnfTag"),
        "cnf-amd"=>Some("CnfAmdTag"),
        _=>None
    };
    let exe=root.join("bin/larp.exe");
    let exact=verified.is_some_and(|tag_key|exact_exe(&exe)&&legacy_cnf_layout(&root)&&managed_install_ok(cfg,spec.id,&root)&&
        default_launch(base,&[spec.id],cfg)&&cfg.is_some_and(|c|
        referenced(c,spec.id)||c.get(tag_key).and_then(Value::as_str).is_some_and(|s|!s.trim().is_empty())));
    let image=exact.then(||title_image(cfg)).flatten();
    let mut row=candidate(&root,spec.id,spec.name,spec.family,exact.then_some(exe),image,exact)?;
    row["rootEvidence"]=json!(tequila_latest::managed_evidence(spec.id,&root,|p|ordinary_here(p,false)).unwrap_or(spec.evidence));
    // A name or clear header alone never makes a public catalog entry
    // archival-ready: demand one complete supported tree. The actual
    // archive transaction will additionally validate manifests and digests.
    if row["archiveEligible"]!=true&&row["migrationEligible"]!=true{row["readOnlyEligible"]=json!(false);}
    Some(row)
}
/// Bounded enumeration of the new fixed roots. No launch, config changes,
/// writing, or recursive search. Unknown family roots remain read-only.
fn fixed_package_row(root:&Path,id:&str,name:&str)->Option<Value>{
    // Package identity is only an installation marker, never title proof.
    // Merlin's runner/bench/golden/... is shipped sample data, never saves.
    let marker=match id {"tequila-neon-default"=>Some("bin/tequila.exe"),
        "merlin-default"=>Some("bin/merlin.exe"),"tequila-userdata"=>None,_=>return None};
    if !ordinary_here(root,true)||marker.is_some_and(|p|!exact_exe(&root.join(p))){return None}
    let mut row=candidate(root,id,name,"larp",None,None,false)?;
    row["rootEvidence"]=json!("launcher_default");
    if row["archiveEligible"]!=true{row["readOnlyEligible"]=json!(false);}
    Some(row)
}
pub(crate) fn extended_at(bases:&[PathBuf],roaming:Option<&Path>)->Vec<Value>{
    let mut out=Vec::new();
    for base in bases.iter().take(2){
        if !ordinary_here(base,true){continue}
        let cfg=config_at(base);
        let doc=cfg.as_ref();
        // The v2 Native tree and old migration source are separate. A
        // registered secondary player can exist without a populated main slot.
        for spec in [&tequila_latest::NATIVE,&tequila_latest::LEGACY]{
            let root=base.join(spec.relative);
            if ordinary_here(&root,true){add_tequila_players(&mut out,&root,spec.id)}
        }
        for spec in LOCAL_CATALOG{if let Some(row)=catalog_row(base,spec,doc){out.push(row)}}
        for spec in &MOVES {
            let Some(root)=moved_path(base,doc,spec) else {continue};
            if !ordinary_here(&root,true)||!spec.binaries.iter().any(|n|exact_exe(&root.join(n))){continue}
            if let Some(mut row)=candidate(&root,spec.id,spec.label,spec.family,None,None,false){
                row["rootEvidence"]=json!("launcher_relocated");
                if row["archiveEligible"]!=true{row["readOnlyEligible"]=json!(false);}
                restrict_row(&mut row,"relocated_archive_only");out.push(row);
            }
        }
        let launch=default_launch(base,&["cnf-community"],doc);
        let larp=base.join(LARP_ROOT);
        let larp_exe=larp.join("bin/larp.exe");
        let executable=exact_exe(&larp_exe);
        let exact=executable&&legacy_cnf_layout(&larp)&&launch&&managed_install_ok(doc,"cnf-community",&larp)&&doc.is_some_and(|c|
            c.get("CnfCommunityTag").and_then(Value::as_str).is_some_and(|s|!s.is_empty())||
             referenced(c,"cnf-community"));
        if let Some(row)=candidate(&larp,"larpcity-community","LarpCity Community","larp",
            executable.then_some(larp_exe),exact.then(||title_image(doc)).flatten(),exact){out.push(row)}
        // New dedicated AmericasLauncher install. Author's standalone
        // configuration can independently corroborate this same native root.
        let continued=base.join(CONTINUED_ROOT);
        let host=continued.join(CONTINUED_EXE);
        let executable=exact_exe(&host);
        let americas=if executable&&continued_markers_default(&continued)&&
            managed_install_ok(doc,CONTINUED_ROOT,&continued)&&default_launch_with_data(base,&[CONTINUED_ROOT],doc,Some(&continued.join("data")))&&
            doc.is_some_and(|c|referenced(c,CONTINUED_ROOT)){title_image(doc)}else{None};
        let mut proofs=StandaloneProofs::gather(base,&continued_host_roots(base,&continued,roaming),&continued,roaming);
        if let Some(image)=americas{
            if !proofs.matches.iter().any(|(h,i)|same_path(h,&host)&&same_path(i,&image)){proofs.matches.push((host.clone(),image))}
        }
        let (bound_host,image,issue)=proofs.finish();let exact=image.is_some();
        if let Some(mut row)=candidate(&continued,CONTINUED_ROOT,"Vodka Continued","vodka",
            bound_host.or_else(||executable.then_some(host)),image,exact){explain_unverified(&mut row,issue);out.push(row)}
        // An in-place standalone upgrade retains the old root. Never list
        // the same saves tree as a second original Vodka destination.
        let old=base.join("vodka");
        if continued_in_place_at(base,roaming,&save_root(&old)){
            let (host,image,issue)=StandaloneProofs::gather(base,&continued_host_roots(base,&old,roaming),&old,roaming).finish();
            let exact=image.is_some();
            if let Some(mut row)=candidate(&old,"vodka-continued-in-place","Vodka Continued (existing data)","vodka",
                host,image,exact){explain_unverified(&mut row,issue);out.push(row)}
        }
        // This directory is used by multiple VIctory forks including Suspect.
        // We may validate a save header, but cannot select one executable by
        // basename or infer which fork owns a shared data root.
        let victory=base.join(VICTORY_ROOT);
        if let Some(row)=candidate(&victory,"victory-family","VIctory / Suspect / SandBar / Foxhound (shared data)","victory",
            None,None,false){out.push(row)}
        // RDNA data root is Roaming AppData, not a legacy Vodka LARP folder.
        if let Some(roaming)=roaming.filter(|r|ordinary_here(r,true)){
            // Secondary players can exist without a populated main save folder.
            add_tequila_players(&mut out,&roaming.join("app.tequila.launcher"),"tequila-recompdev");
            for spec in ROAMING_CATALOG{if let Some(row)=catalog_row(roaming,spec,None){
                // Roaming catalog roots do not depend on the presence of a
                // particular Americas launcher base; dedupe without promotion.
                if !out.iter().any(|r|r["path"]==row["path"]){out.push(row)}
            }}
            // Standalone default roaming data location. The exact explicit
            // configured core is considered, never guessed or discovered
            // by searching arbitrary folders.
            let root=roaming.join(VODKA_ROAMING_ROOT);
            let (host,image,issue)=StandaloneProofs::gather(base,&continued_host_roots(base,&root,Some(roaming)),&root,Some(roaming)).finish();
            let exact=image.is_some();
            if let Some(mut row)=candidate(&root,"vodka-continued-roaming","Vodka / Continued (roaming data)","vodka",host,image,exact){
                explain_unverified(&mut row,issue);push_roaming(&mut out,row)
            }
            // AmericasLauncher documents Kovak's separate roaming data.
            // No installed/configured executable identity or real format
            // equivalence is proven, so recognize the family for read-only
            // inspection / normal local archival backup only.
            let kovak=roaming.join(KOVAK_ROOT);
            if let Some(row)=candidate(&kovak,"kovak-family","Project Kovak (shared data)","kovak",None,None,false){push_roaming(&mut out,row)}
            let rdna=roaming.join(RDNA_ROOT);
            let host=base.join("AmericasLauncher/sources/vodka-rdna/target/release/vodka.exe");
            let executable=exact_exe(&host);
            let exact=executable&&default_launch(base,&["vodka-rdna"],doc)&&doc.is_some_and(|c|
                referenced(c,"vodka-rdna"));
            if let Some(row)=candidate(&rdna,"vodka-rdna","Vodka-RDNA","vodka",
                executable.then_some(host),exact.then(||title_image(doc)).flatten(),exact){
                push_roaming(&mut out,row)
            }
        }
    }
    for (root,id,name) in fixed_package_roots(){
        // Do not probe a missing drive or descend a linked installation.
        if !ordinary_here(&root,true){continue}
        if id=="tequila-userdata"{add_tequila_players(&mut out,&root,id)}
        if let Some(row)=fixed_package_row(&root,id,name){
            if !out.iter().any(|r|r["path"]==row["path"]){out.push(row)}
        }
    }
    out
}

fn push_roaming(rows:&mut Vec<Value>,row:Value){
    // Multiple registered launcher roots for the same roaming data folder
    // are ambiguous rather than silently accepting either executable.
    if let Some(previous)=rows.iter_mut().find(|r|r["path"].as_str().zip(row["path"].as_str())
        .is_some_and(|(a,b)|same_path(Path::new(a),Path::new(b)))){
        previous["ambiguous"]=json!(true);
        previous["migrationEligible"]=json!(false);
        previous["autoEligible"]=json!(false);
        previous["executablePath"]=Value::Null;
        previous["executableVerified"]=json!(false);
        previous["titleImage"]=Value::Null;
        previous["reason"]=json!("multiple_launcher_roots");
    }else{rows.push(row)}
}
pub fn candidates()->Vec<Value> {
    stats::discovery()["candidates"].as_array().cloned().unwrap_or_default()
}
// A manually selected data root can be outside the default catalog. Do not
// search disks or trust the names alone; only the declared standalone config
// and exact ordinary core/launcher pair can independently identify this root.
pub(crate) fn selected_candidate_at(save:&Path,rows:&[Value],bases:&[PathBuf],roaming:Option<&Path>)->Option<Value>{
    if !stats::local_volume(save){return None}
    let path_of=|row:&Value|row["path"].as_str().map(PathBuf::from);
    let known=rows.iter().find(|r|path_of(r).is_some_and(|p|same_path(&p,save)));
    if let Some(row)=known{
        if row["runnerId"]!="vodka-continued-moved"||row["reason"]!="relocated_archive_only"{
            return Some(row.clone())
        }
    }
    let previous=known.cloned();
    // Only the exact title tree; a textual alias of an already-discovered
    // different folder must not acquire independent write permissions.
    if rows.iter().any(|r|path_of(r).is_some_and(|p|!same_path(&p,save)&&protected_root_matches(&p,save))){
        return previous
    }
    if bases.is_empty(){return previous}
    let Some(root)=save.parent().and_then(Path::parent).and_then(Path::parent)else{return previous};
    if !same_path(save,&save_root(root))||!ordinary_here(save,true){return previous}
    if known.is_none()&&(bases.iter().any(|b|recognized_extended(b,roaming,save)||
       ["vodka","larp"].iter().any(|id|protected_root_matches(save,&save_root(&b.join(id)))))||
       fixed_package_roots().iter().any(|(r,_,_)|protected_root_matches(save,&save_root(r)))){
        return previous
    }
    // A competing registration, a shared/linked tree or an ambiguous launch
    // configuration is not resolved solely by the standalone executable.
    let mut moved=0usize;
    for base in bases.iter().take(2){
        if !is_absent(&base.join("AmericasLauncher"))&&!shared_saves_clear(base){return previous}
        let doc=config_at(base);
        // A custom runner may claim the same root even if VODKA has no
        // registration of its own. Never promote that standalone folder.
        if americas_latest::conflicting_registration(doc.as_ref(),CONTINUED_ROOT,InstallKind::Managed,root){return previous}
        for spec in &MOVES{
            if moved_path(base,doc.as_ref(),spec).is_some_and(|p|protected_root_matches(save,&save_root(&p))){
                moved+=1;
                if spec.id!="vodka-continued-moved"||moved>1||
                   !default_launch_with_data(base,&[CONTINUED_ROOT],doc.as_ref(),Some(&root.join("data"))){
                    return previous
                }
            }
        }
    }
    if known.is_some()!=(moved==1){return previous}
    // Probe at most the selected installation and one exact explicit roaming
    // binding. Existing malformed/portable config takes priority and refuses.
    let mut hosts=vec![root.to_path_buf()];
    if let Some(core)=configured_roaming_core(root,roaming){add_configured_hosts(&mut hosts,&core)}
    let (Some(host),Some(image),_)=StandaloneProofs::gather(&bases[0],&hosts,root,roaming).finish() else{return previous};
    let mut candidate=candidate(root,"vodka-continued-explicit","Vodka Continued (explicit standalone data)","vodka",
        Some(host),Some(image),true)?;
    candidate["rootEvidence"]=json!("standalone_explicit");
    // All existing profile, ordinary-file and native-layout checks come from
    // candidate(). No setup directory is created, no implicit auto-watcher.
    Some(candidate)
}
// Informational only: failing discovery never produces an operational
// candidate. Explain a manually selected standalone record when an actual
// launcher and a config/marker exist, not merely from a folder name.
pub(crate) fn explicit_standalone_issue_at(save:&Path,bases:&[PathBuf],roaming:Option<&Path>)->Option<&'static str>{
    let base=bases.first()?;
    let root=save.parent()?.parent()?.parent()?;
    if !ordinary_here(save,true)||!same_path(save,&save_root(root)){return None}
    let mut hosts=vec![root.to_owned()];
    if let Some(core)=configured_roaming_core(root,roaming){add_configured_hosts(&mut hosts,&core)}
    hosts.retain(|host|exact_exe(&host.join(CONTINUED_LAUNCHER))&&(
        !is_absent(&host.join("launcher-config.json"))||!is_absent(&host.join("vodka-portable.txt"))||
        fallback_config_file(roaming,legacy_config_directory).ok().is_some_and(|p|ordinary_here(&p,false))));
    if hosts.is_empty(){return None}
    StandaloneProofs::gather(base,&hosts,root,roaming).finish().2
}
pub fn candidates_for_selection(save:&Path)->Vec<Value>{
    let mut rows=candidates();
    if let Some(row)=selected_candidate_at(save,&rows,&stats::local_bases(),stats::roaming_data().as_deref()){
        if let Some(index)=rows.iter().position(|v|v["path"].as_str().is_some_and(|p|same_path(Path::new(p),save))){
            rows[index]=row
        }else{rows.push(row)}
    }
    rows
}
pub fn candidate_for_path(save:&Path)->Option<Value>{
    if !stats::local_volume(save){return None}
    selected_candidate_at(save,&candidates(),&stats::local_bases(),stats::roaming_data().as_deref())
}

#[cfg(test)]
mod package_catalog_tests {
    use super::*;
    #[test]fn merlin_requires_marker_and_actual_player_data_not_bench(){
        let t=tempfile::tempdir().unwrap();
        let root=t.path().join("MERLIN/runner");
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("bench/golden/default/7952987A/saves")).unwrap();
        fs::write(root.join("bin/merlin.exe"),b"synthetic").unwrap();
        assert!(fixed_package_row(&root,"merlin-default","MERLIN").is_none());
        let save=save_root(&root);fs::create_dir_all(&save).unwrap();
        let r=fixed_package_row(&root,"merlin-default","MERLIN").unwrap();
        assert_eq!(r["path"],json!(save));assert_eq!(r["migrationEligible"],false);
        fs::remove_file(root.join("bin/merlin.exe")).unwrap();
        assert!(fixed_package_row(&root,"merlin-default","MERLIN").is_none());
    }
}
