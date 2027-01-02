//! Bounded, read-only local statistics. No gameplay decoding or save modification.
//! Format facts: AmericasLauncher SaveScanner.cs, commit 8f0b86254ea437358bc73dffefce06267f11ad2c.
//! Only known clear SARC/ASAV headers, launcher metadata, selected photos and
//! explicitly selected plain JSON reports are read. Unsupported metrics stay null.
use base64::{Engine as _, engine::general_purpose::STANDARD};
use chrono::{DateTime,Datelike,SecondsFormat,TimeDelta,Utc};
use regex::Regex;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::Deserializer;
use serde_json::{Map,Number,Value,json};
use std::collections::{BTreeMap,HashSet};
#[cfg(test)] use std::collections::BTreeSet;
use std::fmt;
use std::fs::{self,File,Metadata,OpenOptions};
use std::io::{self,Read};
use std::path::{Component,Path,PathBuf};
use std::sync::LazyLock;

#[derive(Debug,thiserror::Error)]
#[error("{0}")]
pub struct StatsError(&'static str);
type R<T>=Result<T,StatsError>;
const FILE_ERR:&str="The selected local metadata file is missing, linked, inaccessible or changed while reading.";
const JSON_ERR:&str="The selected file is not a supported plain JSON document.";
fn bad<T>(s:&'static str)->R<T>{Err(StatsError(s))}
impl From<io::Error> for StatsError {fn from(_:io::Error)->Self{Self(FILE_ERR)}}

const INDEX_LIMIT:usize=2*1024*1024;
const CONFIG_LIMIT:usize=256*1024;
const MAX_ENTRIES:usize=3000;
const MAX_HISTORY:usize=32;
const MAX_SLOTS:usize=128;
const MAX_VISITS:usize=4096;
const HEADER_SIZE:usize=296;
const MAX_SAFE_INT:u64=(1u64<<53)-1;
const SARC_SOURCE:&str="Local SARC 296-byte save header";
static TITLE_ID:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^[0-9a-f]{8}$").unwrap());
static PROFILE:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^[0-9a-f]{16}$").unwrap());
static GUID:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$").unwrap());
static GROUP:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^SARC[0-9]{4}~[0-9a-f]{16}$").unwrap());
static VERSION:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^v[1-9][0-9]{0,8}$").unwrap());
static BACKUP_NAME:LazyLock<Regex>=LazyLock::new(||Regex::new(r"(?i-u)^backup-[0-9]{8}-[0-9]{6}(?:[-_][0-9A-Za-z_-]{1,32})?\.zip$").unwrap());
static UTC_PATTERN:LazyLock<Regex>=LazyLock::new(||Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,7})?(?:Z|[+-][0-9]{2}:[0-9]{2})$").unwrap());
static UNSAFE_TITLE:LazyLock<Regex>=LazyLock::new(||Regex::new(r"[\p{C}<>/\\]").unwrap());
static NON_PRINTING:LazyLock<Regex>=LazyLock::new(||Regex::new(r"[\p{C}\p{Zl}\p{Zp}]").unwrap());

fn local_abs(path:&Path)->bool{
    if !path.is_absolute()||path.as_os_str().len()>4096{return false}
    #[cfg(windows)]
    {
        use std::path::Prefix;
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_))){return false}
    }
    if path.to_string_lossy().starts_with("//")||path.to_string_lossy().starts_with("\\\\"){return false}
    for c in path.components(){
        match c{
            Component::ParentDir|Component::CurDir=>return false,
            Component::Normal(n)=>{
                let Some(s)=n.to_str() else{return false};
                if s.contains('\0'){return false}
                #[cfg(windows)]
                if s.contains(':')||s.ends_with('.')||s.ends_with(' '){return false}
            },
            _=>{}
        }
    }
    true
}
#[cfg(windows)]
pub(crate) fn local_volume(path:&Path)->bool{
    use std::path::Prefix;
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    if !local_abs(path){return false}
    let Some(Component::Prefix(prefix))=path.components().next() else{return false};
    let Prefix::Disk(letter)=prefix.kind() else{return false};
    let root=[u16::from(letter),b':' as u16,b'\\' as u16,0];
    // Win32 GetDriveTypeW: fixed (3), removable (2), RAM disk (6).
    // Reject mapped remote (4), unknown/no root (0/1) and optical drives.
    // SAFETY: NUL terminated drive-root WCHAR buffer.
    matches!(unsafe{GetDriveTypeW(root.as_ptr())},2|3|6)
}
#[cfg(not(windows))]
pub(crate) fn local_volume(path:&Path)->bool{local_abs(path)}
fn ordinary_meta(m:&Metadata)->bool{
    if m.file_type().is_symlink(){return false}
    #[cfg(windows)] {use std::os::windows::fs::MetadataExt; if m.file_attributes()&(0x400|0x1000|0x40000|0x400000)!=0{return false}}
    true
}
/// Refuse every linked/reparse/non-ordinary ancestor before any file open.
pub(crate) fn ordinary(path:&Path,directory:bool)->R<Metadata>{
    if !local_abs(path){return bad(FILE_ERR)}
    let chain:Vec<_>=path.ancestors().collect();
    for p in chain.iter().rev(){
        let m=fs::symlink_metadata(p)?;
        if !ordinary_meta(&m){return bad(FILE_ERR)}
        let leaf=*p==path;
        if !leaf||directory{
            if !m.is_dir(){return bad(FILE_ERR)}
        }else if !m.is_file(){return bad(FILE_ERR)}
        if leaf{return Ok(m)}
    }
    bad(FILE_ERR)
}
#[derive(Clone,Debug,Eq,PartialEq)]
struct Stamp{
    size:u64, identity:(u64,u64), modified:(i64,i64), changed:(i64,i64),
}
#[cfg(unix)]
fn stamp(file:&File)->R<Stamp>{
    use std::os::unix::fs::MetadataExt;
    let m=file.metadata()?;
    if !ordinary_meta(&m)||!m.is_file()||m.nlink()!=1{return bad(FILE_ERR)}
    Ok(Stamp{size:m.len(),identity:(m.dev(),m.ino()),modified:(m.mtime(),m.mtime_nsec()),changed:(m.ctime(),m.ctime_nsec())})
}
#[cfg(windows)]
fn stamp(file:&File)->R<Stamp>{
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle,
        FILE_BASIC_INFO,GetFileInformationByHandleEx,FileBasicInfo};
    let m=file.metadata()?;
    if !ordinary_meta(&m)||!m.is_file(){return bad(FILE_ERR)}
    let mut info=std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    // SAFETY: valid owning read-only file handle; API writes a fixed struct.
    if unsafe{GetFileInformationByHandle(file.as_raw_handle() as _,info.as_mut_ptr())}==0{return bad(FILE_ERR)}
    let h=unsafe{info.assume_init()};
    if h.nNumberOfLinks!=1||h.dwFileAttributes&0x400!=0{return bad(FILE_ERR)}
    let join=|hi:u32,lo:u32|((hi as u64)<<32)|(lo as u64);
    let id=join(h.nFileIndexHigh,h.nFileIndexLow);
    let size=join(h.nFileSizeHigh,h.nFileSizeLow);
    if id==0||size!=m.len(){return bad(FILE_ERR)}
    // Creation time is not change time: in-place modifications followed by
    // restoring mtime must invalidate the cache. Read native ChangeTime.
    let mut basic=std::mem::MaybeUninit::<FILE_BASIC_INFO>::zeroed();
    // SAFETY: valid owning read-only file handle; exact writable struct.
    if unsafe{GetFileInformationByHandleEx(file.as_raw_handle() as _,FileBasicInfo,basic.as_mut_ptr().cast(),
        std::mem::size_of::<FILE_BASIC_INFO>() as u32)}==0{return bad(FILE_ERR)}
    let basic=unsafe{basic.assume_init()};
    if basic.FileAttributes&0x400!=0||basic.LastWriteTime!=join(h.ftLastWriteTime.dwHighDateTime,h.ftLastWriteTime.dwLowDateTime) as i64{return bad(FILE_ERR)}
    Ok(Stamp{size,identity:(h.dwVolumeSerialNumber as u64,id),
        modified:(basic.LastWriteTime,0),changed:(basic.ChangeTime,0)})
}
#[cfg(not(any(unix,windows)))]
fn stamp(_: &File)->R<Stamp>{bad(FILE_ERR)}

fn open_read(path:&Path)->R<File>{
    let mut options=OpenOptions::new();options.read(true);
    #[cfg(unix)] {use std::os::unix::fs::OpenOptionsExt; options.custom_flags(libc::O_NOFOLLOW|libc::O_NONBLOCK);}
    #[cfg(windows)] {use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: never follow a replaced leaf.
        options.custom_flags(0x00200000);}
    Ok(options.open(path)?)
}
fn same_path_meta(a:&Metadata,b:&Metadata)->bool{
    if a.len()!=b.len()||a.modified().ok()!=b.modified().ok(){return false}
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(),a.ino(),a.ctime(),a.ctime_nsec(),a.nlink())!=(b.dev(),b.ino(),b.ctime(),b.ctime_nsec(),b.nlink()){return false}
    }
    true
}
pub(crate) fn checked_read(path:&Path,limit:usize)->R<Vec<u8>>{
    let before=ordinary(path,false)?;
    if before.len()>limit as u64{return bad(FILE_ERR)}
    let mut f=open_read(path)?;
    let opened=f.metadata()?;
    let initial=stamp(&f)?;
    if initial.size>limit as u64||!same_path_meta(&before,&opened){return bad(FILE_ERR)}
    // Reopen the ordinary leaf to bind pathname to the original descriptor.
    // On Windows compare Win32 file ID and handle times, not lossy CRT ctime.
    ordinary(path,false)?;
    if stamp(&open_read(path)?)?!=initial{return bad(FILE_ERR)}
    let mut raw=Vec::with_capacity(initial.size as usize);
    (&mut f).take(limit as u64+1).read_to_end(&mut raw)?;
    if raw.len()>limit||raw.len() as u64!=initial.size||stamp(&f)?!=initial{return bad(FILE_ERR)}
    let after=ordinary(path,false)?;
    if !same_path_meta(&before,&after)||stamp(&open_read(path)?)?!=initial{return bad(FILE_ERR)}
    Ok(raw)
}

// serde_json::Value alone silently accepts duplicate object keys. Preserve no
// ambiguous input: parse with a custom visitor and reject duplicates.
struct Unique(Value);
impl<'de> serde::Deserialize<'de> for Unique {
    fn deserialize<D:Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value=Unique;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("bounded unique-key JSON")}
            fn visit_bool<E:de::Error>(self,v:bool)->Result<Unique,E>{Ok(Unique(Value::Bool(v)))}
            fn visit_i64<E:de::Error>(self,v:i64)->Result<Unique,E>{Ok(Unique(json!(v)))}
            fn visit_u64<E:de::Error>(self,v:u64)->Result<Unique,E>{Ok(Unique(json!(v)))}
            fn visit_f64<E:de::Error>(self,v:f64)->Result<Unique,E>{Number::from_f64(v).map(|n|Unique(Value::Number(n))).ok_or_else(||E::custom("Non-finite number"))}
            fn visit_str<E:de::Error>(self,v:&str)->Result<Unique,E>{Ok(Unique(Value::String(v.into())))}
            fn visit_string<E:de::Error>(self,v:String)->Result<Unique,E>{Ok(Unique(Value::String(v)))}
            fn visit_none<E:de::Error>(self)->Result<Unique,E>{Ok(Unique(Value::Null))}
            fn visit_unit<E:de::Error>(self)->Result<Unique,E>{Ok(Unique(Value::Null))}
            fn visit_seq<A:SeqAccess<'de>>(self,mut seq:A)->Result<Unique,A::Error>{
                let mut out=Vec::new();
                while let Some(Unique(v))=seq.next_element::<Unique>()?{
                    if out.len()>=200_000{return Err(de::Error::custom("Oversized array"))}
                    out.push(v)
                }
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A:MapAccess<'de>>(self,mut map:A)->Result<Unique,A::Error>{
                let mut out=Map::new();
                while let Some((k,Unique(v)))=map.next_entry::<String,Unique>()?{
                    if out.len()>=100_000{return Err(de::Error::custom("Oversized object"))}
                    if out.insert(k,v).is_some(){return Err(de::Error::custom("Duplicate JSON field"))}
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}
/// Reject excessive numeric token lengths before allocating parsed JSON and
/// cap depth early; serde performs full syntax/finite-number validation.
fn lexical_bounds(raw:&[u8])->R<()>{
    let mut i=0;let mut in_string=false;let mut depth=0usize;
    while i<raw.len(){
        let b=raw[i];
        if in_string{
            if b==b'\\'{i=i.saturating_add(2);continue}
            if b==b'"'{in_string=false}
        }else if b==b'"'{in_string=true}
        else if b==b'['||b==b'{'{depth+=1;if depth>65{return bad(JSON_ERR)}}
        else if b==b']'||b==b'}'{depth=depth.saturating_sub(1)}
        else if b==b'-'||b.is_ascii_digit(){
            let start=i;
            let mut decimal=false;
            while i<raw.len()&&matches!(raw[i],b'0'..=b'9'|b'-'|b'+'|b'.'|b'e'|b'E'){
                decimal|=matches!(raw[i],b'.'|b'e'|b'E');i+=1
            }
            if i-start>if decimal{96}else{24}{return bad(JSON_ERR)}
            continue
        }
        i+=1
    }
    Ok(())
}
fn bound(root:&Value)->R<()>{
    let mut todo=vec![(root,0usize)];let mut visited=0usize;
    while let Some((v,d))=todo.pop(){
        visited+=1;if visited>1_000_000||d>64{return bad(JSON_ERR)}
        match v{
            Value::Array(a)=>{if a.len()>200_000{return bad(JSON_ERR)}todo.extend(a.iter().map(|x|(x,d+1)));},
            Value::Object(m)=>{if m.len()>100_000{return bad(JSON_ERR)}todo.extend(m.values().map(|x|(x,d+1)));},
            _=>{}
        }
    }
    Ok(())
}
fn json_bytes(raw:&[u8])->R<Value>{
    let raw=raw.strip_prefix(&[0xEF,0xBB,0xBF]).unwrap_or(raw);
    lexical_bounds(raw)?;
    let Unique(v)=serde_json::from_slice::<Unique>(raw).map_err(|_|StatsError(JSON_ERR))?;
    bound(&v)?;Ok(v)
}
pub(crate) fn json_file(path:&Path,limit:usize)->Option<Value>{json_bytes(&checked_read(path,limit).ok()?).ok()}
// Only VODKA's launcher config permits multiple leading UTF-8 byte-order
// marks (Config::parse_saved). Preserve ordinary-file checks, the byte cap
// and strict duplicate-key/depth checks. Other JSON formats stay unchanged.
pub(crate) fn vodka_config_file(path:&Path)->Option<Value>{
    let bytes=checked_read(path,CONFIG_LIMIT).ok()?;
    let mut raw=bytes.as_slice();
    while let Some(rest)=raw.strip_prefix(&[0xEF,0xBB,0xBF]){raw=rest}
    json_bytes(raw).ok()
}


const PUBLIC_GAME_ID:&str="7952987A";
const KNOWN_RUNNER:&str="vodka.exe";
// Public upstream launcher documentation at 8f0b86254ea437358bc73dffefce06267f11ad2c:
// docs/known-issues.md identifies the title ID and legacy larp/data root;
// Data/runners.json identifies Vodka's host executable as vodka.exe.
// Current launcher versions migrated the default data root from larp to vodka.
// Never scan arbitrary drives or follow config path references to new roots.
fn documented_root(base:&Path,runner:&str)->PathBuf{
    base.join(runner).join("data").join(PUBLIC_GAME_ID).join("saves")
}
fn supported_runner_dir(name:&str)->bool{name.eq_ignore_ascii_case("vodka")||name.eq_ignore_ascii_case("larp")}
#[cfg(any(windows,test))]
fn installed_root(registered:Option<PathBuf>,profile:Option<PathBuf>)->Option<PathBuf>{
    [registered,profile.filter(|p|local_abs(p)).map(|p|p.join("AppData").join("Local"))]
        .into_iter().flatten().find(|p|ordinary(&p.join("AmericasLauncher").join("save-backups").join("index.json"),false).is_ok())
}
#[cfg(windows)]
pub(crate) fn local_bases()->Vec<PathBuf>{
    use std::{ffi::c_void,os::windows::ffi::OsStringExt};
    #[link(name="shell32")]
    unsafe extern "system"{
        fn SHGetFolderPathW(hwnd:*mut c_void,csidl:i32,token:*mut c_void,flags:u32,path:*mut u16)->i32;
    }
    fn folder(csidl:i32)->Option<PathBuf>{
        let mut buf=vec![0u16;32768];
        // SAFETY: CSIDL_LOCAL_APPDATA/PROFILE, null owner and token, writable wchar buffer.
        if unsafe{SHGetFolderPathW(std::ptr::null_mut(),csidl,std::ptr::null_mut(),0,buf.as_mut_ptr())}!=0{return None}
        let n=buf.iter().position(|v|*v==0)?;
        if n==0{return None}
        Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..n])))
    }
    let candidates=[folder(0x001c),folder(0x0028).map(|p|p.join("AppData").join("Local"))];
    let mut out=Vec::<PathBuf>::new();
    for p in candidates.into_iter().flatten(){
        if local_volume(&p)&&ordinary(&p,true).is_ok()&&!out.iter().any(|q|same_path(&p,q)){out.push(p)}
    }
    out
}
#[cfg(not(windows))]
pub(crate) fn local_bases()->Vec<PathBuf>{vec![]}
#[cfg(windows)]
pub(crate) fn roaming_data()->Option<PathBuf>{
    use std::{ffi::c_void,os::windows::ffi::OsStringExt};
    #[link(name="shell32")]
    unsafe extern "system"{
        fn SHGetFolderPathW(hwnd:*mut c_void,csidl:i32,token:*mut c_void,flags:u32,path:*mut u16)->i32;
    }
    let mut buf=vec![0u16;32768];
    // SAFETY: CSIDL_APPDATA, null owner and token, writable wchar buffer.
    if unsafe{SHGetFolderPathW(std::ptr::null_mut(),0x001a,std::ptr::null_mut(),0,buf.as_mut_ptr())}!=0{return None}
    let n=buf.iter().position(|v|*v==0)?;
    if n==0{return None}
    let path=PathBuf::from(std::ffi::OsString::from_wide(&buf[..n]));
    (local_volume(&path)&&ordinary(&path,true).is_ok()).then_some(path)
}
#[cfg(not(windows))]
pub(crate) fn roaming_data()->Option<PathBuf>{None}
/// Identity-only verification: whole-file hashing is an explicit preflight task.
pub(crate) fn ordinary_file_identity(path:&Path)->bool { deep_stamp(path).is_ok() }

/// Configuration default: prefer the known Local AppData base with launcher
/// presence (registered location then profile fallback), otherwise the
/// registered ordinary directory. Detection never writes to the filesystem.
pub(crate) fn local_data()->Option<PathBuf>{
    let bases=local_bases();
    bases.iter().find(|p|ordinary(&p.join("AmericasLauncher/save-backups/index.json"),false).is_ok()
        ||["vodka","larp"].iter().any(|r|ordinary(&documented_root(p,r),true).is_ok()))
        .cloned().or_else(||bases.into_iter().next())
}

fn component_eq(a:Component<'_>,b:Component<'_>)->bool{
    #[cfg(windows)]{a.as_os_str().to_string_lossy().eq_ignore_ascii_case(&b.as_os_str().to_string_lossy())}
    #[cfg(not(windows))]{a==b}
}
pub(crate) fn same_path(a:&Path,b:&Path)->bool{
    let aa:Vec<_>=a.components().collect();let bb:Vec<_>=b.components().collect();
    aa.len()==bb.len()&&aa.iter().zip(bb.iter()).all(|(a,b)|component_eq(*a,*b))
}
fn candidate(raw:&Path,base:&Path)->Option<PathBuf>{
    if !local_abs(raw)||!local_abs(base){return None}
    let a:Vec<_>=raw.components().collect();let b:Vec<_>=base.components().collect();
    if a.len()!=b.len()+4||!a.iter().zip(b.iter()).all(|(x,y)|component_eq(*x,*y)){return None}
    let rel:&[Component<'_>]=&a[b.len()..];
    let rel:Vec<_>=rel.iter().map(|c|c.as_os_str().to_str()).collect::<Option<_>>()?;
    if !supported_runner_dir(rel[0])||!rel[1].eq_ignore_ascii_case("data")||!TITLE_ID.is_match(rel[2])||!rel[3].eq_ignore_ascii_case("saves"){return None}
    Some(raw.to_path_buf())
}
fn records(base:&Path)->Vec<(PathBuf,Value)>{
    let Some(Value::Array(rows))=json_file(&base.join("AmericasLauncher").join("save-backups").join("index.json"),INDEX_LIMIT) else{return vec![]};
    if rows.len()>MAX_ENTRIES{return vec![]}
    rows.into_iter().filter_map(|row|{
        if row.get("Source")?.as_str()? !="Vodka"{return None}
        let target=candidate(Path::new(row.get("SourcePath")?.as_str()?),base)?;
        Some((target,row))
    }).collect()
}
fn unique_paths(rows:&[(PathBuf,Value)])->Vec<PathBuf>{
    let mut out=Vec::new();let mut seen=HashSet::new();
    for (p,_) in rows{
        let key=p.components().map(|c|c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
        #[cfg(windows)] let key=key.to_ascii_lowercase();
        if seen.insert(key){out.push(p.clone())}
    }
    out
}

fn compatible_base(save_dir:&Path)->Option<PathBuf>{
    local_bases().into_iter().find(|base|public_title_root(save_dir)&&candidate(save_dir,base).is_some()&&ordinary(save_dir,true).is_ok())
}
fn public_title_root(path:&Path)->bool{
    path.parent().and_then(Path::file_name).and_then(|n|n.to_str())
        .is_some_and(|s|s.eq_ignore_ascii_case(PUBLIC_GAME_ID))
}
fn legacy_root(path:&Path)->bool{
    path.parent().and_then(Path::parent).and_then(Path::parent)
        .and_then(Path::file_name).and_then(|n|n.to_str())
        .is_some_and(|s|s.eq_ignore_ascii_case("larp"))
}
pub(crate) fn profile_count(root:&Path)->Option<usize>{
    let mut visits=0usize;
    let profiles=matched(root,&PROFILE,&mut visits).ok()?;
    // A linked matching profile is an ambiguity, never a reason to follow
    // or silently omit it and declare the remaining profile unique.
    if profiles.iter().any(|p|ordinary(p,true).is_err()){return None}
    Some(profiles.len())
}
fn historic_runner(config:Option<&Value>)->bool{
    config.and_then(|c|c.get("PlayTime")).and_then(|p|p.get("vodka"))
        .and_then(|r|r.get("Seconds")).and_then(Value::as_u64).is_some_and(|v|v>0&&v<=MAX_SAFE_INT)
}
fn selected_vodka(config:Option<&Value>)->Option<&'static str>{
    match config.and_then(|c|c.get("SelectedRunnerId")).and_then(Value::as_str){
        Some("vodka")=>Some("vodka"),Some("vodka-rdna")=>Some("vodka-rdna"),_=>None
    }
}
/// Launcher v3.5.4 moved installed Vodka releases to Local AppData/vodka
/// (release notes, tag v3.5.4 / 62d30ac; InstallFinder tests recognize
/// both a direct release executable and an older compiled checkout).
/// A UI-selected runner is not proof of the game actually used. Corroborate
/// the public save root with source index/history or current selection.
/// Never follow user-configured arbitrary executable paths.
fn expected_runner_path(base:&Path,save:&Path,indexed:bool,config:Option<&Value>)->Option<PathBuf>{
    if !public_title_root(save)||candidate(save,base).is_none(){return None}
    let selected=selected_vodka(config);
    let history=historic_runner(config);
    let direct=base.join("vodka").join(KNOWN_RUNNER);
    let legacy:Vec<_>=["vodka","vodka-rdna"].iter().map(|name|
        base.join("AmericasLauncher").join("sources").join(name).join("target").join("release").join(KNOWN_RUNNER)).collect();
    // Configured custom/linked copies are outside the intentionally narrow
    // automatic contract; default native folder detection never guesses them.
    let moved=config.is_some_and(|c|
        c.get("VodkaRoot").and_then(Value::as_str).is_some_and(|v|!v.is_empty()&&!same_path(Path::new(v),&base.join("vodka")))
        ||c.get("LinkedRunners").and_then(Value::as_object).is_some_and(|m|m.contains_key("vodka")||m.contains_key("vodka-rdna")));
    if moved{return None}
    use crate::americas_latest::{install_folder,conflicting_registration,InstallKind};
    let registered=|id:&str,kind:InstallKind,root:&Path|
        !install_folder(config,id,kind).blocks_expected(root)&&!conflicting_registration(config,id,kind,root);
    let mut found=Vec::new();
    if !legacy_root(save)&&(indexed||history||selected.is_some())&&ordinary(&direct,false).is_ok()
        &&registered("vodka",InstallKind::Release,&base.join("vodka")){found.push(direct.clone())}
    // An old compiled checkout may use the old save/data location. Any
    // simultaneous ordinary installation is ambiguous rather than guessed.
    for (i,p) in legacy.iter().enumerate(){
        let id=if i==0{"vodka"}else{"vodka-rdna"};
        let source_root=base.join("AmericasLauncher").join("sources").join(id);
        if selected==Some(id)&&ordinary(p,false).is_ok()&&registered(id,InstallKind::Source,&source_root){found.push(p.clone())}
    }
    if found.len()!=1{return None}
    if found[0]==direct&&legacy.iter().any(|p|ordinary(p,false).is_ok()){return None}
    if found[0]!=direct&&ordinary(&direct,false).is_ok(){return None}
    if found[0]!=direct&&legacy.iter().filter(|p|ordinary(p,false).is_ok()).count()!=1{return None}
    Some(found.remove(0))
}
/// Return no generic/manual path fallback. This early pure path check must
/// precede any launcher metadata read; synthetic or unrelated save roots
/// must not cause reads of the user's real launcher records.
fn recognized_root_at<'a>(save:&Path,bases:&'a [PathBuf])->Option<&'a PathBuf>{
    bases.iter().find(|b|candidate(save,b).is_some()&&public_title_root(save))
}
/// Pure source-path classification; no launcher config/index or process reads.
pub fn watch_source_path(save:&Path)->bool{
    recognized_root_at(save,&local_bases()).is_some()||crate::runner_discovery::is_extended_path(save)
        ||crate::runner_discovery::is_documented_vodka_alias(save)
}
#[cfg(test)]
fn watch_expected_at(save:&Path,bases:&[PathBuf])->R<PathBuf>{
    watch_expected_at_with_roaming(save,bases,None)
}
fn watch_expected_at_with_roaming(save:&Path,bases:&[PathBuf],roaming:Option<&Path>)->R<PathBuf>{
    let Some(base)=recognized_root_at(save,bases)else{
        return bad("This save path has no documented automatic runner.")
    };
    if crate::runner_discovery::continued_in_place_at(base,roaming,save){
        return bad("Vodka Continued requires explicit closed-game manual synchronization.")
    }
    if ordinary(save,true).is_err()||profile_count(save)!=Some(1){return bad("The save profile is unavailable or ambiguous.")}
    for b in bases.iter().take(2){
        for runner in ["vodka","larp"]{
            let other=documented_root(b,runner);
            if same_path(&other,save){continue}
            // Missing roots are normal; linked, inaccessible or multiple
            // profile roots are not safe to silently treat as absent.
            match fs::symlink_metadata(&other){
                Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
                Ok(_) if ordinary(&other,true).is_ok()&&profile_count(&other)==Some(0)=>{},
                _=>return bad("Multiple possible save profiles or runner roots."),
            }
        }
    }
    let rows=records(base);
    let indexed=rows.iter().any(|(q,_)|same_path(q,save));
    let cfg=json_file(&base.join("AmericasLauncher/config.json"),CONFIG_LIMIT);
    let expected=expected_runner_path(base,save,indexed,cfg.as_ref()).ok_or(StatsError("The exact installed runner is not verified."))?;
    if !crate::runner_discovery::shared_saves_clear(base){return bad("The launcher shared-save mapping is unresolved.")}
    // Distinct other runner roots are not automatically the same profile.
    // Preserve explicit dedicated Vodka only with independent default path,
    // no custom/shared options, ordinary distinct metadata, and the same
    // strict process image classifier that rejects all competing hosts.
    if crate::runner_discovery::has_alternate_root(bases,roaming)&&
        !crate::runner_discovery::can_keep_dedicated_watch(base,save,&expected,cfg.as_ref(),bases,roaming){
        return bad("Multiple possible save profiles or runner roots.")
    }
    Ok(expected)
}
pub fn watch_supported(save:&Path)->bool{
    watch_expected_at_with_roaming(save,&local_bases(),roaming_data().as_deref()).is_ok()
        &&story(save)["progress_slot_count"].as_u64().is_some_and(|v|v>0)
}
/// Basenames of known potential competing host processes are a safety
/// block, never evidence of a compatible running session.
fn potential_host(name:&str)->bool{
    // Native EXEs carry the version in the filename in SuspectPackage.
    let lower=name.to_ascii_lowercase();
    if lower.strip_prefix("suspect-native-").and_then(|s|s.strip_suffix(".exe"))
        .is_some_and(|v|!v.is_empty()&&!v.contains(['/', '\\'])) {return true}
    ["vodka.exe","vodka-continued.exe","vodka-native.exe","kovak.exe","larp.exe","larp-znver5.exe","larp-alderlake.exe","darner.exe","victory.exe","victory-amd.exe","victory-nvidia.exe","sandbar.exe","revictory.exe",
        "minixs.exe","jaxe.exe","clancy.exe","justcity.exe","leila.exe","kestrel-next.exe","revive-runtime.exe","darlinglucia.exe","kelvaroq-engine.exe","kelvaroq.exe","mandy.exe","palmline.exe","tequila.exe","coroq-engine.exe","revictory-rdna3.exe","bandaid.exe",
        "merlin.exe","foxhound.exe","suspect.exe","suspect-classic.exe","suspect-native.exe","game_scarlett_master.exe","xenia.exe","xenia_canary.exe"].iter()
        .any(|n|name.eq_ignore_ascii_case(n))
}
fn classify_hosts(expected:&Path,rows:&[(String,Option<PathBuf>)])->R<Option<String>>{
    let mut running=false;
    for (name,path) in rows.iter().filter(|(n,_)|potential_host(n)){
        if !name.eq_ignore_ascii_case(KNOWN_RUNNER){return bad("Another possible game runner is active.")}
        let Some(p)=path else{return bad("The game process image could not be verified.")};
        if !same_path(p,expected)||ordinary(p,false).is_err(){return bad("A matching runner name has an unverified image path.")}
        running=true;
    }
    Ok(running.then(||KNOWN_RUNNER.to_owned()))
}
/// Migration uses the stricter launcher guard because a launcher may
/// relocate or update saves even when the game host has exited. The legacy
/// after-game watcher retains its prior host observation semantics.
fn migration_launcher(name:&str)->bool{
    ["AmericasLauncher.exe","vodka-launcher.exe","vodka-continued-launcher.exe","kovak-launcher.exe","larp-launcher.exe","victory-launcher.exe","suspect-launcher.exe",
        "XSEmu.exe","clancy launcher.exe","jaxe-launcher.exe","leila-launcher.exe","revive-launcher.exe","kelvaroq-launcher.exe","palmline-launcher.exe","tequila-launcher.exe","launch.exe","GameSetup.exe","benchmark.exe","coroq.exe"]
        .iter().any(|n|name.eq_ignore_ascii_case(n))
}
#[cfg(windows)]
fn host_snapshot_mode(expected:Option<&Path>,migration:bool)->R<Option<String>>{
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::{CloseHandle,INVALID_HANDLE_VALUE,GetLastError,ERROR_NO_MORE_FILES};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot,Process32FirstW,Process32NextW,PROCESSENTRY32W,TH32CS_SNAPPROCESS};
    use windows_sys::Win32::System::Threading::{OpenProcess,QueryFullProcessImageNameW,PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: checked, limited native handles; no process memory or command
    // lines, only exact potential host basenames and image path of vodka.exe.
    unsafe{
        let snap=CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS,0);
        if snap==INVALID_HANDLE_VALUE{return bad("Game process snapshot is unavailable.")}
        let mut entry:PROCESSENTRY32W=std::mem::zeroed();
        entry.dwSize=std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok=Process32FirstW(snap,&mut entry);
        if ok==0{CloseHandle(snap);return bad("Game process snapshot is unavailable.")}
        let mut rows=Vec::new();
        while ok!=0{
            let end=entry.szExeFile.iter().position(|c|*c==0).unwrap_or(entry.szExeFile.len());
            let name=String::from_utf16_lossy(&entry.szExeFile[..end]);
            if migration&&migration_launcher(&name){CloseHandle(snap);return bad("Close the game and runner launcher before migration.")}
            if potential_host(&name){
                if rows.len()>=64{CloseHandle(snap);return bad("Too many possible game processes.")}
                let image=if name.eq_ignore_ascii_case(KNOWN_RUNNER){
                    let h=OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION,0,entry.th32ProcessID);
                    if h.is_null(){None}else{
                        let mut buf=vec![0u16;32768];let mut len=buf.len() as u32;
                        let status=QueryFullProcessImageNameW(h,0,buf.as_mut_ptr(),&mut len);
                        CloseHandle(h);
                        if status!=0&&len>0&&(len as usize)<buf.len(){
                            Some(PathBuf::from(std::ffi::OsString::from_wide(&buf[..len as usize])))
                        }else{None}
                    }
                }else{None};
                rows.push((name,image));
            }
            ok=Process32NextW(snap,&mut entry);
        }
        let complete=GetLastError()==ERROR_NO_MORE_FILES;
        CloseHandle(snap);
        if !complete{return bad("Game process snapshot did not complete.")}
        match expected{
            Some(p)=>classify_hosts(p,&rows),
            None if rows.is_empty()=>Ok(None),
            None=>bad("A possible game process is active or unverified."),
        }
    }
}
#[cfg(not(windows))]
fn host_snapshot_mode(_:Option<&Path>,_:bool)->R<Option<String>>{bad("Game process observation requires Windows.")}
fn host_snapshot(expected:Option<&Path>)->R<Option<String>>{host_snapshot_mode(expected,false)}
/// Ok(None) is a complete idle snapshot for this exact installed source;
/// Ok(Some) is one or more live exact matches. Any competing/inaccessible
/// candidate is Err, never a false game exit.
pub fn probe_runner(save:&Path)->R<Option<String>>{
    let expected=watch_expected_at_with_roaming(save,&local_bases(),roaming_data().as_deref())?;
    host_snapshot(Some(&expected))
}
/// Manual transfer into a genuinely empty ordinary recognized game root:
/// a complete native snapshot must show no possible game host at all. For
/// nonempty recognized roots, exact source-corroborated host probe or error.
/// Unrelated/manual paths never read the real launcher or process records.
/// Explicit migration/backup guard for a fresh, documented ordinary root.
/// Never launches a runner; every known potential host must be absent.
pub fn probe_migration_closed(save:&Path)->R<bool>{
    let row=crate::runner_discovery::candidate_for_path(save).ok_or(StatsError("No verified runner save folder."))?;
    if (row["readOnlyEligible"]!=true&&row["migrationEligible"]!=true)||
        ordinary(save,true).is_err(){return bad("The selected runner save folder is unavailable or unverified.")}
    probe_migration_processes_closed()
}
/// Strict process-only check, for publication boundaries after independently
/// validated root identities have been checked. Never reclassify a partially
/// installed destination as a fresh candidate while an atomic restore runs.
pub fn probe_migration_processes_closed()->R<bool>{
    host_snapshot_mode(None,true).map(|p|p.is_none())
}
pub fn probe_manual_closed(save:&Path)->R<bool>{
    if crate::runner_discovery::is_extended_path(save){
        let row=crate::runner_discovery::candidate_for_path(save)
            .ok_or(StatsError("This runner save folder is no longer detected."))?;
        let initialized=crate::vault_core::empty_restore_profile(save).is_ok_and(|p|p.is_some());
        if row["autoEligible"]!=true||(row["readOnlyEligible"]!=true&&!initialized)||row["migrationEligible"]!=true||
            ordinary(save,true).is_err(){return bad("The selected runner save folder is not verified for normal synchronization.")}
        return probe_migration_processes_closed()
    }
    let bases=local_bases();
    let Some(base)=recognized_root_at(save,&bases)else{return bad("The save path is not a documented runner root.")};
    ordinary(save,true)?;
    if crate::vault_core::empty_restore_root(save).is_ok(){
        // Re-corroborate the installed host for a clean native root at
        // every transfer, not only initial Finish. An uninstalled/changed
        // launcher after setup is no longer a verified destination.
        let rows=records(base);
        let indexed=rows.iter().any(|(q,_)|same_path(q,save));
        let cfg=json_file(&base.join("AmericasLauncher/config.json"),CONFIG_LIMIT);
        if clean_restore_candidate(base,save,indexed,cfg.as_ref())!=Some(false){
            return bad("The empty game restore target is no longer verified. Refresh setup.")
        }
        host_snapshot(None).map(|p|p.is_none())
    }else{
        probe_runner(save).map(|p|p.is_none())
    }
}
/// A fresh restore target is only an ordinary, genuinely empty documented
/// GTA VI root, or its missing final "saves" directory below the existing
/// ordinary title directory. The installed host and launcher record must
/// corroborate the source; never create a guessed game root.
fn clean_restore_candidate(base:&Path,path:&Path,indexed:bool,config:Option<&Value>)->Option<bool>{
    if !local_volume(path)||!public_title_root(path)||candidate(path,base).is_none()
        ||expected_runner_path(base,path,indexed,config).is_none(){return None}
    match fs::symlink_metadata(path){
        Ok(_) => {
            ordinary(path,true).ok()?;
            if crate::vault_core::empty_restore_root(path).is_ok(){Some(false)}else{None}
        }
        Err(e) if e.kind()==io::ErrorKind::NotFound => {
            ordinary(path.parent()?,true).ok()?;
            Some(true)
        }
        Err(_) => None,
    }
}
/// Finish must re-discover the chosen candidate and verify a closed game.
/// No path is created merely by opening or staging the onboarding wizard.
fn prepare_clean_target_at(save:&Path,bases:&[PathBuf],idle:impl FnOnce()->R<bool>)->R<()>{
    let d=discovery_at_with_roaming(bases,None);
    let row=d["candidates"].as_array().and_then(|rows|rows.iter().find(|r|
        r["autoEligible"]==true&&r["restoreOnly"]==true&&r["path"].as_str().is_some_and(|p|same_path(Path::new(p),save))))
        .ok_or(StatsError("The chosen empty game folder is no longer verified. Refresh setup."))?;
    if !idle()?{return bad("Close the game before preparing an empty restore folder.")}
    if row["createOnFinish"]==true{
        // Reconfirm the existing ordinary parent immediately before the only
        // mkdir. A racing directory or reparse point is not silently adopted.
        ordinary(save.parent().ok_or(StatsError(FILE_ERR))?,true)?;
        match fs::symlink_metadata(save){
            Err(e) if e.kind()==io::ErrorKind::NotFound=>{},
            _=>return bad("The selected restore folder changed. Refresh setup."),
        }
        fs::create_dir(save)?;
    }
    ordinary(save,true)?;
    if crate::vault_core::empty_restore_root(save).is_err(){return bad("The selected restore folder is no longer empty. Refresh setup.")}
    Ok(())
}
pub fn prepare_clean_target(save:&Path)->R<()>{
    if crate::runner_discovery::is_extended_path(save){
        let row=crate::runner_discovery::candidate_for_path(save).ok_or(StatsError("The chosen runner is no longer detected."))?;
        if row["autoEligible"]!=true||row["restoreOnly"]!=true||row["migrationEligible"]!=true
            ||!crate::vault_core::empty_restore_profile(save).is_ok_and(|p|p.is_some()){
            return bad("The chosen initialized restore target is no longer verified. Refresh setup.")
        }
        if !probe_migration_processes_closed()?{return bad("Close the game before restoring saves.")}
        return Ok(())
    }
    prepare_clean_target_at(save,&local_bases(),||host_snapshot(None).map(|p|p.is_none()))
}
/// Read-only, bounded first-run discovery. Candidate source paths come only
/// from the registered Windows Local AppData/profile roots and an explicit
/// public game title ID. A valid SARC header is necessary for a populated
/// profile. Clean roots are separately identified as restore-only targets.
/// Existing multiple profiles/legacy copies remain ambiguous.
#[cfg(test)]
fn discovery_at(bases:&[PathBuf],_observed:bool)->Value{
    discovery_at_with_roaming(bases,None)
}
fn discovery_at_with_roaming(bases:&[PathBuf],roaming:Option<&Path>)->Value{
    let mut candidates=Vec::<Value>::new();let mut seen=Vec::<PathBuf>::new();let mut ambiguity=false;
    for base in bases.iter().take(2){
        if ordinary(base,true).is_err(){continue}
        let rows=records(base);
        let config=json_file(&base.join("AmericasLauncher/config.json"),CONFIG_LIMIT);
        let history=historic_runner(config.as_ref());
        let mut roots=unique_paths(&rows);
        for runner in ["vodka","larp"]{
            let p=documented_root(base,runner);
            if !roots.iter().any(|q|same_path(q,&p)){roots.push(p)}
        }
        // Only the public GTA VI title ID; unrelated titles in the launcher
        // index never become suggestions. At most two default runner roots
        // per base, with case-equivalent references deduplicated.
        for path in roots{
            if !public_title_root(&path)||candidate(&path,base).is_none()
                ||seen.iter().any(|p|same_path(p,&path)){continue}
            seen.push(path.clone());
            // The renamed standalone core can keep old Vodka data in place.
            // Its adapter owns that row; don't duplicate/enable the old watcher.
            if crate::runner_discovery::continued_in_place_at(base,roaming,&path){continue}
            let indexed=rows.iter().any(|(q,_)|same_path(q,&path));
            // An empty target can be selected for download before the game
            // has produced any save. It is not proof of an active profile
            // and cannot enable the automatic watcher.
            if let Some(create)=clean_restore_candidate(base,&path,indexed,config.as_ref()){
                let label=if legacy_root(&path){"Americas Launcher — Vodka (legacy)"}else{"Americas Launcher — Vodka"};
                candidates.push(json!({"path":path,"label":label,"source":"Americas Launcher",
                    "profileCount":0,"autoEligible":true,"restoreOnly":true,"createOnFinish":create,
                    "processName":null,"processVerified":false,"processSuggestion":null}));
                continue
            }
            match fs::symlink_metadata(&path){
                Err(e) if e.kind()==io::ErrorKind::NotFound=>continue,
                _=>{},
            }
            if ordinary(&path,true).is_err(){
                // Existing or inaccessible documented root may be another
                // profile. Do not follow it or call another root unique.
                ambiguity=true;
                candidates.push(json!({"path":path,"label":"Ambiguous or inaccessible game save root",
                    "source":"Americas Launcher","profileCount":null,"autoEligible":false,
                    "processName":null,"processVerified":false,"processSuggestion":null}));
                continue
            }
            let count=profile_count(&path);
            let n=count.unwrap_or(0);
            if count==Some(0){continue}
            let valid=n==1&&story(&path)["progress_slot_count"].as_u64().is_some_and(|v|v>0);
            let mixed=count.is_none()||n>1;
            if mixed{ambiguity=true}
            if !valid&&!mixed{continue}
            let corroborated=indexed||history;
            // A verified installed host enables wait-for-real-process mode;
            // it does not assert that a game process is currently running.
            let verified=valid&&expected_runner_path(base,&path,indexed,config.as_ref()).is_some();
            let suggestion=(corroborated||verified).then_some(KNOWN_RUNNER);
            let process=verified.then_some(KNOWN_RUNNER);
            let label=if legacy_root(&path){"Americas Launcher · Vodka (legacy)"}else{"Americas Launcher · Vodka"};
            candidates.push(json!({"path":path,"label":label,"source":"Americas Launcher",
                "profileCount":count,"autoEligible":valid,"processName":process,
                "processVerified":verified,"processSuggestion":suggestion}));
        }
    }
    for row in &mut candidates{
        let Some(path)=row["path"].as_str().map(PathBuf::from)else{continue};
        if let Some(base)=bases.iter().find(|b|candidate(&path,b).is_some()&&public_title_root(&path)){
            let rows=records(base);let indexed=rows.iter().any(|(p,_)|same_path(p,&path));
            let cfg=json_file(&base.join("AmericasLauncher/config.json"),CONFIG_LIMIT);
            let exe=expected_runner_path(base,&path,indexed,cfg.as_ref());
            crate::runner_discovery::enrich_vodka(row,base,&path,exe.as_deref(),cfg.as_ref());
        }
    }
    for row in crate::runner_discovery::extended_at(bases,roaming){
        // A populated alternate root must not silently auto-select a stale
        // Vodka root. New adapters are selected in the migration wizard.
        ambiguity|=row["ambiguous"]==true||(row["readOnlyEligible"]==true&&row["autoEligible"]!=true);
        candidates.push(row);
    }
    crate::runner_discovery::restrict_moved_rows(&mut candidates,bases);
    ambiguity|=candidates.iter().any(|r|r["ambiguous"]==true);
    candidates.sort_by(|a,b|a["path"].as_str().cmp(&b["path"].as_str()));
    let paths:Vec<_>=candidates.iter().filter(|c|c["autoEligible"]==true)
        .filter_map(|c|c["path"].as_str().map(str::to_owned)).collect();
    let status=if ambiguity||paths.len()>1{"ambiguous"}else if paths.len()==1{"unique"}else{"unavailable"};
    let selected=if status=="unique"{candidates.iter().find(|c|c["autoEligible"]==true)}else{None};
    json!({"paths":paths,"candidates":candidates,"status":status,
        "processName":selected.map_or(Value::Null,|c|c["processName"].clone()),
        "processVerified":selected.is_some_and(|c|c["processVerified"]==true),
        "processSuggestion":selected.map_or(Value::Null,|c|c["processSuggestion"].clone())})
}
pub fn discovery()->Value{discovery_at_with_roaming(&local_bases(),roaming_data().as_deref())}
pub fn detect_save_dirs()->Vec<PathBuf>{
    discovery()["paths"].as_array().into_iter().flatten().filter_map(|v|v.as_str().map(PathBuf::from)).collect()
}
pub fn detect_save_dir()->Option<PathBuf>{
    let d=discovery();if d["status"]!="unique"{return None}
    d["paths"].as_array()?.first()?.as_str().map(PathBuf::from)
}

fn utc(v:Option<&Value>)->Option<String>{
    let text=v?.as_str()?;
    if !UTC_PATTERN.is_match(text){return None}
    if &text[17..19]=="60"{return None}
    let dt=DateTime::parse_from_rfc3339(text).ok()?.with_timezone(&Utc);
    if !(1..=9999).contains(&dt.year()){return None}
    // Format precisely like the reference, truncating seven-digit .NET fraction.
    Some(dt.to_rfc3339_opts(SecondsFormat::Micros,true))
}
fn number(v:Option<&Value>,max:u64)->Value{v.and_then(Value::as_u64).filter(|n|*n<=max).map_or(Value::Null,|n|json!(n))}
fn safe_title(v:&str,max:usize)->Option<String>{
    if v.is_empty()||v.chars().count()>max||UNSAFE_TITLE.is_match(v){return None}
    let s=v.trim();(!s.is_empty()).then(||s.to_string())
}
fn person(id:&str,name:&str)->Value{json!({"id":id,"name":name,"progress_percent":null,"playtime_seconds":null,"money":null,"mission_count":null,"source":null})}
fn story_empty(status:&str)->Value{json!({"progress_percent":null,"best_progress_percent":null,"progress_source":null,"progress_saved_utc":null,
    "progress_slot_count":null,"progress_unreadable_slot_count":null,"progress_status":status,"current_save_title":null,
    "progress_basis":null,"progress_approximate":null,"story_progress_percent":null,"overall_progress_percent":null,
    "story_progress_approximate":null,"overall_progress_approximate":null,"best_progress_basis":null,"best_progress_approximate":null,
    "best_story_progress_percent":null,"best_overall_progress_percent":null,"best_story_progress_approximate":null,"best_overall_progress_approximate":null,
    "character_availability":{"jason":{"status":"unknown","evidence":null},"lucia":{"status":"unknown","evidence":null}},
    "source_availability":{"save_header":"unavailable","launcher_metadata":"unavailable","gallery":"separate","detailed":"unavailable"},
    "characters":[person("jason","Jason"),person("lucia","Lucia")]})}
fn empty()->Value{
    let mut v=json!({"available":false,"source":"Americas Launcher","playtime_seconds":null,"last_played":null,"last_saved_utc":null,
        "slot_count":null,"latest_title":null,"launcher_backup_count":null,"history":[]});
    v.as_object_mut().unwrap().extend(story_empty("unavailable").as_object().unwrap().clone());v
}
fn matched(parent:&Path,pattern:&Regex,visits:&mut usize)->R<Vec<PathBuf>>{
    ordinary(parent,true)?;
    let mut seen=HashSet::new();let mut out=Vec::new();
    for e in fs::read_dir(parent)?{
        *visits+=1;if *visits>MAX_VISITS{return bad("Too many directory entries.")}
        let e=e?;let name=e.file_name();
        let Some(n)=name.to_str() else{continue};
        if pattern.is_match(n){
            if !seen.insert(n.to_ascii_lowercase()){return bad("Case-conflicting entries.")}
            out.push(parent.join(name));
        }
    }
    Ok(out)
}
// Public save-format observations: https://vicehook.com/save-editor/FORMAT.txt,
// especially the clear ASAV v2 header and load-menu word mirrored in blob 1.
// This parser never opens or decompresses the protected story payload.
// Header checksum is a public non-secret Jenkins integrity check, not an
// authentication bypass. We do not authenticate/read the enciphered body.
// The legacy launcher catalog interpreted the whole word as a fraction;
// its high bits alone represent quantized overall progress; low bits are
// a separate story figure and mission index.
const ASAV_HEADER_SIZE:usize=368;
const LOAD_MENU_RESERVED:u32=0x0003_00ff;
const ASAV_SOURCE:&str="Local matching ASAV/SARC clear headers";
#[derive(Clone,Debug)]
struct SlotHeader{
    date:DateTime<Utc>,title:String,story:f64,overall:f64,
    story_approx:bool,overall_approx:bool,basis:&'static str,paired:bool,
}
impl SlotHeader{
    fn display(&self)->f64{if self.basis=="story"{self.story}else{self.overall}}
    fn display_approx(&self)->bool{if self.basis=="story"{self.story_approx}else{self.overall_approx}}
}
fn word(bytes:&[u8],offset:usize)->Option<u32>{Some(u32::from_le_bytes(bytes.get(offset..offset+4)?.try_into().ok()?))}
fn time_word(bytes:&[u8],offset:usize)->Option<i64>{Some(i64::from_le_bytes(bytes.get(offset..offset+8)?.try_into().ok()?))}
fn jenkins_signed(bytes:&[u8],seed:u32)->u32{
    let mut h=seed;
    for &b in bytes{
        h=h.wrapping_add(i32::from(b as i8) as u32);
        h=h.wrapping_add(h<<10);
        h^=h>>6;
    }
    h=h.wrapping_add(h<<3);h^=h>>11;h.wrapping_add(h<<15)
}
fn clear_asav_prefix(path:&Path)->R<(Vec<u8>,u64)>{
    // Bounded prefix only: a file may be large, but this never reads a
    // byte beyond the clear header or any raw protected payload.
    let before=ordinary(path,false)?;
    if before.len()<ASAV_HEADER_SIZE as u64||before.len()>u32::MAX as u64{return bad(FILE_ERR)}
    let mut f=open_read(path)?;
    let opened=f.metadata()?;
    let initial=stamp(&f)?;
    if !same_path_meta(&before,&opened)||initial.size!=before.len(){return bad(FILE_ERR)}
    ordinary(path,false)?;
    if stamp(&open_read(path)?)?!=initial{return bad(FILE_ERR)}
    let mut raw=vec![0u8;ASAV_HEADER_SIZE];
    f.read_exact(&mut raw)?;
    if stamp(&f)?!=initial||!same_path_meta(&before,&ordinary(path,false)?)||stamp(&open_read(path)?)?!=initial{return bad(FILE_ERR)}
    Ok((raw,initial.size))
}
fn quantized_percent(v:u32)->f64{((v as f64/1.27)*100.0).round()/100.0}
fn header(path:&Path)->Option<SlotHeader>{
    let raw=checked_read(path,HEADER_SIZE).ok()?;
    let paired=path.parent()?.join("0");
    match fs::symlink_metadata(&paired){
        Err(e) if e.kind()==io::ErrorKind::NotFound=>header_from_parts(&raw,None),
        Err(_)=>None,
        Ok(_)=>{let (h,size)=clear_asav_prefix(&paired).ok()?;header_from_parts(&raw,Some((&h,size)))}
    }
}
/// Parse the same clear pair directly from captured exact bytes in the
/// deep read path; never validate different bytes than those authenticated.
fn header_from_parts(raw:&[u8],paired:Option<(&[u8],u64)>)->Option<SlotHeader>{
    if raw.len()!=HEADER_SIZE||word(&raw,0)!=Some(6){return None}
    let length=word(&raw,4)? as u64;
    if length<ASAV_HEADER_SIZE as u64{return None}
    let ts=time_word(&raw,16)?;
    let menu=word(&raw,24)?;
    if menu&LOAD_MENU_RESERVED!=0{return None}
    let date=DateTime::from_timestamp(ts,0)?;
    if date.timestamp()<1_577_836_800||date>Utc::now()+TimeDelta::hours(24){return None}
    let units:Vec<u16>=raw[36..].chunks_exact(2).map(|c|u16::from_le_bytes([c[0],c[1]])).take_while(|v|*v!=0).collect();
    let text=String::from_utf16(&units).ok()?;
    let title=safe_title(text.trim(),130)?;
    let story_bits=(menu>>18)&127;let overall_bits=(menu>>25)&127;
    let basis=if story_bits==127{"overall"}else{"story"};
    let mut row=SlotHeader{date,title,story:quantized_percent(story_bits),overall:quantized_percent(overall_bits),
        story_approx:true,overall_approx:true,basis,paired:false};
    let Some((head,size))=paired else{return Some(row)};
    if head.len()!=ASAV_HEADER_SIZE{return None}
    let mut h=head.to_vec();
    if h.get(0..4)!=Some(b"ASAV")||word(&h,4)!=Some(2)||word(&h,8)!=Some(1)
        ||word(&h,12)!=Some(3)||word(&h,20)!=Some(ASAV_HEADER_SIZE as u32)
        ||word(&h,0x168)? as u64!=size||length!=size
        ||time_word(&h,0x20)!=Some(ts)||word(&h,0x154)!=Some(menu)
        ||word(&h,0x18)!=word(&raw,0x1c)||word(&h,0x1c)!=word(&raw,0x20)
        ||h.get(0x28..0x128)!=raw.get(0x24..0x124){return None}
    let exact=f32::from_bits(word(&h,0x158)?) as f64;
    let checksum=word(&h,0x160)?;
    h[0x160..0x164].fill(0);
    if checksum!=jenkins_signed(&h,0x4bf672ed)||!exact.is_finite()||!(0.0..=100.0).contains(&exact){return None}
    // Clear float is story completion until the menu marks story completed,
    // then overall completion. Cross-check the corresponding quantized field.
    let quant=if basis=="story"{story_bits}else{overall_bits};
    if (exact*1.27).round() as u32!=quant{return None}
    let exact=(exact*100.0).round()/100.0;
    if basis=="story"{row.story=exact;row.story_approx=false}else{row.overall=exact;row.overall_approx=false}
    row.paired=true;Some(row)
}
fn same_observation(a:&SlotHeader,b:&SlotHeader)->bool{
    a.date==b.date&&a.title==b.title&&a.story==b.story&&a.overall==b.overall&&a.story_approx==b.story_approx
        &&a.overall_approx==b.overall_approx&&a.basis==b.basis&&a.paired==b.paired
}
// Deep inspection is opt-in through the Statistics endpoint, never startup.
// The only cache is derived display JSON plus private strong current identity.
// No raw story/title buffers, cipher state, save path, or hash is exported.
pub(crate) struct DeepCache{entry:Option<DeepEntry>}
impl Default for DeepCache{fn default()->Self{Self{entry:None}}}
impl DeepCache{pub(crate) fn clear(&mut self){self.entry=None}}
#[derive(PartialEq,Eq)]
struct DeepKey{
    slot:PathBuf,source_stamp:Stamp,menu_stamp:Stamp,
    source_digest:[u8;32],menu_digest:[u8;32],title_path:PathBuf,title_stamp:Stamp,
}
struct DeepEntry{key:DeepKey,value:Value}
#[derive(Clone,Copy,Debug,Eq,PartialEq,thiserror::Error)]
pub(crate) enum DeepError{
    #[error("The local build or story format is unsupported.")] Unsupported,
    #[error("The local story could not be authenticated.")] IntegrityError,
    #[error("The current local story changed while reading.")] Stale,
    #[error("The detailed local story is unavailable.")] Unavailable,
}
impl DeepError{
    pub(crate) fn status(self)->&'static str{
        match self{Self::Unsupported=>"unsupported",Self::IntegrityError=>"integrity_error",Self::Stale=>"stale",Self::Unavailable=>"unavailable"}
    }
}
fn deep_error_from(error:StatsError)->DeepError{
    match error.0{
        "DEEP_UNSUPPORTED"|"The configured title is unsupported."|"The configured local title build is unsupported."
        |"The configured local title build is unsupported or changed."|"The selected file is not on a supported local volume."
        |"The selected story or title image exceeds the supported size."=>DeepError::Unsupported,
        "DEEP_INTEGRITY"|"The detailed statistics were not bound to the current save."
        |"The captured story headers did not match."=>DeepError::IntegrityError,
        "The current story changed during inspection."|"The current story or installed title changed during inspection."=>DeepError::Stale,
        _=>DeepError::Unavailable,
    }
}
struct PairCapture{
    slot:PathBuf,source_stamp:Stamp,menu_stamp:Stamp,
    source_digest:[u8;32],menu_digest:[u8;32],encrypted:Vec<u8>,header:SlotHeader
}
const TITLE_IMAGE_LENGTH:usize=120_181_760;
const MAX_ENCRYPTED_STORY:usize=64*1024*1024;
const TITLE_IMAGE_SHA:[u8;32]=[0xe9,0x50,0x20,0xb2,0xfa,0x4a,0x72,0x1d,0xb3,0xdf,0x59,0xfd,0xec,0xf7,0x56,0x21,0x73,0x0a,0xc5,0x59,0xd8,0x83,0x52,0x52,0xf6,0xc3,0xb6,0x58,0xd5,0xa0,0x89,0x93];

fn deep_digest(bytes:&[u8])->[u8;32]{
    use sha2::{Sha256,Digest};
    Sha256::digest(bytes).into()
}
/// Get the current exact file stamp with stable ordinary path identity.
/// A caller never follows a linked or virtual cloud placeholder.
fn deep_stamp(path:&Path)->R<Stamp>{
    if !local_volume(path){return bad("The selected file is not on a supported local volume.")}
    let before=ordinary(path,false)?;
    let f=open_read(path)?;
    if !same_path_meta(&before,&f.metadata()?){return bad(FILE_ERR)}
    let s=stamp(&f)?;
    if !same_path_meta(&before,&ordinary(path,false)?)||stamp(&open_read(path)?)?!=s{return bad(FILE_ERR)}
    Ok(s)
}
fn deep_read(path:&Path,limit:usize)->R<(Vec<u8>,Stamp)>{
    let before=deep_stamp(path)?;
    if before.size>limit as u64{return bad("The selected story or title image exceeds the supported size.")}
    let value=checked_read(path,limit)?;
    let after=deep_stamp(path)?;
    if before!=after||value.len() as u64!=before.size{return bad(FILE_ERR)}
    Ok((value,after))
}
/// Select only ONE newest physical slot, from exact recognized paths.
/// The newest vN of every SARC group must be valid; an unreadable group
/// could be newer, and two physically distinct saves with equal date
/// are unresolved even when their clear menu metadata looks the same.
fn deep_current_slot(root:&Path)->R<(PathBuf,SlotHeader)>{
    let mut visited=0;
    let profiles=matched(root,&PROFILE,&mut visited)?;
    if profiles.len()!=1||ordinary(&profiles[0],true).is_err(){return bad("The selected profile is unavailable or ambiguous.")}
    let mut groups=Vec::new();
    for container in matched(&profiles[0],&GUID,&mut visited)?{
        groups.extend(matched(&container,&GROUP,&mut visited)?);
        if groups.len()>MAX_SLOTS{return bad("Too many story slots to select safely.")}
    }
    let mut selected:Option<(PathBuf,SlotHeader)>=None;
    let mut ambiguous=false;
    for group in groups{
        let versions=matched(&group,&VERSION,&mut visited)?;
        let slot=versions.into_iter().max_by_key(|v|v.file_name().and_then(|x|x.to_str()).and_then(|s|s[1..].parse::<u32>().ok()).unwrap_or_default())
            .ok_or(StatsError("A story slot has no current version."))?;
        let meta=header(&slot.join("1")).filter(|h|h.paired).ok_or(StatsError("A current story slot's paired headers are unsupported or changed."))?;
        match &selected{
            None=>{selected=Some((slot,meta));ambiguous=false;}
            Some((_,prev)) if meta.date>prev.date=>{selected=Some((slot,meta));ambiguous=false;}
            Some((_,prev)) if meta.date==prev.date=>{ambiguous=true;}
            _=>{},
        }
    }
    if ambiguous{return bad("Several current story saves have the same timestamp.")}
    selected.ok_or(StatsError("No compatible current story slot was found."))
}
fn capture_pair(root:&Path)->R<PairCapture>{
    let (slot,expected)=deep_current_slot(root)?;
    let (encrypted,source_stamp)=deep_read(&slot.join("0"),MAX_ENCRYPTED_STORY)?;
    let (menu,menu_stamp)=deep_read(&slot.join("1"),HEADER_SIZE)?;
    let raw_head=encrypted.get(..ASAV_HEADER_SIZE).ok_or(StatsError("The story header is incomplete."))?;
    let header=header_from_parts(&menu,Some((raw_head,encrypted.len() as u64))).filter(|h|h.paired)
        .ok_or(StatsError("The captured story headers did not match."))?;
    if !same_observation(&header,&expected){return bad("The current story changed during inspection.")}
    // Select again before expensive decoder work; ensure ordinary identities
    // remained unchanged, not merely title text or save timestamps.
    let (current,current_header)=deep_current_slot(root)?;
    if !same_path(&current,&slot)||!same_observation(&header,&current_header)
        ||deep_stamp(&slot.join("0"))?!=source_stamp||deep_stamp(&slot.join("1"))?!=menu_stamp{
        return bad("The current story changed during inspection.")
    }
    Ok(PairCapture{slot,source_stamp,menu_stamp,source_digest:deep_digest(&encrypted),menu_digest:deep_digest(&menu),encrypted,header})
}
fn deep_title_path(base:&Path)->R<PathBuf>{
    // Read ONLY the explicitly selected launcher GameExe field from the same
    // registered Local AppData base supplying this public title save root.
    // SelectedRunnerId is a UI preference and may differ from actual Vodka.
    let doc=json_file(&base.join("AmericasLauncher/config.json"),CONFIG_LIMIT).ok_or(StatsError("The launcher title path is unavailable."))?;
    let p=PathBuf::from(doc.get("GameExe").and_then(Value::as_str).ok_or(StatsError("The launcher title path is unavailable."))?);
    checked_title_path(p)
}
fn checked_title_path(p:PathBuf)->R<PathBuf>{
    if !local_volume(&p)||!p.file_name().and_then(|x|x.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("game_scarlett_master.exe")){
        return bad("The configured title is unsupported.")
    }
    if ordinary(&p,false)?.len()!=TITLE_IMAGE_LENGTH as u64{return bad("The configured local title build is unsupported.")}
    Ok(p)
}
fn deep_candidate_title(row:&Value)->R<PathBuf>{
    // Only explicitly verified, initialized adapters may use the normal
    // authenticated statistics decoder. Read-only shared VIctory roots,
    // moved/linked, missing, or ambiguous sources do not read title bytes.
    if !matches!(row["runnerId"].as_str(),Some("larpcity-community"|"cnf-original"|"cnf-amd"|"vodka-rdna"|"vodka-continued"|"vodka-continued-in-place"|"vodka-continued-roaming"))||
        row["autoEligible"]!=true||row["readOnlyEligible"]!=true||row["migrationEligible"]!=true||
        row["ambiguous"]==true||row["titleImageEvidence"]!="current_configured_title_only"{
        return bad("The detailed statistics require a verified local runner profile.")
    }
    let p=PathBuf::from(row["titleImage"].as_str().ok_or(StatsError("The launcher title path is unavailable."))?);
    checked_title_path(p)
}
fn deep_title_path_for(save:&Path)->R<PathBuf>{
    // Pure path classification precedes any extra launcher metadata reads.
    // In-place Continued upgrades mustn't take the stale original metadata path.
    if crate::runner_discovery::is_extended_path(save){
        let row=crate::runner_discovery::candidate_for_path(save)
            .ok_or(StatsError("The selected local runner profile is no longer detected."))?;
        return deep_candidate_title(&row)
    }
    if let Some(base)=compatible_base(save){return deep_title_path(&base)}
    bad("Detailed statistics require a recognized local GTA VI save root.")
}
fn deep_key(pair:&PairCapture,title_path:PathBuf,title_stamp:Stamp)->DeepKey{
    DeepKey{slot:pair.slot.clone(),source_stamp:pair.source_stamp.clone(),menu_stamp:pair.menu_stamp.clone(),
        source_digest:pair.source_digest,menu_digest:pair.menu_digest,title_path,title_stamp}
}
fn same_deep_pair(a:&DeepKey,p:&PairCapture,title_path:&Path,title_stamp:&Stamp)->bool{
    same_path(&a.slot,&p.slot)&&a.source_stamp==p.source_stamp&&a.menu_stamp==p.menu_stamp
        &&a.source_digest==p.source_digest&&a.menu_digest==p.menu_digest
        &&same_path(&a.title_path,title_path)&&&a.title_stamp==title_stamp
}
fn validate_deep_summary(mut normalized:Value,header:&SlotHeader)->R<Value>{
    let ts=header.date.to_rfc3339_opts(SecondsFormat::Micros,true);
    if normalized["dataOrigin"]!="authenticated_local_save"||normalized["verifiedSaveTimestamp"]!=ts{
        return bad("The detailed statistics were not bound to the current save.")
    }
    // Clear header and in-body Stats_2 use different precision, but describe
    // the same current save. A mismatching body counter must not replace the
    // independently verified clear header. Preserve other verified metrics.
    let mut discrepant=0u64;
    for (name,expected,approx) in [("storyPercent",header.story,header.story_approx),("overallPercent",header.overall,header.overall_approx)]{
        if normalized[name].as_f64().is_some_and(|x|!x.is_finite()||(x-expected).abs()>if approx{0.41}else{0.02}){
            normalized[name]=Value::Null;discrepant+=1;
            // Do not leak a rejected progress counter as a duplicate in the
            // detailed metric index or through its independent grouping.
            if let Some(groups)=normalized.get_mut("metricGroups").and_then(Value::as_array_mut){
                for g in groups.iter_mut(){
                    if let Some(items)=g.get_mut("metrics").and_then(Value::as_array_mut){
                        items.retain(|i|i["directPath"]!=name);
                    }
                }
                groups.retain(|g|g["metrics"].as_array().is_some_and(|items|!items.is_empty()));
            }
        }
    }
    // Coverage counts the raw table's structural mapping, prior to this
    // independent header cross-check. Record the subset withheld here
    // separately so raw row counts still form an exact partition and a
    // cached, already-filtered report does not lose its discrepancy count.
    if let Some(c)=normalized.get_mut("coverage").and_then(Value::as_object_mut){
        let prior=c.get("headerDiscrepancies").and_then(Value::as_u64).unwrap_or(0);
        c.insert("headerDiscrepancies".to_owned(),json!(prior.saturating_add(discrepant).min(2)));
    }
    if discrepant>0{
        if let Some(w)=normalized.get_mut("warnings").and_then(Value::as_array_mut){
            w.push(json!("A saved completion counter disagrees with the verified menu header; that detailed counter is unavailable."));
        }
    }
    Ok(normalized)
}
/// Read a new authenticated result or reuse only previously verified derived
/// JSON if the exact current encrypted pair digest, file identity, title path
/// and title file stamp still agree. The actual decoder callback is provided
/// by the local read-only decoder module; neither source bytes nor title image
/// are retained in cache. Failure clears stale cache. Only invoke explicitly.
pub(crate) fn read_deep_with(
    save:&Path,cache:&mut DeepCache,
    decode:impl FnOnce(&[u8],&[u8],&str)->R<Value>,
)->R<Value>{
    let result=(||->R<Value>{
        if !local_volume(save){return bad("The selected file is not on a supported local volume.")}
        let title_path=deep_title_path_for(save)?;
        let pair=capture_pair(save)?;
        let image_stamp=deep_stamp(&title_path)?;
        if let Some(entry)=cache.entry.as_ref().filter(|e|same_deep_pair(&e.key,&pair,&title_path,&image_stamp)){
            let candidate=validate_deep_summary(entry.value.clone(),&pair.header)?;
            let now=capture_pair(save)?;
            let now_title=deep_title_path_for(save)?;
            if !same_deep_pair(&entry.key,&now,&now_title,&deep_stamp(&now_title)?){return bad("The current story or installed title changed during inspection.")}
            return Ok(candidate)
        }
        let (title,read_stamp)=deep_read(&title_path,TITLE_IMAGE_LENGTH)?;
        if title.len()!=TITLE_IMAGE_LENGTH||read_stamp!=image_stamp||deep_digest(&title)!=TITLE_IMAGE_SHA{
            return bad("The configured local title build is unsupported or changed.")
        }
        let ts=pair.header.date.to_rfc3339_opts(SecondsFormat::Micros,true);
        let value=validate_deep_summary(decode(&title,&pair.encrypted,&ts)?,&pair.header)?;
        drop(title); // no 120 MB image retained beyond authenticated decode
        let now=capture_pair(save)?;
        let now_title=deep_title_path_for(save)?;
        let now_stamp=deep_stamp(&now_title)?;
        let key=deep_key(&pair,title_path,image_stamp);
        if !same_deep_pair(&key,&now,&now_title,&now_stamp){return bad("The current story or installed title changed during inspection.")}
        cache.entry=Some(DeepEntry{key,value:value.clone()});
        Ok(value)
    })();
    if result.is_err(){cache.clear()}
    result
}

pub(crate) fn story_inner(root:&Path)->R<Value>{
    let mut report=story_empty("unavailable");let mut visited=0;
    let profiles=matched(root,&PROFILE,&mut visited)?;
    if profiles.len()!=1{return Ok(story_empty(if profiles.is_empty(){"unavailable"}else{"multiple_profiles"}))}
    let mut groups=Vec::new();
    for container in matched(&profiles[0],&GUID,&mut visited)?{
        groups.extend(matched(&container,&GROUP,&mut visited)?);
        if groups.len()>MAX_SLOTS{return Ok(report)}
    }
    let mut records=Vec::new();let mut unreadable=0usize;
    for group in groups{
        let rec=matched(&group,&VERSION,&mut visited).ok().and_then(|versions|{
            versions.into_iter().max_by_key(|v|v.file_name().and_then(|x|x.to_str()).and_then(|s|s[1..].parse::<u32>().ok()).unwrap_or_default())
        }).and_then(|v|header(&v.join("1")));
        if visited>MAX_VISITS{return Ok(story_empty("unavailable"))}
        if let Some(rec)=rec{records.push(rec)}else{unreadable+=1}
    }
    report["progress_slot_count"]=json!(records.len());report["progress_unreadable_slot_count"]=json!(unreadable);
    if records.is_empty(){return Ok(report)}
    report["progress_status"]=json!("valid");
    report["source_availability"]["save_header"]=json!("available");
    let best_story=records.iter().max_by(|a,b|a.story.total_cmp(&b.story).then_with(||b.story_approx.cmp(&a.story_approx))).unwrap();
    let best_overall=records.iter().max_by(|a,b|a.overall.total_cmp(&b.overall).then_with(||b.overall_approx.cmp(&a.overall_approx))).unwrap();
    report["best_story_progress_percent"]=json!(best_story.story);
    report["best_story_progress_approximate"]=json!(best_story.story_approx);
    report["best_overall_progress_percent"]=json!(best_overall.overall);
    report["best_overall_progress_approximate"]=json!(best_overall.overall_approx);
    let date=records.iter().map(|r|r.date).max().unwrap();
    let latest:Vec<_>=records.iter().filter(|r|r.date==date).collect();
    let first=latest[0];
    if latest.iter().any(|r|!same_observation(first,r)){
        report["progress_status"]=json!("ambiguous_latest");
        // Best figures are independently comparable, but no current basis.
        return Ok(report)
    }
    report["progress_source"]=json!(if first.paired{ASAV_SOURCE}else{SARC_SOURCE});
    report["progress_basis"]=json!(first.basis);
    report["progress_percent"]=json!(first.display());
    report["progress_approximate"]=json!(first.display_approx());
    report["story_progress_percent"]=json!(first.story);
    report["story_progress_approximate"]=json!(first.story_approx);
    report["overall_progress_percent"]=json!(first.overall);
    report["overall_progress_approximate"]=json!(first.overall_approx);
    report["best_progress_basis"]=json!(first.basis);
    report["best_progress_percent"]=json!(if first.basis=="story"{best_story.story}else{best_overall.overall});
    report["best_progress_approximate"]=json!(if first.basis=="story"{best_story.story_approx}else{best_overall.overall_approx});
    report["progress_saved_utc"]=json!(date.to_rfc3339_opts(SecondsFormat::Micros,true));
    report["current_save_title"]=json!(first.title);
    Ok(report)
}
fn story(root:&Path)->Value{
    if !local_abs(root){return story_empty("unavailable")}
    let Some(title)=root.parent() else{return story_empty("unavailable")};
    let names=[root.file_name(),title.file_name(),title.parent().and_then(Path::file_name),
        title.parent().and_then(Path::parent).and_then(Path::file_name)];
    let Some(names)=names.into_iter().map(|x|x.and_then(|n|n.to_str())).collect::<Option<Vec<_>>>() else{return story_empty("unavailable")};
    if !names[0].eq_ignore_ascii_case("saves")||!TITLE_ID.is_match(names[1])||!names[2].eq_ignore_ascii_case("data")||!supported_runner_dir(names[3]){return story_empty("unavailable")}
    story_inner(root).unwrap_or_else(|_|story_empty("unavailable"))
}
fn read_stats_at(save_dir:&Path,base:&Path)->Value{
    let mut out=empty();
    let Some(selected)=candidate(save_dir,base) else{return out};
    if ordinary(&selected,true).is_err(){return out}
    let rows=records(base);
    let mut by_file:BTreeMap<String,(Value,Option<String>)>=BTreeMap::new();
    for (path,row) in &rows{
        if !same_path(path,&selected){continue}
        let Some(when)=utc(row.get("CreatedUtc"))else{continue};
        let Some(file)=row.get("File").and_then(Value::as_str).filter(|s|BACKUP_NAME.is_match(s))else{continue};
        let key=file.to_ascii_lowercase();
        let info=json!({"created_utc":when,"saved_utc":utc(row.get("SavedAtUtc")),
            "slots":number(row.get("SlotsInSave"),100000),"bytes":number(row.get("Bytes"),MAX_SAFE_INT),
            "manual":row.get("Manual").and_then(Value::as_bool)});
        let title=row.get("Title").and_then(Value::as_str).and_then(|s|safe_title(s,144));
        if by_file.get(&key).is_none_or(|(v,_)|v["created_utc"].as_str()<Some(when.as_str())){
            by_file.insert(key,(info,title));
        }
    }
    let sr=story(&selected);out.as_object_mut().unwrap().extend(sr.as_object().unwrap().clone());
    if !by_file.is_empty(){
        let mut rows_sorted:Vec<_>=by_file.into_values().collect();
        rows_sorted.sort_by(|a,b|b.0["created_utc"].as_str().cmp(&a.0["created_utc"].as_str()));
        let latest=rows_sorted.iter().max_by(|a,b|(a.0["saved_utc"].as_str().unwrap_or(""),a.0["created_utc"].as_str().unwrap_or(""))
            .cmp(&(b.0["saved_utc"].as_str().unwrap_or(""),b.0["created_utc"].as_str().unwrap_or("")))).unwrap();
        out["source_availability"]["launcher_metadata"]=json!("available");
        out["available"]=json!(true);out["last_saved_utc"]=latest.0["saved_utc"].clone();out["slot_count"]=latest.0["slots"].clone();
        out["latest_title"]=json!(latest.1);out["launcher_backup_count"]=json!(rows_sorted.len());
        out["history"]=json!(rows_sorted.iter().take(MAX_HISTORY).map(|(r,_)|r).collect::<Vec<_>>());
        if unique_paths(&rows).len()==1{
            if let Some(doc)=json_file(&base.join("AmericasLauncher").join("config.json"),CONFIG_LIMIT){
                if let Some(runner)=doc.get("PlayTime").and_then(|x|x.get("vodka")).filter(|v|v.is_object()){
                    out["playtime_seconds"]=number(runner.get("Seconds"),MAX_SAFE_INT);out["last_played"]=json!(utc(runner.get("LastPlayed")));
                }
            }
        }
    }else if !sr["progress_percent"].is_null()||!sr["best_progress_percent"].is_null(){out["available"]=json!(true)}
    if sr["progress_saved_utc"].is_string(){out["last_saved_utc"]=sr["progress_saved_utc"].clone();out["latest_title"]=sr["current_save_title"].clone()}
    out
}
pub fn read_stats(save_dir:&Path)->R<Value>{
    if crate::runner_discovery::is_extended_path(save_dir){
        if let Some(row)=crate::runner_discovery::candidate_for_path(save_dir).filter(|r|r["readOnlyEligible"]==true){
            let mut out=empty();
            let sr=story_inner(save_dir)?;
            out.as_object_mut().unwrap().extend(sr.as_object().unwrap().clone());
            out["source"]=row["runnerName"].clone();
            let clock=crate::runner_discovery::launcher_counter(&row,roaming_data().as_deref());
            if let Some(seconds)=clock{
                out["playtime_seconds"]=json!(seconds);
                out["playtime_source"]=json!("vodka_launcher");
            }
            out["available"]=json!(clock.is_some()||sr["progress_percent"].is_number()||sr["best_progress_percent"].is_number());
            out["last_saved_utc"]=sr["progress_saved_utc"].clone();
            out["latest_title"]=sr["current_save_title"].clone();
            return Ok(out)
        }
        return Ok(empty())
    }
    if let Some(base)=compatible_base(save_dir){return Ok(read_stats_at(save_dir,&base))}
    Ok(empty())
}


const MAX_PHOTO_FILE:usize=4*1024*1024;
const MAX_JPEG:usize=3*1024*1024;
const MAX_GALLERY_TOTAL:u64=24*1024*1024;
const MAX_PHOTOS:usize=64;
const MAX_GALLERY_ENTRIES:usize=1024;
const MAX_SEGMENTS:usize=512;
const MAX_DIM:u32=4096;
const MAX_PIXELS:u32=8_000_000;
static PHOTO_ID:LazyLock<Regex>=LazyLock::new(||Regex::new(r"^GA(?:411|412|811|812)_[0-9]{1,30}$").unwrap());
pub fn is_photo_id(value:&str)->bool{PHOTO_ID.is_match(value)}
fn storage(save_dir:&Path,base:&Path)->Option<PathBuf>{
    let s=candidate(save_dir,base)?;ordinary(&s,true).ok()?;
    let folder=s.parent()?.join("storage");ordinary(&folder,true).ok()?;Some(folder)
}
struct Jpeg{data:Vec<u8>,width:u32,height:u32}
fn jpeg_at(raw:&[u8],start:usize)->Option<Jpeg>{
    let mut pos=start.checked_add(2)?;
    let mut dims=None;let mut scan=false;
    let mut out=vec![0xff,0xd8];
    let mut n=0usize;
    while pos<raw.len()&&pos-start<=MAX_JPEG{
        n+=1;if n>MAX_SEGMENTS||raw[pos]!=0xff{return None}
        let begin=pos;
        while pos<raw.len()&&raw[pos]==0xff{pos+=1}
        let marker=*raw.get(pos)?;pos+=1;
        if marker==0xd9{
            let (width,height)=dims?;
            if !scan{return None}
            out.extend_from_slice(&[0xff,0xd9]);
            if out.len()>MAX_JPEG{return None}
            return Some(Jpeg{data:out,width,height})
        }
        if matches!(marker,0|1|0xd8|0xd0..=0xd7){return None}
        let length=u16::from_be_bytes(raw.get(pos..pos+2)?.try_into().ok()?) as usize;
        let end=pos.checked_add(length)?;
        if length<2||end>raw.len()||end-start>MAX_JPEG{return None}
        let data=&raw[pos+2..end];
        if !matches!(marker,0xc0..=0xc2|0xc4|0xda|0xdb|0xdd|0xfe|0xe0..=0xef){return None}
        if matches!(marker,0xc0..=0xc2){
            if dims.is_some()||data.len()<6||data[0]!=8{return None}
            let h=u16::from_be_bytes([data[1],data[2]]) as u32;
            let w=u16::from_be_bytes([data[3],data[4]]) as u32;
            let channels=data[5] as usize;
            if w==0||h==0||w>MAX_DIM||h>MAX_DIM||w*h>MAX_PIXELS||!matches!(channels,1|3)||data.len()!=6+3*channels{return None}
            dims=Some((w,h));
        }
        // Strip every metadata segment except fixed no-thumbnail JFIF/Adobe
        // markers required for conventional color interpretation.
        let mut keep=!matches!(marker,0xe0..=0xef|0xfe);
        if marker==0xe0&&data.len()==14&&data.starts_with(b"JFIF\0")&&data.ends_with(&[0,0]){keep=true}
        if marker==0xee&&data.len()==12&&data.starts_with(b"Adobe"){keep=true}
        if keep{out.extend_from_slice(&raw[begin..end])}
        pos=end;
        if marker!=0xda{continue}
        if dims.is_none()||data.len()<6||!matches!(data[0],1..=3)||data.len()!=4+2*data[0] as usize{return None}
        scan=true;let scan_start=pos;
        let mut found=false;
        while pos<raw.len()&&pos-start<=MAX_JPEG{
            let bound=raw.len().min(start+MAX_JPEG+1);
            let ff=pos+raw.get(pos..bound)?.iter().position(|v|*v==0xff)?;
            let mut next=ff+1;
            while next<raw.len()&&raw[next]==0xff{next+=1}
            let code=*raw.get(next)?;
            if code==0||matches!(code,0xd0..=0xd7){pos=next+1;continue}
            if ff==scan_start{return None}
            out.extend_from_slice(&raw[scan_start..ff]);pos=ff;found=true;break
        }
        if !found{return None}
    }
    None
}
fn extract_jpeg(raw:&[u8])->Option<Jpeg>{
    let mut offset=0usize;
    for _ in 0..8{
        let start=offset+raw.get(offset..)?.windows(2).position(|w|w==[0xff,0xd8])?;
        if let Some(jpeg)=jpeg_at(raw,start){return Some(jpeg)}
        offset=start+2;
    }
    None
}
fn photo(folder:&Path,id:&str)->R<Jpeg>{
    if !is_photo_id(id){return bad("No compatible local game photo selected.")}
    let raw=checked_read(&folder.join(id),MAX_PHOTO_FILE)
        .map_err(|_|StatsError("Game photo is missing, unsupported or inaccessible."))?;
    extract_jpeg(&raw).ok_or(StatsError("Game photo is missing, unsupported or inaccessible."))
}
fn list_photos_at(save_dir:&Path,base:&Path)->Value{
    let empty=|truncated:bool|json!({"photos":[],"truncated":truncated});
    let Some(folder)=storage(save_dir,base)else{return empty(false)};
    let Ok(entries)=fs::read_dir(&folder)else{return empty(false)};
    let mut names=Vec::new();
    for (n,e) in entries.enumerate(){
        if n>=MAX_GALLERY_ENTRIES{return empty(true)}
        let Ok(e)=e else{return empty(false)};
        if let Ok(name)=e.file_name().into_string(){if is_photo_id(&name){names.push(name)}}
    }
    names.sort_by(|a,b|b.cmp(a));
    let mut truncated=names.len()>MAX_PHOTOS;
    let mut budget=0u64;let mut photos=Vec::new();
    for id in names.into_iter().take(MAX_PHOTOS){
        let Ok(m)=ordinary(&folder.join(&id),false)else{continue};
        if m.len()>MAX_PHOTO_FILE as u64{continue}
        budget+=m.len();if budget>MAX_GALLERY_TOTAL{truncated=true;break}
        if let Ok(jpg)=photo(&folder,&id){photos.push(json!({"id":id,"width":jpg.width,"height":jpg.height}))}
    }
    json!({"photos":photos,"truncated":truncated})
}
pub fn list_photos(save_dir:&Path)->R<Value>{Ok(compatible_base(save_dir).map_or_else(||json!({"photos":[],"truncated":false}),|base|list_photos_at(save_dir,&base)))}
fn read_photo_at(save_dir:&Path,id:&str,base:&Path)->R<Value>{
    let folder=storage(save_dir,base).ok_or(StatsError("No compatible local game photo selected."))?;
    let jpg=photo(&folder,id)?;
    Ok(json!({"id":id,"width":jpg.width,"height":jpg.height,"data_uri":format!("data:image/jpeg;base64,{}",STANDARD.encode(jpg.data))}))
}
pub fn read_photo(save_dir:&Path,id:&str)->R<Value>{
    if !is_photo_id(id){return bad("No compatible local game photo selected.")}
    let base=compatible_base(save_dir).ok_or(StatsError("No compatible local game photo selected."))?;
    read_photo_at(save_dir,id,&base)
}


// Explicitly chosen *plain JSON* only. The 67 stat identifiers and report
// fields are public schema facts from the previous reviewed implementation:
// LeonidaSaveEditor source 7b1ffea9b85dec50a6037d3236df1a23227b735b (MIT);
// Save Garage progress-format docs d0eb3fda972e5bd9cd8600da6db3a061d503a198.
// No editor, encrypted containers, game assets or cryptographic keys are used.
const MAX_EXPORT:usize=16*1024*1024;
const MAX_BLOCKS:usize=4096;
const MAX_ROWS:usize=100_000;
const MAX_CATEGORIES:usize=256;
const MAX_REPORT_ITEMS:usize=20_000;
const MAX_NAMED_MISSIONS:usize=2_000;
const SOURCE:&str="LeonidaSaveEditor JSON (user supplied)";
const REPORT_SOURCE:&str="Save Garage progress JSON (user supplied)";
const STAT_BLOCK:&str="$0x0635cbd9";
const BASES:&str="$0x50983a95";
const QUALIFIERS:&str="$0x592f1d24";
const OWNERS:&str="$0xe93457ea";
const BASE_INDEX:&str="$0x92f37a48";
const QUAL_INDEX:&str="$0x4d20ff5b";
const OWNER_INDEX:&str="$0x46be9d78";
const STAT_VALUE:&str="$0x450ce2f0";
const TABLE_KEYS:[&str;4]=[BASE_INDEX,QUAL_INDEX,OWNER_INDEX,STAT_VALUE];
#[derive(Clone,Copy)]
enum Kind{Time,Count,Percent,Distance}
const FIELDS:&[((u32,u32,u32), &[&str],Kind)]=&[
    ((0xFCF37417,0x00000000,0x5B5EEFFE), &["totalPlaytimeSeconds"], Kind::Time),
    ((0xFCF37417,0x00000000,0x99B6B6DC), &["togetherPlaytimeSeconds"], Kind::Time),
    ((0xD3526971,0x00000000,0x5B5EEFFE), &["overallPercent"], Kind::Percent),
    ((0xD3526971,0xAE6E9C22,0x5B5EEFFE), &["storyPercent"], Kind::Percent),
    ((0x2494118A,0x00000000,0x5B5EEFFE), &["missions", "optionalTasksCompleted"], Kind::Count),
    ((0xFCF37417,0x00000000,0x25350E5C), &["characters", "jason", "playtimeSeconds"], Kind::Time),
    ((0x6A2101EE,0x151FA137,0x25350E5C), &["characters", "jason", "cardioLevelUps"], Kind::Count),
    ((0x6A2101EE,0xBA36579A,0x25350E5C), &["characters", "jason", "strengthLevelUps"], Kind::Count),
    ((0x6A2101EE,0xE391E9E5,0x25350E5C), &["characters", "jason", "focusLevelUps"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0x25350E5C), &["characters", "jason", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0x25350E5C), &["characters", "jason", "soloMeditations"], Kind::Count),
    ((0xFCF37417,0x00000000,0xB3634B85), &["characters", "lucia", "playtimeSeconds"], Kind::Time),
    ((0x6A2101EE,0x151FA137,0xB3634B85), &["characters", "lucia", "cardioLevelUps"], Kind::Count),
    ((0x6A2101EE,0xBA36579A,0xB3634B85), &["characters", "lucia", "strengthLevelUps"], Kind::Count),
    ((0x6A2101EE,0xE391E9E5,0xB3634B85), &["characters", "lucia", "focusLevelUps"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0xB3634B85), &["characters", "lucia", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0xB3634B85), &["characters", "lucia", "soloMeditations"], Kind::Count),
    ((0xD27AC355,0x36EFDB93,0x5B5EEFFE), &["activities", "distanceMeters", "walking"], Kind::Distance),
    ((0xD27AC355,0x68AB84B5,0x5B5EEFFE), &["activities", "distanceMeters", "running"], Kind::Distance),
    ((0xD27AC355,0x5DA2A411,0x5B5EEFFE), &["activities", "distanceMeters", "swimming"], Kind::Distance),
    ((0xD27AC355,0x8B00064C,0x5B5EEFFE), &["activities", "distanceMeters", "landVehicle"], Kind::Distance),
    ((0xD27AC355,0x001DB47A,0x5B5EEFFE), &["activities", "distanceMeters", "watercraft"], Kind::Distance),
    ((0xD27AC355,0x4538C3B2,0x5B5EEFFE), &["activities", "distanceMeters", "aircraft"], Kind::Distance),
    ((0xD27AC355,0x5B5D91FD,0x5B5EEFFE), &["activities", "distanceMeters", "parachute"], Kind::Distance),
    ((0xD27AC355,0xA2663418,0x5B5EEFFE), &["activities", "distanceMeters", "underwater"], Kind::Distance),
    ((0x85715126,0x612920B7,0x5B5EEFFE), &["activities", "fishCaught"], Kind::Count),
    ((0xE07DDDC2,0x00000000,0x5B5EEFFE), &["activities", "meditationSpotsCompleted"], Kind::Count),
    ((0x2BECC89C,0x00000000,0x5B5EEFFE), &["activities", "gymMemberships"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0x5B5EEFFE), &["activities", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0x5B5EEFFE), &["activities", "meditations"], Kind::Count),
    ((0x6B8C17A2,0x612920B7,0x5B5EEFFE), &["activities", "fishingSpeciesCaught"], Kind::Count),
    ((0x692FF164,0x612920B7,0x5B5EEFFE), &["activities", "fishLost"], Kind::Count),
    ((0xD70BB3FC,0x00000000,0x5B5EEFFE), &["activities", "uniqueRacesWon"], Kind::Count),
    ((0x44C9B543,0x3CD8DD9F,0x5B5EEFFE), &["activities", "stuntJumpsCompleted"], Kind::Count),
    ((0x725CE4E1,0x3CD8DD9F,0x5B5EEFFE), &["activities", "stuntJumpsDiscovered"], Kind::Count),
    ((0x44C9B543,0x0A1A8FE7,0x5B5EEFFE), &["activities", "stuntsCompleted"], Kind::Count),
    ((0xA1A4B648,0x00000000,0x5B5EEFFE), &["activities", "challengesCompleted"], Kind::Count),
    ((0x41F14D28,0x57682BAB,0x5B5EEFFE), &["activities", "basketballHoops"], Kind::Count),
    ((0x358351B9,0xA34B1939,0x5B5EEFFE), &["activities", "foodEaten"], Kind::Count),
    ((0x358351B9,0x543652CE,0x5B5EEFFE), &["activities", "drinksConsumed"], Kind::Count),
    ((0x348D8FA4,0x08DCB100,0x5B5EEFFE), &["transport", "taxisTaken"], Kind::Count),
    ((0x348D8FA4,0x1A10B2A1,0x5B5EEFFE), &["transport", "publicTransitTaken"], Kind::Count),
    ((0x348D8FA4,0x2C71251F,0x5B5EEFFE), &["transport", "vehiclesRented"], Kind::Count),
    ((0x348D8FA4,0x57C2E5F7,0x5B5EEFFE), &["transport", "rideshareTrips"], Kind::Count),
    ((0x348D8FA4,0xB6BBEFD4,0x5B5EEFFE), &["transport", "vehicleRecharges"], Kind::Count),
    ((0x348D8FA4,0xF29E8AD2,0x5B5EEFFE), &["transport", "vehicleRefuels"], Kind::Count),
    ((0x348D8FA4,0xEEF65FE1,0x5B5EEFFE), &["transport", "vehiclesRegistered"], Kind::Count),
    ((0xC11DBDDF,0x00000000,0x5B5EEFFE), &["transport", "garagesOwned"], Kind::Count),
    ((0x9AFE26CC,0xDD245B9C,0x5B5EEFFE), &["transport", "standoutVehiclesFound"], Kind::Count),
    ((0xD3526971,0x064B814A,0x5B5EEFFE), &["checklist", "kentonSets"], Kind::Percent),
    ((0xD3526971,0x09055145,0x5B5EEFFE), &["checklist", "collectibleCardSets"], Kind::Percent),
    ((0xD3526971,0x3854E2D1,0x5B5EEFFE), &["checklist", "wainkLocations"], Kind::Percent),
    ((0xD3526971,0x3C1FF692,0x5B5EEFFE), &["checklist", "underwaterDiscoveries"], Kind::Percent),
    ((0xD3526971,0xA224761E,0x5B5EEFFE), &["checklist", "magazinesBooksComics"], Kind::Percent),
    ((0xD3526971,0x8B41AF94,0x5B5EEFFE), &["checklist", "discoveredStyles"], Kind::Percent),
    ((0xD3526971,0x785B43AA,0x5B5EEFFE), &["checklist", "raceChallengeGoldMedals"], Kind::Percent),
    ((0xD3526971,0xE92206E3,0x5B5EEFFE), &["checklist", "videoGames"], Kind::Percent),
    ((0xD3526971,0xDA956BAB,0x5B5EEFFE), &["checklist", "poolOpponents"], Kind::Percent),
    ((0xD3526971,0xEF2D00A2,0x5B5EEFFE), &["checklist", "miniGolf"], Kind::Percent),
    ((0xD3526971,0xED95C41D,0x5B5EEFFE), &["checklist", "droneTrials"], Kind::Percent),
    ((0xD3526971,0x7FDAF325,0x5B5EEFFE), &["checklist", "baseModelVehicles"], Kind::Percent),
    ((0xD3526971,0xE759C3F0,0x5B5EEFFE), &["checklist", "animals"], Kind::Percent),
    ((0xD3526971,0xD70BB3FC,0x5B5EEFFE), &["checklist", "uniqueRaces"], Kind::Percent),
    ((0xD3526971,0xE07DDDC2,0x5B5EEFFE), &["checklist", "meditationSpots"], Kind::Percent),
    ((0xD3526971,0x0A1A8FE7,0x5B5EEFFE), &["checklist", "stunts"], Kind::Percent),
    ((0xD3526971,0xA1A4B648,0x5B5EEFFE), &["checklist", "challenges"], Kind::Percent),
    ((0xD3526971,0x57682BAB,0x5B5EEFFE), &["checklist", "basketballHoops"], Kind::Percent),
];
const REPORT_CHECKLIST:&[(&str,&str)]=&[
    ("kenton","kentonSets"),
    ("cardsets","collectibleCardSets"),
    ("waink","wainkLocations"),
    ("underwater","underwaterDiscoveries"),
    ("magazines","magazinesBooksComics"),
    ("styles","discoveredStyles"),
    ("racechallenges","raceChallengeGoldMedals"),
    ("videogames","videoGames"),
    ("pool","poolOpponents"),
    ("minigolf","miniGolf"),
    ("drones","droneTrials"),
    ("vehicles","baseModelVehicles"),
    ("animals","animals"),
    ("races","uniqueRaces"),
    ("meditation","meditationSpots"),
    ("stunts","stunts"),
    ("challenges","challenges"),
    ("hoops","basketballHoops"),
    ("optionaltasks","optionalTasks"),
];


fn value_at<'a>(v:&'a Value,key:&str)->R<&'a Value>{
    // Only named known schema fields; no arbitrary recursive search.
    v.get(key).ok_or(StatsError("Required statistics field is missing."))
}
fn u32_value(v:&Value)->R<u32>{
    v.as_u64().and_then(|n|u32::try_from(n).ok()).ok_or(StatsError("Invalid numeric stat identifier."))
}
fn index(table:&[Value],v:&Value)->R<u32>{
    let n=v.as_u64().and_then(|n|usize::try_from(n).ok()).ok_or(StatsError("Statistics table index is out of range."))?;
    u32_value(table.get(n).ok_or(StatsError("Statistics table index is out of range."))?)
}
fn metric(v:&Value,kind:Kind)->R<Value>{
    match kind{
        Kind::Time=>{
            let n=v.as_u64().filter(|n|*n<=MAX_SAFE_INT).ok_or(StatsError("Invalid playtime counter in selected export."))?;
            Ok(json!(n as f64/1000.0))
        },
        Kind::Count=>Ok(json!(v.as_u64().filter(|n|*n<=u32::MAX as u64).ok_or(StatsError("Invalid activity counter in selected export."))?)),
        Kind::Percent|Kind::Distance=>{
            let max=if matches!(kind,Kind::Percent){100.0}else{1e12};
            let x=v.as_f64().filter(|n|n.is_finite()&&*n>=0.0&&*n<=max).ok_or(StatsError("Invalid numeric metric in selected export."))?;
            Ok(json!(x))
        }
    }
}
fn set_path(root:&mut Value,path:&[&str],v:Value){
    let mut node=root;
    for key in &path[..path.len()-1]{if node.is_null(){*node=json!({})}node=&mut node[*key]}
    if node.is_null(){*node=json!({})}
    node[path[path.len()-1]]=v;
}
fn blank(source:&str)->Value{
    let mut out=json!({"schemaVersion":1,"source":source,
        "importedAt":Utc::now().to_rfc3339_opts(SecondsFormat::Secs,true),
        "verifiedSaveTimestamp":null,"reportedExportedAt":null,
        "storyPercent":null,"overallPercent":null,"totalPlaytimeSeconds":null,"togetherPlaytimeSeconds":null,
        "characters":{"jason":{},"lucia":{}},"activities":{"distanceMeters":{}},"transport":{},"checklist":{"optionalTasks":null},
        "missions":{"optionalTasksCompleted":null,"storyMissions":null,"sideMissions":null,"storyMissionsReportedCompleted":null,
            "storyMissionsReportedTotal":null,"sideMissionsReportedCompleted":null,"sideMissionsReportedTotal":null},
        "progressCategories":null,"progressMissing":null,
        "warnings":["Unverified external export. Its save timestamp and association with the current save are unknown."]});
    for (_,path,_) in FIELDS{set_path(&mut out,path,Value::Null)}
    out
}
fn warning(out:&mut Value,msg:&str){out["warnings"].as_array_mut().expect("constant warnings array").push(json!(msg));}
fn section(root:&Value)->R<&Map<String,Value>>{
    let blocks=root.get("CodeSaveBlocks").and_then(Value::as_array).ok_or(StatsError("Plain JSON save export with CodeSaveBlocks required."))?;
    if blocks.len()>MAX_BLOCKS{return bad("Too many code save blocks.")}
    let mut candidate=None;
    for wrapper in blocks{
        let w=wrapper.as_object().ok_or(StatsError("Unsupported code-save block layout."))?;
        for group in w.values(){
            if let Some(stat)=group.as_object().and_then(|g|g.get(STAT_BLOCK)){
                if candidate.is_some(){return bad("Ambiguous duplicate statistics block.")}
                candidate=Some(stat);
            }
        }
    }
    candidate.and_then(Value::as_object).ok_or(StatsError("No recognized statistics block in this JSON export."))
}
fn col(v:Option<&Value>)->R<&[Value]>{
    let v=v.ok_or(StatsError("Invalid statistics column."))?;
    let v=if v.is_object(){v.get("$data").ok_or(StatsError("Invalid statistics column."))?}else{v};
    v.as_array().map(|a|a.as_slice()).ok_or(StatsError("Invalid statistics column."))
}
fn normalize_editor(root:&Value)->R<Value>{
    let sec=section(root)?;
    let bases=col(sec.get(BASES))?;let qualifiers=col(sec.get(QUALIFIERS))?;let owners=col(sec.get(OWNERS))?;
    for dictionary in [bases,qualifiers,owners]{
        if dictionary.len()>MAX_ROWS{return bad("Statistics identifier table exceeds size limit.")}
        for n in dictionary{u32_value(n)?;}
    }
    let mut out=blank(SOURCE);let mut found=HashSet::new();let mut rows=0usize;
    for table in sec.values().filter_map(Value::as_object){
        if !TABLE_KEYS.iter().any(|k|table.contains_key(*k)){continue}
        if !TABLE_KEYS.iter().all(|k|table.contains_key(*k)){return bad("Incomplete statistics table.")}
        let bi=col(table.get(BASE_INDEX))?;let qi=col(table.get(QUAL_INDEX))?;
        let oi=col(table.get(OWNER_INDEX))?;let values=col(table.get(STAT_VALUE))?;
        if [bi.len(),qi.len(),oi.len()].iter().any(|n|*n!=values.len()){return bad("Statistics column lengths disagree.")}
        rows=rows.checked_add(values.len()).ok_or(StatsError("Too many statistics rows."))?;
        if rows>MAX_ROWS{return bad("Too many statistics rows.")}
        for i in 0..values.len(){
            let key=(index(bases,&bi[i])?,index(qualifiers,&qi[i])?,index(owners,&oi[i])?);
            let Some((_,target,kind))=FIELDS.iter().find(|f|f.0==key)else{continue};
            if !found.insert(key){return bad("Duplicate or ambiguous recognized statistic.")}
            set_path(&mut out,target,metric(&values[i],*kind)?);
        }
    }
    if found.is_empty(){return bad("No recognized metrics found in the selected JSON export.")}
    if found.len()<FIELDS.len(){warning(&mut out,"Some metrics are absent. Missing values are unknown, not zero.")}
    if !out["missions"]["optionalTasksCompleted"].is_null(){warning(&mut out,"The optional-task counter may lag behind the game records; it is not the number of all side missions.")}
    Ok(out)
}
static REPORT_ID:LazyLock<Regex>=LazyLock::new(||Regex::new(r"^[A-Za-z0-9][A-Za-z0-9_.:-]{0,159}$").unwrap());
static REPORT_TIME:LazyLock<Regex>=LazyLock::new(||Regex::new(r"^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}Z$").unwrap());
fn report_id(v:Option<&Value>)->R<&str>{
    v.and_then(Value::as_str).filter(|s|REPORT_ID.is_match(s)).ok_or(StatsError("Invalid progress report identifier."))
}
fn report_name(v:Option<&Value>)->R<&str>{
    v.and_then(Value::as_str).filter(|s|!s.trim().is_empty()&&s.chars().count()<=256&&!s.contains(['<','>'])
        &&!NON_PRINTING.is_match(s)&&!s.chars().any(|c|c!=' '&&c.is_whitespace()))
        .ok_or(StatsError("Invalid progress report display name."))
}
fn report_rows<'a>(root:&'a Value,key:&str,limit:usize)->R<&'a [Value]>{
    root.get(key).and_then(Value::as_array).filter(|a|a.len()<=limit).map(|a|a.as_slice()).ok_or(StatsError("Invalid or oversized progress report section."))
}
fn mission_category(k:&str)->Option<&'static str>{
    match k{"story-missions"=>Some("storyMissions"),"side-missions"=>Some("sideMissions"),_=>None}
}
struct Category{
    value:Value,reported_done:u64,total:u64,listed:bool,
    count:u64,completed:u64,missions:Vec<Value>
}
fn normalize_report(root:&Value)->R<Value>{
    if root.get("version").and_then(Value::as_u64)!=Some(1)||root.get("game").and_then(Value::as_str)!=Some("Grand Theft Auto VI")
        ||root.get("mode").and_then(Value::as_str)!=Some("story")
        ||root.get("app").and_then(|a|a.get("name")).and_then(Value::as_str)!=Some("Save Garage")
        ||root.get("CodeSaveBlocks").is_some(){return bad("Unsupported or mixed progress report format/version.")}
    let mut out=blank(REPORT_SOURCE);
    let timestamp=root.get("exportedAt").and_then(Value::as_str).filter(|s|REPORT_TIME.is_match(s)&&utc(Some(&json!(s))).is_some())
        .ok_or(StatsError("Invalid progress report export timestamp."))?;
    out["reportedExportedAt"]=json!(timestamp);
    if let Some(overall)=root.get("overall").filter(|v|!v.is_null()){
        let value=overall.get("percent").ok_or(StatsError("Invalid progress report completion figure."))?;
        if !value.is_null(){out["overallPercent"]=metric(value,Kind::Percent)?}
    }
    let mut seen=HashSet::new();
    for row in report_rows(root,"checklist",MAX_CATEGORIES)?{
        if !row.is_object(){return bad("Invalid progress checklist entry.")}
        let key=report_id(row.get("id"))?;
        if !seen.insert(key){return bad("Duplicate progress checklist entry.")}
        let target=REPORT_CHECKLIST.iter().find(|(k,_)|*k==key).map(|(_,n)|*n);
        if key=="story"||target.is_some(){
            if let Some(v)=row.get("percent").filter(|x|!x.is_null()){
                let n=metric(v,Kind::Percent)?;
                if key=="story"{out["storyPercent"]=n}else if let Some(t)=target{out["checklist"][t]=n}
            }
        }
    }
    let mut keys=BTreeMap::new();let mut categories=Vec::new();
    for row in report_rows(root,"categories",MAX_CATEGORIES)?{
        if !row.is_object(){return bad("Invalid progress category.")}
        let key=report_id(row.get("id"))?;
        if keys.insert(key,categories.len()).is_some(){return bad("Duplicate progress category.")}
        let name=report_name(row.get("name"))?;
        let section=row.get("section").and_then(Value::as_str).filter(|s|matches!(*s,"stunts"|"collectibles"|"activities"|"crime"|"missions"|"other"))
            .ok_or(StatsError("Invalid progress category metadata."))?;
        let listed=row.get("listed").and_then(Value::as_bool).ok_or(StatsError("Invalid progress category metadata."))?;
        let done=metric(value_at(row,"done")?,Kind::Count)?.as_u64().unwrap();
        let total=metric(value_at(row,"total")?,Kind::Count)?.as_u64().unwrap();
        if done>total||total>MAX_REPORT_ITEMS as u64{return bad("Invalid progress report category count.")}
        if mission_category(key).is_some()&&section!="missions"{return bad("Invalid mission category metadata.")}
        categories.push(Category{value:json!({"id":key,"name":name,"section":section,"completed":done,"reportedTotal":total,"listed":listed}),
            reported_done:done,total,listed,count:0,completed:0,missions:vec![]});
    }
    let mut item_ids=HashSet::new();
    for row in report_rows(root,"items",MAX_REPORT_ITEMS)?{
        if !row.is_object(){return bad("Invalid progress report item.")}
        let key=report_id(row.get("category"))?;let item=report_id(row.get("id"))?;
        let pos=*keys.get(key).ok_or(StatsError("Invalid or duplicate progress report item."))?;
        let category=&mut categories[pos];
        let done=row.get("done").and_then(Value::as_bool).ok_or(StatsError("Invalid or duplicate progress report item."))?;
        if !category.listed||!item.strip_prefix(key).and_then(|x|x.strip_prefix(':')).is_some_and(|x|!x.is_empty())
            ||!item_ids.insert(item){return bad("Invalid or duplicate progress report item.")}
        let name=report_name(row.get("name"))?;
        category.count+=1;category.completed+=u64::from(done);
        if mission_category(key).is_some(){
            if category.missions.len()>=MAX_NAMED_MISSIONS{return bad("Too many named missions in report.")}
            let kind=row.get("group").and_then(Value::as_str).filter(|s|matches!(*s,"objective"|"mission"|"side mission"|"optional task"));
            category.missions.push(json!({"id":item,"name":name,"completed":done,"kind":kind}));
        }
    }
    for (key,pos) in &keys{
        let c=&categories[*pos];
        if c.listed&&(c.count!=c.total||c.completed!=c.reported_done){return bad("Named progress items disagree with report totals.")}
        if let Some(target)=mission_category(key){
            out["missions"][format!("{target}ReportedCompleted")]=json!(c.reported_done);
            out["missions"][format!("{target}ReportedTotal")]=json!(c.total);
            if c.listed{out["missions"][target]=json!(c.missions)}
        }
    }
    out["progressCategories"]=json!(categories.into_iter().map(|c|c.value).collect::<Vec<_>>());
    let missing=report_rows(root,"missing",MAX_CATEGORIES)?;
    let mut seen_missing=HashSet::new();let mut ids=Vec::new();
    for row in missing{
        let id=report_id(Some(row))?;
        if !seen_missing.insert(id){return bad("Duplicate missing progress section.")}
        ids.push(id)
    }
    out["progressMissing"]=json!(ids);
    if !ids.is_empty(){warning(&mut out,"Some report sections could not be read; unavailable entries are not zero.")}
    warning(&mut out,"Mission and category totals describe this report's coverage, not the complete list of missions in the game.");
    warning(&mut out,"This progress report has no per-character playtime or raw activity counters. A report is not merged with any other export.");
    Ok(out)
}
fn normalize_export(root:&Value)->R<Value>{
    bound(root)?;
    if root.get("format").and_then(Value::as_str)==Some("save-garage-progress"){normalize_report(root)}else{normalize_editor(root)}
}
pub fn read_export(path:&Path)->R<Value>{
    if path.extension().and_then(|n|n.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("json")){
        return bad("Only a previously exported .json file is accepted.")
    }
    if !local_abs(path){return bad("Only a local JSON file is accepted.")}
    let raw=checked_read(path,MAX_EXPORT)?;
    if raw.is_empty(){return bad("The JSON export must be nonempty and at most 16 MiB.")}
    normalize_export(&json_bytes(&raw)?)
}


#[cfg(test)]
mod tests{
    use super::*;
    use tempfile::{TempDir,tempdir};
    fn setup()->(TempDir,PathBuf,PathBuf){
        let tmp=tempdir().unwrap();
        let base=tmp.path().canonicalize().unwrap();
        // Windows std::canonicalize yields verbatim prefix; choose the ordinary
        // original rooted temp path used by the app instead.
        #[cfg(windows)] let base=tmp.path().to_path_buf();
        let save=base.join("vodka/data/0123ABCD/saves");
        fs::create_dir_all(&save).unwrap();(tmp,base,save)
    }
    fn put(path:&Path,bytes:&[u8]){fs::create_dir_all(path.parent().unwrap()).unwrap();fs::write(path,bytes).unwrap()}
    fn put_json(path:&Path,value:&Value){put(path,&serde_json::to_vec(value).unwrap())}
    fn header_bytes(timestamp:i64,fraction:f64,title:&str)->Vec<u8>{
        let mut v=vec![0u8;296];
        let exact=(fraction*100.0) as f32;
        let quant=(fraction*127.0).round() as u32;
        let menu=(quant<<25)|(quant<<18);
        v[0..4].copy_from_slice(&6u32.to_le_bytes());
        v[4..8].copy_from_slice(&400u32.to_le_bytes());
        v[16..24].copy_from_slice(&timestamp.to_le_bytes());
        v[24..28].copy_from_slice(&menu.to_le_bytes());
        v[28..32].copy_from_slice(&400u32.to_le_bytes());
        v[32..36].copy_from_slice(&500u32.to_le_bytes());
        for (i,u) in title.encode_utf16().enumerate(){v[36+i*2..38+i*2].copy_from_slice(&u.to_le_bytes())}
        // Test-only envelope: fixture completion float for the paired clear
        // synthetic ASAV header. slot() consumes it before writing blob 1.
        v.extend(exact.to_le_bytes());v
    }
    fn fixture_pair(menu:&[u8],exact:f32)->Vec<u8>{
        let mut h=vec![0u8;400];
        h[0..4].copy_from_slice(b"ASAV");
        for (i,v) in [(4,2u32),(8,1),(12,3),(20,368),(0x168,400)]{h[i..i+4].copy_from_slice(&v.to_le_bytes())}
        h[0x18..0x1c].copy_from_slice(&menu[28..32]);h[0x1c..0x20].copy_from_slice(&menu[32..36]);
        h[0x20..0x28].copy_from_slice(&menu[16..24]);h[0x28..0x128].copy_from_slice(&menu[36..292]);
        h[0x154..0x158].copy_from_slice(&menu[24..28]);h[0x158..0x15c].copy_from_slice(&exact.to_le_bytes());
        let hash=jenkins_signed(&h[..368],0x4bf672ed);h[0x160..0x164].copy_from_slice(&hash.to_le_bytes());h
    }
    fn day(day:u32)->i64{DateTime::parse_from_rfc3339(&format!("2025-01-{day:02}T00:00:00Z")).unwrap().timestamp()}
    fn slot(save:&Path,n:u32,v:u32,raw:&[u8],profile:&str)->PathBuf{
        let d=save.join(profile).join("11111111-2222-4333-8444-555555555555")
            .join(format!("SARC{n:04}~abcdef1234567890")).join(format!("v{v}"));
        if raw.len()==300{
            let menu=&raw[..296];let exact=f32::from_le_bytes(raw[296..300].try_into().unwrap());
            put(&d.join("1"),menu);put(&d.join("0"),&fixture_pair(menu,exact));
        }else{put(&d.join("1"),raw);put(&d.join("0"),b"SYNTHETIC INVALID HEADER")}
        for f in ["blobs","manifest"]{put(&d.join(f),b"SYNTHETIC DO NOT USE")}
        d
    }
    const PROFILE_FIXTURE:&str="1234567890abcdef";
    #[test]fn live_latest_and_best_are_distinct(){
        let (_t,_b,s)=setup();
        slot(&s,1,2,&header_bytes(day(4),0.375,"Current"),PROFILE_FIXTURE);
        slot(&s,1,1,&header_bytes(day(7),0.75,"Old not read"),PROFILE_FIXTURE);
        slot(&s,2,1,&header_bytes(day(3),0.625,"Higher but older"),PROFILE_FIXTURE);
        let r=story(&s);
        assert_eq!(r["progress_percent"],json!(37.5));assert_eq!(r["best_progress_percent"],json!(62.5));
        assert_eq!(r["progress_slot_count"],2);assert_eq!(r["progress_saved_utc"],"2025-01-04T00:00:00.000000Z");
        assert_eq!(r["current_save_title"],"Current");
        assert_eq!(r["characters"][0]["id"],"jason");assert!(r["characters"][0]["progress_percent"].is_null());
        assert!(r["characters"][1]["money"].is_null());
        assert!(!r.to_string().contains("SYNTHETIC DO NOT USE"));
    }
    #[test]fn newest_corrupt_no_fallback(){
        let (_t,_b,s)=setup();
        slot(&s,1,9,&header_bytes(day(4),0.25,"Older"),PROFILE_FIXTURE);
        slot(&s,1,10,b"wrong size",PROFILE_FIXTURE);
        let r=story(&s);assert!(r["progress_percent"].is_null());assert_eq!(r["progress_unreadable_slot_count"],1);
    }
    #[test]fn invalid_header_date_title_size(){
        let (_t,_b,s)=setup();
        for (i,raw) in [header_bytes(0,0.125,"Invalid"),header_bytes(i64::MAX,0.25,"Invalid"),
            header_bytes(day(2),0.25,"<script>"),vec![b'x';297],vec![b'x';295]].iter().enumerate(){
            slot(&s,(i+1) as u32,1,raw,PROFILE_FIXTURE);
        }
        let r=story(&s);assert_eq!(r["progress_slot_count"],0);assert_eq!(r["progress_unreadable_slot_count"],5);
        assert!(r["best_progress_percent"].is_null());
    }
    #[test]fn zero_and_ambiguous_time(){
        let (_t,_b,s)=setup();slot(&s,1,1,&header_bytes(day(5),0.0,"Zero"),PROFILE_FIXTURE);
        assert_eq!(story(&s)["progress_percent"].as_f64(),Some(0.0));
        slot(&s,2,1,&header_bytes(day(5),0.5,"Another"),PROFILE_FIXTURE);
        let r=story(&s);assert_eq!(r["progress_status"],"ambiguous_latest");assert!(r["progress_percent"].is_null());
        assert_eq!(r["best_story_progress_percent"].as_f64(),Some(50.0));assert!(r["best_progress_percent"].is_null());
    }
    #[test]fn multiple_profile_no_mix(){
        let (_t,_b,s)=setup();slot(&s,1,1,&header_bytes(day(3),0.25,"One"),PROFILE_FIXTURE);
        slot(&s,1,1,&header_bytes(day(4),0.75,"Other"),"abcdef1234567890");
        let r=story(&s);assert_eq!(r["progress_status"],"multiple_profiles");assert!(r["best_progress_percent"].is_null());
    }
    #[cfg(unix)]
    #[test]fn linked_header_and_hardlink_rejected(){
        use std::os::unix::fs::symlink;
        let (_t,b,s)=setup();let d=slot(&s,1,1,&header_bytes(day(3),0.25,"One"),PROFILE_FIXTURE);
        let external=b.join("outside");put(&external,&header_bytes(day(3),0.9,"Not selected"));
        fs::remove_file(d.join("1")).unwrap();symlink(&external,d.join("1")).unwrap();
        assert!(story(&s)["progress_percent"].is_null());
        fs::remove_file(d.join("1")).unwrap();fs::hard_link(&external,d.join("1")).unwrap();
        assert!(story(&s)["progress_percent"].is_null());
    }
    #[test]fn live_header_without_index_record(){
        let (_t,b,s)=setup();slot(&s,1,1,&header_bytes(day(5),0.125,"Live"),PROFILE_FIXTURE);
        let r=read_stats_at(&s,&b);assert_eq!(r["available"],true);assert_eq!(r["progress_percent"],12.5);
        assert_eq!(r["last_saved_utc"],"2025-01-05T00:00:00.000000Z");assert_eq!(r["latest_title"],"Live");
    }
    fn launcher_fixture()->(TempDir,PathBuf,PathBuf,PathBuf,PathBuf,Value){
        let (t,b,s)=setup();
        let i=b.join("AmericasLauncher/save-backups/index.json");let c=b.join("AmericasLauncher/config.json");
        let row=json!({"File":"backup-20260104-120000.zip","Source":"Vodka","SourcePath":s,
            "Title":"Sample checkpoint","SavedAtUtc":"2026-01-04T11:58:00Z","CreatedUtc":"2026-01-04T12:00:00.1234567Z",
            "SlotsInSave":3,"Progress":0.25,"Bytes":8000,"Manual":true,"Note":"PRIVATE TEST"});
        let mut raw=vec![0xef,0xbb,0xbf];raw.extend(serde_json::to_vec(&json!([row.clone()])).unwrap());put(&i,&raw);
        put_json(&c,&json!({"PlayTime":{"vodka":{"Seconds":2705,"LastPlayed":"2026-01-04T14:00:00+02:00"}},"UnrelatedPreference":"PRIVATE TEST"}));
        (t,b,s,i,c,row)
    }
    #[test]fn launcher_metrics_and_privacy(){
        let (_t,b,s,_i,_c,_row)=launcher_fixture();
        assert_eq!(unique_paths(&records(&b)),vec![s.clone()]);
        let r=read_stats_at(&s,&b);
        assert_eq!(r["available"],true);assert_eq!(r["last_played"],"2026-01-04T12:00:00.000000Z");
        assert_eq!(r["playtime_seconds"],2705);assert!(r["progress_percent"].is_null());
        assert_eq!(r["launcher_backup_count"],1);assert_eq!(r["slot_count"],3);assert_eq!(r["latest_title"],"Sample checkpoint");
        assert_eq!(r["history"][0]["created_utc"],"2026-01-04T12:00:00.123456Z");assert_eq!(r["history"][0]["bytes"],8000);
        let serialized=r.to_string();
        for private in ["SourcePath","Progress","0.25","PRIVATE TEST","PlayTime","0123ABCD","backup-20260104"]{assert!(!serialized.contains(private))}
    }
    #[test]fn different_title_suppresses_runner_time(){
        let (_t,b,s,i,_c,row)=launcher_fixture();let second=b.join("vodka/data/1234BCDE/saves");fs::create_dir_all(&second).unwrap();
        let mut alien=row.clone();alien["SourcePath"]=json!(second);alien["Title"]=json!("Separate title");
        put_json(&i,&json!([row,alien]));assert_eq!(unique_paths(&records(&b)).len(),2);
        let r=read_stats_at(&s,&b);assert_eq!(r["launcher_backup_count"],1);assert_eq!(r["latest_title"],"Sample checkpoint");
        assert!(r["playtime_seconds"].is_null());assert!(r["last_played"].is_null());
    }
    #[test]fn archive_time_dedup_and_saved_time(){
        let (_t,b,s,i,_c,row)=launcher_fixture();let mut other=row.clone();
        other["File"]=json!("backup-20260105-130000.zip");other["Title"]=json!("Older slot");
        other["CreatedUtc"]=json!("2026-01-05T13:00:00Z");other["SavedAtUtc"]=json!("2026-01-03T11:00:00Z");
        put_json(&i,&json!([other,row.clone(),row]));let r=read_stats_at(&s,&b);
        assert_eq!(r["launcher_backup_count"],2);assert_eq!(r["latest_title"],"Sample checkpoint");
        assert!(r["history"][0]["created_utc"].as_str().unwrap().starts_with("2026-01-05"));
    }
    #[test]fn unsafe_candidates_ignored(){
        let (_t,b,s,i,_c,row)=launcher_fixture();
        for val in [json!(b),json!(s.parent().unwrap().join("not-saves")),json!(b.join("vodka/data/not-title/saves")),
            json!(s.join("../saves")),json!(null),json!("../saves"),json!("//network-share/unsupported/saves")]{
            let mut r=row.clone();r["SourcePath"]=val;put_json(&i,&json!([r]));
            assert!(records(&b).is_empty());assert_eq!(read_stats_at(&s,&b)["available"],false);
        }
    }
    #[test]fn unknown_fields_and_bounded_json(){
        let (_t,b,s,i,c,mut row)=launcher_fixture();
        row["Manual"]=json!(1);row["Bytes"]=json!(-4);row["SlotsInSave"]=json!("3");row["Title"]=json!("<invalid>");row["SavedAtUtc"]=json!("missing timezone");
        put_json(&i,&json!([row]));put(&c,b"not JSON");let r=read_stats_at(&s,&b);
        for key in ["slot_count","last_saved_utc","latest_title","playtime_seconds"]{assert!(r[key].is_null())}
        assert!(r["history"][0]["manual"].is_null());assert!(r["history"][0]["bytes"].is_null());
        assert!(utc(Some(&json!("0001-01-01T00:00:00+04:00"))).is_none());
        assert!(utc(Some(&json!("2026-01-01T00:00:60Z"))).is_none());
        assert!(json_file(&i,15).is_none());assert!(json_file(&c,5).is_none());
    }
    #[test]fn known_folder_profile_fallback(){
        let (_t,b,_s,i,_c,_row)=launcher_fixture();
        let actual=b.join("AppData/Local");put(&actual.join("AmericasLauncher/save-backups/index.json"),b"[]");
        assert_eq!(installed_root(Some(b.join("virtual")),Some(b.clone())),Some(actual));
        assert_eq!(installed_root(Some(b.clone()),Some(b.clone())),Some(b.clone()));
        fs::remove_file(i).unwrap();assert!(installed_root(Some(b.join("virtual")),Some(b.join("other"))).is_none());
    }
    #[cfg(unix)]
    #[test]fn reject_linked_launcher_metadata_and_title_root(){
        use std::os::unix::fs::symlink;
        let (_t,b,s,i,_c,mut row)=launcher_fixture();
        let linked=b.join("vodka/data/9876CDEF");symlink(s.parent().unwrap(),&linked).unwrap();
        row["SourcePath"]=json!(linked.join("saves"));put_json(&i,&json!([row]));
        assert_eq!(read_stats_at(&linked.join("saves"),&b)["available"],false);
        let moved=i.with_file_name("copy");fs::rename(&i,&moved).unwrap();symlink(&moved,&i).unwrap();
        assert!(records(&b).is_empty());
    }
    #[cfg(not(windows))]
    #[test]fn unknown_local_data_off(){
        let (_t,_b,s)=setup();assert!(detect_save_dir().is_none());assert!(detect_save_dirs().is_empty());
        assert_eq!(read_stats(&s).unwrap()["available"],false);
    }

    fn jpeg_fixture()->Vec<u8>{STANDARD.decode("/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/2wBDAQkJCQwLDBgNDRgyIRwhMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjIyMjL/wAARCAAMABADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAAAAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAkM2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKTlJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QAHwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdhcRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hpanN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwDFooorwD6s/9k=").unwrap()}
    fn gallery_fixture()->(TempDir,PathBuf,PathBuf,PathBuf){
        let (t,b,s)=setup();let st=s.parent().unwrap().join("storage");fs::create_dir(&st).unwrap();(t,b,s,st)
    }
    #[test]fn gallery_exact_metadata_stripped(){
        let (_t,b,s,st)=gallery_fixture();let jpeg=jpeg_fixture();
        let private=b"synthetic container preference";let app1=b"synthetic JPEG metadata";
        let mut raw=private.to_vec();raw.extend(&jpeg[..2]);raw.extend([0xff,0xe1]);raw.extend(((app1.len()+2) as u16).to_be_bytes());raw.extend(app1);raw.extend(&jpeg[2..]);raw.extend(b"container tail");
        put(&st.join("GA411_123"),&raw);put(&st.join("credentials.json"),&jpeg);put(&st.join("other/GA812_22"),&jpeg);
        let r=list_photos_at(&s,&b);assert_eq!(r,json!({"photos":[{"id":"GA411_123","width":16,"height":12}],"truncated":false}));
        let f=read_photo_at(&s,"GA411_123",&b).unwrap();
        let image=STANDARD.decode(f["data_uri"].as_str().unwrap().strip_prefix("data:image/jpeg;base64,").unwrap()).unwrap();
        assert_eq!(image,jpeg);assert_eq!(fs::read(st.join("GA411_123")).unwrap(),raw);
    }
    #[test]fn gallery_invalid_ids_and_root(){
        let (_t,b,s,st)=gallery_fixture();put(&st.join("GA411_123"),&jpeg_fixture());
        assert_eq!(list_photos_at(&b,&b)["photos"],json!([]));
        for id in ["../GA411_123","GA411_123.jpg","GA999_12","GA411_x","GA411_123/1","GA411_123?x"]{
            assert!(!is_photo_id(id));assert!(read_photo_at(&s,id,&b).is_err());
        }
    }
    #[cfg(unix)]
    #[test]fn gallery_links_rejected(){
        use std::os::unix::fs::symlink;
        let (_t,b,s,st)=gallery_fixture();let outside=b.join("external.jpg");put(&outside,&jpeg_fixture());
        symlink(&outside,st.join("GA411_123")).unwrap();fs::hard_link(&outside,st.join("GA412_456")).unwrap();
        assert_eq!(list_photos_at(&s,&b)["photos"],json!([]));assert!(read_photo_at(&s,"GA411_123",&b).is_err());
    }
    #[test]fn gallery_invalid_framing_dimensions_and_bound(){
        let (_t,b,s,st)=gallery_fixture();let jpeg=jpeg_fixture();
        put(&st.join("GA411_123"),&jpeg[..jpeg.len()-2]);let mut big=jpeg.clone();
        let at=big.windows(2).position(|w|w==[0xff,0xc0]).unwrap();big[at+5..at+7].copy_from_slice(&65000u16.to_be_bytes());
        put(&st.join("GA412_456"),&big);
        File::create(st.join("GA811_789")).unwrap().set_len(MAX_PHOTO_FILE as u64+1).unwrap();
        let mut bad=jpeg[..2].to_vec();bad.extend([0xff,0xdc,0,4,0xff,0xff]);bad.extend(&jpeg[2..]);put(&st.join("GA812_22"),&bad);
        assert_eq!(list_photos_at(&s,&b)["photos"],json!([]));
        for id in ["GA411_123","GA412_456","GA811_789","GA812_22"]{assert!(read_photo_at(&s,id,&b).is_err())}
    }
    #[test]fn gallery_scan_entry_cap(){
        let (_t,b,s,st)=gallery_fixture();put(&st.join("GA411_123"),&jpeg_fixture());
        for i in 0..MAX_GALLERY_ENTRIES{put(&st.join(format!("ignore-{i}")),b"x")}
        assert_eq!(list_photos_at(&s,&b),json!({"photos":[],"truncated":true}));
    }
    const TIME:u32=0xfcf37417;
    const PROGRESS:u32=0xd3526971;
    const LEVEL:u32=0x6a2101ee;
    const DISTANCE:u32=0xd27ac355;
    const STORY:u32=0x5b5eeffe;
    const JASON:u32=0x25350e5c;
    const LUCIA:u32=0xb3634b85;
    const TOGETHER:u32=0x99b6b6dc;
    fn editor(rows:&[(u32,u32,u32,Value)],wrap:bool)->Value{
        let table=|i:usize,reverse:bool|{let mut t:Vec<_>=rows.iter().map(|r|match i{0=>r.0,1=>r.1,_=>r.2}).collect::<BTreeSet<_>>().into_iter().collect();if reverse{t.reverse()}t};
        let b=table(0,true);let q=table(1,false);let o=table(2,true);
        let col=|v:Value|if wrap{json!({"$type":"synthetic","$data":v})}else{v};
        json!({"CodeSaveBlocks":[{"Synthetic":{"$0x0635cbd9":{
            "$0x50983a95":col(json!(b)),"$0x592f1d24":col(json!(q)),"$0xe93457ea":col(json!(o)),
            "$0xaaaa0001":{
                "$0x92f37a48":col(json!(rows.iter().map(|r|b.iter().position(|v|*v==r.0).unwrap()).collect::<Vec<_>>())),
                "$0x4d20ff5b":col(json!(rows.iter().map(|r|q.iter().position(|v|*v==r.1).unwrap()).collect::<Vec<_>>())),
                "$0x46be9d78":col(json!(rows.iter().map(|r|o.iter().position(|v|*v==r.2).unwrap()).collect::<Vec<_>>())),
                "$0x450ce2f0":col(json!(rows.iter().map(|r|r.3.clone()).collect::<Vec<_>>()))
            }}}}],"ScriptSaveBlocks":[],"unrelated_info":"DO-NOT-EXPOSE","saveTime":"untrusted-fake"})
    }
    fn stat_block(doc:&mut Value)->&mut Value{&mut doc["CodeSaveBlocks"][0]["Synthetic"]["$0x0635cbd9"]}
    fn report()->Value{json!({
        "format":"save-garage-progress","version":1,"game":"Grand Theft Auto VI","mode":"story",
        "app":{"name":"Save Garage","version":"synthetic"},"exportedAt":"2026-12-24T05:10:00Z",
        "overall":{"name":"Completion","percent":24.6},
        "checklist":[{"id":"story","name":"Story","percent":31.5},
            {"id":"optionaltasks","name":"Optional","value":7,"of":100,"percent":6.93},
            {"id":"magazines","name":"Collectibles","percent":3.33333},
            {"id":"styles","name":"Styles","percent":0},{"id":"underwater","name":"Underwater","percent":null}],
        "categories":[{"id":"story-missions","name":"Story missions","section":"missions","done":1,"total":2,"listed":true},
            {"id":"side-missions","name":"Optional tasks","section":"missions","done":0,"total":1,"listed":true},
            {"id":"cards","name":"Collectible cards","section":"collectibles","done":5,"total":20,"listed":false}],
        "items":[{"id":"story-missions:synthetic-a","name":"Test Mission A","category":"story-missions","done":true,"x":1,"y":2},
            {"id":"story-missions:synthetic-b","name":"Test Mission B","category":"story-missions","done":false},
            {"id":"side-missions:synthetic-c","name":"Test Optional Task","category":"side-missions","done":false,"group":"optional task"}],
        "missing":["hoops","gyms"],"unknown":"PRIVATE NOT TO RETURN"
    })}
    #[test]fn editor_mappings_units_and_allowlist(){
        let doc=editor(&[(TIME,0,STORY,json!(12345678)),(TIME,0,JASON,json!(3600000)),(TIME,0,LUCIA,json!(5000123)),
            (TIME,0,TOGETHER,json!(0)),(PROGRESS,0,STORY,json!(24.7)),(PROGRESS,0xae6e9c22,STORY,json!(87.125)),
            (LEVEL,0x151fa137,LUCIA,json!(4)),(LEVEL,0xba36579a,JASON,json!(0)),(LEVEL,0xe391e9e5,JASON,json!(9)),
            (DISTANCE,0x36efdb93,STORY,json!(13.125)),(DISTANCE,0x8b00064c,STORY,json!(27000)),(0x85715126,0x612920b7,STORY,json!(19)),
            (0xe07dddc2,0,STORY,json!(2)),(PROGRESS,0xae6e9c22,JASON,json!(77.0)),(0x1234,0,STORY,json!("PRIVATE DATA"))],true);
        let (_t,b,_s)=setup();let path=b.join("export.json");put_json(&path,&doc);let bytes=fs::read(&path).unwrap();
        let r=read_export(&path).unwrap();assert_eq!(fs::read(&path).unwrap(),bytes);
        assert_eq!(r["totalPlaytimeSeconds"],12345.678);assert_eq!(r["togetherPlaytimeSeconds"].as_f64(),Some(0.0));
        assert_eq!(r["storyPercent"],87.125);assert_eq!(r["overallPercent"],24.7);
        assert_eq!(r["characters"]["jason"]["strengthLevelUps"],0);assert!(r["characters"]["jason"]["cardioLevelUps"].is_null());
        assert_eq!(r["characters"]["lucia"]["playtimeSeconds"],5000.123);assert_eq!(r["activities"]["distanceMeters"]["walking"],13.125);
        assert_eq!(r["activities"]["fishCaught"],19);assert!(r["verifiedSaveTimestamp"].is_null());
        for private in ["PRIVATE DATA","DO-NOT-EXPOSE","untrusted-fake"]{assert!(!r.to_string().contains(private))}
    }
    #[test]fn direct_arrays_zero_not_missing(){
        let r=normalize_export(&editor(&[(TIME,0,LUCIA,json!(0))],false)).unwrap();
        assert!(r["totalPlaytimeSeconds"].is_null());assert!(r["characters"]["jason"]["playtimeSeconds"].is_null());
        assert_eq!(r["characters"]["lucia"]["playtimeSeconds"].as_f64(),Some(0.0));assert!(r["storyPercent"].is_null());
    }
    #[test]fn count_percent_transport_and_personal_activity(){
        let r=normalize_export(&editor(&[(0x2494118a,0,STORY,json!(9)),(0x2494118a,0,JASON,json!(8)),
            (0x0a5c48b6,0,JASON,json!(13)),(0x0a5c48b6,0,LUCIA,json!(0)),(0x0a5c48b6,0,STORY,json!(18)),
            (0x75e82aea,0,LUCIA,json!(4)),(DISTANCE,0x5b5d91fd,STORY,json!(10)),(DISTANCE,0xa2663418,STORY,json!(9.25)),
            (0x348d8fa4,0x08dcb100,STORY,json!(2)),(0x9afe26cc,0xdd245b9c,STORY,json!(3)),
            (0x44c9b543,0x0a1a8fe7,STORY,json!(50)),(PROGRESS,0x0a1a8fe7,STORY,json!(16.666667)),
            (PROGRESS,0x09055145,STORY,json!(3.125)),(PROGRESS,0x8b41af94,STORY,json!(0))],true)).unwrap();
        assert_eq!(r["missions"]["optionalTasksCompleted"],9);assert!(r["missions"]["sideMissions"].is_null());
        assert!(r["checklist"]["optionalTasks"].is_null());assert_eq!(r["characters"]["jason"]["gymExercisesCompleted"],13);
        assert_eq!(r["characters"]["lucia"]["gymExercisesCompleted"],0);assert_eq!(r["activities"]["gymExercisesCompleted"],18);
        assert_eq!(r["transport"]["taxisTaken"],2);assert_eq!(r["transport"]["standoutVehiclesFound"],3);
        assert_eq!(r["activities"]["stuntsCompleted"],50);assert_eq!(r["checklist"]["stunts"],16.666667);
        assert_eq!(r["checklist"]["discoveredStyles"].as_f64(),Some(0.0));assert!(r["progressCategories"].is_null());
    }
    #[test]fn named_report_partial_coverage_and_no_merge(){
        let r=normalize_export(&report()).unwrap();
        assert_eq!(r["source"],REPORT_SOURCE);assert_eq!(r["reportedExportedAt"],"2026-12-24T05:10:00Z");
        assert!(r["verifiedSaveTimestamp"].is_null());assert_eq!(r["overallPercent"],24.6);assert_eq!(r["storyPercent"],31.5);
        assert_eq!(r["checklist"]["optionalTasks"],6.93);assert!(r["missions"]["optionalTasksCompleted"].is_null());
        assert_eq!(r["missions"]["storyMissionsReportedCompleted"],1);assert_eq!(r["missions"]["storyMissionsReportedTotal"],2);
        assert_eq!(r["missions"]["sideMissions"][0]["kind"],"optional task");assert!(r["missions"]["storyMissions"][0].get("x").is_none());
        assert_eq!(r["progressCategories"][2]["reportedTotal"],20);assert_eq!(r["progressMissing"],json!(["hoops","gyms"]));
        assert!(r["characters"]["jason"]["playtimeSeconds"].is_null());assert!(r["activities"]["fishCaught"].is_null());
        assert!(!r.to_string().contains("PRIVATE NOT TO RETURN"));
    }
    #[test]fn partial_empty_report_unknown(){
        let mut doc=report();doc["overall"]=Value::Null;
        for field in ["checklist","categories","items"]{doc[field]=json!([])}
        let r=normalize_export(&doc).unwrap();assert!(r["overallPercent"].is_null()&&r["storyPercent"].is_null());
        assert!(r["missions"]["storyMissions"].is_null());assert_eq!(r["progressCategories"],json!([]));
    }
    #[test]fn reject_semantically_inconsistent_report(){
        let mut cases=Vec::new();
        for (k,v) in [("version",json!(true)),("mode",json!("online")),("game",json!("Other")),("CodeSaveBlocks",json!([])),("exportedAt",json!("2026-02-31T12:00:00Z"))]{
            let mut d=report();d[k]=v;cases.push(d)
        }
        let mut d=report();d["overall"]["percent"]=json!(101);cases.push(d);
        let mut d=report();let clone=d["checklist"][0].clone();d["checklist"].as_array_mut().unwrap().push(clone);cases.push(d);
        let mut d=report();let clone=d["categories"][0].clone();d["categories"].as_array_mut().unwrap().push(clone);cases.push(d);
        for (k,v) in [("done",json!(3)),("section",json!([])),("total",json!(3))]{let mut d=report();d["categories"][0][k]=v;cases.push(d)}
        for (k,v) in [("done",json!(1)),("category",json!("cards")),("name",json!("<script>"))]{let mut d=report();d["items"][0][k]=v;cases.push(d)}
        let mut d=report();let clone=d["items"][0].clone();d["items"].as_array_mut().unwrap().push(clone);cases.push(d);
        let mut d=report();d["missing"]=json!(["story","story"]);cases.push(d);
        for case in cases{assert!(normalize_export(&case).is_err())}
    }
    #[test]fn duplicates_and_bad_columns_rejected(){
        assert!(normalize_export(&editor(&[(TIME,0,LUCIA,json!(0)),(TIME,0,LUCIA,json!(5))],true)).is_err());
        let mut d=editor(&[(TIME,0,LUCIA,json!(0))],true);let clone=d["CodeSaveBlocks"][0].clone();d["CodeSaveBlocks"].as_array_mut().unwrap().push(clone);
        assert!(normalize_export(&d).is_err());
        for invalid in [json!(-1),json!(999),json!(true),json!(0.0)]{
            let mut d=editor(&[(TIME,0,LUCIA,json!(0))],true);
            stat_block(&mut d)["$0xaaaa0001"]["$0x92f37a48"]["$data"]=json!([invalid]);
            assert!(normalize_export(&d).is_err());
        }
        let mut d=editor(&[(TIME,0,LUCIA,json!(0))],true);stat_block(&mut d)["$0xaaaa0001"]["$0x92f37a48"]["$data"]=json!([]);
        assert!(normalize_export(&d).is_err());
    }
    #[test]fn invalid_metrics_no_forged_zero(){
        for n in [json!(true),json!(-1),json!(1.5),json!("5"),json!(MAX_SAFE_INT+1)]{
            assert!(normalize_export(&editor(&[(TIME,0,LUCIA,n)],true)).is_err())
        }
        for n in [json!(false),json!(-1),json!(101),json!("4")]{assert!(normalize_export(&editor(&[(PROGRESS,0,STORY,n)],true)).is_err())}
        assert!(normalize_export(&editor(&[(0x1234,0,STORY,json!(1))],true)).is_err());
        assert!(normalize_export(&json!({})).is_err());
    }
    #[test]fn reject_duplicate_json_nonfinite_and_limits(){
        for raw in [b"{\"a\":1,\"a\":2}".as_slice(),b"{\"a\":NaN}",b"{\"a\":Infinity}",b"{\"a\":1e9999}",b"\xff\x01",b"{\"n\":1234567890123456789012345}"]{
            assert!(json_bytes(raw).is_err())
        }
        let deep=format!("{}0{}","[".repeat(70),"]".repeat(70));assert!(json_bytes(deep.as_bytes()).is_err());
        let (_t,b,_s)=setup();let p=b.join("huge.json");File::create(&p).unwrap().set_len(MAX_EXPORT as u64+1).unwrap();
        assert!(read_export(&p).is_err());put(&b.join("not.txt"),b"{}");assert!(read_export(&b.join("not.txt")).is_err());
    }
    #[cfg(unix)]
    #[test]fn export_links_rejected(){
        use std::os::unix::fs::symlink;
        let (_t,b,_s)=setup();let src=b.join("source.json");put_json(&src,&report());
        let sy=b.join("linked.json");symlink(&src,&sy).unwrap();assert!(read_export(&sy).is_err());
        let hard=b.join("hard.json");fs::hard_link(&src,&hard).unwrap();assert!(read_export(&hard).is_err());
    }

    fn default_fixture(runner:&str)->(TempDir,PathBuf,PathBuf){
        let t=tempdir().unwrap();
        #[cfg(not(windows))] let b=t.path().canonicalize().unwrap();
        #[cfg(windows)] let b=t.path().to_path_buf();
        let p=documented_root(&b,runner);
        fs::create_dir_all(&p).unwrap();
        (t,b,p)
    }
    fn discovery_config(base:&Path,doc:&Value){put_json(&base.join("AmericasLauncher/config.json"),doc)}
    fn discovery_index(base:&Path,path:&Path){put_json(&base.join("AmericasLauncher/save-backups/index.json"),
        &json!([{"Source":"Vodka","SourcePath":path,"File":"backup-20260104-120000.zip","CreatedUtc":"2026-01-04T12:00:00Z"}]))}
    #[test]fn clean_restore_existing_and_missing_leaf_are_read_only_until_finish(){
        let (_t,b,p)=default_fixture("vodka");
        put(&b.join("vodka/vodka.exe"),b"synthetic executable metadata only");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka"}));
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"unique");
        assert_eq!(d["candidates"][0]["restoreOnly"],true);
        assert_eq!(d["candidates"][0]["createOnFinish"],false);
        assert_eq!(d["candidates"][0]["processVerified"],false);
        assert_eq!(d["paths"],json!([p]));
        put(&p.join("desktop.ini"),b"ordinary metadata");
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["candidates"][0]["restoreOnly"],true);
        fs::remove_file(p.join("desktop.ini")).unwrap();
        fs::remove_dir(&p).unwrap();
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["candidates"][0]["createOnFinish"],true);
        assert!(!p.exists());
        assert!(prepare_clean_target_at(&p,&[b.clone()],||Ok(false)).is_err());
        assert!(!p.exists());
        prepare_clean_target_at(&p,&[b.clone()],||Ok(true)).unwrap();
        assert!(p.is_dir());
        assert!(fs::read_dir(&p).unwrap().next().is_none());
        put(&p.join("unrelated.txt"),b"unrelated user file");
        assert!(prepare_clean_target_at(&p,&[b],||Ok(true)).is_err());
        assert_eq!(fs::read(p.join("unrelated.txt")).unwrap(),b"unrelated user file");
    }
    #[test]fn clean_restore_rejects_unverified_and_ambiguous_sources(){
        let (_t,b,p)=default_fixture("vodka");
        assert_eq!(discovery_at(&[b.clone()],false)["status"],"unavailable");
        put(&b.join("vodka/vodka.exe"),b"synthetic executable metadata only");
        // Installed path alone is insufficient without matching launcher history/selection.
        assert_eq!(discovery_at(&[b.clone()],false)["status"],"unavailable");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka"}));
        let legacy=documented_root(&b,"larp");
        slot(&legacy,1,1,&header_bytes(day(2),0.25,"Older"),PROFILE_FIXTURE);
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"ambiguous");
        assert_eq!(d["paths"].as_array().unwrap().len(),2);
        // Missing title parent or arbitrary missing root must not be made.
        let other=b.join("vodka/data/0123ABCD/saves");
        assert!(prepare_clean_target_at(&other,&[b.clone()],||Ok(true)).is_err());
        assert!(!other.exists());
        fs::remove_dir(&p).unwrap();
        fs::remove_dir(p.parent().unwrap()).unwrap();
        assert!(prepare_clean_target_at(&p,&[b],||Ok(true)).is_err());
        assert!(!p.exists());
    }
    #[test]fn clean_restore_rejects_target_changed_after_discovery(){
        let (_t,b,p)=default_fixture("vodka");
        put(&b.join("vodka/vodka.exe"),b"synthetic executable metadata only");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka"}));
        fs::remove_dir(&p).unwrap();
        let raced=prepare_clean_target_at(&p,&[b],||{
            fs::create_dir(&p).unwrap();
            put(&p.join("existing.sav"),b"keep");
            Ok(true)
        });
        assert!(raced.is_err());
        assert_eq!(fs::read(p.join("existing.sav")).unwrap(),b"keep");
    }
    #[test]fn americas369_moved_roots_do_not_target_previous_installation(){
        let (_t,b,_)=default_fixture("vodka");
        let default=b.join("vodka-continued");
        let target=b.join("moved/continued");
        let relocated=target.join("data/7952987A/saves");
        for (root,daynum) in [(&default,3),(&target,5)] {
            put(&root.join("vodka-continued.exe"),b"synthetic");
            slot(&root.join("data/7952987A/saves"),1,1,&header_bytes(day(daynum),0.2,"C"),PROFILE_FIXTURE);
        }
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka-continued","GameExe":title,"VodkaContinuedDir":target}));
        let get=||discovery_at_with_roaming(std::slice::from_ref(&b),None);
        let entries=get();let rows=entries["candidates"].as_array().unwrap();
        let old=rows.iter().find(|r|r["runnerId"]=="vodka-continued").unwrap();
        assert_eq!(old["reason"],"previous_install_location");assert_eq!(old["autoEligible"],false);
        let new=rows.iter().find(|r|r["runnerId"]=="vodka-continued-moved").unwrap();
        assert!(same_path(Path::new(new["path"].as_str().unwrap()),&relocated));assert_eq!(new["readOnlyEligible"],true);
        assert!(new["titleImage"].is_null());assert_eq!(new["migrationEligible"],false);
        assert_eq!(get()["paths"],json!([]));
        // A stale local directory is not promoted if the configured target
        // has vanished, is relative, or its config field has the wrong type.
        for value in [json!("relative/ignored"),json!(b.join("missing")),json!(123)]{
            discovery_config(&b,&json!({"SelectedRunnerId":"vodka-continued","GameExe":title,"VodkaContinuedDir":value}));
            let r=get();assert!(!r["candidates"].as_array().unwrap().iter().any(|r|r["runnerId"]=="vodka-continued-moved"));
            assert!(r["paths"].as_array().unwrap().is_empty());
        }
    }
    #[test]fn americas369_moved_lmb_and_community_are_not_writable_or_double_counted(){
        let (_t,b,_)=default_fixture("vodka");let root=b.join("adopted");
        put(&root.join("bin/larp.exe"),b"synthetic");
        let save=root.join("data/7952987A/saves");
        slot(&save,1,1,&header_bytes(day(6),0.4,"C"),PROFILE_FIXTURE);
        for (key,id) in [("LmbDir","lmb-moved"),("CnfCommunityFolder","larpcity-community-moved")]{
            let mut cfg=json!({});cfg[key]=json!(root);discovery_config(&b,&cfg);
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
            let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]==id).unwrap();
            assert!(same_path(Path::new(r["path"].as_str().unwrap()),&save));assert_eq!(r["migrationEligible"],false);assert!(r["titleImage"].is_null());
        }
        discovery_config(&b,&json!({"LmbDir":root,"CnfCommunityFolder":root}));
        let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
        let found:Vec<_>=d["candidates"].as_array().unwrap().iter().filter(|r|same_path(Path::new(r["path"].as_str().unwrap()),&save)).collect();
        assert_eq!(found.len(),1);assert_eq!(found[0]["reason"],"overlapping_registrations");
        assert_eq!(found[0]["autoEligible"],false);assert_eq!(found[0]["archiveEligible"],false);
    }
    #[test]fn americas375_vodka_direct_release_registration_overrides_legacy_but_not_data_override(){
        let (_t,b,p)=default_fixture("vodka");
        let fixed=b.join("vodka");let exe=fixed.join("vodka.exe");put(&exe,b"synthetic metadata only");
        let group=slot(&p,1,1,&header_bytes(day(4),0.3,"Native"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let old=b.join("elsewhere");put(&old.join("vodka.exe"),b"different unsupported install");
        let mut cfg=json!({"SelectedRunnerId":"vodka","VodkaInstallDir":old,
            "RunnerInstallFolders":{"VoDkA":fixed}});
        discovery_config(&b,&cfg);
        assert_eq!(expected_runner_path(&b,&p,false,Some(&cfg)),Some(exe.clone()));
        let discover=||discovery_at_with_roaming(std::slice::from_ref(&b),None);
        assert_eq!(discover()["processVerified"],true);
        for (map,data) in [
            (json!({"VoDkA":old}),json!("")),
            (json!({"VoDkA":fixed,"custom2:release":fixed}),json!("")),
            (json!({"VoDkA":fixed,"vodka":old}),json!("")),
            (json!({"vodka":"..\\outside"}),json!("")),
            (json!({"vodka:release":fixed}),json!("")),
            (json!({"vodka":fixed}),json!(old)),
        ] {
            cfg["RunnerInstallFolders"]=map;cfg["VodkaRoot"]=data;
            discovery_config(&b,&cfg);
            assert_eq!(expected_runner_path(&b,&p,false,Some(&cfg)),None,"{cfg}");
            let discovery=discover();
            let row=discovery["candidates"].as_array().unwrap().iter()
                .find(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&p))).unwrap();
            assert_eq!(row["processVerified"],false,"{cfg}");
            assert_eq!(row["migrationEligible"],false,"{cfg}");
        }
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn americas375_vodka_source_registration_is_not_release_registration(){
        let (_t,b,p)=default_fixture("larp");let root=b.join("AmericasLauncher/sources/vodka");
        let exe=root.join("target/release/vodka.exe");put(&exe,b"synthetic metadata only");
        slot(&p,1,1,&header_bytes(day(5),0.3,"Build"),PROFILE_FIXTURE);
        let elsewhere=b.join("releases/manual");
        let mut cfg=json!({"SelectedRunnerId":"vodka","VodkaInstallDir":elsewhere,
            "RunnerInstallFolders":{"VODKA:SOURCE":root,"vodka":elsewhere}});
        discovery_config(&b,&cfg);
        assert_eq!(expected_runner_path(&b,&p,false,Some(&cfg)),Some(exe));
        for map in [json!({"vodka:source":elsewhere,"vodka":root}),
            json!({"vodka:source":root,"custom:release":root}),
            json!({"vodka:source":12,"vodka":root})] {
            cfg["RunnerInstallFolders"]=map;discovery_config(&b,&cfg);
            assert_eq!(expected_runner_path(&b,&p,false,Some(&cfg)),None,"{cfg}");
        }
    }
    #[test]fn americas375_managed_move_overrides_legacy_and_never_promotes_unverified_install(){
        for (id,legacy_field,fixed_name,moved_id,marker) in [
            ("vodka-continued","VodkaContinuedDir","vodka-continued","vodka-continued-moved","vodka-continued.exe"),
            ("lmb","LmbDir","larp-more-better","lmb-moved","bin/larp.exe"),
        ] {
            let (_t,b,_)=default_fixture("vodka");let fixed=b.join(fixed_name);
            let old=b.join("old");let new=b.join("new");
            let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic");
            let save_of=|root:&Path|root.join("data/7952987A/saves");
            let mut snapshots=Vec::new();
            for (root,d) in [(&fixed,2),(&old,3),(&new,4)] {
                put(&root.join(marker),b"synthetic");
                let file=slot(&save_of(root),1,1,&header_bytes(day(d),0.3,"C"),PROFILE_FIXTURE).join("0");
                snapshots.push((file.clone(),fs::read(file).unwrap()));
            }
            let mut cfg=json!({"SelectedRunnerId":id,"GameExe":title,
                "RunnerInstallFolders":{id.to_ascii_uppercase():new}});
            cfg[legacy_field]=json!(old);
            discovery_config(&b,&cfg);
            let discover=||discovery_at_with_roaming(std::slice::from_ref(&b),None);
            let d=discover();let rows=d["candidates"].as_array().unwrap();
            let fixed_row=rows.iter().find(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&save_of(&fixed)))).unwrap();
            assert_eq!(fixed_row["autoEligible"],false,"{id}");
            assert_eq!(fixed_row["migrationEligible"],false,"{id}");
            assert_eq!(fixed_row["reason"],"previous_install_location","{id}");
            let new_row=rows.iter().find(|r|r["runnerId"]==moved_id).unwrap();
            assert!(new_row["path"].as_str().is_some_and(|s|same_path(Path::new(s),&save_of(&new))),"{id}");
            assert_eq!(new_row["archiveEligible"],true,"{id}");
            assert_eq!(new_row["migrationEligible"],false,"{id}");
            assert_eq!(new_row["autoEligible"],false,"{id}");
            assert!(!rows.iter().any(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&save_of(&old)))),"{id}");
            assert_eq!(d["paths"],json!([]));
            for bad in [json!({id:42}),json!({id:new,id.to_ascii_uppercase():old}),
                json!({id:b.join("missing")}),json!({id:"./unresolved"})] {
                cfg["RunnerInstallFolders"]=bad;discovery_config(&b,&cfg);
                let d=discover();let rows=d["candidates"].as_array().unwrap();
                assert!(!rows.iter().any(|r|r["runnerId"]==moved_id),"{cfg}");
                assert_eq!(d["paths"],json!([]),"{cfg}");
            }
            // Returning to an explicitly registered standard root ignores leftover
            // legacy fields, but does not confer any proof absent from that root.
            cfg["RunnerInstallFolders"]=json!({id.to_ascii_uppercase():fixed});discovery_config(&b,&cfg);
            let d=discover();let rows=d["candidates"].as_array().unwrap();
            assert!(!rows.iter().any(|r|r["runnerId"]==moved_id),"{id}");
            assert!(rows.iter().any(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&save_of(&fixed)))&&r["reason"]!="previous_install_location"),"{id}");
            for (file,contents) in snapshots {assert_eq!(fs::read(file).unwrap(),contents);}
        }
    }
    #[test]fn americas375_two_managed_registrations_for_one_tree_are_preservation_only(){
        let (_t,b,_)=default_fixture("vodka");let root=b.join("adopted");
        let save=root.join("data/7952987A/saves");
        put(&root.join("bin/larp.exe"),b"synthetic");put(&root.join("vodka-continued.exe"),b"synthetic");
        slot(&save,1,1,&header_bytes(day(7),0.4,"Overlap"),PROFILE_FIXTURE);
        discovery_config(&b,&json!({"RunnerInstallFolders":{"LMB":root,"VoDkA-CoNtInUeD":root},
            "LmbDir":b.join("old-lmb"),"VodkaContinuedDir":b.join("old-continued")}));
        let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
        let rows:Vec<_>=d["candidates"].as_array().unwrap().iter().filter(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&save))).collect();
        assert_eq!(rows.len(),1,"{d}");
        assert_eq!(rows[0]["autoEligible"],false);assert_eq!(rows[0]["migrationEligible"],false);
        assert_eq!(rows[0]["archiveEligible"],false);assert_eq!(rows[0]["readOnlyEligible"],false);
        assert_eq!(rows[0]["reason"],"overlapping_registrations");
        assert_eq!(d["paths"],json!([]));
    }
    #[test]fn americas375_foreign_registration_blocks_selected_standalone_sync(){
        let (_t,b,_)=default_fixture("vodka");
        let root=b.join("Games/Explicit");let save=root.join("data/7952987A/saves");
        let core=root.join("bin/vodka-continued.exe");put(&core,b"synthetic core");
        put(&root.join("vodka-continued-launcher.exe"),b"synthetic launcher");
        let game=b.join("title");put(&game.join("game_scarlett_master.exe"),b"synthetic title");
        let group=slot(&save,1,1,&header_bytes(day(8),0.25,"Standalone"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        put_json(&root.join("launcher-config.json"),&json!({"paths":{"larpExe":core,
            "dataDir":root.join("data"),"gameDir":game}}));
        let get=||{
            let bases=std::slice::from_ref(&b);
            let d=discovery_at_with_roaming(bases,None);
            crate::runner_discovery::selected_candidate_at(&save,d["candidates"].as_array().unwrap(),bases,None)
        };
        discovery_config(&b,&json!({"RunnerInstallFolders":{"custom3:source":b.join("unrelated")}}));
        let selected=get().expect("ordinary independent configured standalone");
        assert_eq!(selected["migrationEligible"],true,"{selected}");
        assert_eq!(selected["autoEligible"],true);
        for map in [json!({"custom3:source":root}),json!({"LMB":root}),
            json!({"vodka-continued":root,"CUSTOM2:RELEASE":root}),
            json!({"vodka-continued":root,"cnf-community":root})] {
            discovery_config(&b,&json!({"RunnerInstallFolders":map}));
            assert!(get().is_none_or(|r|r["autoEligible"]!=true&&r["migrationEligible"]!=true),"{map}");
        }
        // Releasing only the unrelated claims restores independent selection;
        // neither the failed selection nor inspection has written any save bytes.
        discovery_config(&b,&json!({"RunnerInstallFolders":{"VODKA-CONTINUED":root}}));
        assert_eq!(get().unwrap()["autoEligible"],true);
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn americas375_tequila_native_and_legacy_keep_distinct_registered_players_without_writes(){
        let (_t,b,_)=default_fixture("vodka");
        let native=b.join("tequila-n");let legacy=b.join("tequila/runner");
        put(&native.join("tequila.exe"),b"synthetic image");
        put(&native.join("tequila-portable.txt"),b"portable");
        let mut allowed=Vec::<(PathBuf,&str,Option<&str>)>::new();
        let mut excluded=Vec::<PathBuf>::new();let mut snapshots=Vec::new();
        for (root,id,player,other) in [(&native,"tequila-americas-native","p2","p3"),
            (&legacy,"tequila-americas","p3","p2")] {
            let title=root.join("data/7952987A");
            put(&title.join("profiles.txt"),format!("main\t0\tMain\n{player}\t1\tPlayer\nbenchmark\t0\tBench\n").as_bytes());
            allowed.push((title.join("saves"),id,None));
            allowed.push((title.join("profiles").join(player).join("saves"),id,Some(player)));
            for nonexistent in [other,"benchmark","main","p99"] {
                excluded.push(title.join("profiles").join(nonexistent).join("saves"));
            }
        }
        for (i,p) in allowed.iter().map(|(p,_,_)|p).chain(&excluded).enumerate() {
            let group=slot(p,1,1,&header_bytes(day(i as u32+1),0.25,"Tequila fixture"),PROFILE_FIXTURE);
            let file=group.join("0");snapshots.push((file.clone(),fs::read(file).unwrap()));
        }
        discovery_config(&b,&json!({"SelectedRunnerId":"tequila","RunnerInstallFolders":{"TEQUILA":native}}));
        let bases=std::slice::from_ref(&b);let d=discovery_at_with_roaming(bases,None);
        let rows=d["candidates"].as_array().unwrap();
        let tequila_rows:Vec<_>=rows.iter().filter(|r|matches!(r["runnerId"].as_str(),Some("tequila-americas"|"tequila-americas-native"))).collect();
        assert_eq!(tequila_rows.len(),4,"{d}");
        for (p,id,player) in allowed {
            let matching:Vec<_>=tequila_rows.iter().filter(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&p))).collect();
            assert_eq!(matching.len(),1,"{p:?}");let row=matching[0];
            assert_eq!(row["runnerId"],id);assert_eq!(row["runnerPlayerId"],json!(player));
            assert_eq!(row["archiveEligible"],true,"{row}");
            assert_eq!(row["autoEligible"],false);assert_eq!(row["migrationEligible"],false);
            assert!(row["titleImage"].is_null());
            let selected=crate::runner_discovery::selected_candidate_at(&p,rows,bases,None).unwrap();
            assert_eq!(selected["autoEligible"],false);assert_eq!(selected["migrationEligible"],false);
        }
        for p in excluded {
            assert!(!rows.iter().any(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&p))),"{p:?}");
            assert!(crate::runner_discovery::selected_candidate_at(&p,rows,bases,None).is_none());
        }
        assert_eq!(d["paths"],json!([]));
        for (file,contents) in snapshots {assert_eq!(fs::read(file).unwrap(),contents);}
    }
    #[test]fn americas375_cnf_original_legacy_is_not_the_new_default(){
        let (_t,b,_)=default_fixture("vodka");
        let old=b.join("CNF-Larp");let native=b.join("cnf");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic metadata only");
        let mut snapshots=Vec::new();
        for (root,d) in [(&old,3),(&native,4)] {
            put(&root.join("bin/larp.exe"),b"synthetic metadata only");
            let group=slot(&root.join("data/7952987A/saves"),1,1,&header_bytes(day(d),0.25,"CNF"),PROFILE_FIXTURE);
            let file=group.join("0");snapshots.push((file.clone(),fs::read(file).unwrap()));
        }
        let get=|cfg:Value|{
            discovery_config(&b,&cfg);
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
            let rows=d["candidates"].as_array().unwrap();
            let pick=|root:&Path|rows.iter().find(|r|r["path"].as_str().is_some_and(|s|same_path(Path::new(s),&root.join("data/7952987A/saves")))).unwrap().clone();
            [pick(&old),pick(&native)]
        };
        let mut cfg=json!({"SelectedRunnerId":"cnf-original","CnfTag":"synthetic","GameExe":title});
        let expect=|rows:[Value;2],old_allowed:bool,native_allowed:bool|{
            for (row,writable) in rows.iter().zip([old_allowed,native_allowed]) {
                assert_eq!(row["archiveEligible"],true,"{row}");
                assert_eq!(row["autoEligible"],writable,"{row}");
                assert_eq!(row["migrationEligible"],writable,"{row}");
            }
        };
        // The current installation is discoverable for preservation only until its
        // independent build/save proof is implemented. No default can authorize the old root.
        expect(get(cfg.clone()),false,false);
        cfg["CnfFolder"]=json!(old);expect(get(cfg.clone()),true,false);
        cfg["RunnerInstallFolders"]=json!({"CNF-ORIGINAL":native});expect(get(cfg.clone()),false,false);
        cfg["CnfFolder"]=json!(native);
        cfg["RunnerInstallFolders"]=json!({"cnf-original":old});expect(get(cfg.clone()),true,false);
        // The current CNF binary or GameSave directory is a different layout,
        // even if an old LARP executable and native save tree also remain.
        put(&old.join("bin/cnf.exe"),b"synthetic CNF v2 marker");
        expect(get(cfg.clone()),false,false);
        fs::remove_file(old.join("bin/cnf.exe")).unwrap();
        fs::create_dir(old.join("GameSave")).unwrap();
        expect(get(cfg.clone()),false,false);
        fs::remove_dir(old.join("GameSave")).unwrap();
        expect(get(cfg.clone()),true,false);
        cfg["RunnerInstallFolders"]=json!({"CNF-ORIGINAL":old,"cnf-original":native});
        expect(get(cfg),false,false);
        for (file,contents) in snapshots {assert_eq!(fs::read(file).unwrap(),contents);}
    }
    #[test]fn tequila082_detects_registered_players_but_not_benchmark_or_names_as_paths(){
        let (_t,b,_)=default_fixture("vodka");let roaming=b.join("roaming");
        let title=roaming.join("app.tequila.launcher/data/7952987A");
        put(&title.join("profiles.txt"),b"main\tblue\tPlayer 1\np2\tred\t../not-a-path\np2\tred\tDuplicate\nbenchmark\ta\tRun\np1234\ta\tBad\np7\ta\t \n../bad\ta\tBad\np10\tgreen\tPlayer");
        for f in ["saves","profiles/p2/saves","profiles/p10/saves","profiles/p7/saves","profiles/p3/saves","profiles/benchmark/saves","profiles/p1234/saves"]{
            slot(&title.join(f),1,1,&header_bytes(day(4),0.25,"Player"),PROFILE_FIXTURE);
        }
        let d=discovery_at_with_roaming(std::slice::from_ref(&b),Some(&roaming));
        let rows:Vec<_>=d["candidates"].as_array().unwrap().iter().filter(|r|r["runnerId"]=="tequila-recompdev").collect();
        assert_eq!(rows.len(),3);
        for r in rows {assert!(r["titleImage"].is_null());assert_eq!(r["migrationEligible"],false);
            assert!([title.join("saves"),title.join("profiles/p2/saves"),title.join("profiles/p10/saves")].iter().any(|p|same_path(p,Path::new(r["path"].as_str().unwrap()))));}
        assert!(d["paths"].as_array().unwrap().is_empty());
    }
    #[test]fn vodka091_explicit_standalone_portable_and_moved(){
        let (_t,b,_)=default_fixture("vodka");
        let install=b.join("Games/Vodka");let p=documented_root(&b,"Games/Vodka");
        let host=install.join("vodka-continued.exe");
        put(&host,b"fixture");put(&install.join("vodka-continued-launcher.exe"),b"fixture");
        let game=b.join("game");put(&game.join("game_scarlett_master.exe"),b"fixture");
        let group=slot(&p,1,1,&header_bytes(day(4),0.25,"Portable"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let roaming=b.join("roaming");
        let conf=install.join("launcher-config.json");
        let good=json!({"paths":{"larpExe":host,"dataDir":install.join("data"),"gameDir":game},"launch":{"customEnv":""}});
        let get=||{
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),Some(&roaming));
            crate::runner_discovery::selected_candidate_at(&p,d["candidates"].as_array().unwrap(),std::slice::from_ref(&b),Some(&roaming))
        };
        // Merely using the native-looking folder structure or matching file
        // names must not override the 0.9.0 stale-source guard.
        assert!(get().is_none());
        put_json(&conf,&good);let row=get().expect("explicit configured portable");
        assert_eq!(row["autoEligible"],true);assert_eq!(row["migrationEligible"],true);
        assert!(same_path(Path::new(row["path"].as_str().unwrap()),&p));
        assert_eq!(row["archiveLayout"],"native_four");
        assert_eq!(row["processVerified"],false);
        // Roaming config may explicitly bind an external host to this exact
        // data dir. An existing malformed portable config still wins/refuses.
        put_json(&roaming.join("app.skuza.vodka/launcher-config.json"),&good);
        put(&conf,b"{");assert!(get().is_none());
        fs::remove_file(&conf).unwrap();assert_eq!(get().unwrap()["autoEligible"],true);
        let mut bad=good.clone();bad["paths"]["dataDir"]=json!(b.join("other"));
        put_json(&conf,&bad);assert!(get().is_none());
        // The rejected explicit source stays absent from every writable
        // list, but the status panel can say what to correct in the launcher.
        assert_eq!(crate::runner_discovery::explicit_standalone_issue_at(&p,std::slice::from_ref(&b),Some(&roaming)),Some("standalone_data_path"));
        put_json(&conf,&good);
        // One explicit move to this same standalone registration is safe;
        // the moved catalogue entry alone may not supply proof.
        discovery_config(&b,&json!({"VodkaContinuedDir":install}));
        assert_eq!(get().unwrap()["autoEligible"],true);
        discovery_config(&b,&json!({"VodkaContinuedDir":install,"LmbDir":install}));
        assert_eq!(get().unwrap()["autoEligible"],false);
        discovery_config(&b,&json!({"VodkaContinuedDir":b.join("new"),"LmbDir":install}));
        assert!(get().is_none_or(|r|r["autoEligible"]!=true));
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[cfg(windows)]
    #[test]fn vodka091_explicit_standalone_state_api_and_retry(){
        use crate::server::Backend;
        // Exact production state/runner-list entry point, but an isolated
        // app config, ordinary fixture files, and a private empty local vault.
        // No real provider and no real game inputs are used by this test.
        let t=tempfile::tempdir().unwrap();
        let b=t.path();let install=b.join("PortableVodka");
        let p=documented_root(b,"PortableVodka");
        let host=install.join("vodka-continued.exe");
        put(&host,b"fixture");put(&install.join("vodka-continued-launcher.exe"),b"fixture");
        let game=b.join("title");put(&game.join("game_scarlett_master.exe"),b"fixture");
        let group=slot(&p,1,1,&header_bytes(day(4),0.2,"Explicit"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let cloud=b.join("isolated-vault");fs::create_dir(&cloud).unwrap();
        let path=b.join("config.json");
        put_json(&path,&json!({"saveDir":p,"vaultDir":cloud,"provider":"local","setupComplete":true}));
        let app=crate::app::App::new(path,std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),false).unwrap();
        let get=||app.get("state").unwrap()["sync"].clone();
        let unknown=get();assert_eq!(unknown["state"],"blocked");assert_eq!(unknown["runnerVerification"],"runner_not_detected");
        assert_eq!(unknown["canPush"],false);assert_eq!(unknown["canPull"],false);
        let cfg=install.join("launcher-config.json");
        let good=json!({"paths":{"larpExe":host,"dataDir":install.join("data"),"gameDir":game}});
        put_json(&cfg,&good);
        let ready=get();assert_eq!(ready["state"],"local_only");assert_eq!(ready["canPush"],true);
        assert_eq!(ready["runnerImportPreflight"],true);
        let r=app.get("runner-list").unwrap();
        assert!(r["candidates"].as_array().unwrap().iter().any(|r|r["runnerId"]=="vodka-continued-explicit"&&
            r["autoEligible"]==true&&same_path(Path::new(r["path"].as_str().unwrap()),&p)));
        put_json(&cfg,&json!({"paths":{"larpExe":host,"dataDir":b.join("other"),"gameDir":game}}));
        let blocked=get();assert_eq!(blocked["canPush"],false);assert_eq!(blocked["state"],"blocked");
        assert!(fs::read_dir(&cloud).unwrap().next().is_none());
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn vodka092_standalone_bin_core_keeps_original_data_and_clock(){
        // The Windows launcher probes its own bin/vodka-continued.exe as well
        // as a sibling core. The config/counter belong to the launcher, not bin.
        let (_t,b,p)=default_fixture("vodka");let install=b.join("Games/Portable");
        let core=install.join("bin/vodka-continued.exe");
        put(&core,b"isolated core");put(&install.join("vodka-continued-launcher.exe"),b"isolated launcher");
        let game=b.join("Game");put(&game.join("game_scarlett_master.exe"),b"isolated title");
        let group=slot(&p,1,1,&header_bytes(day(4),0.25,"Bin core"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let roaming=b.join("Roaming");let home=roaming.join("app.skuza.vodka");
        let good=json!({"paths":{"larpExe":core,"dataDir":b.join("vodka/data"),"gameDir":game}});
        let conf=home.join("launcher-config.json");put_json(&conf,&good);
        put_json(&home.join("playtime.json"),&json!({"version":1,"totalSeconds":5400,"lastSessionSeconds":10}));
        let get=||{
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),Some(&roaming));
            d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap().clone()
        };
        let row=get();assert_eq!(row["migrationEligible"],true,"{}",row["reason"]);
        assert_eq!(row["autoEligible"],true);assert_eq!(row["executablePath"],json!(core));
        assert_eq!(row["processVerified"],false);
        assert_eq!(crate::runner_discovery::launcher_counter(&row,Some(&roaming)),Some(5400));
        // No other executable is guessed when the one actually recorded moves.
        fs::rename(&core,install.join("vodka-continued.exe")).unwrap();
        assert_eq!(get()["autoEligible"],false);
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn vodka092_launcher_bom_and_competing_launchers(){
        let (_t,b,p)=default_fixture("vodka");let install=b.join("External");
        let core=install.join("bin/vodka-continued.exe");
        put(&core,b"isolated");put(&install.join("vodka-continued-launcher.exe"),b"launcher");
        let game=b.join("title");put(&game.join("game_scarlett_master.exe"),b"title");
        let group=slot(&p,1,1,&header_bytes(day(4),0.25,"Roaming"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let roaming=b.join("Roaming");
        let cfg=roaming.join("app.skuza.vodka/launcher-config.json");
        let valid=json!({"paths":{"larpExe":core,"gameDir":game,"dataDir":b.join("vodka/data")}});
        let mut bytes=vec![0xef,0xbb,0xbf,0xef,0xbb,0xbf];
        bytes.extend(serde_json::to_vec(&valid).unwrap());put(&cfg,&bytes);
        let get=||{
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),Some(&roaming));
            d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap().clone()
        };
        assert_eq!(get()["autoEligible"],true);
        // An explicitly configured second launcher for this core is not
        // merged by basename, even though its title and data paths agree.
        put(&install.join("bin/vodka-continued-launcher.exe"),b"second launcher");
        let row=get();assert_eq!(row["migrationEligible"],false);assert_eq!(row["reason"],"multiple_launcher_roots");
        fs::remove_file(install.join("bin/vodka-continued-launcher.exe")).unwrap();
        // Existing malformed portable record wins over the usable roaming
        // record; accepting BOMs never makes duplicate JSON fields valid.
        put(&install.join("launcher-config.json"),b"\xEF\xBB\xBF\xEF\xBB\xBF{\"paths\":{},\"paths\":{}}");
        let row=get();assert_eq!(row["reason"],"standalone_config");assert_eq!(row["migrationEligible"],false);
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn vodka092_cosmetic_env_is_not_a_location_override(){
        let (_t,b,p)=default_fixture("vodka");let install=b.join("vodka");
        let core=install.join("vodka-continued.exe");put(&core,b"fixture");
        put(&install.join("vodka-continued-launcher.exe"),b"fixture");
        let game=b.join("Game");put(&game.join("game_scarlett_master.exe"),b"fixture");
        let group=slot(&p,1,1,&header_bytes(day(4),0.25,"Graphics only"),PROFILE_FIXTURE);
        let before=fs::read(group.join("0")).unwrap();
        let conf=install.join("launcher-config.json");
        let good=json!({"paths":{"larpExe":core,"dataDir":install.join("data"),"gameDir":game}});
        let get=|env:&str|{
            let mut cfg=good.clone();cfg["launch"]=json!({"customEnv":env});put_json(&conf,&cfg);
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
            d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap().clone()
        };
        for text in [" ; ","larp_allow_taa_off = 1;","LARP_ALLOW_TAA_OFF=0"]{
            let row=get(text);assert_eq!(row["autoEligible"],true,"{text}: {}",row["reason"]);
            assert_eq!(row["processVerified"],false);
        }
        for text in ["LARP_DATA_DIR=other","LARP_UNKNOWN=1","LARP_ALLOW_TAA_OFF=1;LARP_SAVE_PROFILE=x",
                     "LARP_ALLOW_TAA_OFF=1;larp_allow_taa_off=0","LARP_ALLOW_TAA_OFF=path"]{
            let row=get(text);assert_eq!(row["autoEligible"],false);assert_eq!(row["reason"],"standalone_launch_override");
        }
        put_json(&conf,&good);fs::remove_file(game.join("game_scarlett_master.exe")).unwrap();
        let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap();
        assert_eq!(row["autoEligible"],false);assert_eq!(row["reason"],"standalone_game_path");
        assert_eq!(before,fs::read(group.join("0")).unwrap());
    }
    #[test]fn vodka114_launcher_counter_uses_only_bound_config_no_sum_and_no_writes(){
        let (_t,b,p)=default_fixture("vodka");let host=b.join("vodka/vodka-continued.exe");
        put(&host,b"fixture");put(&b.join("vodka/vodka-continued-launcher.exe"),b"fixture");
        let game=b.join("game");put(&game.join("game_scarlett_master.exe"),b"fixture");
        slot(&p,1,1,&header_bytes(day(4),0.2,"Clock"),PROFILE_FIXTURE);
        let roaming=b.join("roaming");let home=roaming.join("app.skuza.vodka");let beside=b.join("vodka");
        let cfg=json!({"paths":{"larpExe":host,"dataDir":beside.join("data"),"gameDir":game}});
        let clock=|total|json!({"version":1,"totalSeconds":total,"lastSessionSeconds":60});
        for (root,total) in [(&beside,36000),(&home,2580)]{
            put_json(&root.join("launcher-config.json"),&cfg);put_json(&root.join("playtime.json"),&clock(total));
        }
        let get=||{
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),Some(&roaming));
            let r=d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap();
            crate::runner_discovery::launcher_counter(r,Some(&roaming))
        };
        assert_eq!(get(),Some(36000));
        put_json(&beside.join("playtime.json"),&json!({"version":2,"totalSeconds":36000,"lastSessionSeconds":60}));
        assert_eq!(get(),None); // do not fall back to unrelated clock
        fs::remove_file(beside.join("launcher-config.json")).unwrap();assert_eq!(get(),Some(2580));
        put_json(&home.join("launcher-config.json"),&json!({"paths":{"larpExe":host,"dataDir":b.join("wrong"),"gameDir":game}}));
        assert_eq!(get(),None);
        assert_eq!(fs::read(home.join("playtime.json")).unwrap(),serde_json::to_vec(&clock(2580)).unwrap());
    }
    #[test]fn suspect_classic_native_and_host_guards(){
        let (_t,b,_)=default_fixture("vodka");
        for (root,id) in [("suspect-classic","suspect-classic"),("suspect-native","suspect-native"),
            ("Suspect/classic","suspect-package-classic"),("Suspect/native","suspect-package-native"),
            ("Suspect","suspect-standalone-classic"),("Suspect/native/home","suspect-standalone-native")]{
            slot(&documented_root(&b,root),1,1,&header_bytes(day(4),0.5,"Suspect"),PROFILE_FIXTURE);
            let d=discovery_at_with_roaming(std::slice::from_ref(&b),None);
            let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]==id).unwrap();
            assert_eq!(r["autoEligible"],false);assert!(r["titleImage"].is_null());
        }
        for n in ["vodka-native.exe","Suspect-Classic.exe","Suspect-Native-4.1.1.exe"]{assert!(potential_host(n))}
        for n in ["vodka-native.txt","Suspect-Native-a.dll","unrelated.exe"]{assert!(!potential_host(n))}
    }
    #[test]fn detects_community_and_victory_as_distinct_explicit_candidates(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Vodka"),PROFILE_FIXTURE);
        let larp=documented_root(&b,"CNF-Larp-Community");
        let vic=documented_root(&b,"victory");
        slot(&larp,1,1,&header_bytes(day(4),0.5,"Larp"),PROFILE_FIXTURE);
        slot(&vic,1,1,&header_bytes(day(5),0.75,"Victory"),PROFILE_FIXTURE);
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"ambiguous");
        assert_eq!(d["paths"],json!([p]));
        for (id,path) in [("larpcity-community",larp),("victory-family",vic)]{
            let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]==id).unwrap();
            assert_eq!(r["path"],json!(path));
            assert_eq!(r["readOnlyEligible"],true);
            assert_eq!(r["autoEligible"],false);
            assert_eq!(r["migrationEligible"],false);
            assert!(r["titleImage"].is_null());
        }
    }
    #[test]fn rdna_roaming_is_not_vodka_legacy(){
        let (_t,b,p)=default_fixture("vodka");
        let roaming=b.join("Roaming");
        let rdna=roaming.join("app.vglalala.vodka-rdna/data/7952987A/saves");
        slot(&rdna,1,1,&header_bytes(day(3),0.25,"RDNA"),PROFILE_FIXTURE);
        assert!(!p.join(PROFILE_FIXTURE).exists());
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="vodka-rdna").unwrap();
        assert!(same_path(Path::new(r["path"].as_str().unwrap()),&rdna));assert_eq!(r["readOnlyEligible"],true);
        assert_eq!(r["migrationEligible"],false);assert!(r["buildFingerprint"].is_null());
    }
    #[test]fn extended_migration_requires_actual_root_and_explicit_default_evidence(){
        let (_t,b,_)=default_fixture("vodka");
        let larp=documented_root(&b,"CNF-Larp-Community");fs::create_dir_all(&larp).unwrap();
        put(&b.join("CNF-Larp-Community/bin/larp.exe"),b"synthetic immutable executable");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title image (hash in preflight)");
        discovery_config(&b,&json!({"SelectedRunnerId":"cnf-community","GameExe":title}));
        let get=||{
            discovery_at(&[b.clone()],false)["candidates"].as_array().unwrap().iter()
              .find(|r|r["runnerId"]=="larpcity-community").unwrap().clone()
        };
        let row=get();assert_eq!(row["migrationEligible"],true);assert_eq!(row["titleImage"],json!(title));
        assert_eq!(row["autoEligible"],false);assert!(row["buildFingerprint"].is_null());
        put_json(&b.join("AmericasLauncher/launch-options.json"),&json!({"runners":{"cnf-community":{"env":{"LARP_DATA_DIR":"other"}}}}));
        let row=get();assert_eq!(row["migrationEligible"],false);assert!(row["titleImage"].is_null());
        fs::remove_dir(&larp).unwrap();
        // Missing leaf remains absent and is not proposed for migration.
        assert!(!larp.exists());
    }
    #[test]fn vodka_continued_americas_default_data_route_is_guarded(){
        let (_t,b,_)=default_fixture("vodka");
        let p=documented_root(&b,"vodka-continued");
        let group=slot(&p,1,1,&header_bytes(day(3),0.25,"Continued"),PROFILE_FIXTURE);
        let host=b.join("vodka-continued/vodka-continued.exe");
        put(&host,b"synthetic immutable executable");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka-continued","GameExe":title}));
        let opt=b.join("AmericasLauncher/launch-options.json");
        put_json(&opt,&json!({"runners":{"vodka-continued":{"env":{"LARP_DATA_DIR":r"{sourceDir}\data","LARP_MODS_DIR":r"{sourceDir}\mods"}}}}));
        let get=||discovery_at(&[b.clone()],false)["candidates"].as_array().unwrap().iter()
              .find(|r|r["runnerId"]=="vodka-continued").unwrap().clone();
        let row=get();assert_eq!(row["path"],json!(p));assert_eq!(row["titleImage"],json!(title));
        assert_eq!(row["migrationEligible"],true);assert_eq!(row["autoEligible"],true);
        assert_eq!(row["processVerified"],false);assert!(row["buildFingerprint"].is_null());
        let before=fs::read(group.join("0")).unwrap();
        for wrong in [json!({"LARP_DATA_DIR":r"{sourceDir}\other"}),json!({"LARP_DATA_DIR":b.join("other")}),
            json!({"LARP_DATA_DIR":r"{sourceDir}\data","larp_data_dir":r"{sourceDir}\data"}),json!({"XUID":"1"})]{
            put_json(&opt,&json!({"runners":{"vodka-continued":{"env":wrong}}}));
            let r=get();assert_eq!(r["migrationEligible"],false);assert_eq!(r["readOnlyEligible"],true);
            assert!(r["titleImage"].is_null());
        }
        put_json(&opt,&json!({"runners":{"vodka-continued":{"env":{"LARP_DATA_DIR":b.join("vodka-continued/data")}}}}));
        assert_eq!(get()["migrationEligible"],true);
        put(&b.join("vodka-continued/.al-exe.txt"),b"other.exe");
        assert_eq!(get()["migrationEligible"],false);
        put(&b.join("vodka-continued/.al-exe.txt"),b"vodka-continued.exe");
        put(&b.join("vodka-continued/.al-release.txt"),b"exe=other.exe");
        assert_eq!(get()["migrationEligible"],false);
        put(&b.join("vodka-continued/.al-release.txt"),b"exe=vodka-continued.exe");
        assert_eq!(get()["migrationEligible"],true);
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka-continued","GameExe":title,"LinkedRunners":{"vodka-continued":host}}));
        assert_eq!(get()["migrationEligible"],false);
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka-continued","GameExe":title}));
        fs::remove_file(group.join("blobs")).unwrap();
        assert_eq!(get()["migrationEligible"],false);
        assert_eq!(fs::read(group.join("0")).unwrap(),before);
    }
    #[test]fn vodka_continued_existing_data_is_one_candidate_not_old_watcher(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Continued in place"),PROFILE_FIXTURE);
        let host=b.join("vodka/vodka-continued.exe");
        put(&host,b"synthetic immutable executable");
        put(&b.join("vodka/vodka-continued-launcher.exe"),b"synthetic launcher");
        put(&b.join("vodka/vodka.exe"),b"older core still present");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka","GameExe":title}));
        let conf=b.join("vodka/launcher-config.json");
        let valid=json!({"paths":{"larpExe":host,"dataDir":b.join("vodka/data"),"gameDir":title.parent().unwrap()},"launch":{"customEnv":""}});
        put_json(&conf,&valid);
        let get=||{
            let d=discovery_at(&[b.clone()],false);
            let rows=d["candidates"].as_array().unwrap();
            assert_eq!(rows.iter().filter(|r|r["path"]==json!(p)).count(),1);
            rows.iter().find(|r|r["path"]==json!(p)).unwrap().clone()
        };
        let row=get();assert_eq!(row["runnerId"],"vodka-continued-in-place");assert_eq!(row["migrationEligible"],true);
        assert_eq!(row["processVerified"],false);assert!(watch_expected_at(&p,&[b.clone()]).is_err());
        let mut bad=valid.clone();bad["launch"]["customEnv"]=json!("LARP_DATA_DIR=other");put_json(&conf,&bad);
        assert_eq!(get()["migrationEligible"],false);assert!(watch_expected_at(&p,&[b.clone()]).is_err());
        bad=valid.clone();bad["paths"]["dataDir"]=json!(b.join("other"));put_json(&conf,&bad);
        assert_eq!(get()["migrationEligible"],false);
        let roaming=b.join("Roaming");
        put_json(&roaming.join("app.skuza.vodka/launcher-config.json"),&valid);
        // Existing unsafe/malformed portable config takes precedence over a valid roaming config.
        put(&conf,b"{");
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap();
        assert_eq!(row["migrationEligible"],false);
        fs::remove_file(&conf).unwrap();
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["path"]==json!(p)).unwrap();
        assert_eq!(row["migrationEligible"],true);
    }
    #[test]fn vodka_continued_separate_core_can_explicitly_use_old_or_roaming_data(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Old data"),PROFILE_FIXTURE);
        let host=b.join("vodka-continued/vodka-continued.exe");put(&host,b"new runner");
        put(&b.join("vodka-continued/vodka-continued-launcher.exe"),b"new launcher");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title");
        let roaming=b.join("Roaming");let conf=roaming.join("app.skuza.vodka/launcher-config.json");
        let data=roaming.join("app.skuza.vodka/data");
        let mut valid=json!({"paths":{"larpExe":host,"dataDir":b.join("vodka/data"),"gameDir":title.parent().unwrap()}});
        put_json(&conf,&valid);
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let rows=d["candidates"].as_array().unwrap();assert_eq!(rows.iter().filter(|r|r["path"]==json!(p)).count(),1);
        let row=rows.iter().find(|r|r["path"]==json!(p)).unwrap();
        assert_eq!(row["runnerId"],"vodka-continued-in-place");assert_eq!(row["migrationEligible"],true);
        let p=data.join("7952987A/saves");
        slot(&p,1,1,&header_bytes(day(4),0.5,"Roaming"),PROFILE_FIXTURE);
        valid["paths"]["dataDir"]=json!(data);put_json(&conf,&valid);
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="vodka-continued-roaming").unwrap();
        assert!(same_path(Path::new(row["path"].as_str().unwrap()),&p));assert_eq!(row["migrationEligible"],true);assert_eq!(row["processVerified"],false);
        valid["paths"]["larpExe"]=json!(b.join("other.exe"));put_json(&conf,&valid);
        let d=discovery_at_with_roaming(&[b],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="vodka-continued-roaming").unwrap();
        assert_eq!(row["migrationEligible"],false);assert_eq!(row["readOnlyEligible"],true);
    }
    #[test]fn vodka_continued_external_standalone_exact_roaming_binding_retains_old_data(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"External Continued"),PROFILE_FIXTURE);
        let install=b.parent().unwrap().join("Games/Vodka");
        let host=install.join("vodka-continued.exe");
        put(&host,b"synthetic new core");put(&install.join("vodka-continued-launcher.exe"),b"synthetic new launcher");
        put(&b.join("vodka/vodka.exe"),b"old core");
        put(&b.join("vodka/vodka-launcher.exe"),b"old launcher");
        let title=b.parent().unwrap().join("Games/GTA/Game/game_scarlett_master.exe");put(&title,b"synthetic title");
        let roaming=b.join("Roaming");
        let conf=roaming.join("app.skuza.vodka/launcher-config.json");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka","GameExe":title}));
        let valid=json!({"paths":{"larpExe":host,"dataDir":b.join("vodka/data"),"gameDir":title.parent().unwrap()},"launch":{"customEnv":""}});
        put_json(&conf,&valid);
        let get=||{
            let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
            let rows=d["candidates"].as_array().unwrap();
            assert_eq!(rows.iter().filter(|r|r["path"]==json!(p)).count(),1);
            rows.iter().find(|r|r["path"]==json!(p)).unwrap().clone()
        };
        let row=get();assert_eq!(row["runnerId"],"vodka-continued-in-place");
        assert_eq!(row["migrationEligible"],true);assert_eq!(row["autoEligible"],true);
        assert_eq!(row["executablePath"],json!(host));assert_eq!(row["processVerified"],false);
        // Existing local host config wins; a broken override never enables the old watcher or target.
        let local=install.join("launcher-config.json");put(&local,b"{");
        assert_eq!(get()["migrationEligible"],false);
        assert_eq!(get()["runnerId"],"vodka-continued-in-place");
        fs::remove_file(local).unwrap();assert_eq!(get()["migrationEligible"],true);
        let mut bad=valid.clone();bad["launch"]["customEnv"]=json!("LARP_DATA_DIR=other");put_json(&conf,&bad);
        assert_eq!(get()["migrationEligible"],false);
        fs::remove_file(install.join("vodka-continued-launcher.exe")).unwrap();put_json(&conf,&valid);
        assert_eq!(get()["migrationEligible"],false);assert_eq!(get()["runnerId"],"vodka-continued-in-place");
    }
    #[test]fn kovak_family_detected_for_inspection_but_not_direct_transfer(){
        let (_t,b,_)=default_fixture("vodka");
        let roaming=b.join("Roaming");
        let p=roaming.join("app.kovak/data/7952987A/saves");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Kovak"),PROFILE_FIXTURE);
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="kovak-family").unwrap();
        assert!(same_path(Path::new(row["path"].as_str().unwrap()),&p));assert_eq!(row["readOnlyEligible"],true);
        assert_eq!(row["migrationEligible"],false);assert_eq!(row["autoEligible"],false);assert!(row["titleImage"].is_null());
        assert!(crate::runner_discovery::has_alternate_root(&[b],Some(&roaming)));
        assert!(potential_host("KOVAK.EXE"));assert!(migration_launcher("kovak-launcher.exe"));
    }
    #[test]fn expanded_runner_catalog_is_bounded_and_only_verified_cnf_is_selectable(){
        let (_t,b,_)=default_fixture("vodka");
        // Absent nested parents must not produce dozens of ambiguous rows.
        let empty=discovery_at(&[b.clone()],false);assert_ne!(empty["status"],"ambiguous");
        let lmb=documented_root(&b,"larp-more-better");
        let group=slot(&lmb,1,1,&header_bytes(day(3),0.25,"LMB"),PROFILE_FIXTURE);
        fs::remove_file(group.join("blobs")).unwrap();
        let x=documented_root(&b,"XSEmu/runners/jaxe");
        slot(&x,1,1,&header_bytes(day(3),0.25,"JAXE"),PROFILE_FIXTURE);
        let unknown=documented_root(&b,"XSEmu/runners/unregistered");
        slot(&unknown,1,1,&header_bytes(day(3),0.25,"Unregistered"),PROFILE_FIXTURE);
        let cnf=documented_root(&b,"CNF-Larp-AMD");slot(&cnf,1,1,&header_bytes(day(3),0.25,"CNF"),PROFILE_FIXTURE);
        put(&b.join("CNF-Larp-AMD/bin/larp.exe"),b"synthetic immutable exe");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title");
        discovery_config(&b,&json!({"SelectedRunnerId":"cnf-amd","GameExe":title}));
        let get=||discovery_at(&[b.clone()],false);
        let d=get();let rows=d["candidates"].as_array().unwrap();
        assert!(!rows.iter().any(|r|r["path"]==json!(unknown)));
        let l=rows.iter().find(|r|r["runnerId"]=="lmb").unwrap();
        assert_eq!(l["archiveLayout"],"native_three");assert_eq!(l["readOnlyEligible"],true);assert_eq!(l["migrationEligible"],false);
        let j=rows.iter().find(|r|r["runnerId"]=="xsemu-jaxe").unwrap();
        assert_eq!(j["path"],json!(x));assert_eq!(j["archiveLayout"],"native_four");assert_eq!(j["migrationEligible"],false);
        assert!(crate::runner_discovery::preservation_family("xsemu-jaxe").is_some());
        assert!(crate::runner_discovery::preservation_family("xsemu-unregistered").is_none());
        let c=rows.iter().find(|r|r["runnerId"]=="cnf-amd").unwrap();
        assert_eq!(c["migrationEligible"],true);assert_eq!(c["processVerified"],false);
        discovery_config(&b,&json!({"SelectedRunnerId":"cnf-amd","GameExe":title,"CnfAmdFolder":b.join("other")}));
        let d=get();assert_eq!(d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="cnf-amd").unwrap()["migrationEligible"],false);
        assert!(potential_host("larp-znver5.exe"));assert!(potential_host("victory-amd.exe"));assert!(potential_host("jaxe.exe"));
    }
    #[test]fn tequila_recompdev_roaming_is_discovered_without_unsafe_restore(){
        let (_t,b,_)=default_fixture("vodka");
        let roaming=b.join("Roaming");
        let t=documented_root(&roaming,"app.tequila.launcher");
        slot(&t,1,1,&header_bytes(day(3),0.25,"Tequila"),PROFILE_FIXTURE);
        let d=discovery_at_with_roaming(&[b.clone()],Some(&roaming));
        let row=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="tequila-recompdev").unwrap();
        assert_eq!(row["path"],json!(t));assert_eq!(row["archiveEligible"],true);
        assert_eq!(row["readOnlyEligible"],true);assert_eq!(row["migrationEligible"],false);
        assert!(crate::runner_discovery::preservation_family("tequila-recompdev").is_some());
        assert!(crate::runner_discovery::preservation_family("tequila-neon-default").is_some());
        assert!(potential_host("tequila.exe"));assert!(migration_launcher("tequila-launcher.exe"));
        assert!(migration_launcher("launch.exe"));assert!(migration_launcher("GameSetup.exe"));
    }
    #[test]fn vodka_continued_process_and_launcher_are_explicit_blocks(){
        let (_t,b,_)=default_fixture("vodka");
        let host=b.join("vodka/vodka.exe");put(&host,b"old runner");
        assert!(potential_host("VODKA-CONTINUED.EXE"));assert!(migration_launcher("VODKA-CONTINUED-LAUNCHER.EXE"));
        assert!(classify_hosts(&host,&[("vodka-continued.exe".into(),None)]).is_err());
        assert!(!migration_launcher("vice-city-save-vault.exe"));
    }
    #[test]fn old_rdna_checkout_is_not_dedicated_vodka_migration_evidence(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Legacy routing"),PROFILE_FIXTURE);
        let host=b.join("AmericasLauncher/sources/vodka-rdna/target/release/vodka.exe");
        put(&host,b"old compiled RDNA");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"test image");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka-rdna","GameExe":title}));
        let d=discovery_at(&[b],false);
        let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="vodka").unwrap();
        assert_eq!(r["readOnlyEligible"],true);assert_eq!(r["migrationEligible"],false);
        assert!(r["titleImage"].is_null());assert_eq!(r["sourceSaveBuildVerified"],false);
        // Existing watcher behavior not broadened or reclassified by migration metadata.
        assert_eq!(r["processVerified"],true);
    }
    #[test]fn explicit_dedicated_vodka_can_watch_distinct_other_runner_but_not_ambiguous_routes(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Vodka"),PROFILE_FIXTURE);
        let host=b.join("vodka/vodka.exe");put(&host,b"synthetic immutable exe");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka"}));
        put_json(&b.join("AmericasLauncher/launch-options.json"),&json!({"runners":{"vodka":{"extraArgs":"-skipToIIS --stream-budget 3000"}}}));
        let other=documented_root(&b,"victory");
        let s=slot(&other,1,1,&header_bytes(day(4),0.5,"Distinct"),PROFILE_FIXTURE);
        fs::remove_file(s.join("blobs")).unwrap(); // three-member preservation-only root
        assert_eq!(watch_expected_at(&p,&[b.clone()]).unwrap(),host);
        assert!(classify_hosts(&host,&[("victory.exe".into(),None)]).is_err());
        put_json(&b.join("AmericasLauncher/shared-saves/sharing.json"),&json!({"enabled":true}));
        assert!(watch_expected_at(&p,&[b.clone()]).is_err());
        fs::remove_file(b.join("AmericasLauncher/shared-saves/sharing.json")).unwrap();
        slot(&other,2,1,&header_bytes(day(5),0.75,"Second profile"),"abcdef1234567890");
        assert!(watch_expected_at(&p,&[b.clone()]).is_err());
        let d=discovery_at(&[b],false);assert_eq!(d["status"],"ambiguous");
    }
    #[test]fn launcher_guard_is_only_for_migration(){
        assert!(migration_launcher("AmericasLauncher.exe"));
        assert!(!potential_host("AmericasLauncher.exe"));
        assert!(migration_launcher("VODKA-LAUNCHER.EXE"));
        assert!(!migration_launcher("vice-city-save-vault.exe"));
    }
    #[test]fn exact_initialized_new_runner_is_selectable_but_not_watched(){
        let (_t,b,_)=default_fixture("vodka");
        let p=documented_root(&b,"CNF-Larp-Community");
        let d=slot(&p,1,1,&header_bytes(day(3),0.25,"New runner"),PROFILE_FIXTURE);
        put(&b.join("CNF-Larp-Community/bin/larp.exe"),b"synthetic immutable executable");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"synthetic title");
        discovery_config(&b,&json!({"SelectedRunnerId":"cnf-community","GameExe":title}));
        let get=||discovery_at(&[b.clone()],false);
        let info=get();assert_eq!(info["status"],"unique");assert_eq!(info["paths"],json!([p]));
        let row=info["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="larpcity-community").unwrap();
        assert_eq!(row["autoEligible"],true);assert_eq!(row["migrationEligible"],true);
        assert_eq!(row["processVerified"],false);assert!(row["processName"].is_null());
        fs::remove_file(d.join("manifest")).unwrap();
        let info=get();let row=info["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="larpcity-community").unwrap();
        assert_eq!(row["autoEligible"],false);assert_eq!(row["migrationEligible"],false);
        assert_ne!(info["status"],"unique");
    }
    #[test]fn extended_multiple_profiles_do_not_become_selectable(){
        let (_t,b,_)=default_fixture("vodka");
        let larp=documented_root(&b,"CNF-Larp-Community");
        slot(&larp,1,1,&header_bytes(day(3),0.25,"One"),PROFILE_FIXTURE);
        slot(&larp,1,1,&header_bytes(day(4),0.75,"Two"),"abcdef1234567890");
        let d=discovery_at(&[b],false);
        let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="larpcity-community").unwrap();
        assert_eq!(d["status"],"ambiguous");assert_eq!(r["profileCount"],2);assert_eq!(r["readOnlyEligible"],false);
        assert_eq!(r["migrationEligible"],false);
    }
    #[cfg(unix)]
    #[test]fn extended_reparse_root_blocks_without_traversal(){
        use std::os::unix::fs::symlink;
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Vodka"),PROFILE_FIXTURE);
        let remote=b.join("outside-runner");
        slot(&remote.join("data/7952987A/saves"),1,1,&header_bytes(day(4),0.5,"Do not inspect"),PROFILE_FIXTURE);
        symlink(&remote,b.join("CNF-Larp-Community")).unwrap();
        let d=discovery_at(&[b.clone()],false);
        let r=d["candidates"].as_array().unwrap().iter().find(|r|r["runnerId"]=="larpcity-community").unwrap();
        assert_eq!(r["reason"],"unsafe_root");assert!(r["profileCount"].is_null());
        assert_eq!(r["readOnlyEligible"],false);assert!(!d.to_string().contains("Do not inspect"));
        assert!(crate::runner_discovery::has_alternate_root(&[b],None));
    }
    #[test]fn discovery_current_default_without_index(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"unique");assert_eq!(d["paths"],json!([p]));
        assert_eq!(d["candidates"][0]["profileCount"],1);assert_eq!(d["candidates"][0]["autoEligible"],true);
        assert_eq!(d["processVerified"],false);assert!(d["processName"].is_null());assert!(d["processSuggestion"].is_null());
        assert_eq!(read_stats_at(&p,&b)["progress_percent"],25.0);
    }
    #[test]fn discovery_legacy_default_supported(){
        let (_t,b,p)=default_fixture("larp");
        slot(&p,1,1,&header_bytes(day(3),0.5,"Synthetic legacy"),PROFILE_FIXTURE);
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"unique");assert_eq!(d["paths"],json!([p]));
        assert!(d["candidates"][0]["label"].as_str().unwrap().contains("legacy"));
        assert_eq!(read_stats_at(&p,&b)["progress_percent"],50.0);
    }
    #[test]fn discovery_corrupt_newest_or_unrelated_title_not_auto(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"Older"),PROFILE_FIXTURE);
        slot(&p,1,2,b"corrupt newest",PROFILE_FIXTURE);
        let other=b.join("vodka/data/0123ABCD/saves");
        slot(&other,1,1,&header_bytes(day(4),0.25,"Other title"),PROFILE_FIXTURE);
        discovery_index(&b,&other);
        let d=discovery_at(&[b],false);
        assert_eq!(d["status"],"unavailable");assert_eq!(d["paths"],json!([]));assert_eq!(d["candidates"],json!([]));
    }
    #[test]fn discovery_current_and_legacy_ambiguous_no_latest_guess(){
        let (_t,b,p)=default_fixture("vodka");let legacy=documented_root(&b,"larp");
        slot(&p,1,1,&header_bytes(day(4),0.75,"Newer"),PROFILE_FIXTURE);
        slot(&legacy,1,1,&header_bytes(day(3),0.25,"Older"),PROFILE_FIXTURE);
        let d=discovery_at(&[b],false);assert_eq!(d["status"],"ambiguous");
        assert_eq!(d["paths"].as_array().unwrap().len(),2);assert!(d["processName"].is_null());
        assert!(d["candidates"].as_array().unwrap().iter().all(|c|c["autoEligible"]==true));
    }
    #[test]fn discovery_multiple_profiles_same_root_not_selectable(){
        let (_t,b,p)=default_fixture("vodka");
        slot(&p,1,1,&header_bytes(day(3),0.25,"One"),PROFILE_FIXTURE);
        slot(&p,1,1,&header_bytes(day(4),0.75,"Two"),"abcdef1234567890");
        let d=discovery_at(&[b.clone()],true);assert_eq!(d["status"],"ambiguous");assert_eq!(d["paths"],json!([]));
        assert_eq!(d["candidates"][0]["profileCount"],2);assert_eq!(d["candidates"][0]["autoEligible"],false);
        assert!(d["processName"].is_null());assert_eq!(d["processVerified"],false);
        let legacy=documented_root(&b,"larp");slot(&legacy,1,1,&header_bytes(day(5),0.5,"Unique other"),PROFILE_FIXTURE);
        let d=discovery_at(&[b],false);assert_eq!(d["status"],"ambiguous");assert_eq!(d["paths"].as_array().unwrap().len(),1);
    }
    #[test]fn discovery_unverified_guest_exe_only_suggestion(){
        let (_t,b,p)=default_fixture("vodka");slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);discovery_index(&b,&p);
        let guest=b.join("arbitrary/game_scarlett_master.exe");put(&guest,b"not a program");
        discovery_config(&b,&json!({"GameExe":guest,"SelectedRunnerId":"another","SteamRunnerId":"vodka","PlayTime":{"vodka":{"Seconds":2705}}}));
        let d=discovery_at(&[b.clone()],false);
        assert_eq!(d["status"],"unique");assert!(d["processName"].is_null());assert_eq!(d["processVerified"],false);
        assert_eq!(d["processSuggestion"],"vodka.exe");assert!(!d.to_string().contains("game_scarlett_master"));
        let observed=discovery_at(&[b],true);assert!(observed["processName"].is_null());assert_eq!(observed["processVerified"],false);
    }
    #[test]fn discovery_installed_runner_needs_current_selected_metadata(){
        let (_t,b,p)=default_fixture("vodka");slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        let exe=b.join("AmericasLauncher/sources/vodka/target/release/vodka.exe");put(&exe,b"synthetic executable metadata only");
        discovery_config(&b,&json!({"SelectedRunnerId":"another","PlayTime":{"vodka":{"Seconds":10}}}));
        let d=discovery_at(&[b.clone()],false);assert!(d["processName"].is_null());
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka","PlayTime":{"vodka":{"Seconds":10}}}));
        let d=discovery_at(&[b],false);assert_eq!(d["processName"],"vodka.exe");assert_eq!(d["processVerified"],true);
    }
    #[cfg(unix)]
    #[test]fn discovery_never_follows_linked_profile_or_runner(){
        use std::os::unix::fs::symlink;
        let (_t,b,p)=default_fixture("vodka");
        let real=b.join("elsewhere");slot(&real,1,1,&header_bytes(day(3),0.25,"Other"),PROFILE_FIXTURE);
        symlink(real.join(PROFILE_FIXTURE),p.join(PROFILE_FIXTURE)).unwrap();
        let d=discovery_at(&[b.clone()],false);assert_eq!(d["status"],"ambiguous");assert_eq!(d["paths"],json!([]));
        fs::remove_file(p.join(PROFILE_FIXTURE)).unwrap();
        slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        let exe=b.join("AmericasLauncher/sources/vodka/target/release/vodka.exe");fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let other=b.join("other.exe");put(&other,b"fake");symlink(other,exe).unwrap();
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka","PlayTime":{"vodka":{"Seconds":3}}}));
        let d=discovery_at(&[b],false);assert!(d["processName"].is_null());assert_eq!(d["processVerified"],false);
    }


    #[test]fn release_direct_root_history_with_other_selected_runner(){
        let (_t,b,p)=default_fixture("vodka");slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        discovery_index(&b,&p);
        discovery_config(&b,&json!({"SelectedRunnerId":"darner","PlayTime":{"vodka":{"Seconds":100}}}));
        let exe=b.join("vodka/vodka.exe");put(&exe,b"synthetic executable metadata only");
        let d=discovery_at(&[b.clone()],false);assert_eq!(d["processName"],"vodka.exe");assert_eq!(d["processVerified"],true);
        assert_eq!(watch_expected_at(&p,&[b.clone()]).unwrap(),exe);
        let another=b.join("AmericasLauncher/sources/vodka/target/release/vodka.exe");put(&another,b"other ordinary build");
        assert!(watch_expected_at(&p,&[b.clone()]).is_err());assert!(discovery_at(&[b],false)["processName"].is_null());
    }
    #[test]fn watch_path_filter_and_process_evidence(){
        let (_t,b,p)=default_fixture("vodka");slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        let exe=b.join("vodka/vodka.exe");put(&exe,b"synthetic host metadata");
        discovery_config(&b,&json!({"SelectedRunnerId":"vodka"}));
        assert!(watch_expected_at(&b.join("manual"),&[b.clone()]).is_err());
        assert_eq!(watch_expected_at(&p,&[b.clone()]).unwrap(),exe);
        assert_eq!(classify_hosts(&exe,&[]).unwrap(),None);
        assert_eq!(classify_hosts(&exe,&[("VODKA.EXE".into(),Some(exe.clone())),("vodka.exe".into(),Some(exe.clone()))]).unwrap(),Some("vodka.exe".into()));
        let wrong=b.join("wrong/vodka.exe");put(&wrong,b"not the expected path");
        assert!(classify_hosts(&exe,&[("vodka.exe".into(),Some(wrong))]).is_err());
        assert!(classify_hosts(&exe,&[("vodka.exe".into(),None)]).is_err());
        assert!(classify_hosts(&exe,&[("darner.exe".into(),None)]).is_err());
        let other=documented_root(&b,"larp");slot(&other,1,1,&header_bytes(day(3),0.25,"Other"),PROFILE_FIXTURE);
        assert!(watch_expected_at(&p,&[b]).is_err());
    }
    #[test]fn split_overall_and_story_menu_and_clear_float(){
        let (_t,_b,s)=setup();let mut raw=header_bytes(day(4),0.1485,"Fixture checkpoint");
        let menu=(14u32<<25)|(19u32<<18)|(3u32<<8);
        raw[24..28].copy_from_slice(&menu.to_le_bytes());
        let d=slot(&s,1,1,&raw,PROFILE_FIXTURE);
        let stats=story(&s);
        assert_eq!(stats["progress_basis"],"story");assert_eq!(stats["progress_percent"],14.85);
        assert_eq!(stats["story_progress_percent"],14.85);assert_eq!(stats["overall_progress_percent"],11.02);
        assert_eq!(stats["story_progress_approximate"],false);assert_eq!(stats["overall_progress_approximate"],true);
        assert_eq!(stats["character_availability"]["lucia"]["status"],"unknown");
        fs::remove_file(d.join("0")).unwrap();
        let approx=story(&s);assert_eq!(approx["story_progress_percent"],14.96);assert_eq!(approx["story_progress_approximate"],true);
        put(&d.join("0"),&fixture_pair(&raw[..296],14.85));
        let mut tampered=fs::read(d.join("0")).unwrap();tampered[0x160]^=1;put(&d.join("0"),&tampered);
        assert!(story(&s)["progress_percent"].is_null());
    }
    #[test]fn existent_unsafe_root_prevents_silent_auto_selection(){
        let (_t,b,p)=default_fixture("vodka");slot(&p,1,1,&header_bytes(day(3),0.25,"Synthetic"),PROFILE_FIXTURE);
        let non_dir=documented_root(&b,"larp");put(&non_dir,b"inaccessible incompatible root");
        let d=discovery_at(&[b.clone()],false);assert_eq!(d["status"],"ambiguous");
        assert_eq!(d["paths"],json!([p]));assert_eq!(d["candidates"].as_array().unwrap().len(),2);
        assert!(d["processName"].is_null());assert!(watch_expected_at(&p,&[b]).is_err());
    }
    #[test]fn completed_story_uses_overall_clear_float(){
        let (_t,_b,s)=setup();let mut raw=header_bytes(day(4),0.67,"Synthetic");
        let menu=(85u32<<25)|(127u32<<18)|(1u32<<8);raw[24..28].copy_from_slice(&menu.to_le_bytes());
        slot(&s,1,1,&raw,PROFILE_FIXTURE);let stats=story(&s);
        assert_eq!(stats["progress_basis"],"overall");assert_eq!(stats["progress_percent"],67.0);
        assert_eq!(stats["story_progress_percent"],100.0);assert_eq!(stats["overall_progress_approximate"],false);
    }


    #[test]fn deep_current_requires_unique_valid_paired_slot(){
        let (_t,_b,s)=setup();
        let d=slot(&s,1,1,&header_bytes(day(4),0.25,"One"),PROFILE_FIXTURE);
        assert!(same_path(&deep_current_slot(&s).unwrap().0,&d));
        let other=slot(&s,2,1,&header_bytes(day(4),0.25,"One"),PROFILE_FIXTURE);
        // Same clear metadata still has two different physical slots.
        assert!(deep_current_slot(&s).is_err());
        fs::remove_dir_all(other.parent().unwrap()).unwrap();
        slot(&s,2,2,b"newest invalid",PROFILE_FIXTURE);
        assert!(deep_current_slot(&s).is_err());
    }
    #[test]fn deep_pair_strong_digest_detects_payload_changes(){
        let (_t,b,s)=setup();
        let d=slot(&s,1,1,&header_bytes(day(4),0.25,"Synthetic"),PROFILE_FIXTURE);
        let pair=capture_pair(&s).unwrap();
        let fake_title=b.join("known-fake-title.exe");put(&fake_title,b"synthetic");
        let ts=deep_stamp(&fake_title).unwrap();let key=deep_key(&pair,fake_title.clone(),ts);
        let same=capture_pair(&s).unwrap();assert!(same_deep_pair(&key,&same,&fake_title,&deep_stamp(&fake_title).unwrap()));
        // Same clear header/time/length; changed opaque payload must not
        // allow a stale verified derived result to be reused.
        let mut raw=fs::read(d.join("0")).unwrap();raw[ASAV_HEADER_SIZE]^=1;put(&d.join("0"),&raw);
        let changed=capture_pair(&s).unwrap();
        assert_eq!(pair.header.date,changed.header.date);assert_ne!(pair.source_digest,changed.source_digest);
        assert!(!same_deep_pair(&key,&changed,&fake_title,&deep_stamp(&fake_title).unwrap()));
    }
    #[test]fn deep_title_path_and_generic_sources_reject_without_callback(){
        let (_t,b,s)=setup();
        let exe=b.join("game_scarlett_master.exe");put(&exe,b"wrong build");
        put_json(&b.join("AmericasLauncher/config.json"),&json!({"GameExe":exe}));
        assert!(deep_title_path(&b).is_err());
        put_json(&b.join("AmericasLauncher/config.json"),&json!({"GameExe":b.join("other.exe")}));
        assert!(deep_title_path(&b).is_err());
        let mut cache=DeepCache::default();
        assert!(read_deep_with(&s,&mut cache,|_,_,_|panic!("decoder must not execute for unrelated synthetic root")).is_err());
        assert!(cache.entry.is_none());
    }
    #[test]fn deep_extended_adapter_requires_exact_verified_selection_and_supported_title(){
        let (_t,b,_)=default_fixture("vodka");
        let title=b.join("title/game_scarlett_master.exe");put(&title,b"wrong build");
        let row=json!({"runnerId":"larpcity-community","autoEligible":true,"readOnlyEligible":true,
            "migrationEligible":true,"ambiguous":false,"titleImageEvidence":"current_configured_title_only",
            "titleImage":title});
        // The dedicated candidate passes adapter gating, then an invalid
        // actual image is rejected by the unchanged size/build check.
        assert_eq!(deep_error_from(deep_candidate_title(&row).unwrap_err()),DeepError::Unsupported);
        for (field,wrong) in [("runnerId",json!("victory-family")),("autoEligible",json!(false)),
          ("migrationEligible",json!(false)),("readOnlyEligible",json!(false)),("ambiguous",json!(true)),
          ("titleImageEvidence",json!(null))]{
            let mut r=row.clone();r[field]=wrong;
            assert_eq!(deep_error_from(deep_candidate_title(&r).unwrap_err()),DeepError::Unavailable);
        }
        for id in ["vodka-rdna","vodka-continued","vodka-continued-in-place","vodka-continued-roaming"]{
            let mut r=row.clone();r["runnerId"]=json!(id);
            assert_eq!(deep_error_from(deep_candidate_title(&r).unwrap_err()),DeepError::Unsupported);
        }
    }
    #[test]fn deep_error_status_is_static_and_volume_guard(){
        assert_eq!(deep_error_from(StatsError("DEEP_UNSUPPORTED")).status(),"unsupported");
        assert_eq!(deep_error_from(StatsError("DEEP_INTEGRITY")).status(),"integrity_error");
        assert_eq!(deep_error_from(StatsError("The current story changed during inspection.")).status(),"stale");
        assert_eq!(deep_error_from(StatsError(FILE_ERR)).status(),"unavailable");
        assert!(!local_volume(Path::new("relative/path")));
        #[cfg(windows)] {assert!(!local_volume(Path::new(r"\\server\share\game.exe")));}
    }
    #[test]fn deep_summary_reports_header_conflicts_without_double_counting(){
        let (_t,_b,s)=setup();
        let d=slot(&s,1,1,&header_bytes(day(4),0.25,"Synthetic"),PROFILE_FIXTURE);
        let h=header(&d.join("1")).unwrap();
        let ts=h.date.to_rfc3339_opts(SecondsFormat::Micros,true);
        let mut report=json!({"dataOrigin":"authenticated_local_save","verifiedSaveTimestamp":ts,
            "storyPercent":25.0,"overallPercent":h.overall,"warnings":[],
            "coverage":{"statRows":7,"knownRows":3,"unknownRows":3,"invalidKnownRows":1},
            "metricGroups":[{"id":"completion","metrics":[
                {"directPath":"storyPercent","value":25.0},{"directPath":"overallPercent","value":h.overall},
                {"directPath":"checklist.optionalTasks","value":7.0}]}]});
        let verified=validate_deep_summary(report.clone(),&h).unwrap();
        assert_eq!(verified["coverage"]["headerDiscrepancies"],0);
        report["storyPercent"]=json!(75.0);
        report["overallPercent"]=if h.overall<50.0{json!(95.0)}else{json!(5.0)};
        let rejected=validate_deep_summary(report,&h).unwrap();
        assert!(rejected["storyPercent"].is_null()&&rejected["overallPercent"].is_null());
        let c=&rejected["coverage"];
        assert_eq!(c["headerDiscrepancies"],2);
        assert_eq!(c["knownRows"],3);
        assert_eq!(c["knownRows"].as_u64().unwrap()+c["unknownRows"].as_u64().unwrap()+c["invalidKnownRows"].as_u64().unwrap(),c["statRows"].as_u64().unwrap());
        let metrics=rejected["metricGroups"][0]["metrics"].as_array().unwrap();
        assert_eq!(metrics.len(),1);assert_eq!(metrics[0]["directPath"],"checklist.optionalTasks");
        let cached=validate_deep_summary(rejected.clone(),&h).unwrap();
        assert_eq!(cached,rejected);
    }
    #[test]fn deep_summary_bound_timestamp_and_counter_consistency(){
        let (_t,_b,s)=setup();
        let d=slot(&s,1,1,&header_bytes(day(4),0.25,"Synthetic"),PROFILE_FIXTURE);
        let h=header(&d.join("1")).unwrap();
        let ts=h.date.to_rfc3339_opts(SecondsFormat::Micros,true);
        let matching=json!({"dataOrigin":"authenticated_local_save","verifiedSaveTimestamp":ts,
            "storyPercent":25.0,"overallPercent":h.overall,"warnings":[]});
        let v=validate_deep_summary(matching.clone(),&h).unwrap();assert_eq!(v["storyPercent"],25.0);
        let mut wrong=matching.clone();wrong["storyPercent"]=json!(75.0);
        let v=validate_deep_summary(wrong,&h).unwrap();assert!(v["storyPercent"].is_null());assert_eq!(v["overallPercent"],h.overall);
        let mut stale=matching.clone();stale["verifiedSaveTimestamp"]=json!("2025-01-03T00:00:00Z");
        assert!(validate_deep_summary(stale,&h).is_err());
        let mut external=matching;external["dataOrigin"]=json!("user_export");
        assert!(validate_deep_summary(external,&h).is_err());
    }

}

pub(crate) fn read_deep_stats(save:&Path,cache:&mut DeepCache)->Result<Value,DeepError>{
    use crate::save_decode::{Group,framing::{TitleImage,Frame,FrameError}};
    use crate::live_metrics::{StoryView,extract_verified};
    let frame_error=|e:FrameError|match e{
        FrameError::Build|FrameError::Section|FrameError::Unsupported=>StatsError("DEEP_UNSUPPORTED"),
        FrameError::Header|FrameError::Length|FrameError::Arithmetic|FrameError::Authentication
        |FrameError::DecodedStructure(_)=>StatsError("DEEP_INTEGRITY"),
    };
    read_deep_with(save,cache,|image,encrypted,timestamp|{
        let title=TitleImage::from_supported(image).map_err(frame_error)?;
        let frame=Frame::inspect(encrypted).map_err(frame_error)?;
        let story=frame.authenticated_read(&title).map_err(frame_error)?;
        let view=StoryView::from_lookup(|k|story.block(Group::Code,k),|k|story.block(Group::Script,k));
        extract_verified(view,timestamp).ok_or(StatsError("DEEP_INTEGRITY"))
    }).map_err(deep_error_from)
}
