//! Bounded, local save vault. The portable ZIP/manifest format is compatible
//! with the audited Python reference. No registry, tokens, game binaries or
//! arbitrary recursive discovery. A provider never receives unverified data.
use chrono::{DateTime, SecondsFormat, Utc};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, fs::{self, File, Metadata, OpenOptions},
          io::{self, Read, Write, Seek, SeekFrom}, path::{Path, PathBuf, Component},
          time::SystemTime, fmt};
use tempfile::{NamedTempFile, Builder};
use unicode_normalization::UnicodeNormalization;
use uuid::Uuid;
use zip::{ZipArchive, ZipWriter, CompressionMethod, write::SimpleFileOptions};

pub const MAX_FILES: usize = 2048;
pub const MAX_FILE: u64 = 64 << 20;
pub const MAX_TOTAL: u64 = 256 << 20;
pub const MAX_MANIFEST: u64 = 1 << 20;
pub const MAX_ARCHIVE: u64 = MAX_TOTAL + (8 << 20);
pub const MAX_DIR_ENTRIES: usize = 12000;
pub const CHUNK: usize = 256 << 10;
pub const CURRENT_ARCHIVE: &str = "vice-city-current.zip";
const FOCUS: &str = "Choose a dedicated save folder (not the game, launcher or user home folder).";
const BUSY: &str = "Save files changed while being read. Close the game and retry.";

#[derive(Debug, Clone)]
pub struct VaultError(pub String);
impl fmt::Display for VaultError { fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result { f.write_str(&self.0) } }
impl std::error::Error for VaultError {}
impl From<io::Error> for VaultError { fn from(e:io::Error)->Self { Self(format!("Local file operation failed ({:?}).",e.kind())) } }
impl From<zip::result::ZipError> for VaultError { fn from(_:zip::result::ZipError)->Self { Self("Unreadable or corrupted snapshot.".into()) } }
impl From<serde_json::Error> for VaultError { fn from(_:serde_json::Error)->Self { Self("Invalid snapshot JSON.".into()) } }
pub type VaultResult<T> = Result<T,VaultError>;
pub(crate) fn fail<T>(s:impl Into<String>)->VaultResult<T> { Err(VaultError(s.into())) }

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncExpectation { pub local_hash:Option<String>, pub cloud_hash:Option<String>, pub cloud_revision:Option<String> }
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncBaseline { pub hash:Option<String>, pub revision:Option<String> }

pub(crate) fn utc_time(t:SystemTime)->String { DateTime::<Utc>::from(t).to_rfc3339_opts(SecondsFormat::Micros,true) }
pub(crate) fn utc()->String { Utc::now().to_rfc3339_opts(SecondsFormat::Micros,true) }
pub(crate) fn ts(s:&str)->VaultResult<DateTime<Utc>> {
    if !s.ends_with('Z') || s.len()<20 || s.len()>27 || !s.is_ascii() { return fail("Invalid snapshot timestamp."); }
    let d=DateTime::parse_from_rfc3339(s).map_err(|_|VaultError("Invalid snapshot timestamp.".into()))?;
    Ok(d.with_timezone(&Utc))
}
fn new_id(created:&str)->VaultResult<String> { Ok(format!("{}-{}",ts(created)?.format("%Y%m%dT%H%M%S%6fZ"), &Uuid::new_v4().simple().to_string()[..16])) }
pub(crate) fn valid_id(id:&str)->bool {
    let b=id.as_bytes(); b.len()==39 && b[8]==b'T' && b[21]==b'Z' && b[22]==b'-' && b[..8].iter().all(u8::is_ascii_digit)
        && b[9..21].iter().all(u8::is_ascii_digit) && lower_hex(&id[23..],16)
}
pub(crate) fn hex(data:&[u8])->String { data.iter().map(|b|format!("{b:02x}")).collect() }
fn lower_hex(s:&str,n:usize)->bool { s.len()==n && s.bytes().all(|b|b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) }
fn any_hex(s:&str,n:usize)->bool { s.len()==n && s.bytes().all(|b|b.is_ascii_hexdigit()) }
pub(crate) fn valid_hash(s:&str)->bool { lower_hex(s,64) }
fn guid(s:&str)->bool { let v:Vec<_>=s.split('-').collect(); v.len()==5 && v.iter().zip([8,4,4,4,12]).all(|(p,n)|any_hex(p,n)) }
fn group(s:&str)->bool {
    let Some((a,b))=s.split_once('~') else {return false};
    let a=a.to_ascii_lowercase(); any_hex(b,16) && (a=="player" || a=="settingsprofilesettings" ||
        (a.len()==8 && a.starts_with("sarc") && a.as_bytes()[4..].iter().all(u8::is_ascii_digit)))
}
fn version(s:&str)->bool { let b=s.as_bytes(); (2..=10).contains(&b.len()) && matches!(b[0],b'v'|b'V') && (b'1'..=b'9').contains(&b[1]) && b[2..].iter().all(u8::is_ascii_digit) }
fn leaf(s:&str)->bool { matches!(s,"0"|"1"|"blobs"|"manifest") }
fn generic(s:&str)->bool {
    if s.is_empty() || s.len()>160 || s.nfc().collect::<String>()!=s || !s.chars().next().is_some_and(char::is_alphanumeric)
        || s.trim_matches([' ','.'])!=s || s.contains("..") || !s.chars().all(|c|c.is_alphanumeric() || " _-.()[]".contains(c)) {return false}
    let fold=s.to_lowercase(); let norm=fold.nfkc().collect::<String>(); let reserved=norm.split('.').next().unwrap_or("").trim_end_matches([' ','.']);
    if matches!(reserved,"con"|"aux"|"prn"|"nul") || (reserved.len()==4 && (reserved.starts_with("com")||reserved.starts_with("lpt")) && reserved.as_bytes()[3].is_ascii_digit()) {return false}
    let base=fold.strip_suffix(".bak").unwrap_or(&fold);
    base.ends_with(".sav") || base.ends_with(".save") || (base.starts_with("sgta") && (6..=12).contains(&base.len()) && base.as_bytes()[4..].iter().all(u8::is_ascii_digit))
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)] pub(crate) enum Family { Generic, Native }
fn shape(s:&str)->Option<Family> {
    if s.len()>220 {return None}
    let p:Vec<_>=s.split('/').collect();
    if p.len()==1 && generic(p[0]) {Some(Family::Generic)}
    else if p.len()==5 && any_hex(p[0],16) && guid(p[1]) && group(p[2]) && version(p[3]) && leaf(p[4]) {Some(Family::Native)} else {None}
}
pub(crate) fn validate_set<'a>(names:impl IntoIterator<Item=&'a str>)->VaultResult<Option<Family>> {
    validate_layout(names,false)
}
// Preservation-only native variant. This is intentionally NOT accepted by
// standard sync/restore archives or by the four-file migration validator.
pub(crate) fn validate_three_set<'a>(names:impl IntoIterator<Item=&'a str>)->VaultResult<Option<Family>>{
    validate_layout(names,true)
}
fn validate_layout<'a>(names:impl IntoIterator<Item=&'a str>,three:bool)->VaultResult<Option<Family>> {
    let mut folded=BTreeSet::new(); let mut family=None;
    let mut containers:BTreeMap<String,BTreeSet<String>>=BTreeMap::new(); let mut prefixes=BTreeMap::new();
    for name in names {
        if folded.len()>=MAX_FILES || !folded.insert(name.to_lowercase()) {return fail("Too many, duplicate or case-conflicting save files.")}
        let current=shape(name).ok_or_else(||VaultError("Unsupported save layout.".into()))?;
        if family.is_some_and(|x|x!=current) { return fail("Unsupported mixed save layout."); }
        family=Some(current);
        if current==Family::Native {
            let bits:Vec<_>=name.split('/').collect();
            for depth in 1..=4 { let p=bits[..depth].join("/"); if prefixes.insert(p.to_lowercase(),p.clone()).is_some_and(|old|old!=p) {return fail("Case-conflicting save directories.")}}
            containers.entry(bits[..4].join("/")).or_default().insert(bits[4].to_string());
        }
    }
    if three {
        if family!=Some(Family::Native)||containers.values().any(|set|set.len()!=3||!["0","1","manifest"].iter().all(|x|set.contains(*x))){
            return fail("Preservation requires exact 0, 1 and manifest containers without blobs.")
        }
    }else if containers.values().any(|set|set.len()!=4 || !["0","1","blobs","manifest"].iter().all(|x|set.contains(*x))) {return fail("Incomplete save container: expected 0, 1, blobs and manifest together.")}
    Ok(family)
}

pub(crate) fn local_path(path:&Path)->VaultResult<PathBuf> {
    let text=path.to_str().ok_or_else(||VaultError("Choose a supported local path.".into()))?;
    if text.trim().is_empty() || text.chars().any(|c|c=='\0'||c.is_control()) || text.starts_with("\\\\") || text.starts_with("//")
        || path.components().any(|c|matches!(c,Component::ParentDir)) {return fail("Choose a local folder (no network/device paths or '..').")}
    #[cfg(windows)] {
        use std::path::Prefix;
        if !matches!(path.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_))) || text.get(2..).is_some_and(|s|s.contains(':')) {
            return fail("Choose an absolute local disk path, not network/device paths or streams.")
        }
        use std::os::windows::ffi::OsStrExt;
        let root=path.ancestors().last().ok_or_else(||VaultError("Invalid local path.".into()))?;
        let wide:Vec<u16>=root.as_os_str().encode_wide().chain([0]).collect();
        if unsafe{windows_sys::Win32::Storage::FileSystem::GetDriveTypeW(wide.as_ptr())}==4 { return fail("Network drives are not supported."); }
    }
    let p=if path.is_absolute(){path.to_path_buf()}else{std::env::current_dir()?.join(path)};
    Ok(p.components().collect())
}
pub(crate) fn scope(path:&Path,label:&str)->VaultResult<()> {
    let home=std::env::var_os(if cfg!(windows){"USERPROFILE"}else{"HOME"}).map(PathBuf::from);
    let name=path.file_name().and_then(|n|n.to_str()).unwrap_or("").to_lowercase();
    if name.is_empty() || home.as_ref().is_some_and(|h|h.ancestors().any(|p|equivalent_paths(p,path))) || matches!(name.as_str(),"documents"|"desktop"|"downloads"|"appdata"|"local"|"roaming"|"program files"|"program files (x86)"|"windows"|"users"|"programdata") {
        return fail(format!("Too broad a {label} folder. {FOCUS}"));
    }
    Ok(())
}
fn special(m:&Metadata)->bool {
    if m.file_type().is_symlink(){return true}
    #[cfg(windows)] { use std::os::windows::fs::MetadataExt; if m.file_attributes() & (0x400|0x1000|0x40000|0x400000)!=0 {return true} }
    false
}
fn dir_track(path:&Path,create:bool,mut made:Option<&mut Vec<PathBuf>>)->VaultResult<()> {
    let mut chain:Vec<_>=path.ancestors().collect(); chain.reverse();
    for p in chain { if p.as_os_str().is_empty(){continue}
        let meta=match fs::symlink_metadata(p) {
            Ok(m)=>m,
            Err(e) if e.kind()==io::ErrorKind::NotFound && create=>{
                match fs::create_dir(p){Ok(())=>if let Some(v)=made.as_deref_mut(){v.push(p.to_path_buf())},Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e.into())};
                fs::symlink_metadata(p)?
            },Err(e)=>return Err(e.into())
        };
        if !meta.is_dir() || special(&meta){return fail("Expected an ordinary local directory, not a link, reparse point or cloud placeholder.")}
    }
    Ok(())
}
pub(crate) fn ensure_dir(path:&Path,create:bool)->VaultResult<()> {dir_track(path,create,None)}
fn open_options(path:&Path,write:bool,create:bool,directory:bool)->VaultResult<File> {
    let mut opts=OpenOptions::new(); opts.read(true).write(write).create(create);
    #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; opts.custom_flags(libc::O_NOFOLLOW).mode(0o600); }
    #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_OPEN_REPARSE_POINT,FILE_FLAG_BACKUP_SEMANTICS};
        opts.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | if directory{FILE_FLAG_BACKUP_SEMANTICS}else{0});
    }
    let _=directory;
    Ok(opts.open(path)?)
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub(crate) struct Stamp { id:(u64,u64), size:u64, modified:SystemTime, changed:i128 }
fn file_stamp(file:&File,limit:u64,directory:bool)->VaultResult<Stamp> {
    let m=file.metadata()?;
    if special(&m) || (directory && !m.is_dir()) || (!directory && !m.is_file()) {return fail("Links, reparse points, cloud placeholders and special files are not save data.")}
    #[cfg(unix)] let (id,links,changed)={use std::os::unix::fs::MetadataExt;((m.dev(),m.ino()),m.nlink(),m.ctime() as i128*1_000_000_000+m.ctime_nsec() as i128)};
    #[cfg(windows)] let (id,links,changed)={
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION,GetFileInformationByHandle};
        let mut b:BY_HANDLE_FILE_INFORMATION=unsafe{std::mem::zeroed()};
        if unsafe{GetFileInformationByHandle(file.as_raw_handle() as _,&mut b)}==0{return Err(io::Error::last_os_error().into())}
        if b.dwFileAttributes & (0x400|0x1000|0x40000|0x400000)!=0{return fail("Reparse points and cloud placeholders are not supported.")}
        ((b.dwVolumeSerialNumber as u64,(b.nFileIndexHigh as u64)<<32|b.nFileIndexLow as u64),b.nNumberOfLinks as u64,
         ((b.ftCreationTime.dwHighDateTime as i128)<<32)|b.ftCreationTime.dwLowDateTime as i128)
    };
    #[cfg(not(any(unix,windows)))] return fail("Unsupported filesystem.");
    if !directory && (links!=1 || m.len()>limit){return fail("Hard-linked or oversized files are not supported.")}
    Ok(Stamp{id,size:m.len(),modified:m.modified()?,changed})
}
fn path_stamp(path:&Path,limit:u64,directory:bool)->VaultResult<Stamp> {
    let m=fs::symlink_metadata(path)?;
    if special(&m){return fail("Links, reparse points and cloud placeholders are not supported.")}
    if directory{ensure_dir(path,false)?}else{ensure_dir(path.parent().ok_or_else(||VaultError(FOCUS.into()))?,false)?}
    file_stamp(&open_options(path,false,false,directory)?,limit,directory)
}
pub(crate) fn directory_identity(path:&Path)->VaultResult<String>{
    ensure_dir(path,false)?;
    let st=path_stamp(path,u64::MAX,true)?;
    Ok(format!("{:016x}:{:016x}",st.id.0,st.id.1))
}
fn equivalent_paths(a:&Path,b:&Path)->bool {
    if cfg!(windows){a.to_string_lossy().to_lowercase()==b.to_string_lossy().to_lowercase()}else{a==b}
}
pub(crate) fn distinct(a:&Path,b:&Path)->VaultResult<()> {
    if a.ancestors().any(|p|equivalent_paths(p,b)) || b.ancestors().any(|p|equivalent_paths(p,a)){return fail("Save, cloud and safety folders must be separate, not inside one another.")}
    let aid=path_stamp(a,u64::MAX,true)?.id;
    let existing=b.ancestors().find(|p|fs::symlink_metadata(p).is_ok()).ok_or_else(||VaultError("Selected destination is not local.".into()))?;
    ensure_dir(existing,false)?;
    for p in existing.ancestors(){if path_stamp(p,u64::MAX,true)?.id==aid{return fail("Selected folders overlap under a filesystem alias.")}}
    if equivalent_paths(b,existing){let bid=path_stamp(b,u64::MAX,true)?.id;for p in a.ancestors(){if path_stamp(p,u64::MAX,true)?.id==bid{return fail("Selected folders overlap under a filesystem alias.")}}}
    Ok(())
}
fn pair(save:&Path,vault:&Path,create:bool)->VaultResult<(PathBuf,PathBuf)>{
    let (a,b)=(local_path(save)?,local_path(vault)?);scope(&a,"save")?;scope(&b,"vault")?;ensure_dir(&a,false)?;distinct(&a,&b)?;ensure_dir(&b,create)?;distinct(&a,&b)?;Ok((a,b))
}
pub(crate) fn open_regular(path:&Path,limit:u64,expected:Option<&Stamp>)->VaultResult<(File,Stamp)>{
    let before=path_stamp(path,limit,false)?;if expected.is_some_and(|s|s!=&before){return fail(BUSY)}
    let file=open_options(path,false,false,false)?;let opened=file_stamp(&file,limit,false)?;
    if before!=opened{return fail(BUSY)} Ok((file,opened))
}
pub(crate) fn finish_regular(path:&Path,file:&File,before:&Stamp,limit:u64)->VaultResult<()> {
    if file_stamp(file,limit,false)?!=*before || path_stamp(path,limit,false)?!=*before{return fail(BUSY)} Ok(())
}
pub(crate) fn stream<R:Read>(source:&mut R,mut dest:Option<&mut dyn Write>,limit:u64)->VaultResult<(u64,String)> {
    let mut h=Sha256::new();let mut n=0u64;let mut buf=vec![0u8;CHUNK];
    loop{let max=(limit.saturating_sub(n)+1).min(CHUNK as u64) as usize;let count=source.read(&mut buf[..max])?;if count==0{break}n+=count as u64;
        if n>limit{return fail("Data exceeds its declared or permitted size.")};h.update(&buf[..count]);if let Some(out)=dest.as_deref_mut(){out.write_all(&buf[..count])?;}}
    Ok((n,hex(&h.finalize())))
}
pub(crate) fn digest(path:&Path,limit:u64,expected:Option<&Stamp>)->VaultResult<String>{let (mut f,s)=open_regular(path,limit,expected)?;let (_,h)=stream(&mut f,None,limit)?;finish_regular(path,&f,&s,limit)?;Ok(h)}

fn entries(path:&Path,seen:&mut usize)->VaultResult<Vec<(String,Metadata)>>{
    ensure_dir(path,false)?;let mut out=vec![];
    for row in fs::read_dir(path)?{*seen+=1;if *seen>MAX_DIR_ENTRIES{return fail(format!("Too many directory entries. {FOCUS}"))};let row=row?;
        let name=row.file_name().into_string().map_err(|_|VaultError("Unsupported filename encoding.".into()))?;
        out.push((name,fs::symlink_metadata(row.path())?));}
    out.sort_by(|a,b|a.0.cmp(&b.0));Ok(out)
}
fn add_scan(root:&Path,name:String,out:&mut BTreeMap<String,Stamp>,total:&mut u64)->VaultResult<()> {
    if out.len()>=MAX_FILES{return fail("Too many save files.")}
    let st=path_stamp(&root.join(&name),MAX_FILE,false)?;*total=total.checked_add(st.size).ok_or_else(||VaultError("Save set exceeds size limit.".into()))?;
    if *total>MAX_TOTAL{return fail("Save set exceeds the supported snapshot limits.")}
    out.insert(name,st);Ok(())
}
fn inside(root:&Path,prefix:&str,depth:usize,seen:&mut usize,total:&mut u64,out:&mut BTreeMap<String,Stamp>)->VaultResult<()> {
    let rows=entries(&root.join(prefix),seen)?;if rows.is_empty(){return fail("Empty or incomplete save container.")}
    for (name,m) in rows{let rel=format!("{prefix}/{name}");
        if depth==4{if !leaf(&name){return fail("Unrecognized file in save container; nothing was copied.")};add_scan(root,rel,out,total)?}
        else {let good=match depth{1=>guid(&name),2=>group(&name),3=>version(&name),_=>false};if !good|| !m.is_dir()||special(&m){return fail("Unrecognized directory in save container; nothing was copied.")};inside(root,&rel,depth+1,seen,total,out)?}}
    Ok(())
}
pub(crate) fn scan(root:&Path)->VaultResult<BTreeMap<String,Stamp>> {
    scan_layout(root,false)
}
pub(crate) fn scan_three(root:&Path)->VaultResult<BTreeMap<String,Stamp>>{
    scan_layout(root,true)
}
fn scan_layout(root:&Path,three:bool)->VaultResult<BTreeMap<String,Stamp>> {
    // A runner can create its exact account/title directory pair before its
    // first actual save. This is a restore destination, not a source.
    if !three&&empty_restore_profile(root).is_ok_and(|p|p.is_some()){return Ok(BTreeMap::new())}
    let(mut seen,mut total)=(0,0);let mut out=BTreeMap::new();let rows=entries(root,&mut seen)?;let native=rows.iter().any(|(n,_)|any_hex(n,16));
    for (name,m) in rows{if native{if matches!(name.as_str(),"desktop.ini"|".DS_Store"|"Thumbs.db"){continue}
        if !any_hex(&name,16)|| !m.is_dir()||special(&m){return fail("Unexpected entry in game save root. Select only the saves directory.")};inside(root,&name,1,&mut seen,&mut total,&mut out)?}
        else if generic(&name){add_scan(root,name,&mut out,&mut total)?}}
    if three{validate_three_set(out.keys().map(String::as_str))?;}else{validate_set(out.keys().map(String::as_str))?;}Ok(out)
}
pub fn preview(save:&Path)->VaultResult<Value>{let root=local_path(save)?;scope(&root,"save")?;Ok(Value::Array(scan(&root)?.into_iter().map(|(name,s)|json!({"name":name,"bytes":s.size,"modifiedAt":utc_time(s.modified)})).collect()))}

#[derive(Debug,Clone,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub(crate) struct Row {pub name:String,pub bytes:u64,pub modified_at:String,pub sha256:String}
#[derive(Debug,Clone,Serialize,Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub(crate) struct Manifest {pub format:String,pub version:u32,pub id:String,pub created_at:String,pub kind:String,pub files:Vec<Row>}
impl Manifest {
    fn new(kind:&str)->VaultResult<Self>{let created=utc();Ok(Self{format:"vice-city-save-vault".into(),version:1,id:new_id(&created)?,created_at:created,kind:kind.into(),files:vec![]})}
    fn validate(&self,ident:Option<&str>)->VaultResult<()> {
        if self.format!="vice-city-save-vault"||self.version!=1||!valid_id(&self.id)||ident.is_some_and(|id|id!=self.id)
            ||self.id[..22]!=ts(&self.created_at)?.format("%Y%m%dT%H%M%S%6fZ").to_string()||!matches!(self.kind.as_str(),"manual"|"after-exit"|"pre-restore"|"runner-normalized")||self.files.is_empty()||self.files.len()>MAX_FILES{return fail("Invalid or unsupported snapshot manifest.")}
        let mut total=0u64;for r in &self.files{if shape(&r.name).is_none()||r.bytes>MAX_FILE||!valid_hash(&r.sha256){return fail("Unsafe snapshot member name, size or digest.")};ts(&r.modified_at)?;total=total.checked_add(r.bytes).ok_or_else(||VaultError("Excessive expanded snapshot size.".into()))?;}
        if total>MAX_TOTAL{return fail("Excessive expanded snapshot size.")};let family=validate_set(self.files.iter().map(|r|r.name.as_str()))?;
        if self.kind=="runner-normalized"&&family!=Some(Family::Native){return fail("Normalized archives require a complete native save tree.")}Ok(())
    }
}
fn contents(rows:&[Row])->Vec<(&str,u64,&str)>{let mut v:Vec<_>=rows.iter().map(|r|(r.name.as_str(),r.bytes,r.sha256.as_str())).collect();v.sort();v}
pub(crate) fn content_hash(rows:&[Row])->String { hex(&Sha256::digest(serde_json::to_vec(&contents(rows)).expect("serialize whitelisted rows"))) }
pub(crate) fn snapshot_info(m:&Manifest)->Value{json!({"id":m.id,"createdAt":m.created_at,"kind":m.kind,"files":m.files.len(),"bytes":m.files.iter().map(|r|r.bytes).sum::<u64>(),"latestSaveAt":latest(&m.files)})}
fn latest(rows:&[Row])->String { rows.iter().filter_map(|r|ts(&r.modified_at).ok()).max().map(|x|x.to_rfc3339_opts(SecondsFormat::Micros,true)).unwrap_or_else(utc) }
pub(crate) fn summary(rows:&[Row],created:Option<&str>)->Value{if rows.is_empty(){Value::Null}else{let t=latest(rows);json!({"hash":content_hash(rows),"createdAt":created.unwrap_or(&t),"latestSaveAt":t,"files":rows.len(),"bytes":rows.iter().map(|r|r.bytes).sum::<u64>()})}}
pub(crate) fn local_manifest(root:&Path)->VaultResult<Vec<Row>> {
    let before=scan(root)?;
    if before.is_empty(){empty_restore_profile(root)?;return Ok(vec![])}
    let mut rows=Vec::new();for(name,st)in &before{rows.push(Row{name:name.clone(),bytes:st.size,modified_at:utc_time(st.modified),sha256:digest(&root.join(name),MAX_FILE,Some(st))?})}
    verify_source(root,&before,&rows)?;Ok(rows)
}
pub(crate) fn local_manifest_three(root:&Path)->VaultResult<Vec<Row>>{
    let before=scan_three(root)?;
    let rows=rows_from_scan(root,&before)?;
    for r in &rows{if digest(&root.join(&r.name),MAX_FILE,before.get(&r.name))?!=r.sha256{return fail(BUSY)}}
    if scan_three(root)?!=before{return fail(BUSY)}
    Ok(rows)
}
fn verify_source(root:&Path,before:&BTreeMap<String,Stamp>,rows:&[Row])->VaultResult<()> {for r in rows{if digest(&root.join(&r.name),MAX_FILE,before.get(&r.name))?!=r.sha256{return fail(BUSY)}}if scan(root)?!=*before{return fail(BUSY)}Ok(())}

fn le16(b:&[u8],i:usize)->u16{u16::from_le_bytes([b[i],b[i+1]])}
fn le32(b:&[u8],i:usize)->u32{u32::from_le_bytes(b[i..i+4].try_into().expect("bounded header"))}
pub(crate) fn zip_preflight(f:&mut File)->VaultResult<BTreeMap<String,u64>> {zip_preflight_mode(f,false)}
pub(crate) fn launcher_zip_preflight(f:&mut File)->VaultResult<BTreeMap<String,u64>> {zip_preflight_mode(f,true)}
fn zip_preflight_mode(f:&mut File,launcher:bool)->VaultResult<BTreeMap<String,u64>> {
    let len=f.metadata()?.len();if len<22||len>MAX_ARCHIVE{return fail("Truncated or oversized snapshot ZIP.")}
    f.seek(SeekFrom::End(-22))?;let mut end=[0u8;22];f.read_exact(&mut end)?;
    let count=le16(&end,10)as usize;let size=le32(&end,12)as u64;let start=le32(&end,16)as u64;
    if &end[..4]!=b"PK\x05\x06"||le16(&end,4)!=0||le16(&end,6)!=0||le16(&end,8)as usize!=count||!(2..=MAX_FILES+1).contains(&count)||size>1<<20||size<(count*46)as u64||start+size+22!=len||le16(&end,20)!=0{return fail("Invalid snapshot ZIP directory.")}
    f.seek(SeekFrom::Start(start))?;let mut dir=vec![0u8;size as usize];f.read_exact(&mut dir)?;let mut pos=0;let mut out=BTreeMap::new();
    for _ in 0..count{if pos+46>dir.len()||&dir[pos..pos+4]!=b"PK\x01\x02"{return fail("Invalid ZIP entry.")};let h=&dir[pos..pos+46];
        let flags=le16(h,8);let method=le16(h,10);let expanded=le32(h,24)as u64;let name_len=le16(h,28)as usize;let extra=le16(h,30)as usize;let comment=le16(h,32)as usize;
        let attr=le32(h,38);let typ=(attr>>16)&0o170000;let finish=pos+46+name_len+extra+comment;
        if finish>dir.len()||name_len==0||flags&1!=0||!matches!(method,0|8)||!matches!(typ,0|0o100000)||attr&0x400!=0||le32(h,42)as u64>=start{return fail("Unsafe ZIP entry.")}
        let name=std::str::from_utf8(&dir[pos+46..pos+46+name_len]).map_err(|_|VaultError("Unsupported ZIP member name.".into()))?;
        if launcher{
            if !name.strip_prefix("saves/").is_some_and(|n|shape(n)==Some(Family::Native)){return fail("Unexpected launcher backup member.")}
        }else if name!="manifest.json"&&!name.strip_prefix("data/").is_some_and(|n|shape(n).is_some()) {return fail("Unexpected ZIP member.")}
        if expanded>if name=="manifest.json"{MAX_MANIFEST}else{MAX_FILE}||out.insert(name.to_string(),expanded).is_some(){return fail("Oversized or duplicate ZIP member.")}
        pos=finish;
    }
    if pos!=dir.len(){return fail("Invalid ZIP directory length.")};f.seek(SeekFrom::Start(0))?;Ok(out)
}
pub(crate) fn archive(path:&Path,ident:Option<&str>,full:bool,stage:Option<&Path>)->VaultResult<Manifest>{
    let (mut f,stamp)=open_regular(path,MAX_ARCHIVE,None)?;let mut members=zip_preflight(&mut f)?;let mut z=ZipArchive::new(f)?;
    if z.len()!=members.len()||!members.contains_key("manifest.json"){return fail("Not a Save Vault snapshot.")}
    let mut raw=Vec::new();{let file=z.by_name("manifest.json")?;file.take(MAX_MANIFEST+1).read_to_end(&mut raw)?;}
    if raw.len()as u64>MAX_MANIFEST{return fail("Manifest is too large.")};let m:Manifest=serde_json::from_slice(&raw)?;m.validate(ident)?;members.remove("manifest.json");
    for (i,row)in m.files.iter().enumerate(){let key=format!("data/{}",row.name);if members.remove(&key)!=Some(row.bytes){return fail("Manifest does not match ZIP contents.")};
        if full||stage.is_some(){let mut member=z.by_name(&key)?;if member.name()!=key||member.is_dir()||member.size()!=row.bytes{return fail("Unexpected ZIP member.")};
            let (n,h)=if let Some(dir)=stage{let target=dir.join(i.to_string());let mut sink=OpenOptions::new().write(true).create_new(true).open(&target)?;let result=stream(&mut member,Some(&mut sink),row.bytes)?;
                let stamp:SystemTime=ts(&row.modified_at)?.into();sink.set_times(fs::FileTimes::new().set_modified(stamp))?;sink.sync_all()?;drop(sink);result}
                else{stream(&mut member,None,row.bytes)?};if n!=row.bytes||h!=row.sha256{return fail("Snapshot integrity check failed; no save files were replaced.")}}
    }
    if !members.is_empty(){return fail("Unexpected ZIP contents.")};let f=z.into_inner();finish_regular(path,&f,&stamp,MAX_ARCHIVE)?;Ok(m)
}

pub(crate) struct Operation { _files:Vec<File> }
pub(crate) fn operation(paths:&[&Path])->VaultResult<Operation>{
    let temp=std::env::temp_dir();ensure_dir(&temp,false)?;let user=std::env::var_os(if cfg!(windows){"USERPROFILE"}else{"HOME"}).unwrap_or_default();
    let name=format!("vice-save-vault-locks-{}",&hex(&Sha256::digest(user.to_string_lossy().as_bytes()))[..16]);let base=temp.join(name);
    #[cfg(unix)] {use std::os::unix::fs::{DirBuilderExt,MetadataExt};let mut builder=fs::DirBuilder::new();builder.mode(0o700);match builder.create(&base){Ok(_)=>(),Err(e)if e.kind()==io::ErrorKind::AlreadyExists=>(),Err(e)=>return Err(e.into())};ensure_dir(&base,false)?;let m=fs::symlink_metadata(&base)?;if m.uid()!=unsafe{libc::geteuid()}||m.mode()&0o077!=0{return fail("Unsafe local lock directory permissions.")}}
    #[cfg(windows)] ensure_dir(&base,true)?;
    let mut keys=BTreeSet::new();for p in paths{let p=fs::canonicalize(p).unwrap_or_else(|_|p.to_path_buf());let mut name=p.to_string_lossy().to_string();if cfg!(windows){name=name.to_lowercase()};keys.insert(hex(&Sha256::digest(name.as_bytes())));}
    let mut files=vec![];for key in keys{let target=base.join(format!("{key}.lock"));let f=open_options(&target,true,true,false)?;file_stamp(&f,8,false)?;
        f.try_lock_exclusive().map_err(|_|VaultError("Another backup or restore is running. Please retry.".into()))?;files.push(f);}Ok(Operation{_files:files})
}
pub(crate) fn durable_dir(dir:&Path)->VaultResult<()> {#[cfg(unix)] File::open(dir)?.sync_all()?;let _=dir;Ok(())}
fn no_replace(source:&Path,dest:&Path)->VaultResult<()> {
    ensure_dir(source.parent().ok_or_else(||VaultError("Invalid source.".into()))?,false)?;ensure_dir(dest.parent().ok_or_else(||VaultError("Invalid destination.".into()))?,false)?;
    #[cfg(windows)] {use std::os::windows::ffi::OsStrExt;use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_WRITE_THROUGH};let a:Vec<u16>=source.as_os_str().encode_wide().chain([0]).collect();let b:Vec<u16>=dest.as_os_str().encode_wide().chain([0]).collect();if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),MOVEFILE_WRITE_THROUGH)}==0{return Err(io::Error::last_os_error().into())}}
    #[cfg(unix)] {fs::hard_link(source,dest)?;fs::remove_file(source)?;}
    Ok(())
}
fn replace(source:&Path,dest:&Path)->VaultResult<()> {
    #[cfg(windows)] {use std::os::windows::ffi::OsStrExt;use windows_sys::Win32::Storage::FileSystem::{MoveFileExW,MOVEFILE_WRITE_THROUGH,MOVEFILE_REPLACE_EXISTING};let a:Vec<u16>=source.as_os_str().encode_wide().chain([0]).collect();let b:Vec<u16>=dest.as_os_str().encode_wide().chain([0]).collect();if unsafe{MoveFileExW(a.as_ptr(),b.as_ptr(),MOVEFILE_WRITE_THROUGH|MOVEFILE_REPLACE_EXISTING)}==0{return Err(io::Error::last_os_error().into())}}
    #[cfg(unix)] fs::rename(source,dest)?;Ok(())
}
pub(crate) fn built_archive(root:&Path,directory:&Path,kind:&str,before:Option<&BTreeMap<String,Stamp>>)->VaultResult<(NamedTempFile,Manifest)>{
    ensure_dir(directory,false)?;let owned;let before=match before{Some(s)=>s,None=>{owned=scan(root)?;&owned}};if before.is_empty(){return fail("No supported save files found.")}
    let mut m=Manifest::new(kind)?;let mut tmp=Builder::new().prefix(".vicevault-backup-").suffix(".part").tempfile_in(directory)?;
    {let mut z=ZipWriter::new(tmp.as_file_mut());let opts=SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(4)).unix_permissions(0o600);
        for(name,st)in before{let path=root.join(name);let(mut source,opened)=open_regular(&path,MAX_FILE,Some(st))?;z.start_file(format!("data/{name}"),opts)?;let (n,h)=stream(&mut source,Some(&mut z),st.size)?;finish_regular(&path,&source,&opened,MAX_FILE)?;
            if n!=st.size{return fail(BUSY)};m.files.push(Row{name:name.clone(),bytes:n,modified_at:utc_time(st.modified),sha256:h});}
        z.start_file("manifest.json",opts)?;let data=serde_json::to_vec(&m)?;if data.len()as u64>MAX_MANIFEST{return fail("Manifest is too large.")};z.write_all(&data)?;z.finish()?;}
    tmp.as_file_mut().sync_all()?;archive(tmp.path(),Some(&m.id),true,None)?;verify_source(root,before,&m.files)?;Ok((tmp,m))
}
fn candidates(dir:&Path)->VaultResult<Vec<String>>{let mut seen=0;let mut ids=vec![];for(n,_)in entries(dir,&mut seen)?{if let Some(id)=n.strip_suffix(".zip"){if valid_id(id){ids.push(id.to_string())}}};ids.sort_by(|a,b|b.cmp(a));Ok(ids)}
pub(crate) fn publish_tmp(tmp:NamedTempFile,dest:&Path,overwrite:bool)->VaultResult<()> {let p=tmp.into_temp_path();if overwrite{replace(&p,dest)?}else{no_replace(&p,dest)?};Ok(())}
pub(crate) fn backup_locked(root:&Path,dir:&Path,kind:&str,before:Option<&BTreeMap<String,Stamp>>)->VaultResult<(Manifest,bool)>{
    let (tmp,m)=built_archive(root,dir,kind,before)?;
    if kind!="pre-restore"{for id in candidates(dir)?{let path=dir.join(format!("{id}.zip"));if let Ok(old)=archive(&path,Some(&id),false,None){if old.kind=="pre-restore"{continue};if contents(&old.files)==contents(&m.files){if archive(&path,Some(&id),true,None).is_ok(){return Ok((old,true))}else{continue}}break}}}
    publish_tmp(tmp,&dir.join(format!("{}.zip",m.id)),false)?;durable_dir(dir)?;Ok((m,false))
}
fn create_backup(save:&Path,vault:&Path,kind:&str)->VaultResult<Value>{let(root,dir)=pair(save,vault,true)?;let _guard=operation(&[&root,&dir])?;let(m,unchanged)=backup_locked(&root,&dir,kind,None)?;let mut r=snapshot_info(&m);r["unchanged"]=json!(unchanged);Ok(r)}
pub fn backup(save:&Path,vault:&Path)->VaultResult<Value>{create_backup(save,vault,"manual")}
pub fn backup_after_exit(save:&Path,vault:&Path)->VaultResult<Value>{create_backup(save,vault,"after-exit")}
pub fn list_snapshot_status(vault:&Path)->VaultResult<Value>{let d=local_path(vault)?;scope(&d,"vault")?;ensure_dir(&d,true)?;let(mut rows,mut unavailable)=(vec![],0);
    for id in candidates(&d)? {match archive(&d.join(format!("{id}.zip")),Some(&id),false,None){Ok(m)=>rows.push(snapshot_info(&m)),Err(_)=>unavailable+=1}}Ok(json!({"snapshots":rows,"unavailable":unavailable}))}
pub fn list_snapshots(vault:&Path)->VaultResult<Value>{Ok(list_snapshot_status(vault)?["snapshots"].clone())}
pub fn import_archive(vault:&Path,origin:&Path)->VaultResult<Value>{let d=local_path(vault)?;scope(&d,"vault")?;ensure_dir(&d,true)?;let source=local_path(origin)?;let _guard=operation(&[&d])?;
    let mut tmp=Builder::new().prefix(".vicevault-import-").suffix(".part").tempfile_in(&d)?;let(mut f,s)=open_regular(&source,MAX_ARCHIVE,None)?;stream(&mut f,Some(&mut tmp),MAX_ARCHIVE)?;finish_regular(&source,&f,&s,MAX_ARCHIVE)?;tmp.as_file().sync_all()?;
    let m=archive(tmp.path(),None,true,None)?;let dest=d.join(format!("{}.zip",m.id));let unchanged=fs::symlink_metadata(&dest).is_ok();if unchanged{if digest(tmp.path(),MAX_ARCHIVE,None)?!=digest(&dest,MAX_ARCHIVE,None)?{return fail("Snapshot ID already exists with different content; no file was replaced.")}}else{publish_tmp(tmp,&dest,false)?;durable_dir(&d)?};let mut r=snapshot_info(&m);r["unchanged"]=json!(unchanged);Ok(r)}

pub(crate) fn layout_conflict(local:&[Row],remote:&[Row])->VaultResult<Option<String>> {
    let f=validate_set(local.iter().map(|r|r.name.as_str()))?;let other=validate_set(remote.iter().map(|r|r.name.as_str()))?;
    if f!=other{return Ok(Some("Local and cloud archives use different save layouts. Choose a matching or truly empty save folder.".into()))}
    if f==Some(Family::Native){let profiles=|rows:&[Row]|->BTreeSet<String>{rows.iter().map(|r|r.name.to_lowercase().split('/').take(2).collect::<Vec<_>>().join("/")).collect()};
        if profiles(local)!=profiles(remote){return Ok(Some("Profile/game IDs differ. No existing profile is overwritten; select the matching profile or a truly empty save folder.".into()))}}
    Ok(None)
}
pub(crate) fn newer_local(local:&[Row],remote:&[Row])->VaultResult<bool>{if validate_set(local.iter().map(|r|r.name.as_str()))?!=Some(Family::Native){return Ok(false)}
    let mut versions=BTreeMap::new();for r in remote {let name=r.name.to_lowercase();let p:Vec<_>=name.split('/').collect();let g=p[..3].join("/");let v=p[3][1..].parse::<u32>().map_err(|_|VaultError("Invalid version.".into()))?;versions.entry(g).and_modify(|x:&mut u32|*x=(*x).max(v)).or_insert(v);}
    for r in local{let name=r.name.to_lowercase();let p:Vec<_>=name.split('/').collect();let g=p[..3].join("/");let v=p[3][1..].parse::<u32>().map_err(|_|VaultError("Invalid version.".into()))?;if versions.get(&g).is_some_and(|old|v>*old){return Ok(true)}}Ok(false)}
fn rows_from_scan(root:&Path,cur:&BTreeMap<String,Stamp>)->VaultResult<Vec<Row>>{cur.iter().map(|(name,st)|Ok(Row{name:name.clone(),bytes:st.size,modified_at:utc_time(st.modified),sha256:digest(&root.join(name),MAX_FILE,Some(st))?})).collect()}
pub(crate) fn optional_hash(rows:&[Row])->Option<String>{if rows.is_empty(){None}else{Some(content_hash(rows))}}
#[derive(Debug)]struct Done{dest:PathBuf,saved:Option<PathBuf>,sha:String,wrote:bool}
fn check_restore_family(native_target:bool,files:&[Row])->VaultResult<()> {
    // A documented native game root is not a generic save-folder import
    // target. Even when empty, only the complete native profile layout can
    // be installed. Manual unrelated folders retain their existing contract.
    if native_target&&validate_set(files.iter().map(|r|r.name.as_str()))?!=Some(Family::Native){
        return fail("The selected game root requires a compatible complete native save archive.")
    }
    Ok(())
}
/// Empty root or one exact ordinary native account/GUID pair with no saves.
/// No guessed identities, multiple profiles, partial containers, or files.
pub(crate) fn empty_restore_profile(root:&Path)->VaultResult<Option<String>> {
    let bad="Restore to a matching save root or a truly empty folder.";
    let mut seen=0;let mut profile=None;
    for (n,m) in entries(root,&mut seen)? {
        if matches!(n.as_str(),"desktop.ini"|".DS_Store"|"Thumbs.db")&&m.is_file()&&!special(&m){continue}
        if profile.is_some()||!any_hex(&n,16)||!m.is_dir()||special(&m){return fail(bad)}
        let children=entries(&root.join(&n),&mut seen)?;
        if children.len()!=1{return fail(bad)}
        let (g,meta)=&children[0];
        if !guid(g)||!meta.is_dir()||special(meta)||!entries(&root.join(&n).join(g),&mut seen)?.is_empty(){return fail(bad)}
        profile=Some(format!("{n}/{g}"));
    }
    Ok(profile)
}
pub(crate) fn empty_restore_root(root:&Path)->VaultResult<()> {empty_restore_profile(root).map(|_|())}
pub(crate) fn match_empty_restore_profile(root:&Path,files:&[Row])->VaultResult<Option<String>> {
    let profile=empty_restore_profile(root)?;
    if let Some(ref p)=profile {
        if validate_set(files.iter().map(|r|r.name.as_str()))?!=Some(Family::Native)
            ||files.iter().any(|r|!r.name.split('/').take(2).collect::<Vec<_>>().join("/").eq_ignore_ascii_case(p)){
            return fail("Cloud archive and initialized destination profile identities differ. No files were replaced.")
        }
    }
    Ok(profile)
}
pub(crate) fn validate_pull_status(root:&Path,status:&mut Value,cloud:Option<&Manifest>){
    if status["state"]!="cloud_only"{return}
    let checked=(||->VaultResult<()>{
        if let Some(m)=cloud{
            let profile=match_empty_restore_profile(root,&m.files)?;
            if (m.kind=="runner-normalized"||crate::runner_discovery::is_extended_path(root))&&profile.is_none(){
                return fail("Initialize the destination runner with the matching profile. No story save is required once its profile directories exist.")
            }
            check_restore_family(crate::stats::watch_source_path(root),&m.files)?;
        }else{empty_restore_root(root)?;}
        Ok(())
    })();
    if let Err(e)=checked{
        status["state"]=json!("blocked");status["reason"]=json!(e.0);
        status["canPull"]=json!(false);status["canPush"]=json!(false);
    }
}
pub(crate) fn restore_archive(root:&Path,safety:&Path,archive_path:&Path,ident:Option<&str>,expected:Option<&SyncExpectation>,mut before_install:Option<&mut dyn FnMut()->VaultResult<()>>)->VaultResult<Value>{
    let extended=crate::runner_discovery::is_extended_path(root);
    let mut wrapped=|first:bool|{
        if extended && !matches!(crate::stats::probe_migration_processes_closed(),Ok(true)){
            return fail("Close all game runners and launchers before restoring to this runner.")
        }
        if first{if let Some(ref mut cb)=before_install{return cb()}} Ok(())
    };
    restore_archive_guard_each(root,safety,archive_path,ident,expected,extended,&mut wrapped)
}
// Existing callers use only the first callback. Migration additionally checks
// closed-game state before each mutation and verifies it after copying, so a
// restarted host triggers the same rollback/recovery path.
pub(crate) fn restore_archive_guard_each(root:&Path,safety:&Path,archive_path:&Path,ident:Option<&str>,expected:Option<&SyncExpectation>,verify_extended:bool,guard:&mut dyn FnMut(bool)->VaultResult<()>)->VaultResult<Value>{
    ensure_dir(root,false)?;let parent=root.parent().ok_or_else(||VaultError(FOCUS.into()))?;let work=Builder::new().prefix(".vicevault-restore-").tempdir_in(parent)?;let new=work.path().join("new");let old=work.path().join("old");ensure_dir(&new,true)?;ensure_dir(&old,true)?;
    let m=archive(archive_path,ident,true,Some(&new))?;check_restore_family(crate::stats::watch_source_path(root),&m.files)?;let cur=scan(root)?;let local=if expected.is_some(){local_manifest(root)?}else{rows_from_scan(root,&cur)?};
    if let Some(e)=expected{if optional_hash(&local)!=e.local_hash||Some(content_hash(&m.files))!=e.cloud_hash{return fail("Local or cloud progress changed since preview. Refresh and confirm again.")}}
    let empty_profile=if local.is_empty(){Some(match_empty_restore_profile(root,&m.files)?)}
    else{if let Some(reason)=layout_conflict(&local,&m.files)?{return fail(reason)}if newer_local(&local,&m.files)?{return fail("Destination has a newer container version. Use a truly empty folder; extra versions are never removed.")}None};
    let normalized=m.kind=="runner-normalized";
    // A normalized archive cannot use the older generic/clean-target path.
    // Reauthenticate the exact staged encrypted members using a verified
    // current destination title/profile. No original runner is required.
    let extended_endpoint=if verify_extended||normalized{Some(crate::runner_transfer::verify_extended_restore_staged(root,&new,&m.files,&local)?)}else{None};
    let mut guarded=|first:bool|{
        if normalized&&!matches!(crate::stats::probe_migration_processes_closed(),Ok(true)){
            return fail("Close all game runners and launchers before restoring the converted archive.")
        }
        guard(first)
    }; let lookup:BTreeMap<_,_>=cur.keys().map(|n|(n.to_lowercase(),n.clone())).collect();let mut dirs=BTreeMap::new();
    for n in cur.keys(){let p:Vec<_>=n.split('/').collect();for i in 1..p.len(){let prefix=p[..i].join("/");dirs.insert(prefix.to_lowercase(),prefix);}}
    if let Some(Some(ref p))=empty_profile{
        dirs.insert(p.to_lowercase(),p.clone());
        let first=p.split('/').next().expect("profile prefix");
        dirs.insert(first.to_lowercase(),first.to_string());
    }
    let local_by_name:BTreeMap<_,_>=local.iter().map(|r|(r.name.as_str(),r)).collect();let mut todo=vec![];
    for(i,row)in m.files.iter().enumerate(){let mut name=lookup.get(&row.name.to_lowercase()).cloned().unwrap_or_else(||row.name.clone());
        if !cur.contains_key(&name){let parts:Vec<_>=name.split('/').collect();for stop in (1..parts.len()).rev(){if let Some(old_prefix)=dirs.get(&parts[..stop].join("/").to_lowercase()){name=format!("{old_prefix}/{}",parts[stop..].join("/"));break}}}
        let existed=cur.contains_key(&name);if existed&&local_by_name.get(name.as_str()).is_some_and(|r|r.sha256==row.sha256){continue}
        if !existed&&fs::symlink_metadata(root.join(&name)).is_ok(){return fail("Destination collides with an unrecognized file or directory.")};todo.push((i,row,name,existed));}
    if todo.is_empty(){let mut r=snapshot_info(&m);r["changedFiles"]=json!(0);r["unchanged"]=json!(true);return Ok(r)}
    let mut rollback_id=None;let mut safe_rows=BTreeMap::new();if !cur.is_empty(){ensure_dir(safety,true)?;distinct(root,safety)?;let(safe,_)=backup_locked(root,safety,"pre-restore",Some(&cur))?;
        rollback_id=Some(safe.id.clone());for r in safe.files{safe_rows.insert(r.name.clone(),r.sha256);}}
    let mut done:Vec<Done>=vec![];let mut made=vec![];
    let result=(||->VaultResult<()>{guarded(true)?;if let Some(ref endpoint)=extended_endpoint{crate::runner_transfer::recheck_authenticated_title(endpoint)?;}
    if let Some(ref observed)=empty_profile{if &match_empty_restore_profile(root,&m.files)?!=observed{return fail("Destination profile changed since preview.")}}
    for(i,row,name,existed)in todo{guarded(false)?;if digest(&new.join(i.to_string()),row.bytes,None)?!=row.sha256{return fail("Staged archive member changed before installation.")} let dest=root.join(&name);dir_track(dest.parent().ok_or_else(||VaultError("Invalid destination.".into()))?,true,Some(&mut made))?;let prior=old.join(i.to_string());
        if existed{let expected=safe_rows.get(&name).ok_or_else(||VaultError(BUSY.into()))?;if digest(&dest,MAX_FILE,cur.get(&name))?!=*expected{return fail(BUSY)};no_replace(&dest,&prior)?;}
        done.push(Done{dest:dest.clone(),saved:if existed{Some(prior.clone())}else{None},sha:row.sha256.clone(),wrote:false});
        if existed&&digest(&prior,MAX_FILE,None)?!=safe_rows[&name]{return fail(BUSY)};guarded(false)?;no_replace(&new.join(i.to_string()),&dest)?;done.last_mut().expect("just pushed").wrote=true;
    }guarded(false)?;for d in &done{if digest(&d.dest,MAX_FILE,None)?!=d.sha{return fail("The destination changed during restore.")};durable_dir(d.dest.parent().expect("file parent"))?}Ok(())})();
    if let Err(e)=result{let mut failures=false;for d in done.iter().rev(){let repaired=(||->VaultResult<()>{ensure_dir(d.dest.parent().expect("file parent"),false)?;
        if d.wrote&&fs::symlink_metadata(&d.dest).is_ok(){if digest(&d.dest,MAX_FILE,None)?!=d.sha{return fail("A restored file was subsequently changed externally.")};no_replace(&d.dest,&work.path().join(format!("rolled-back-{}",Uuid::new_v4())))?;}
        if let Some(saved)=&d.saved{if fs::symlink_metadata(saved).is_ok(){no_replace(saved,&d.dest)?}}
        Ok(())})();if repaired.is_err(){failures=true}}for dir in made.iter().rev(){let _=fs::remove_dir(dir);}
        if failures{let path=work.keep();return fail(format!("Restore interrupted; external changes preserved. Recovery files: {}. Pre-restore snapshot: {}.",path.display(),rollback_id.as_deref().unwrap_or("none")))}return Err(e)}
    let mut r=snapshot_info(&m);r["changedFiles"]=json!(done.len());r["unchanged"]=json!(false);if let Some(id)=rollback_id{r["previousId"]=json!(id)}Ok(r)
}
pub fn restore(save:&Path,vault:&Path,id:&str)->VaultResult<Value>{restore_guarded(save,vault,id,&mut ||Ok(()))}
pub fn restore_guarded(save:&Path,vault:&Path,id:&str,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{if !valid_id(id){return fail("Invalid snapshot ID.")};let(root,dir)=pair(save,vault,true)?;let _guard=operation(&[&root,&dir])?;restore_archive(&root,&dir,&dir.join(format!("{id}.zip")),Some(id),None,Some(guard))}

pub(crate) fn sync_status_rows(local:&[Row],cloud:Option<&Manifest>)->VaultResult<Value>{
    let a=summary(local,None);let b=cloud.map(|m|summary(&m.files,Some(&m.created_at))).unwrap_or(Value::Null);let mut r=json!({"state":"empty","local":a,"cloud":b,"reason":null,"canPush":!local.is_empty(),"canPull":cloud.is_some()});
    if let Some(m)=cloud{if local.is_empty(){r["state"]=json!("cloud_only")}else if let Some(reason)=layout_conflict(local,&m.files)?{r["state"]=json!("blocked");r["reason"]=json!(reason);r["canPush"]=json!(false);r["canPull"]=json!(false)}else if content_hash(local)==content_hash(&m.files){r["state"]=json!("same")}else{r["state"]=json!("conflict");if newer_local(local,&m.files)?{r["canPull"]=json!(false);r["reason"]=json!("Destination has a newer container version. Use a truly empty folder; extra versions are never removed.")}}}else if !local.is_empty(){r["state"]=json!("local_only")};Ok(r)
}
pub(crate) fn blocked(reason:impl Into<String>)->Value{json!({"state":"blocked","local":null,"cloud":null,"reason":reason.into(),"canPush":false,"canPull":false})}
pub(crate) fn check_expected(status:&Value,e:&SyncExpectation)->VaultResult<()> {
    for (key,expected)in[("local",&e.local_hash),("cloud",&e.cloud_hash)]{if expected.as_ref().is_some_and(|h|!valid_hash(h)){return fail("Invalid observed content hash. Refresh before continuing.")};if status.get(key).and_then(|v|v.get("hash")).and_then(Value::as_str)!=expected.as_deref(){return fail("Local or cloud contents changed since preview. Refresh and confirm again.")}}
    Ok(())
}
fn current(dir:&Path)->VaultResult<Option<(Manifest,Stamp)>>{let mut seen=0;let rows=entries(dir,&mut seen)?;let mut present=false;for(name,_)in rows{if name==CURRENT_ARCHIVE{present=true}else if name.to_lowercase().contains("vice-city-current"){return fail("Possible cloud conflict or partial archive in the selected folder.")}}
    let p=dir.join(CURRENT_ARCHIVE);if !present{if fs::symlink_metadata(&p).is_ok(){return fail("Cloud archive appeared during inspection.")};return Ok(None)};let before=path_stamp(&p,MAX_ARCHIVE,false)?;let m=archive(&p,None,true,None)?;if path_stamp(&p,MAX_ARCHIVE,false)?!=before{return fail("Cloud archive changed while being checked.")};Ok(Some((m,before)))}
/// Publish a separate validated normalized ZIP as the first current file.
    /// No local game source is read, and a different existing current version
    /// is never overwritten by the converter.
    pub(crate) fn publish_normalized_current(vault:&Path,origin:&Path,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
        let dir=local_path(vault)?;scope(&dir,"vault")?;ensure_dir(&dir,true)?;
        let origin=local_path(origin)?;let _operation=operation(&[&dir])?;
        let mut tmp=Builder::new().prefix(".vicevault-converted-").suffix(".part").tempfile_in(&dir)?;
        let(mut f,stamp)=open_regular(&origin,MAX_ARCHIVE,None)?;
        stream(&mut f,Some(&mut tmp),MAX_ARCHIVE)?;finish_regular(&origin,&f,&stamp,MAX_ARCHIVE)?;
        tmp.as_file_mut().sync_all()?;
        let m=crate::runner_transfer::validate_normalized_zip(tmp.path())?;
        let dest=dir.join(CURRENT_ARCHIVE);let sha=digest(tmp.path(),MAX_ARCHIVE,None)?;
        if let Some((old,_))=current(&dir)?{
            if old.kind=="runner-normalized"&&digest(&dest,MAX_ARCHIVE,None)?==sha{
                return Ok(json!({"action":"unchanged","cloud":summary(&old.files,Some(&old.created_at)),"sourceRunnerRequired":false}))
            }
            return fail("A different cloud archive already exists. Nothing was replaced. Keep both versions and use the explicit synchronization conflict workflow after restore.")
        }
        guard()?;if current(&dir)?.is_some(){return fail("A different cloud archive appeared. Nothing was replaced.")}
        publish_tmp(tmp,&dest,false)?;durable_dir(&dir)?;
        let (verified,_)=current(&dir)?.ok_or_else(||VaultError("Converted archive could not be verified.".into()))?;
        if digest(&dest,MAX_ARCHIVE,None)?!=sha||verified.files!=m.files{return fail("Published archive differs; keep the local converted ZIP.")}
        Ok(json!({"action":"pushed-archive","cloud":summary(&verified.files,Some(&verified.created_at)),"sourceRunnerRequired":false}))
    }
fn inspect_sync(root:&Path,dir:&Path)->VaultResult<(Value,Vec<Row>,Option<(Manifest,Stamp)>)>{ensure_dir(root,false)?;ensure_dir(dir,false)?;distinct(root,dir)?;let local=local_manifest(root)?;let remote=current(dir)?;let mut status=sync_status_rows(&local,remote.as_ref().map(|v|&v.0))?;
    if let Some((m,_))=&remote{if let Ok(Some((date,revision)))=crate::runner_transfer::archive_story_info(&dir.join(CURRENT_ARCHIVE),&m.files){
        status["cloud"]["latestStoryAt"]=json!(date);status["cloud"]["storyRevision"]=json!(revision);
    }}
    validate_pull_status(root,&mut status,remote.as_ref().map(|v|&v.0));Ok((status,local,remote))}
pub fn cloud_status(save:&Path,cloud:&Path)->Value{match pair(save,cloud,false).and_then(|(a,b)|inspect_sync(&a,&b).map(|v|v.0)){Ok(v)=>v,Err(e)=>blocked(e.0)}}
pub(crate) fn check_push(status:&Value,e:&SyncExpectation,b:&SyncBaseline,confirm:bool,remote:bool)->VaultResult<()> {check_expected(status,e)?;if status["canPush"]!=true{return fail(status["reason"].as_str().unwrap_or("No local progress to synchronize."))}
    if b.hash.as_ref().is_some_and(|h|!valid_hash(h))||b.revision.as_ref().is_some_and(|h|!valid_hash(h)){return fail("Invalid previous synchronization fingerprint.")};if status["state"]=="same"{return Ok(())}
    let safe=(e.cloud_hash.is_none()&&b.hash.is_none()&&(!remote||b.revision.is_none()))||(e.cloud_hash.is_some()&&e.cloud_hash==b.hash&&(!remote||(e.cloud_revision.is_some()&&e.cloud_revision==b.revision)));
    if !safe&&!confirm{return fail("Cloud progress differs from the last verified sync. Review both versions and confirm which to keep.")};Ok(())}
pub fn cloud_push(save:&Path,cloud:&Path,e:&SyncExpectation,b:&SyncBaseline,confirm:bool)->VaultResult<Value>{cloud_push_guarded(save,cloud,e,b,confirm,&mut ||Ok(()))}
// Automatic callers can re-observe the exact game host at the publication boundary.
pub fn cloud_push_guarded(save:&Path,cloud:&Path,e:&SyncExpectation,b:&SyncBaseline,confirm:bool,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{let(root,dir)=pair(save,cloud,false)?;let _guard=operation(&[&root,&dir])?;
    let(status,_,initial)=inspect_sync(&root,&dir)?;check_push(&status,e,b,confirm,false)?;if status["state"]=="same"{let mut r=status;r["action"]=json!("unchanged");return Ok(r)}
    let (tmp,m)=built_archive(&root,&dir,"manual",None)?;if Some(content_hash(&m.files))!=e.local_hash{return fail(BUSY)};
    let(now,_,latest)=inspect_sync(&root,&dir)?;check_push(&now,e,b,confirm,false)?;let dest=dir.join(CURRENT_ARCHIVE);guard()?;ensure_dir(&dir,false)?;
    if let Some((_,st))=&latest{if initial.as_ref().map(|v|&v.1)!=Some(st)||path_stamp(&dest,MAX_ARCHIVE,false)?!=*st{return fail("Cloud archive changed before synchronization. Refresh and retry.")};publish_tmp(tmp,&dest,true)?}else{publish_tmp(tmp,&dest,false)?};durable_dir(&dir)?;
    let mut r=cloud_status(&root,&dir);r["action"]=json!("pushed");Ok(r)}
pub fn cloud_pull(save:&Path,cloud:&Path,safety:&Path,e:&SyncExpectation,confirm:bool)->VaultResult<Value>{cloud_pull_guarded(save,cloud,safety,e,confirm,&mut ||Ok(()))}
pub fn cloud_pull_guarded(save:&Path,cloud:&Path,safety:&Path,e:&SyncExpectation,confirm:bool,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{if !confirm{return fail("Import modifies game save files. Confirm the selected versions and close the game first.")};let(root,dir)=pair(save,cloud,false)?;let safety=local_path(safety)?;scope(&safety,"local safety")?;distinct(&root,&safety)?;distinct(&dir,&safety)?;
    let _guard=operation(&[&root,&dir,&safety])?;let(status,local,_)=inspect_sync(&root,&dir)?;check_expected(&status,e)?;if status["canPull"]!=true{return fail(status["reason"].as_str().unwrap_or("No verified cloud progress available locally."))}
    if status["state"]=="same"{let mut r=status;r["action"]=json!("unchanged");r["changedFiles"]=json!(0);r["safetySnapshot"]=Value::Null;return Ok(r)}if !local.is_empty(){ensure_dir(&safety,true)?;distinct(&root,&safety)?;distinct(&dir,&safety)?}
    let mut recheck=||{let (now,_,_)=inspect_sync(&root,&dir)?;check_expected(&now,e)?;if now["canPull"]!=true{return fail(now["reason"].as_str().unwrap_or("Cloud archive no longer available."))}guard()};
    let restored=restore_archive(&root,&safety,&dir.join(CURRENT_ARCHIVE),None,Some(e),Some(&mut recheck))?;let mut r=cloud_status(&root,&dir);r["action"]=json!(if restored["unchanged"]==true{"unchanged"}else{"pulled"});r["changedFiles"]=restored["changedFiles"].clone();r["safetySnapshot"]=restored.get("previousId").cloned().unwrap_or(Value::Null);Ok(r)}

#[cfg(test)]
mod tests{
    use super::*;
    struct Fixture{_work:tempfile::TempDir,save:PathBuf,cloud:PathBuf,safety:PathBuf}
    impl Fixture{fn new()->Self{let work=tempfile::tempdir().unwrap();let save=work.path().join("save-area");let cloud=work.path().join("cloud-area");let safety=work.path().join("safety-area");fs::create_dir(&save).unwrap();fs::create_dir(&cloud).unwrap();Self{_work:work,save,cloud,safety}}
        fn put(&self,name:&str,data:&[u8])->PathBuf{let p=self.save.join(name);fs::create_dir_all(p.parent().unwrap()).unwrap();fs::write(&p,data).unwrap();p}
        fn native(&self,profile:&str,ver:u32,data:&[u8])->String{let prefix=format!("{profile}/11111111-2222-4333-8444-555555555555/Player~abcdef1234567890/v{ver}");for leaf in ["0","1","blobs","manifest"]{self.put(&format!("{prefix}/{leaf}"),data);}prefix}
        fn clean(&self,n:&str)->PathBuf{let p=self.save.parent().unwrap().join(n);fs::create_dir(&p).unwrap();p}
        fn state(&self)->Value{cloud_status(&self.save,&self.cloud)}
        fn push(&self,b:&SyncBaseline,confirm:bool)->VaultResult<Value>{cloud_push(&self.save,&self.cloud,&observed(&self.state()),b,confirm)}
    }
    fn observed(s:&Value)->SyncExpectation{SyncExpectation{local_hash:s["local"]["hash"].as_str().map(String::from),cloud_hash:s["cloud"]["hash"].as_str().map(String::from),cloud_revision:s["cloudRevision"].as_str().map(String::from)}}
    fn id(s:&Value)->&str{s["id"].as_str().unwrap()}
    fn baseline(s:&Value)->SyncBaseline{SyncBaseline{hash:s["cloud"]["hash"].as_str().map(String::from),revision:None}}

    #[test]fn generic_archive_filter_dedupe_and_history(){let f=Fixture::new();f.put("slot.sav",b"A");f.put("SGTA60001.bak",b"B");f.put("launcher.json",b"private");f.put("nested/other.sav",b"not recursive");let p=preview(&f.save).unwrap();assert_eq!(p.as_array().unwrap().len(),2);
        let first=backup(&f.save,&f.cloud).unwrap();assert_eq!(first["files"],2);assert_eq!(first["unchanged"],false);let next=backup_after_exit(&f.save,&f.cloud).unwrap();assert_eq!(next["unchanged"],true);assert_eq!(id(&next),id(&first));f.put("slot.sav",b"new");let newer=backup_after_exit(&f.save,&f.cloud).unwrap();assert_eq!(newer["kind"],"after-exit");assert_eq!(list_snapshots(&f.cloud).unwrap().as_array().unwrap().len(),2);}

    #[test]fn native_restore_rejects_generic_archive_even_for_clean_destination(){
        let f=Fixture::new();f.put("slot.sav",b"generic");
        let generic=local_manifest(&f.save).unwrap();
        assert!(check_restore_family(true,&generic).is_err());
        assert!(check_restore_family(false,&generic).is_ok());
        let other=Fixture::new();other.native("1234567890abcdef",1,b"native");
        let native=local_manifest(&other.save).unwrap();
        assert!(check_restore_family(true,&native).is_ok());
    }
    #[test]fn nonempty_unrelated_target_blocks_cloud_only_preflight(){
        let f=Fixture::new();f.put("slot.sav",b"cloud");f.push(&SyncBaseline::default(),false).unwrap();
        let other=f.clean("other-files");fs::write(other.join("other.txt"),b"keep").unwrap();
        let state=cloud_status(&other,&f.cloud);assert_eq!(state["state"],"blocked");assert_eq!(state["canPull"],false);
        assert!(cloud_pull(&other,&f.cloud,&f.safety,&observed(&state),true).is_err());
        assert_eq!(fs::read(other.join("other.txt")).unwrap(),b"keep");
        assert!(!other.join("slot.sav").exists());
    }
    #[test]fn initialized_empty_profile_is_not_a_backup_and_matches_cloud_identity(){
        let f=Fixture::new();let prefix=f.native("1234567890abcdef",1,b"cloud");f.push(&SyncBaseline::default(),false).unwrap();
        let cloud_bytes=fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap();
        let clean=f.clean("initialized-pc");
        let account="1234567890abcdef/11111111-2222-4333-8444-555555555555";
        fs::create_dir_all(clean.join(account)).unwrap();
        assert_eq!(empty_restore_profile(&clean).unwrap().as_deref(),Some(account));
        assert!(local_manifest(&clean).unwrap().is_empty());assert!(backup(&clean,&f.safety).is_err());
        let state=cloud_status(&clean,&f.cloud);assert_eq!(state["canPull"],true);assert_eq!(state["canPush"],false);
        let bad=f.clean("partial");fs::create_dir_all(bad.join(account).join("Player~abcdef1234567890")).unwrap();
        assert!(local_manifest(&bad).is_err());
        let multiple=f.clean("multiple");fs::create_dir_all(multiple.join(account)).unwrap();
        fs::create_dir_all(multiple.join("1234567890abcdef/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee")).unwrap();
        assert!(local_manifest(&multiple).is_err());
        let wrong=f.clean("different");fs::create_dir_all(wrong.join("abcdef1234567890/11111111-2222-4333-8444-555555555555")).unwrap();
        assert_eq!(cloud_status(&wrong,&f.cloud)["canPull"],false);
        let result=cloud_pull(&clean,&f.cloud,&f.safety,&observed(&state),true).unwrap();
        assert_eq!(result["state"],"same");assert_eq!(fs::read(clean.join(format!("{prefix}/0"))).unwrap(),b"cloud");
        assert_eq!(fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap(),cloud_bytes);
    }
    #[test]fn clean_pull_rechecks_closed_game_at_install_boundary(){
        let f=Fixture::new();f.native("1234567890abcdef",1,b"cloud");f.push(&SyncBaseline::default(),false).unwrap();
        let cloud_bytes=fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap();
        let clean=f.clean("new-pc");let state=cloud_status(&clean,&f.cloud);let e=observed(&state);
        assert_eq!(state["state"],"cloud_only");assert_eq!(state["canPush"],false);assert_eq!(state["canPull"],true);
        let mut calls=0;
        let mut running=||{calls+=1;fail("synthetic host restarted")};
        assert!(cloud_pull_guarded(&clean,&f.cloud,&f.safety,&e,true,&mut running).is_err());
        assert_eq!(calls,1);
        assert!(fs::read_dir(&clean).unwrap().next().is_none());
        assert_eq!(fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap(),cloud_bytes);
        let result=cloud_pull_guarded(&clean,&f.cloud,&f.safety,&e,true,&mut ||Ok(())).unwrap();
        assert_eq!(result["state"],"same");assert_eq!(result["local"]["hash"],result["cloud"]["hash"]);
        assert_eq!(fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap(),cloud_bytes);
    }
    #[test]fn restore_nonempty_preserves_extras_and_safety(){let f=Fixture::new();f.put("slot.sav",b"cloud");let m=backup(&f.save,&f.cloud).unwrap();f.put("slot.sav",b"local");f.put("extra.sav",b"extra");f.put("private.txt",b"not data");let result=restore(&f.save,&f.cloud,id(&m)).unwrap();assert_eq!(fs::read(f.save.join("slot.sav")).unwrap(),b"cloud");assert_eq!(fs::read(f.save.join("extra.sav")).unwrap(),b"extra");assert_eq!(fs::read(f.save.join("private.txt")).unwrap(),b"not data");let clean=f.clean("undo-area");restore(&clean,&f.cloud,result["previousId"].as_str().unwrap()).unwrap();assert_eq!(fs::read(clean.join("slot.sav")).unwrap(),b"local");assert!(!clean.join("private.txt").exists());}

    #[test]fn native_clean_import_exact_profile_and_newer_version_blocked(){let f=Fixture::new();let prefix=f.native("1234567890abcdef",1,b"base");let m=backup(&f.save,&f.cloud).unwrap();let clean=f.clean("clean-area");restore(&clean,&f.cloud,id(&m)).unwrap();assert_eq!(fs::read(clean.join(format!("{prefix}/0"))).unwrap(),b"base");let newer=f.native("1234567890abcdef",2,b"newer");assert!(restore(&f.save,&f.cloud,id(&m)).is_err());assert_eq!(fs::read(f.save.join(format!("{newer}/0"))).unwrap(),b"newer");}

    #[test]fn native_profile_mismatch_and_incomplete_tree_rejected(){let f=Fixture::new();f.native("1234567890abcdef",1,b"base");let m=backup(&f.save,&f.cloud).unwrap();let other=Fixture::new();other.native("abcdef1234567890",1,b"other");assert!(restore(&other.save,&f.cloud,id(&m)).is_err());let leaf=f.save.join("1234567890abcdef/11111111-2222-4333-8444-555555555555/Player~abcdef1234567890/v1/manifest");fs::remove_file(leaf).unwrap();assert!(backup(&f.save,&f.cloud).is_err());}

    #[test]fn rejects_bad_names_and_case_collisions(){for n in ["../escape.sav","/absolute.sav","nested/slot.sav","NUL.sav","CON.sav.bak","foo.sav:stream","foo\\slot.sav","launcher.exe","settings.json",".sav"]{assert!(shape(n).is_none(),"{n}")};assert_eq!(shape("Слот 1.sav"),Some(Family::Generic));assert!(validate_set(["slot.sav","SLOT.SAV"]).is_err())}

    #[test]fn overlap_broad_and_nonempty_unknown_root_refused(){let f=Fixture::new();assert!(backup(&f.save,&f.save.join("archives")).is_err());assert!(!f.save.join("archives").exists());f.put("private.json",b"not save");assert_eq!(f.state()["state"],"blocked");assert!(backup(&f.save,&f.cloud).is_err());}

    #[test]fn hardlinks_and_symlinks_never_copied(){let f=Fixture::new();let original=f.save.parent().unwrap().join("private");fs::write(&original,b"private").unwrap();let dest=f.save.join("slot.sav");if fs::hard_link(&original,&dest).is_ok(){assert!(backup(&f.save,&f.cloud).is_err());fs::remove_file(&dest).unwrap()};#[cfg(unix)] {std::os::unix::fs::symlink(&original,&dest).unwrap();assert!(backup(&f.save,&f.cloud).is_err());}assert_eq!(fs::read(&original).unwrap(),b"private");}

    #[test]fn no_replace_existing_file_leaves_original(){let f=Fixture::new();let a=f.put("a.sav",b"A");let b=f.put("b.sav",b"B");assert!(no_replace(&a,&b).is_err());assert_eq!(fs::read(&a).unwrap(),b"A");assert_eq!(fs::read(&b).unwrap(),b"B");}

    #[test]fn zip_traversal_and_modified_payload_refused(){let f=Fixture::new();f.put("slot.sav",b"A");let m=backup(&f.save,&f.cloud).unwrap();let p=f.cloud.join(format!("{}.zip",id(&m)));let manifest=archive(&p,None,false,None).unwrap();
        for bad in ["data/../escaped.sav","data/slot.sav"]{let mut z=ZipWriter::new(File::create(&p).unwrap());let opts=SimpleFileOptions::default().compression_method(CompressionMethod::Stored);z.start_file(bad,opts).unwrap();z.write_all(b"B").unwrap();z.start_file("manifest.json",opts).unwrap();z.write_all(&serde_json::to_vec(&manifest).unwrap()).unwrap();z.finish().unwrap();f.put("slot.sav",b"current");assert!(restore(&f.save,&f.cloud,id(&m)).is_err());assert_eq!(fs::read(f.save.join("slot.sav")).unwrap(),b"current");assert!(!f.save.parent().unwrap().join("escaped.sav").exists());}}

    #[test]fn stale_first_push_and_existing_baseline_deletion_conflict(){let f=Fixture::new();f.put("slot.sav",b"A");let empty=observed(&f.state());let first=f.push(&SyncBaseline::default(),false).unwrap();assert_eq!(first["state"],"same");assert!(cloud_push(&f.save,&f.cloud,&empty,&SyncBaseline::default(),true).is_err());let b=baseline(&first);f.put("slot.sav",b"B");assert!(f.push(&SyncBaseline::default(),false).is_err());let next=f.push(&b,false).unwrap();assert_eq!(next["state"],"same");assert_eq!(fs::read_dir(&f.cloud).unwrap().count(),1);fs::remove_file(f.cloud.join(CURRENT_ARCHIVE)).unwrap();assert!(f.push(&baseline(&next),false).is_err());}

    #[test]fn guarded_local_push_rechecks_at_publish_and_preserves_current(){
        let f=Fixture::new();let source=f.put("slot.sav",b"A");let current=f.cloud.join(CURRENT_ARCHIVE);
        let mut calls=0;let mut blocked=||{calls+=1;fail("synthetic host restarted")};
        let e=observed(&f.state());assert!(cloud_push_guarded(&f.save,&f.cloud,&e,&SyncBaseline::default(),false,&mut blocked).is_err());
        assert_eq!(calls,1);assert!(!current.exists());assert_eq!(fs::read(&source).unwrap(),b"A");
        let first=f.push(&SyncBaseline::default(),false).unwrap();let baseline=baseline(&first);let bytes=fs::read(&current).unwrap();
        let same=observed(&f.state());let mut never=||->VaultResult<()>{panic!("unchanged operation must not invoke mutation guard")};
        assert_eq!(cloud_push_guarded(&f.save,&f.cloud,&same,&baseline,false,&mut never).unwrap()["action"],"unchanged");
        f.put("slot.sav",b"B");let e=observed(&f.state());let mut blocked=||fail("synthetic host restarted");
        assert!(cloud_push_guarded(&f.save,&f.cloud,&e,&baseline,false,&mut blocked).is_err());
        assert_eq!(fs::read(&source).unwrap(),b"B");assert_eq!(fs::read(&current).unwrap(),bytes);
        assert_eq!(fs::read_dir(&f.cloud).unwrap().count(),1);
    }
    #[test]fn cloud_clean_pull_and_extra_slots_safety(){let f=Fixture::new();f.put("slot.sav",b"A");let pushed=f.push(&SyncBaseline::default(),false).unwrap();let clean=f.clean("clean-area");let state=cloud_status(&clean,&f.cloud);assert_eq!(state["state"],"cloud_only");assert!(cloud_pull(&clean,&f.cloud,&f.safety,&observed(&state),false).is_err());let pulled=cloud_pull(&clean,&f.cloud,&f.safety,&observed(&state),true).unwrap();assert_eq!(pulled["state"],"same");assert_eq!(pulled["local"]["hash"],pushed["cloud"]["hash"]);assert!(pulled["safetySnapshot"].is_null());assert!(!f.safety.exists());
        f.put("slot.sav",b"local");f.put("extra.sav",b"extra");let pulled=cloud_pull(&f.save,&f.cloud,&f.safety,&observed(&f.state()),true).unwrap();assert_eq!(pulled["state"],"conflict");assert!(pulled["safetySnapshot"].is_string());assert_eq!(fs::read(f.save.join("extra.sav")).unwrap(),b"extra");assert_eq!(fs::read(f.save.join("slot.sav")).unwrap(),b"A");}

    #[test]fn cloud_conflicted_and_partial_archive_blocked(){let f=Fixture::new();f.put("slot.sav",b"A");f.push(&SyncBaseline::default(),false).unwrap();let copy=f.cloud.join("vice-city-current (conflict).zip");fs::write(&copy,b"invalid").unwrap();assert_eq!(f.state()["state"],"blocked");fs::remove_file(copy).unwrap();fs::write(f.cloud.join(CURRENT_ARCHIVE),b"partial").unwrap();assert_eq!(f.state()["state"],"blocked");assert!(f.push(&SyncBaseline::default(),true).is_err());assert_eq!(fs::read(f.cloud.join(CURRENT_ARCHIVE)).unwrap(),b"partial")}

    #[test]fn restore_transaction_rolls_back_first_file_on_late_collision(){let f=Fixture::new();f.put("a.sav",b"cloud A");let added=f.put("b.sav",b"cloud B");let m=backup(&f.save,&f.cloud).unwrap();f.put("a.sav",b"local A");fs::remove_file(added).unwrap();let p=f.cloud.join(format!("{}.zip",id(&m)));let status=sync_status_rows(&local_manifest(&f.save).unwrap(),Some(&archive(&p,None,true,None).unwrap())).unwrap();let expected=observed(&status);let mut collision=||{f.put("b.sav",b"external writer");Ok(())};assert!(restore_archive(&f.save,&f.safety,&p,None,Some(&expected),Some(&mut collision)).is_err());assert_eq!(fs::read(f.save.join("a.sav")).unwrap(),b"local A");assert_eq!(fs::read(f.save.join("b.sav")).unwrap(),b"external writer");assert_eq!(list_snapshots(&f.safety).unwrap()[0]["kind"],"pre-restore");}

    #[test]fn immutable_import_collision_refused(){let f=Fixture::new();f.put("slot.sav",b"A");let m=backup(&f.save,&f.cloud).unwrap();let source=f.cloud.join(format!("{}.zip",id(&m)));let other=f.clean("other-vault");assert_eq!(import_archive(&other,&source).unwrap()["unchanged"],false);assert_eq!(import_archive(&other,&source).unwrap()["unchanged"],true);fs::write(other.join(source.file_name().unwrap()),b"partial").unwrap();assert!(import_archive(&other,&source).is_err());assert_eq!(fs::read(other.join(source.file_name().unwrap())).unwrap(),b"partial");}
}
