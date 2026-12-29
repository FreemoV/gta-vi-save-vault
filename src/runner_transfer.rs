//! Explicit, local-only migration between independently discovered runner roots.
//! Archive normalization only reconstructs verified count metadata. No title/profile rebinding, storage changes or auto-installation.
//! A four-file native layout is currently required (the existing vault contract).
//! The XGameSave manifest facts are cross-checked against the local supported
//! Vodka data layout and publicly documented length-prefixed name fields.
use crate::vault_core::{self as v, Family, Row, SyncExpectation, VaultError, VaultResult};
use crate::save_decode::framing::{Frame,TitleImage};
use chrono::{DateTime, Utc, TimeDelta};
use serde_json::{Value,json};
use sha2::{Sha256,Digest};
use std::{collections::{BTreeMap,BTreeSet}, io::Read, path::{Path,PathBuf}};

const GAME_BUILD:&str="1.0.2.1";
const BUILD_HASH:&str="e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993";
const BUILD_SIZE:u64=120_181_760;
const MENU_SIZE:usize=296;
const HEADER_SIZE:usize=368;

#[derive(Clone,Debug)]
pub struct RunnerEndpoint {
    /// Opaque adapter identity, not a user-provided arbitrary folder selection.
    pub runner_id:String,
    pub save_root:PathBuf,
    /// Independently discovered actual title image, not the runner executable.
    pub title_image:Option<PathBuf>,
}
#[derive(Clone,Debug,PartialEq,Eq)]
struct NativeShape {
    profiles:BTreeSet<String>,
    slots:BTreeSet<String>,
    versions:BTreeMap<String,u32>,
}
#[derive(Clone,Debug)]
struct Inspection {
    value:Value,
    source_rows:Vec<Row>,
    destination_rows:Vec<Row>,
    source:PathBuf,
    destination:PathBuf,
}

fn block(state:&str,code:&str,reason:&str,can_backup:bool,source:&[Row],destination:&[Row])->Value {
    json!({
        "state":state,"code":code,"reason":reason,
        "canTransfer":false,"canBackup":can_backup,"fingerprint":null,
        "source":v::summary(source,None),"destination":v::summary(destination,None),
        "build":null,"format":null,"structuralCheck":false,"payloadAuthenticated":false,"actualGameLoadVerified":false,"historicalBuildVerified":false
    })
}
fn word(b:&[u8],i:usize)->Option<u32>{Some(u32::from_le_bytes(b.get(i..i+4)?.try_into().ok()?))}
fn long(b:&[u8],i:usize)->Option<u64>{Some(u64::from_le_bytes(b.get(i..i+8)?.try_into().ok()?))}
fn fnv1a64(name:&str)->u64 {
    name.bytes().fold(0xcbf29ce484222325u64,|h,x|(h^u64::from(x)).wrapping_mul(0x100000001b3u64))
}
fn valid_container(s:&str)->bool {
    s=="Player" || s=="SettingsProfileSettings" ||
        (s.len()==8 && s.starts_with("SARC") && s.as_bytes()[4..].iter().all(u8::is_ascii_digit))
}
// An existing root is read by its validated relative names. The core ZIP
// extractor writes exact manifest-indexed numbered files to a private staging
// directory; use those exact encrypted files, not a second archive read.
struct FileView<'a> {
    root:&'a Path,
    rows:&'a [Row],
    staged:bool,
}
impl FileView<'_> {
    fn path(&self,row:&Row)->VaultResult<PathBuf>{
        if self.staged {
            let i=self.rows.iter().position(|v|v==row).ok_or_else(||VaultError("Unknown staged save member.".into()))?;
            Ok(self.root.join(i.to_string()))
        }else{Ok(self.root.join(&row.name))}
    }
    fn read(&self,row:&Row,limit:u64)->VaultResult<Vec<u8>> {
        read_checked_path(&self.path(row)?,row,limit)
    }
    fn verify(&self)->VaultResult<()> {self.verify_layout(false)}
    fn verify_layout(&self,three:bool)->VaultResult<()> {
        if self.staged {
            for row in self.rows {
                if v::digest(&self.path(row)?,row.bytes,None)?!=row.sha256 {
                    return v::fail("A staged archive member changed after extraction.")
                }
            }
        }else if (if three{v::local_manifest_three(self.root)?}else{v::local_manifest(self.root)?})!=self.rows {
            return v::fail("Save data changed during compatibility inspection.")
        }
        Ok(())
    }
}

fn read_checked_path(p:&Path,row:&Row,limit:u64)->VaultResult<Vec<u8>> {
    if row.bytes>limit{return v::fail("A native container member has an unsupported size.")}

    let (mut f,s)=v::open_regular(p,limit,None)?;
    let mut bytes=Vec::with_capacity(row.bytes as usize);
    (&mut f).take(limit+1).read_to_end(&mut bytes)?;
    v::finish_regular(p,&f,&s,limit)?;
    if bytes.len() as u64!=row.bytes || v::hex(&Sha256::digest(&bytes))!=row.sha256 {
        return v::fail("Save data changed during compatibility inspection.")
    }
    Ok(bytes)
}
fn manifest_ok(bytes:&[u8],container:&str)->bool {
    // All four strings are length-prefixed UTF-8. Require the exact known
    // case-sensitive container and blob names, no unexplained trailing bytes.
    let mut i=0usize;
    let mut fields=Vec::with_capacity(4);
    for _ in 0..4 {
        let Some(n)=word(bytes,i).map(|n|n as usize) else{return false};
        if n>128{return false}
        let Some(end)=i.checked_add(4).and_then(|i|i.checked_add(n)) else{return false};
        let Some(s)=bytes.get(i+4..end).and_then(|s|std::str::from_utf8(s).ok()) else{return false};
        fields.push(s); i=end;
    }
    i==bytes.len() && fields==[container,container,"Save Game Data","Save Game Header"]
}
fn sarc_pair_ok(data:&[u8],menu:&[u8])->bool {
    // Frame checks ASAV marker/version/flags, clear-header checksum, size,
    // trailer/body alignment, decompression bounds and packed length. It
    // deliberately does NOT authenticate the encrypted payload or run a title.
    if Frame::inspect(data).is_err() || menu.len()!=MENU_SIZE || word(menu,0)!=Some(6)
        || word(menu,4).map(u64::from)!=Some(data.len() as u64)
        || long(data,0x20)!=long(menu,16) || word(data,0x154)!=word(menu,24)
        || word(data,0x18)!=word(menu,28) || word(data,0x1c)!=word(menu,32)
        || data.get(0x28..0x128)!=menu.get(36..292) {return false}
    let Some(ts)=long(menu,16).and_then(|n|i64::try_from(n).ok()).and_then(|n|DateTime::from_timestamp(n,0)) else{return false};
    if ts.timestamp()<1_577_836_800 || ts>Utc::now()+TimeDelta::hours(24){return false}
    let Some(q)=word(menu,24) else{return false};
    if q&0x0003_00ff!=0{return false}
    let text:Vec<u16>=menu[36..].chunks_exact(2).map(|a|u16::from_le_bytes([a[0],a[1]])).take_while(|x|*x!=0).collect();
    if String::from_utf16(&text).ok().is_none_or(|t|t.trim().is_empty()||t.chars().any(char::is_control)){return false}
    let Some(exact)=word(data,0x158).map(f32::from_bits) else{return false};
    let story=(q>>18)&127;
    let quant=if story==127{(q>>25)&127}else{story};
    exact.is_finite() && (0.0..=100.0).contains(&exact) && ((f64::from(exact)*1.27).round() as u32)==quant
}
fn validate_native(root:&Path,rows:&[Row])->VaultResult<NativeShape> {
    validate_native_view(&FileView{root,rows,staged:false})
}
fn validate_native_view(view:&FileView)->VaultResult<NativeShape> {
    validate_native_view_mode(view,false)
}
fn validate_native_view_mode(view:&FileView,three:bool)->VaultResult<NativeShape> {
    let rows=view.rows;
    if (if three{v::validate_three_set(rows.iter().map(|r|r.name.as_str()))?}else{v::validate_set(rows.iter().map(|r|r.name.as_str()))?})!=Some(Family::Native) {
        return v::fail("Runner migration requires complete native save containers, not generic save files.")
    }
    let mut profiles=BTreeSet::new();
    let mut groups:BTreeMap<String,BTreeMap<&str,&Row>>=BTreeMap::new();
    let mut current:BTreeMap<String,u32>=BTreeMap::new();
    let mut slots=BTreeSet::new();
    for row in rows {
        let p:Vec<_>=row.name.split('/').collect();
        let profile=p[..2].join("/").to_lowercase();
        profiles.insert(profile.clone());
        let Some((container,h))=p[2].split_once('~') else {return v::fail("Invalid container identity.")};
        if !valid_container(container)||!h.eq_ignore_ascii_case(&format!("{:016x}",fnv1a64(container))) {
            return v::fail("Container name/hash does not match the known native layout.")
        }
        let rev=p[3][1..].parse::<u32>().map_err(|_|VaultError("Unsupported container revision.".into()))?;
        let slot=format!("{profile}/{}",p[2].to_lowercase());
        current.entry(slot.clone()).and_modify(|v|*v=(*v).max(rev)).or_insert(rev);
        if container.starts_with("SARC"){slots.insert(slot);}
        groups.entry(p[..4].join("/")).or_default().insert(p[4],row);
    }
    if profiles.len()!=1 {
        return v::fail("Multiple local profiles are ambiguous. A migration must preserve one exact profile identity.")
    }
    if slots.is_empty(){return v::fail("No complete story save slot to transfer. Save the game first.")}
    for (group,files) in groups {
        let name=group.split('/').nth(2).and_then(|s|s.split_once('~')).map(|x|x.0).ok_or_else(||VaultError("Invalid native container.".into()))?;
        let get=|k:&str|files.get(k).copied().ok_or_else(||VaultError("Incomplete native container.".into()));
        let blobs_ok=if three{true}else{view.read(get("blobs")?,4)?.as_slice()==2u32.to_le_bytes()};
        let manifest=view.read(get("manifest")?,512)?;
        if !blobs_ok || !manifest_ok(&manifest,name) || get("0")?.bytes==0 || get("1")?.bytes==0 {
            return v::fail("Native manifest, blob count or required data does not match the supported layout.")
        }
        if name.starts_with("SARC") {
            let data=view.read(get("0")?,v::MAX_FILE)?;
            let menu=view.read(get("1")?,MENU_SIZE as u64)?;
            if !sarc_pair_ok(&data,&menu) {
                return v::fail("A SARC/ASAV pair has an invalid or unsupported clear header, length or checksum.")
            }
        }
        // For Player and SettingsProfileSettings, only verified manifest and
        // snapshot byte integrity are known; never interpret their payload.
    }
    view.verify_layout(three)?;
    Ok(NativeShape{profiles,slots,versions:current})
}
#[derive(Debug)]
enum AuthProof { Verified, UnknownBuild, AuthenticationFailed }
type VerifyProof<'a>=dyn Fn(&RunnerEndpoint,&RunnerEndpoint,&[Row],&[Row])->VaultResult<AuthProof>+'a;

pub(crate) fn recheck_endpoint(endpoint:&RunnerEndpoint)->VaultResult<()> {
    // Candidate evidence is rebuilt from the ordinary documented root,
    // selected/historic runner and current launcher settings, never supplied by
    // a renderer request or accepted from a stale earlier preview.
    let row=crate::runner_discovery::candidate_for_path(&endpoint.save_root)
        .filter(|r|r["migrationEligible"]==true&&r["runnerId"].as_str()==Some(endpoint.runner_id.as_str()))
        .ok_or_else(||VaultError("Runner identity or compatibility evidence changed. Search again.".into()))?;
    let title=row["titleImage"].as_str().map(Path::new);
    if title.zip(endpoint.title_image.as_deref()).is_none_or(|(a,b)|!crate::stats::same_path(a,b)){
        return v::fail("The configured title image changed. Check compatibility again.")
    }
    Ok(())
}

pub(crate) fn recheck_authenticated_title(endpoint:&RunnerEndpoint)->VaultResult<()> {
    recheck_endpoint(endpoint)?;
    let path=endpoint.title_image.as_deref().ok_or_else(||VaultError("Configured title image not verified.".into()))?;
    if v::digest(path,BUILD_SIZE,None)?!=BUILD_HASH {
        return v::fail("The supported title image changed before installation. No save files were replaced.")
    }
    Ok(())
}

fn verified_payloads(source:&RunnerEndpoint,destination:&RunnerEndpoint,src:&[Row],dst:&[Row])->VaultResult<AuthProof> {
    if recheck_endpoint(source).is_err()||recheck_endpoint(destination).is_err(){return Ok(AuthProof::UnknownBuild)}

    let proof=verified_payloads_in(source,destination,&FileView{root:&source.save_root,rows:src,staged:false},&FileView{root:&destination.save_root,rows:dst,staged:false})?;
    if matches!(proof,AuthProof::Verified)&&(recheck_endpoint(source).is_err()||recheck_endpoint(destination).is_err()){
        return Ok(AuthProof::UnknownBuild)
    }
    Ok(proof)

}
fn verified_payloads_in(source:&RunnerEndpoint,destination:&RunnerEndpoint,src:&FileView,dst:&FileView)->VaultResult<AuthProof> {
    let (Some(a),Some(b))=(&source.title_image,&destination.title_image) else{return Ok(AuthProof::UnknownBuild)};
    let a=v::local_path(a)?;
    let b=v::local_path(b)?;
    let (mut f,stamp)=v::open_regular(&a,BUILD_SIZE,None)?;
    if f.metadata()?.len()!=BUILD_SIZE{return Ok(AuthProof::UnknownBuild)}
    // Read the exact locally selected supported image once. It is not executed,
    // uploaded, or retained beyond this comparison. A second different image
    // path is independently hashed, avoiding another 120 MiB memory buffer.
    let mut image=Vec::with_capacity(BUILD_SIZE as usize);
    (&mut f).take(BUILD_SIZE+1).read_to_end(&mut image)?;
    v::finish_regular(&a,&f,&stamp,BUILD_SIZE)?;
    let title=match TitleImage::from_supported(&image) {
        Ok(v)=>v,Err(_)=>return Ok(AuthProof::UnknownBuild)
    };
    let same=if cfg!(windows){a.to_string_lossy().eq_ignore_ascii_case(&b.to_string_lossy())}else{a==b};
    let other=if same{None}else{
        let (g,other_stamp)=v::open_regular(&b,BUILD_SIZE,None)?;
        if g.metadata()?.len()!=BUILD_SIZE || v::digest(&b,BUILD_SIZE,Some(&other_stamp))?!=BUILD_HASH {
            return Ok(AuthProof::UnknownBuild)
        }
        v::finish_regular(&b,&g,&other_stamp,BUILD_SIZE)?;
        Some((g,other_stamp))
    };
    // Bound the aggregate number of authentication/decompression operations.
    // The full snapshot independently enforces file/count/total byte budgets.
    let is_story=|r:&&Row|r.name.split('/').nth(2).is_some_and(|s|s.starts_with("SARC"))&&r.name.ends_with("/0");
    let count=src.rows.iter().filter(is_story).count()+dst.rows.iter().filter(is_story).count();
    if count==0||count>64 {return Ok(AuthProof::AuthenticationFailed)}
    let mut authenticated=BTreeSet::new();
    for view in [src,dst] {
        for row in view.rows.iter().filter(is_story) {
            let bytes=view.read(row,v::MAX_FILE)?;
            // Read/verify each exact row even if the same encrypted bytes were
            // previously authenticated; SHA-256 dedup only avoids repeated decode.
            if authenticated.insert(row.sha256.clone()) {
                let frame=match Frame::inspect(&bytes){Ok(x)=>x,Err(_)=>return Ok(AuthProof::AuthenticationFailed)};
                let plain=match frame.authenticated_read(&title) {Ok(x)=>x,Err(_)=>return Ok(AuthProof::AuthenticationFailed)};
                // Existing parser drops/wipes the temporary decoded data. Never
                // expose it in return values, logs, backups or persistent caches.
                drop(plain);
            }
        }
        view.verify()?;
    }
    v::finish_regular(&a,&f,&stamp,BUILD_SIZE)?;
    if let Some((g,st))=other{v::finish_regular(&b,&g,&st,BUILD_SIZE)?;}
    Ok(AuthProof::Verified)
}
// Used only for normal history/cloud import into an extended runner root.
// Verify the EXACT already-extracted files that the core will install; the
// original external ZIP may change afterward but is no longer the source of
// the transaction. Existing Vodka behavior and direct migration are separate.
pub(crate) fn verify_extended_restore_staged(root:&Path,stage:&Path,archive_rows:&[Row],destination_rows:&[Row])->VaultResult<RunnerEndpoint> {
    v::distinct(root,stage)?;
    let candidate=crate::runner_discovery::candidate_for_path(root)
        .filter(|r|r["migrationEligible"]==true)
        .ok_or_else(||VaultError("The destination runner/profile is not independently verified for restore.".into()))?;
    let image=candidate["titleImage"].as_str().filter(|s|!s.is_empty()).map(PathBuf::from)
        .ok_or_else(||VaultError("The destination's configured title image is not verified.".into()))?;
    let endpoint=RunnerEndpoint{
        runner_id:candidate["runnerId"].as_str().unwrap_or("").to_string(),
        save_root:root.to_path_buf(),title_image:Some(image)
    };
    let src=FileView{root:stage,rows:archive_rows,staged:true};
    let dst=FileView{root,rows:destination_rows,staged:false};
    verify_restore_views(&src,&dst)?;
    recheck_endpoint(&endpoint)?; match verified_payloads_in(&endpoint,&endpoint,&src,&dst)? {
        AuthProof::Verified=>{recheck_endpoint(&endpoint)?;Ok(endpoint)},
        AuthProof::UnknownBuild=>v::fail("Destination title build is not supported. No save files were replaced."),
        AuthProof::AuthenticationFailed=>v::fail("An incoming or local story payload failed authenticated compatibility checks. No save files were replaced.")
    }
}
fn verify_restore_views(src:&FileView,dst:&FileView)->VaultResult<()> {
    let a=validate_native_view(src)?;
    if dst.rows.is_empty(){
        let profile=v::match_empty_restore_profile(dst.root,src.rows)?
            .ok_or_else(||VaultError("Initialize the matching destination profile first. Profile/storage identity is not yet verified.".into()))?;
        if a.profiles!=BTreeSet::from([profile.to_lowercase()]){return v::fail("Archive and destination profile identities differ.")}
        dst.verify()?;
        return Ok(())
    }
    let b=validate_native_view(dst)?;
    if a.profiles!=b.profiles {
        return v::fail("Archive and destination profile identities differ. No identity rebinding is performed.")
    }
    if v::newer_local(dst.rows,src.rows)? {
        return v::fail("The destination has a newer overlapping container revision.")
    }
    Ok(())
}

// Separate local preservation format for an independently discovered shared
// VIctory-family root. No guessed blobs member, rebinding or import promises.
// Standard Vault archives only accept the four-file contract and reject this
// manifest format; users can keep the original encrypted bytes safely.
fn three_rows(source:&RunnerEndpoint,root:&Path)->VaultResult<Vec<Row>>{
    if crate::runner_discovery::preservation_family(&source.runner_id).is_none()&&source.runner_id!="archive-normalized-legacy"{
        return v::fail("Three-file preservation requires a recognized native runner or a validated archive.")
    }
    let rows=v::local_manifest_three(root)?;
    validate_native_view_mode(&FileView{root,rows:&rows,staged:false},true)?;
    Ok(rows)
}
fn preserve_three(source:&RunnerEndpoint,root:&Path,dir:&Path,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
    use std::io::Write;
    use zip::{ZipWriter,ZipArchive,CompressionMethod,write::SimpleFileOptions};
    guard()?;
    let before=v::scan_three(root)?;
    let rows=three_rows(source,root)?;
    let id=format!("runner-preservation-{}",uuid::Uuid::new_v4().simple());
    let created=v::utc();
    let manifest=json!({
        "format":"vice-city-save-vault-runner-preservation","version":1,"id":id,
        "createdAt":created,"runnerFamily":crate::runner_discovery::preservation_family(&source.runner_id).unwrap_or("archive"),
        "runnerId":source.runner_id,"preservationOnly":true,"files":rows
    });
    let encoded=serde_json::to_vec(&manifest)?;
    if encoded.len()as u64>v::MAX_MANIFEST{return v::fail("Preservation manifest exceeds the supported size.")}
    let mut tmp=tempfile::Builder::new().prefix(".vicevault-preserve-").suffix(".part").tempfile_in(dir)?;
    {
        let mut zip=ZipWriter::new(tmp.as_file_mut());
        let opts=SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(Some(4)).unix_permissions(0o600);
        for row in &rows{
            let path=root.join(&row.name);
            let stamp=before.get(&row.name).ok_or_else(||VaultError("Source changed during preservation.".into()))?;
            let (mut f,s)=v::open_regular(&path,row.bytes,Some(stamp))?;
            zip.start_file(format!("data/{}",row.name),opts)?;
            let (n,digest)=v::stream(&mut f,Some(&mut zip),row.bytes)?;
            v::finish_regular(&path,&f,&s,row.bytes)?;
            if n!=row.bytes||digest!=row.sha256{return v::fail("Source changed during preservation.")}
        }
        zip.start_file("manifest.json",opts)?;
        zip.write_all(&encoded)?;
        zip.finish()?;
    }
    tmp.as_file_mut().sync_all()?;
    // Verify every exact generated ZIP member and the complete manifest before
    // publishing. This reader is intentionally not exposed as a restore path.
    {
        let (f,stamp)=v::open_regular(tmp.path(),v::MAX_ARCHIVE,None)?;
        let mut zip=ZipArchive::new(f)?;
        if zip.len()!=rows.len()+1{return v::fail("Preservation ZIP member count mismatch.")}
        let mut raw=vec![];
        zip.by_name("manifest.json")?.take(v::MAX_MANIFEST+1).read_to_end(&mut raw)?;
        if raw!=encoded{return v::fail("Preservation manifest integrity check failed.")}
        for row in &rows{
            let key=format!("data/{}",row.name);
            let mut member=zip.by_name(&key)?;
            if member.is_dir()||member.name()!=key||member.size()!=row.bytes{return v::fail("Preservation ZIP member mismatch.")}
            let (n,digest)=v::stream(&mut member,None,row.bytes)?;
            if n!=row.bytes||digest!=row.sha256{return v::fail("Preservation ZIP integrity check failed.")}
        }
        let f=zip.into_inner();v::finish_regular(tmp.path(),&f,&stamp,v::MAX_ARCHIVE)?;
    }
    if v::scan_three(root)?!=before||v::local_manifest_three(root)?!=rows{return v::fail("Source changed before preservation publication.")}
    guard()?;
    v::distinct(root,dir)?;
    let dest=dir.join(format!("{id}.zip"));
    v::publish_tmp(tmp,&dest,false)?;
    v::durable_dir(dir)?;
    Ok(json!({"id":id,"createdAt":created,"kind":"preservation-only","archivePath":dest,
        "files":rows.len(),"bytes":rows.iter().map(|r|r.bytes).sum::<u64>(),"unchanged":false,"preservationOnly":true}))
}

// Strict reader for our own preservation archives. The legacy 0.8.7
// manifest has no runnerId; do not read arbitrary ZIPs as native progress.
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
struct PreservationManifest {
    format:String,version:u32,id:String,created_at:String,runner_family:String,
    #[serde(default)] runner_id:Option<String>,
    preservation_only:bool,files:Vec<Row>,
}
fn read_preserved_archive(path:&Path,stage:&Path)->VaultResult<Vec<Row>>{
    use std::{fs::OpenOptions,io::Write};
    let (mut f,stamp)=v::open_regular(path,v::MAX_ARCHIVE,None)?;
    let mut members=v::zip_preflight(&mut f)?;
    let mut zip=zip::ZipArchive::new(f)?;
    let len=members.remove("manifest.json").ok_or_else(||VaultError("Missing preservation manifest.".into()))?;
    let mut raw=Vec::new();zip.by_name("manifest.json")?.take(v::MAX_MANIFEST+1).read_to_end(&mut raw)?;
    if raw.len()as u64!=len{return v::fail("Preservation manifest length mismatch.")}
    let m:PreservationManifest=serde_json::from_slice(&raw)?;
    let id=m.id.strip_prefix("runner-preservation-");
    if m.format!="vice-city-save-vault-runner-preservation"||m.version!=1||!m.preservation_only||
        id.is_none_or(|s|s.len()!=32||!s.bytes().all(|b|b.is_ascii_hexdigit()))||
        !matches!(m.runner_family.as_str(),"victory"|"vodka"|"larp"|"kovak"|"unknown"|"archive")||
        (m.runner_id.is_none()&&m.runner_family!="victory")||
        m.runner_id.as_deref().is_some_and(|id|crate::runner_discovery::preservation_family(id)
            .or((id=="archive-normalized-legacy").then_some("archive"))!=Some(m.runner_family.as_str()))||
        m.files.is_empty()||m.files.len()>v::MAX_FILES||zip.len()!=m.files.len()+1||members.len()!=m.files.len(){
        return v::fail("Unsupported or inconsistent preservation manifest.")
    }
    v::ts(&m.created_at)?;
    if v::validate_three_set(m.files.iter().map(|r|r.name.as_str()))?!=Some(Family::Native){
        return v::fail("Preservation archive does not hold a complete three-member native tree.")
    }
    let mut total=0u64;
    for (i,row) in m.files.iter().enumerate(){
        total=total.checked_add(row.bytes).ok_or_else(||VaultError("Excessive expanded preservation archive.".into()))?;
        if total>v::MAX_TOTAL||row.bytes>v::MAX_FILE||!v::valid_hash(&row.sha256){
            return v::fail("Oversized or invalid preservation member.")
        }
        let time:std::time::SystemTime=v::ts(&row.modified_at)?.into();
        let key=format!("data/{}",row.name);
        if members.remove(&key)!=Some(row.bytes){return v::fail("Preservation ZIP member mismatch.")}
        let mut member=zip.by_name(&key)?;
        if member.is_dir()||member.name()!=key||member.size()!=row.bytes{return v::fail("Unexpected preservation ZIP member.")}
        let mut sink=OpenOptions::new().write(true).create_new(true).open(stage.join(i.to_string()))?;
        let (n,digest)=v::stream(&mut member,Some(&mut sink),row.bytes)?;
        if n!=row.bytes||digest!=row.sha256{return v::fail("Preservation archive member integrity check failed.")}
        sink.flush()?;sink.set_times(std::fs::FileTimes::new().set_modified(time))?;sink.sync_all()?;
    }
    if !members.is_empty(){return v::fail("Unexpected preservation ZIP contents.")}
    let f=zip.into_inner();v::finish_regular(path,&f,&stamp,v::MAX_ARCHIVE)?;
    validate_native_view_mode(&FileView{root:stage,rows:&m.files,staged:true},true)?;
    Ok(m.files)
}
pub(crate) fn validate_normalized_zip(path:&Path)->VaultResult<v::Manifest>{
    let staged=tempfile::Builder::new().prefix(".vicevault-normalized-check-").tempdir()?;
    let m=v::archive(path,None,true,Some(staged.path()))?;
    if m.kind!="runner-normalized"{return v::fail("Choose a converted four-member Vault archive.")}
    validate_native_view(&FileView{root:staged.path(),rows:&m.files,staged:true})?;
    Ok(m)
}
/// Convert a user-chosen immutable Vault ZIP into a new ZIP, never a game
/// install. A valid 3-member manifest names exactly two numbered blobs;
/// Continued's complete_manifest checks the optional u32 LE count. LMB's
/// reader derives the list from the manifest. Leave all game bytes, names,
/// profile identities, and revision numbers unchanged.
pub fn convert_archive(origin:&Path,out:&Path,to_four:bool)->VaultResult<Value>{
    use std::{fs,fs::OpenOptions,io::Write};
    let origin=v::local_path(origin)?;
    if !origin.extension().and_then(|s|s.to_str()).is_some_and(|s|s.eq_ignore_ascii_case("zip")){
        return v::fail("Choose a Save Vault ZIP.")
    }
    let destination=v::local_path(out)?;v::scope(&destination,"converted archive")?;
    v::ensure_dir(&destination,true)?;
    let _operation=v::operation(&[&destination])?;
    // Separate disposable stages, so a failed existing-format extraction
    // can't contaminate a different archive parser.
    let standard=tempfile::Builder::new().prefix(".vicevault-convert-input-").tempdir()?;
    let preserved=tempfile::Builder::new().prefix(".vicevault-convert-legacy-").tempdir()?;
    let (rows,root,three)=if let Ok(m)=v::archive(&origin,None,true,Some(standard.path())){
        (m.files,standard.path(),false)
    }else{
        (read_preserved_archive(&origin,preserved.path())?,preserved.path(),true)
    };
    let source=FileView{root,rows:&rows,staged:true};
    let shape=validate_native_view_mode(&source,three)?;
    if to_four==!three{
        return v::fail("The archive already uses the chosen layout. Keep the original ZIP.")
    }
    let staged=tempfile::Builder::new().prefix(".vicevault-convert-").tempdir()?;
    let tree=staged.path().join("saves");v::ensure_dir(&tree,true)?;
    for row in &rows{
        if !to_four&&row.name.ends_with("/blobs"){continue}
        let path=tree.join(&row.name);
        let parent=path.parent().ok_or_else(||VaultError("Invalid archive path.".into()))?;
        v::ensure_dir(parent,true)?;
        let mut file=OpenOptions::new().write(true).create_new(true).open(&path)?;
        let bytes=source.read(row,v::MAX_FILE)?;
        file.write_all(&bytes)?;
        let time:std::time::SystemTime=v::ts(&row.modified_at)?.into();
        file.set_times(fs::FileTimes::new().set_modified(time))?;file.sync_all()?;
        // The strict manifest has already proved exactly 0 and 1, in
        // their required order. Synthesize only this freely derived count.
        if to_four&&row.name.ends_with("/manifest"){
            let mut count=OpenOptions::new().write(true).create_new(true).open(parent.join("blobs"))?;
            count.write_all(&2u32.to_le_bytes())?;count.set_times(fs::FileTimes::new().set_modified(time))?;count.sync_all()?;
        }
    }
    let converted=if to_four{v::local_manifest(&tree)?}else{v::local_manifest_three(&tree)?};
    let converted_shape=validate_native_view_mode(&FileView{root:&tree,rows:&converted,staged:false},!to_four)?;
    let common=|r:&[Row]|->BTreeMap<String,(u64,String)>{
        r.iter().filter(|x|!x.name.ends_with("/blobs")).map(|x|(x.name.clone(),(x.bytes,x.sha256.clone()))).collect()
    };
    if shape!=converted_shape||common(&rows)!=common(&converted)||converted.len()==rows.len(){
        return v::fail("Normalization changed game data or profile identity.")
    }
    source.verify_layout(three)?;
    let mut result=if to_four{
        let (tmp,m)=v::built_archive(&tree,&destination,"runner-normalized",None)?;
        let check=v::archive(tmp.path(),Some(&m.id),true,None)?;
        if m.files!=check.files||common(&converted)!=common(&m.files){return v::fail("Converted ZIP failed verification.")}
        let path=destination.join(format!("{}.zip",m.id));v::publish_tmp(tmp,&path,false)?;v::durable_dir(&destination)?;
        let mut r=v::snapshot_info(&m);r["archivePath"]=json!(path);r["preservationOnly"]=json!(false);r
    }else{
        let endpoint=RunnerEndpoint{runner_id:"archive-normalized-legacy".into(),save_root:tree.clone(),title_image:None};
        preserve_three(&endpoint,&tree,&destination,&mut ||Ok(()))?
    };
    result["converted"]=json!(true);result["sourceLayout"]=json!(if three{"three"}else{"four"});
    result["targetLayout"]=json!(if to_four{"four"}else{"three"});
    result["gameBytesUnchanged"]=json!(true);result["actualGameLoadVerified"]=json!(false);
    result["profileIdentityUnchanged"]=json!(true);result["titleAuthenticationRequired"]=json!(true);
    Ok(result)
}

// Automatic recovery from independently stored launcher/Vault ZIPs. A file's
// creation time is not the game progress date; read the actual SARC header.
// Only native 3/4-member layouts are recognized. No profile rebinding.
const RECOVERY_MAX_BYTES:u64=32*1024*1024;
const RECOVERY_MAX_FILES:usize=256;
const RECOVERY_MAX_CANDIDATES:usize=24;
struct RecoveryArchive{
    _work:tempfile::TempDir,tree:PathBuf,rows:Vec<Row>,original_sha:String,
    source_layout:&'static str,converted:bool,latest_story:DateTime<Utc>,revision:u32,
}
fn read_launcher_backup(path:&Path,stage:&Path)->VaultResult<(Vec<Row>,bool)>{
    use std::{fs,fs::OpenOptions};
    let (mut f,stamp)=v::open_regular(path,v::MAX_ARCHIVE,None)?;
    let mut members=v::launcher_zip_preflight(&mut f)?;
    if members.len()>RECOVERY_MAX_FILES{return v::fail("Too many launcher backup members.")}
    let names:Vec<_>=members.keys().map(|x|x.strip_prefix("saves/").expect("checked prefix").to_string()).collect();
    let four=v::validate_set(names.iter().map(String::as_str)).ok().flatten()==Some(Family::Native);
    let three=!four&&v::validate_three_set(names.iter().map(String::as_str)).ok().flatten()==Some(Family::Native);
    if !four&&!three{return v::fail("Launcher backup is not a complete native save tree.")}
    let created=v::utc_time(fs::metadata(path)?.modified()?);
    let volume: u64=members.values().sum();if volume>RECOVERY_MAX_BYTES{return v::fail("Launcher backup exceeds recovery inspection limit.")}
    let mut zip=zip::ZipArchive::new(f)?;if zip.len()!=members.len(){return v::fail("Launcher ZIP directory mismatch.")}
    let mut rows=Vec::new();
    for (i,name) in names.into_iter().enumerate(){
        let key=format!("saves/{name}");let size=members.remove(&key).ok_or_else(||VaultError("Unknown launcher member.".into()))?;
        let mut entry=zip.by_name(&key)?;
        if entry.is_dir()||entry.name()!=key||entry.size()!=size{return v::fail("Unexpected launcher backup member.")}
        let mut sink=OpenOptions::new().write(true).create_new(true).open(stage.join(i.to_string()))?;
        let(n,digest)=v::stream(&mut entry,Some(&mut sink),size)?;
        if n!=size{return v::fail("Truncated launcher backup member.")}
        sink.sync_all()?;
        rows.push(Row{name,bytes:n,modified_at:created.clone(),sha256:digest});
    }
    let f=zip.into_inner();v::finish_regular(path,&f,&stamp,v::MAX_ARCHIVE)?;
    validate_native_view_mode(&FileView{root:stage,rows:&rows,staged:true},three)?;
    Ok((rows,three))
}
fn latest_story_rows(rows:&[Row])->Vec<&Row>{
    let mut groups=BTreeMap::<String,(u32,&Row)>::new();
    for row in rows.iter().filter(|r|r.name.split('/').nth(2).is_some_and(|v|v.starts_with("SARC"))&&r.name.ends_with("/0")){
        let p:Vec<_>=row.name.split('/').collect();
        if let Some(rev)=p[3].strip_prefix('v').and_then(|v|v.parse::<u32>().ok()){
            let key=p[..3].join("/").to_lowercase();
            if groups.get(&key).is_none_or(|(old,_)|rev>*old){groups.insert(key,(rev,row));}
        }
    }
    groups.into_values().map(|(_,r)|r).collect()
}
fn recovery_story(view:&FileView)->VaultResult<(DateTime<Utc>,u32)>{
    let mut newest=None;
    for r in latest_story_rows(view.rows){
        let b=view.read(r,v::MAX_FILE)?;
        let time=long(&b,0x20).and_then(|n|i64::try_from(n).ok()).and_then(|n|DateTime::from_timestamp(n,0))
            .ok_or_else(||VaultError("Missing authenticated-layout story date.".into()))?;
        let rev=r.name.split('/').nth(3).and_then(|v|v.strip_prefix('v')).and_then(|v|v.parse::<u32>().ok()).ok_or_else(||VaultError("Invalid story revision.".into()))?;
        let candidate=(time,rev);
        if newest.is_none_or(|old|candidate>old){newest=Some(candidate)}
    }
    newest.ok_or_else(||VaultError("No complete story save in backup.".into()))
}
pub(crate) fn archive_story_info(path:&Path,rows:&[Row])->VaultResult<Option<(String,u32)>>{
    if v::validate_set(rows.iter().map(|r|r.name.as_str()))?!=Some(Family::Native){return Ok(None)}
    let (f,stamp)=v::open_regular(path,v::MAX_ARCHIVE,None)?;
    let mut zip=zip::ZipArchive::new(f)?;
    let mut latest=None;
    let selected=latest_story_rows(rows);
    if selected.len()>64{return Ok(None)}
    for row in selected{
        let prefix=row.name.strip_suffix("/0").expect("story path");
        let Some(menu)=rows.iter().find(|r|r.name==format!("{prefix}/1"))else{return Ok(None)};
        let mut get=|r:&Row,limit:u64|->VaultResult<Vec<u8>>{
            if r.bytes>limit{return v::fail("Story member too large.")}
            let mut f=zip.by_name(&format!("data/{}",r.name))?;
            if f.size()!=r.bytes{return v::fail("Story member changed.")}
            let mut b=vec![];(&mut f).take(limit+1).read_to_end(&mut b)?;
            if b.len() as u64!=r.bytes||v::hex(&Sha256::digest(&b))!=r.sha256{return v::fail("Story member checksum mismatch.")}
            Ok(b)
        };
        let data=get(row,v::MAX_FILE)?;let header=get(menu,MENU_SIZE as u64)?;
        if !sarc_pair_ok(&data,&header){return Ok(None)}
        let date=long(&data,0x20).and_then(|n|i64::try_from(n).ok()).and_then(|n|DateTime::from_timestamp(n,0));
        let rev=row.name.split('/').nth(3).and_then(|v|v.strip_prefix('v')).and_then(|v|v.parse::<u32>().ok());
        if let (Some(t),Some(rev))=(date,rev){if latest.is_none_or(|prev|(t,rev)>prev){latest=Some((t,rev))}}
    }
    let f=zip.into_inner();v::finish_regular(path,&f,&stamp,v::MAX_ARCHIVE)?;
    Ok(latest.map(|(t,r)|(t.to_rfc3339_opts(chrono::SecondsFormat::Secs,true),r)))
}
fn prepare_recovery(origin:&Path)->VaultResult<RecoveryArchive>{
    use std::{fs,fs::OpenOptions,io::Write};
    let origin=v::local_path(origin)?;
    if origin.extension().and_then(|s|s.to_str()).is_none_or(|s|!s.eq_ignore_ascii_case("zip")){
        return v::fail("Choose a supported ZIP save backup.")
    }
    let sha=v::digest(&origin,v::MAX_ARCHIVE,None)?;
    let work=tempfile::Builder::new().prefix("vicevault-recovery-").tempdir()?;
    let standard=work.path().join("standard");let legacy=work.path().join("legacy");let raw=work.path().join("launcher");
    for d in [&standard,&legacy,&raw]{v::ensure_dir(d,true)?}
    let (rows,root,three,layout)=if let Ok(m)=v::archive(&origin,None,true,Some(&standard)){
        (m.files,&standard,false,"vault-four")
    }else if let Ok(rows)=read_preserved_archive(&origin,&legacy){
        (rows,&legacy,true,"vault-three")
    }else{
        let (r,t)=read_launcher_backup(&origin,&raw)?;
        (r,&raw,t,if t{"launcher-three"}else{"launcher-four"})
    };
    if rows.len()>RECOVERY_MAX_FILES||rows.iter().map(|r|r.bytes).sum::<u64>()>RECOVERY_MAX_BYTES{
        return v::fail("Recovery archive exceeds inspection limits.")
    }
    let source=FileView{root,rows:&rows,staged:true};
    let shape=validate_native_view_mode(&source,three)?;
    let (latest_story,revision)=recovery_story(&source)?;
    let tree=work.path().join("saves");v::ensure_dir(&tree,true)?;
    for row in &rows{
        let location=tree.join(&row.name);let parent=location.parent().ok_or_else(||VaultError("Invalid recovery member path.".into()))?;
        v::ensure_dir(parent,true)?;
        let mut file=OpenOptions::new().write(true).create_new(true).open(&location)?;
        file.write_all(&source.read(row,v::MAX_FILE)?)?;
        // Raw launcher ZIP member dates may be clock/display dependent.
        // Preserve the verified SARC date as the recovered snapshot timestamp.
        let time:std::time::SystemTime=latest_story.into();
        file.set_times(fs::FileTimes::new().set_modified(time))?;file.sync_all()?;
        if three&&row.name.ends_with("/manifest"){
            let mut count=OpenOptions::new().write(true).create_new(true).open(parent.join("blobs"))?;
            count.write_all(&2u32.to_le_bytes())?;count.set_times(fs::FileTimes::new().set_modified(time))?;count.sync_all()?;
        }
    }
    let recovered=v::local_manifest(&tree)?;
    let verified=validate_native_view(&FileView{root:&tree,rows:&recovered,staged:false})?;
    if shape!=verified||rows.iter().any(|r|!recovered.iter().any(|x|x.name==r.name&&x.sha256==r.sha256&&x.bytes==r.bytes))
        ||v::digest(&origin,v::MAX_ARCHIVE,None)?!=sha{
        return v::fail("Backup changed or recovery normalization altered game payload.")
    }
    Ok(RecoveryArchive{_work:work,tree,rows:recovered,original_sha:sha,source_layout:layout,converted:three,latest_story,revision})
}
/// A legacy cloud object remains byte-for-byte unchanged. Only the private
/// downloaded copy is normalized for the normal guarded restore pipeline.
pub(crate) fn normalize_cloud_backup(origin:&Path,work:&Path)->VaultResult<(PathBuf,v::Manifest)>{
    let source=prepare_recovery(origin)?;
    if source.source_layout=="vault-four"{return v::fail("A standard Vault archive must pass its original validation.")}
    let (tmp,m)=v::built_archive(&source.tree,work,"runner-normalized",None)?;
    if v::archive(tmp.path(),Some(&m.id),true,None)?.files!=m.files{return v::fail("Normalized cloud archive failed verification.")}
    let path=work.join(format!("normalized-cloud-{}.zip",uuid::Uuid::new_v4().simple()));
    v::publish_tmp(tmp,&path,false)?;
    Ok((path,m))
}
fn recovery_choice(r:&RecoveryArchive,path:&Path)->Value{
    json!({"path":path,"sourceLayout":r.source_layout,"converted":r.converted,
      "latestSaveAt":r.latest_story.to_rfc3339_opts(chrono::SecondsFormat::Secs,true),
      "revision":r.revision,"files":r.rows.len(),"bytes":r.rows.iter().map(|r|r.bytes).sum::<u64>(),
      "sourceHash":r.original_sha,"actualGameLoadVerified":false})
}
fn launcher_backup_name(s:&str)->bool{
    let Some(t)=s.strip_prefix("backup-").and_then(|s|s.strip_suffix(".zip")) else{return false};
    // SaveBackupStore adds "-2", "-3", ... if two saves land in one UTC second.
    let (stamp,suffix)=match t.get(..15){Some(stamp)=>(stamp,&t[15..]),None=>return false};
    let counter=suffix.is_empty()||suffix.strip_prefix('-').is_some_and(|n|
        !n.starts_with('0')&&n.bytes().all(|c|c.is_ascii_digit())&&n.parse::<i32>().is_ok_and(|v|v>=2));
    counter&&stamp.as_bytes()[8]==b'-'&&stamp.bytes().enumerate().all(|(i,b)|i==8||b.is_ascii_digit())
}
pub(crate) fn recovery_list_at(bases:&[PathBuf])->VaultResult<Value>{
    use std::fs;
    let mut paths=Vec::new();
    for base in bases.iter().take(2){
        let dir=base.join("AmericasLauncher/save-backups");
        if !dir.exists(){continue}
        if crate::stats::ordinary(&dir,true).is_err(){continue}
        let mut count=0;
        for entry in fs::read_dir(&dir)?{
            count+=1;if count>512{break}
            let entry=entry?;let path=entry.path();
            if path.file_name().and_then(|n|n.to_str()).is_some_and(launcher_backup_name)&&crate::stats::ordinary(&path,false).is_ok(){
                paths.push(path)
            }
        }
    }
    paths.sort_by(|a,b|b.file_name().cmp(&a.file_name()));paths.truncate(RECOVERY_MAX_CANDIDATES);
    let mut rows=Vec::new();let mut rejected=0;
    for path in paths{
        match prepare_recovery(&path){
            Ok(r)=>rows.push(recovery_choice(&r,&path)),
            Err(_)=>rejected+=1
        }
    }
    rows.sort_by(|a,b|b["latestSaveAt"].as_str().cmp(&a["latestSaveAt"].as_str()).then(b["revision"].as_u64().cmp(&a["revision"].as_u64())));
    Ok(json!({"backups":rows,"unavailable":rejected,"autoDetected":true}))
}
pub(crate) fn recovery_list()->VaultResult<Value>{recovery_list_at(&crate::stats::local_bases())}
fn recovery_fingerprint(source:&RecoveryArchive,destination:&RunnerEndpoint,local:&[Row])->String{
    v::hex(&Sha256::digest(serde_json::to_vec(&(&source.original_sha,&destination.runner_id,&destination.save_root,&destination.title_image,v::optional_hash(local))).expect("serialize recovery fingerprint")))
}
fn verify_recovery(source:&RecoveryArchive,destination:&RunnerEndpoint,local:&[Row])->VaultResult<()> {
    recheck_endpoint(destination)?;
    let src=FileView{root:&source.tree,rows:&source.rows,staged:false};
    let dst=FileView{root:&destination.save_root,rows:local,staged:false};
    verify_restore_views(&src,&dst)?;
    match verified_payloads_in(destination,destination,&src,&dst)?{
        AuthProof::Verified=>recheck_endpoint(destination),
        AuthProof::UnknownBuild=>v::fail("The current runner's title build is not supported."),
        AuthProof::AuthenticationFailed=>v::fail("Save payload is not authenticated for the current runner.")
    }
}
pub(crate) fn recovery_preflight(origin:&Path,destination:&RunnerEndpoint)->VaultResult<Value>{
    let source=prepare_recovery(origin)?;
    let local=v::local_manifest(&destination.save_root)?;
    let mut result=recovery_choice(&source,origin);
    match verify_recovery(&source,destination,&local){
        Ok(())=>{result["canRestore"]=json!(true);result["fingerprint"]=json!(recovery_fingerprint(&source,destination,&local));}
        Err(e)=>{result["canRestore"]=json!(false);result["reason"]=json!(e.0);}
    }
    Ok(result)
}
pub(crate) fn recovery_restore(origin:&Path,destination:&RunnerEndpoint,safety:&Path,expected:&str,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
    guard()?;
    let source=prepare_recovery(origin)?;
    let root=v::local_path(&destination.save_root)?;
    let safety=v::local_path(safety)?;v::scope(&safety,"recovery")?;v::distinct(&root,&safety)?;
    let _operation=v::operation(&[&root,&safety])?;
    let local=v::local_manifest(&root)?;
    if recovery_fingerprint(&source,destination,&local)!=expected{return v::fail("Backup or destination changed. Check compatibility again.")}
    verify_recovery(&source,destination,&local)?;
    guard()?;
    let (tmp,m)=v::built_archive(&source.tree,source._work.path(),if source.converted{"runner-normalized"}else{"manual"},None)?;
    let e=SyncExpectation{local_hash:v::optional_hash(&local),cloud_hash:Some(v::content_hash(&m.files)),cloud_revision:None};
    let mut boundary=|_first:bool|guard();
    let result=v::restore_archive_guard_each(&root,&safety,tmp.path(),None,Some(&e),true,&mut boundary)?;
    let now=v::local_manifest(&root)?;
    if !source.rows.iter().all(|r|now.iter().any(|x|x.name.eq_ignore_ascii_case(&r.name)&&x.sha256==r.sha256&&x.bytes==r.bytes)){
        return v::fail("Recovery returned but restored members could not be verified. Keep the safety snapshot.")
    }
    let mut value=recovery_choice(&source,origin);value["action"]=json!("recovered");value["verifiedMembers"]=json!(true);
    value["changedFiles"]=result["changedFiles"].clone();value["safetySnapshot"]=result.get("previousId").cloned().unwrap_or(Value::Null);
    value["extraFilesPreserved"]=json!(now.len().saturating_sub(source.rows.len()));value["cloudUnchanged"]=json!(true);
    Ok(value)
}
fn inspect_with(source:&RunnerEndpoint,destination:&RunnerEndpoint,proof:&VerifyProof)->VaultResult<Inspection>{
    let s=v::local_path(&source.save_root)?;
    let d=v::local_path(&destination.save_root)?;
    v::scope(&s,"source save")?;v::scope(&d,"destination save")?;
    v::ensure_dir(&s,false)?;
    // Only the independently discovered dedicated existing root named saves
    // can be a cross-runner target. Never create an arbitrary missing profile.
    if !s.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("saves"))
        || !d.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("saves")) {
        return v::fail("Migration requires independently discovered native saves folders.")
    }
    let source_rows=match v::local_manifest(&s) {
        Ok(r)=>r,
        Err(e)=>{
            if let Ok(rows)=three_rows(source,&s){
                let mut value=block("unknown","source_preservation_only","The verified three-file native tree can be preserved byte-for-byte in a local ZIP. This raw archive is not a normal restore; convert a separate copy to the verified four-member archive format first.",true,&rows,&[]);
                value["preservationOnly"]=json!(true);
                return Ok(Inspection{source:s,destination:d,source_rows:rows,destination_rows:vec![],value})
            }
            return Ok(Inspection{value:block("unknown","source_layout",&format!("Source cannot be archived under the current save layout: {}",e.0),false,&[],&[]),

            source:s,destination:d,source_rows:vec![],destination_rows:vec![]})}
    };
    let backup=!source_rows.is_empty();
    let mut result=Inspection{source:s,destination:d,source_rows,destination_rows:vec![],value:Value::Null};
    let rejected=|r:&Inspection,state,code,reason|block(state,code,reason,backup,&r.source_rows,&r.destination_rows);
    if !backup {
        result.value=rejected(&result,"unknown","source_empty","No supported local source progress. Save the game first.");
        return Ok(result)
    }
    if source.runner_id.trim().is_empty()||destination.runner_id.trim().is_empty() {
        result.value=rejected(&result,"unknown","runner_unknown","Runner identity is not independently verified.");
        return Ok(result)
    }
    if let Err(e)=v::ensure_dir(&result.destination,false).and_then(|_|v::distinct(&result.source,&result.destination)) {
        result.value=rejected(&result,"incompatible","destination_root",&e.0);
        return Ok(result)
    }
    result.destination_rows=match v::local_manifest(&result.destination){
        Ok(r)=>r,Err(e)=>{
            result.value=rejected(&result,"unknown","destination_layout",&format!("Destination is unsupported or incomplete: {}",e.0));
            return Ok(result)
        }
    };
    if result.destination_rows.is_empty() {
        result.value=rejected(&result,"unknown","destination_profile_unverified","Destination profile/storage identity is not established. Initialize the runner and save once; its exact profile identity must match. No storage is copied.");
        return Ok(result)
    }
    let a=match validate_native(&result.source,&result.source_rows) {Ok(v)=>v,Err(e)=>{
        result.value=rejected(&result,"unknown","source_format",&e.0);return Ok(result)
    }};
    let b=match validate_native(&result.destination,&result.destination_rows){Ok(v)=>v,Err(e)=>{
        result.value=rejected(&result,"unknown","destination_format",&e.0);return Ok(result)
    }};
    if a.profiles!=b.profiles {
        result.value=rejected(&result,"incompatible","profile_mismatch","Profile/game identities differ. The app will not rebind identities or copy runner storage.");
        return Ok(result)
    }
    // A lower source revision in any existing destination group is unsafe.
    if v::newer_local(&result.destination_rows,&result.source_rows)? {
        result.value=rejected(&result,"incompatible","newer_destination","The destination has a newer overlapping container revision. Keep both backups and choose a matching/newer source; no versions are deleted.");
        return Ok(result)
    }
    match proof(source,destination,&result.source_rows,&result.destination_rows) {
        Ok(AuthProof::Verified)=>(),
        Ok(AuthProof::UnknownBuild)|Err(_)=>{
            result.value=rejected(&result,"unknown","build_unverified","Both installed title images must independently match the supported game build; or their paths changed. A runner name or vN folder number is not game-version evidence.");
            return Ok(result)
        }
        Ok(AuthProof::AuthenticationFailed)=>{
            result.value=rejected(&result,"unknown","payload_unverified","Every SARC story slot must authenticate and parse under the supported local title image. At least one payload or the authentication budget is unsupported; backup only.");
            return Ok(result)
        }
    }
    let fingerprint=v::hex(&Sha256::digest(serde_json::to_vec(&json!({
        "sourceId":source.runner_id,"destinationId":destination.runner_id,
        "sourcePath":result.source,"destinationPath":result.destination,
        "sourceRootIdentity":v::directory_identity(&result.source)?,
        "destinationRootIdentity":v::directory_identity(&result.destination)?,
        "sourceTitle":source.title_image,"destinationTitle":destination.title_image,
        "build":BUILD_HASH,"sourceHash":v::content_hash(&result.source_rows),"destinationHash":v::content_hash(&result.destination_rows)
    }))?));
    let same=v::content_hash(&result.source_rows)==v::content_hash(&result.destination_rows);
    result.value=json!({
        "state":"compatible","code":if same{"already_equal"}else{"structural_match"},
        "reason":"Exact profile identity, native four-file layout and every story slot are authenticated under the supported local title image. Actual game loading and historical save version are not established; no conversion or storage copy.",
        "canTransfer":true,"canBackup":true,"fingerprint":fingerprint,
        "source":v::summary(&result.source_rows,None),"destination":v::summary(&result.destination_rows,None),
        "build":GAME_BUILD,"format":"ASAV v2 / native 4-file XGameSave",
        "structuralCheck":true,"payloadAuthenticated":true,"actualGameLoadVerified":false,"historicalBuildVerified":false,
        "sourceSlots":a.slots.len(),"destinationSlots":b.slots.len(),
        "unchanged":same
    });
    Ok(result)
}
pub fn preflight(source:&RunnerEndpoint,destination:&RunnerEndpoint)->VaultResult<Value>{
    Ok(inspect_with(source,destination,&verified_payloads)?.value)
}
fn checked_safety(safety:&Path,roots:&[&Path])->VaultResult<PathBuf>{
    let p=v::local_path(safety)?;v::scope(&p,"migration backup")?;
    for root in roots{v::distinct(root,&p)?;}
    Ok(p)
}
/// Read-only source backup except for the normal local safety archive. Never
/// modifies source or writes runner storage.
pub fn backup_source(source:&RunnerEndpoint,safety:&Path,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
    let root=v::local_path(&source.save_root)?;
    v::scope(&root,"source save")?;v::ensure_dir(&root,false)?;
    let dir=checked_safety(safety,&[&root])?;
    let _operation=v::operation(&[&root,&dir])?;
    guard()?;
    v::ensure_dir(&dir,true)?;v::distinct(&root,&dir)?;
    if v::local_manifest(&root).is_err(){return preserve_three(source,&root,&dir,guard)} let (m,unchanged)=v::backup_locked(&root,&dir,"manual",None)?;
    let mut result=v::snapshot_info(&m);
    result["unchanged"]=json!(unchanged);
    result["archivePath"]=json!(dir.join(format!("{}.zip",m.id)));
    Ok(result)
}
fn transfer_with(source:&RunnerEndpoint,destination:&RunnerEndpoint,safety:&Path,expected:&str,confirm:bool,
    guard:&mut dyn FnMut()->VaultResult<()>,proof:&VerifyProof)->VaultResult<Value>
{
    if !confirm||!v::valid_hash(expected){return v::fail("Confirm a freshly checked runner transfer.")}
    let root=v::local_path(&source.save_root)?;
    let target=v::local_path(&destination.save_root)?;
    v::ensure_dir(&root,false)?;v::ensure_dir(&target,false)?;v::distinct(&root,&target)?;
    let dir=checked_safety(safety,&[&root,&target])?;
    let _operation=v::operation(&[&root,&target,&dir])?;
    guard()?;
    let current=inspect_with(source,destination,proof)?;
    if current.value["canTransfer"]!=true || current.value["fingerprint"].as_str()!=Some(expected){
        return v::fail("Runner compatibility or save contents changed since preview. Check again.")
    }
    if current.value["unchanged"]==true {
        return Ok(json!({"action":"unchanged","changedFiles":0,"unchanged":true,"sourceUnmodified":true,"actualGameLoadVerified":false}))
    }
    // The source is captured as a verified, durable safety archive before any
    // destination mutation. The existing restore transaction then makes a
    // separate pre-restore snapshot of the destination; unrelated slots remain.
    v::ensure_dir(&dir,true)?;v::distinct(&root,&dir)?;v::distinct(&target,&dir)?;
    let (m,_)=v::backup_locked(&root,&dir,"manual",None)?;
    if Some(v::content_hash(&m.files))!=v::optional_hash(&current.source_rows){
        return v::fail("Source changed during backup; original progress is untouched.")
    }
    let archive_path=dir.join(format!("{}.zip",m.id));
    let expectation=SyncExpectation{local_hash:v::optional_hash(&current.destination_rows),
        cloud_hash:Some(v::content_hash(&m.files)),cloud_revision:None};
    // Re-check actual runner closure, root identity, builds and both contents
    // at the existing atomic-file restore transaction's installation boundary.
    let mut boundary=|first:bool|{
        guard()?;
        if !first{return Ok(())} let now=inspect_with(source,destination,proof)?;
        if now.value["canTransfer"]!=true || now.value["fingerprint"].as_str()!=Some(expected){
            return v::fail("Compatibility changed before installation. Original progress is untouched.")
        }
        guard()
    };
    let restored=v::restore_archive_guard_each(&target,&dir,&archive_path,Some(&m.id),Some(&expectation),false,&mut boundary)?;
    Ok(json!({
        "action":if restored["unchanged"]==true{"unchanged"}else{"transferred"},
        "changedFiles":restored["changedFiles"],"unchanged":restored["unchanged"],
        "sourceBackupId":m.id,"sourceArchivePath":archive_path,
        "destinationBackupId":restored.get("previousId").cloned().unwrap_or(Value::Null),
        "sourceUnmodified":true,"actualGameLoadVerified":false
    }))
}
pub fn transfer(source:&RunnerEndpoint,destination:&RunnerEndpoint,safety:&Path,expected:&str,confirm:bool,
    guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
    transfer_with(source,destination,safety,expected,confirm,guard,&verified_payloads)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    const P:&str="1234567890abcdef/11111111-2222-4333-8444-555555555555";
    const P2:&str="abcdef1234567890/11111111-2222-4333-8444-555555555555";
    fn fake_build(_: &RunnerEndpoint,_:&RunnerEndpoint,_:&[Row],_:&[Row])->VaultResult<AuthProof> {Ok(AuthProof::Verified)}
    fn endpoint(base:&Path,name:&str)->RunnerEndpoint {
        let save_root=base.join(name).join("saves");
        fs::create_dir_all(&save_root).unwrap();
        RunnerEndpoint{runner_id:name.into(),save_root,title_image:None}
    }
    fn put32(b:&mut [u8],off:usize,x:u32){b[off..off+4].copy_from_slice(&x.to_le_bytes())}
    fn put64(b:&mut [u8],off:usize,x:u64){b[off..off+8].copy_from_slice(&x.to_le_bytes())}
    fn checksum(b:&[u8])->u32{
        let mut h=0x4bf672edu32;
        for &v in b{h=h.wrapping_add(i32::from(v as i8)as u32);h=h.wrapping_add(h<<10);h^=h>>6}
        h=h.wrapping_add(h<<3);h^=h>>11;h.wrapping_add(h<<15)
    }
    fn paired(fill:u8)->(Vec<u8>,Vec<u8>){
        let size=HEADER_SIZE+16+32;
        let mut a=vec![0u8;size];
        a[..4].copy_from_slice(b"ASAV");
        for (off,x) in [(4,2),(8,1),(12,3),(20,HEADER_SIZE as u32),(24,(HEADER_SIZE+10)as u32),(28,(HEADER_SIZE+32)as u32)]{put32(&mut a,off,x)}
        put64(&mut a,0x168,size as u64);
        put64(&mut a,0x20,1_735_689_600);
        a[0x28..0x2a].copy_from_slice(&(b'T' as u16).to_le_bytes());
        a[HEADER_SIZE..].fill(fill);
        let checksum=checksum(&a[..HEADER_SIZE]);put32(&mut a,0x160,checksum);
        let mut m=vec![0u8;MENU_SIZE];put32(&mut m,0,6);put32(&mut m,4,size as u32);put64(&mut m,16,1_735_689_600);
        put32(&mut m,28,(HEADER_SIZE+10)as u32);put32(&mut m,32,(HEADER_SIZE+32)as u32);
        m[36..292].copy_from_slice(&a[0x28..0x128]);
        (a,m)
    }
    fn slot(e:&RunnerEndpoint,profile:&str,name:&str,revision:u32,fill:u8)->PathBuf{
        let path=e.save_root.join(profile).join(format!("{name}~{:016x}",fnv1a64(name))).join(format!("v{revision}"));
        fs::create_dir_all(&path).unwrap();
        let (a,b)=paired(fill);fs::write(path.join("0"),a).unwrap();fs::write(path.join("1"),b).unwrap();
        fs::write(path.join("blobs"),2u32.to_le_bytes()).unwrap();
        let mut m=vec![];for s in [name,name,"Save Game Data","Save Game Header"]{m.extend((s.len()as u32).to_le_bytes());m.extend(s.as_bytes())}
        fs::write(path.join("manifest"),m).unwrap();
        path
    }
    fn setup()->(tempfile::TempDir,RunnerEndpoint,RunnerEndpoint,PathBuf){
        let t=tempfile::tempdir().unwrap();
        let s=endpoint(t.path(),"vodka");let d=endpoint(t.path(),"larp");
        let safety=t.path().join("migration-backups");
        (t,s,d,safety)
    }
    fn check(a:&RunnerEndpoint,b:&RunnerEndpoint)->Value{inspect_with(a,b,&fake_build).unwrap().value}

    fn raw_launcher_zip(path:&Path,root:&Path,three:bool){
        use std::io::Write;
        let rows=if three{v::local_manifest_three(root).unwrap()}else{v::local_manifest(root).unwrap()};
        let mut z=zip::ZipWriter::new(fs::File::create(path).unwrap());
        let opts=zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for row in rows{
            z.start_file(format!("saves/{}",row.name),opts).unwrap();
            z.write_all(&fs::read(root.join(row.name)).unwrap()).unwrap();
        }
        z.finish().unwrap();
    }
    #[test]fn auto_recovery_finds_latest_story_not_latest_zip_and_normalizes_three(){
        let t=tempfile::tempdir().unwrap();
        let base=t.path().join("local-appdata");
        let backups=base.join("AmericasLauncher/save-backups");fs::create_dir_all(&backups).unwrap();
        let old=endpoint(t.path(),"old-source");let new=endpoint(t.path(),"new-source");
        let older=slot(&old,P,"SARC0015",1,3);let newer=slot(&new,P,"SARC0015",336,7);
        let mut data=fs::read(newer.join("0")).unwrap();let mut header=fs::read(newer.join("1")).unwrap();
        put64(&mut data,0x20,1_735_776_000);put32(&mut data,0x160,0);let sum=checksum(&data[..HEADER_SIZE]);put32(&mut data,0x160,sum);
        put64(&mut header,16,1_735_776_000);fs::write(newer.join("0"),&data).unwrap();fs::write(newer.join("1"),&header).unwrap();
        let oldzip=backups.join("backup-20261227-065332.zip");let newzip=backups.join("backup-20261226-140438-2.zip");
        raw_launcher_zip(&oldzip,&old.save_root,false);
        fs::remove_file(newer.join("blobs")).unwrap();raw_launcher_zip(&newzip,&new.save_root,true);
        let hash=v::digest(&newzip,v::MAX_ARCHIVE,None).unwrap();
        let list=recovery_list_at(&[base]).unwrap();let choices=list["backups"].as_array().unwrap();
        assert_eq!(choices.len(),2);assert_eq!(choices[0]["revision"],336);assert_eq!(choices[0]["converted"],true);
        assert!(choices[0]["latestSaveAt"].as_str()>choices[1]["latestSaveAt"].as_str());
        let source=prepare_recovery(&newzip).unwrap();assert_eq!(source.rows.len(),4);assert_eq!(source.source_layout,"launcher-three");
        let count=source.rows.iter().find(|r|r.name.ends_with("/blobs")).unwrap();
        assert_eq!(fs::read(source.tree.join(&count.name)).unwrap(),2u32.to_le_bytes());
        let old_data=fs::read(older.join("0")).unwrap();assert_ne!(old_data,data);
        let story=source.rows.iter().find(|r|r.name.ends_with("/0")).unwrap();assert_eq!(fs::read(source.tree.join(&story.name)).unwrap(),data);
        assert_eq!(v::digest(&newzip,v::MAX_ARCHIVE,None).unwrap(),hash);
        let target=endpoint(t.path(),"unknown-target");fs::create_dir_all(target.save_root.join(P)).unwrap();
        assert_eq!(recovery_preflight(&newzip,&target).unwrap()["canRestore"],false);
    }
    #[test]fn recovery_recognizes_exact_americas_collision_suffix(){
        for n in ["backup-20261229-213400.zip","backup-20261229-213400-2.zip","backup-20261229-213400-10.zip"]{assert!(launcher_backup_name(n))}
        for n in ["backup-20261229-213400-1.zip","backup-20261229-213400-01.zip","backup-20261229-213400-.zip",
            "backup-20261229-213400-2.tmp","backup-20261229-213400-xyz.zip","backup-20261229-213400-99999999999.zip"]{assert!(!launcher_backup_name(n))}
    }
    #[test]fn raw_launcher_backup_with_arbitrary_path_is_rejected(){
        use std::io::Write;
        let t=tempfile::tempdir().unwrap();let path=t.path().join("bad.zip");
        let mut z=zip::ZipWriter::new(fs::File::create(&path).unwrap());
        let opts=zip::write::SimpleFileOptions::default();
        for n in ["saves/../../bad","saves/../../evil"]{z.start_file(n,opts).unwrap();z.write_all(b"bad").unwrap();}
        z.finish().unwrap();
        assert!(prepare_recovery(&path).is_err());
    }
    #[test]fn validates_pair_and_manifest_and_real_build_is_not_bypassed(){
        let (_t,s,d,_)=setup();let p=slot(&s,P,"SARC0015",2,4);slot(&d,P,"SARC0015",1,5);
        assert_eq!(check(&s,&d)["state"],"compatible");
        assert_eq!(preflight(&s,&d).unwrap()["code"],"build_unverified");
        let mut x=fs::read(p.join("manifest")).unwrap();x.push(0);fs::write(p.join("manifest"),x).unwrap();
        assert_eq!(check(&s,&d)["code"],"source_format");
    }
    #[test]fn corrupt_pair_and_missing_file_are_blocked(){
        let (_t,s,d,_)=setup();let p=slot(&s,P,"SARC0015",2,4);slot(&d,P,"SARC0015",1,5);
        let mut x=fs::read(p.join("1")).unwrap();x[16]^=1;fs::write(p.join("1"),x).unwrap();
        let value=check(&s,&d);assert_eq!(value["canTransfer"],false);assert_eq!(value["canBackup"],true);
        fs::remove_file(p.join("blobs")).unwrap();
        let value=check(&s,&d);assert_eq!(value["code"],"source_layout");assert_eq!(value["canBackup"],false);
    }
    #[test]fn empty_foreign_and_ambiguous_profiles_block_transfer(){
        let (_t,s,d,_)=setup();slot(&s,P,"SARC0015",2,4);
        assert_eq!(check(&s,&d)["code"],"destination_profile_unverified");
        slot(&d,P2,"SARC0015",1,5);
        assert_eq!(check(&s,&d)["code"],"profile_mismatch");
        slot(&s,P2,"SARC0001",2,4);
        assert_eq!(check(&s,&d)["code"],"source_format");
    }
    #[test]fn rollback_and_stale_preview_and_unrelated_slot_preserved(){
        let (_t,s,d,safety)=setup();let src=slot(&s,P,"SARC0015",2,4);let dest=slot(&d,P,"SARC0015",1,5);
        let other=slot(&d,P,"SARC0002",3,6);let before=fs::read(other.join("0")).unwrap();
        let source_before=v::local_manifest(&s.save_root).unwrap();let target_before=v::local_manifest(&d.save_root).unwrap();
        let proof=check(&s,&d)["fingerprint"].as_str().unwrap().to_string();
        let mut n=0;let mut restart=||{n+=1;if n>=6 {v::fail("Game restarted mid-transaction")}else{Ok(())}};
        assert!(transfer_with(&s,&d,&safety,&proof,true,&mut restart,&fake_build).is_err());assert!(n>=6);
        assert_eq!(v::local_manifest(&d.save_root).unwrap(),target_before);
        assert_eq!(v::local_manifest(&s.save_root).unwrap(),source_before);
        let stale=proof.clone();slot(&s,P,"SARC0015",2,9);
        let mut closed=||Ok(());
        assert!(transfer_with(&s,&d,&safety,&stale,true,&mut closed,&fake_build).is_err());
        let current=check(&s,&d)["fingerprint"].as_str().unwrap().to_string();
        let srcnow=v::local_manifest(&s.save_root).unwrap();
        let result=transfer_with(&s,&d,&safety,&current,true,&mut closed,&fake_build).unwrap();
        assert_eq!(result["action"],"transferred");assert!(result["destinationBackupId"].is_string());
        assert!(result["sourceBackupId"].is_string());
        assert_eq!(fs::read(other.join("0")).unwrap(),before);
        assert!(dest.exists());assert_eq!(v::local_manifest(&s.save_root).unwrap(),srcnow);
        assert_eq!(fs::read(d.save_root.join(src.strip_prefix(&s.save_root).unwrap()).join("0")).unwrap(),fs::read(src.join("0")).unwrap());
    }
    #[test]fn same_and_newer_and_overlapping_root(){
        let (_t,s,d,safety)=setup();slot(&s,P,"SARC0015",2,4);slot(&d,P,"SARC0015",2,4);
        let proof=check(&s,&d);
        assert_eq!(proof["code"],"already_equal");
        let mut guard=||Ok(());
        let result=transfer_with(&s,&d,&safety,proof["fingerprint"].as_str().unwrap(),true,&mut guard,&fake_build).unwrap();
        assert_eq!(result["action"],"unchanged");
        slot(&d,P,"SARC0015",3,4);
        assert_eq!(check(&s,&d)["code"],"newer_destination");
        let mut alias=d.clone();alias.save_root=s.save_root.clone();assert_eq!(check(&s,&alias)["code"],"destination_root");
    }
    #[test]fn staged_restore_checks_exact_archive_members_and_profile(){
        let (_t,s,d,safety)=setup();slot(&s,P,"SARC0015",2,4);slot(&d,P,"SARC0015",1,5);
        let mut guard=||Ok(());
        let snapshot=backup_source(&s,&safety,&mut guard).unwrap();
        let stage=tempfile::tempdir().unwrap();
        let archive=v::archive(Path::new(snapshot["archivePath"].as_str().unwrap()),snapshot["id"].as_str(),true,Some(stage.path())).unwrap();
        let local=v::local_manifest(&d.save_root).unwrap();
        let src=FileView{root:stage.path(),rows:&archive.files,staged:true};
        let dst=FileView{root:&d.save_root,rows:&local,staged:false};
        assert!(verify_restore_views(&src,&dst).is_ok());
        // Arbitrary local path cannot qualify as an independently detected
        // extended adapter, even when synthetic structural checks pass.
        assert!(verify_extended_restore_staged(&d.save_root,stage.path(),&archive.files,&local).is_err());
        let slot0=archive.files.iter().position(|r|r.name.ends_with("/0")).unwrap();
        let path=stage.path().join(slot0.to_string());
        let mut raw=fs::read(&path).unwrap();raw[HEADER_SIZE]^=1;fs::write(&path,raw).unwrap();
        assert!(verify_restore_views(&src,&dst).is_err());
        assert_eq!(v::local_manifest(&d.save_root).unwrap(),local);
    }
    #[test]fn staged_restore_accepts_initialized_matching_profile_without_story_slot(){
        let (_t,s,d,safety)=setup();slot(&s,P,"SARC0015",2,4);
        let snapshot=backup_source(&s,&safety,&mut ||Ok(())).unwrap();
        let stage=tempfile::tempdir().unwrap();
        let archive=v::archive(Path::new(snapshot["archivePath"].as_str().unwrap()),snapshot["id"].as_str(),true,Some(stage.path())).unwrap();
        fs::create_dir_all(d.save_root.join(P)).unwrap();
        let local=v::local_manifest(&d.save_root).unwrap();assert!(local.is_empty());
        let src=FileView{root:stage.path(),rows:&archive.files,staged:true};
        let dst=FileView{root:&d.save_root,rows:&local,staged:false};
        assert!(verify_restore_views(&src,&dst).is_ok());
        // Structural acceptance never authorizes an unknown executable.
        assert!(verify_extended_restore_staged(&d.save_root,stage.path(),&archive.files,&local).is_err());
        fs::create_dir_all(d.save_root.join(P2)).unwrap();
        assert!(verify_restore_views(&src,&dst).is_err());
    }
    #[test]fn continued_cloud_archive_retains_bytes_and_profile_gate(){
        let t=tempfile::tempdir().unwrap();
        let source=endpoint(t.path(),"vodka");
        let target=endpoint(t.path(),"vodka-continued");
        slot(&source,P,"SARC0015",2,4);slot(&target,P,"SARC0015",1,5);
        let original=v::local_manifest(&source.save_root).unwrap();
        let local=v::local_manifest(&target.save_root).unwrap();
        let cloud=t.path().join("mock-cloud");let mut guard=||Ok(());
        let published=backup_source(&source,&cloud,&mut guard).unwrap();
        let staged=tempfile::tempdir().unwrap();
        let archive=v::archive(Path::new(published["archivePath"].as_str().unwrap()),published["id"].as_str(),true,Some(staged.path())).unwrap();
        assert_eq!(archive.files,original);
        let incoming=FileView{root:staged.path(),rows:&archive.files,staged:true};
        let destination=FileView{root:&target.save_root,rows:&local,staged:false};
        assert!(verify_restore_views(&incoming,&destination).is_ok());
        // Unknown/unsupported actual title image never passes authentication.
        assert!(verify_extended_restore_staged(&target.save_root,staged.path(),&archive.files,&local).is_err());
        assert_eq!(preflight(&source,&target).unwrap()["code"],"build_unverified");
        let foreign=endpoint(t.path(),"vodka-continued-foreign");
        slot(&foreign,P2,"SARC0015",1,5);
        let rows=v::local_manifest(&foreign.save_root).unwrap();
        assert!(verify_restore_views(&incoming,&FileView{root:&foreign.save_root,rows:&rows,staged:false}).is_err());
        assert_eq!(v::local_manifest(&source.save_root).unwrap(),original);
        assert_eq!(v::local_manifest(&target.save_root).unwrap(),local);
    }
    pub(crate) fn make_normalized_fixture(base:&Path,fill:u8)->PathBuf{
        let source_root=base.join(format!("legacy{fill}"));
        let source=endpoint(&source_root,"victory-family");
        let p=slot(&source,P,"SARC0015",2,fill);
        fs::remove_file(p.join("blobs")).unwrap();
        let raw=backup_source(&source,&base.join("raw"),&mut ||Ok(())).unwrap();
        let archive=PathBuf::from(raw["archivePath"].as_str().unwrap());
        // Remove ONLY the disposable fixture, proving the ZIP alone suffices.
        fs::remove_dir_all(&source_root).unwrap();
        let result=convert_archive(&archive,&base.join("normalized"),true).unwrap();
        PathBuf::from(result["archivePath"].as_str().unwrap())
    }
    #[test]fn offline_zip_conversion_roundtrip_and_cloud_archive_is_self_contained(){
        let t=tempfile::tempdir().unwrap();
        let source=endpoint(t.path(),"darner-family");
        let p=slot(&source,P,"SARC0015",2,4);fs::remove_file(p.join("blobs")).unwrap();
        let before=v::local_manifest_three(&source.save_root).unwrap();
        let raw=backup_source(&source,&t.path().join("raw"),&mut ||Ok(())).unwrap();
        let input=PathBuf::from(raw["archivePath"].as_str().unwrap());let input_sha=v::digest(&input,v::MAX_ARCHIVE,None).unwrap();
        fs::remove_dir_all(&source.save_root).unwrap();assert!(!source.save_root.exists());
        let converted=convert_archive(&input,&t.path().join("normalized"),true).unwrap();
        assert_eq!(converted["gameBytesUnchanged"],true);assert_eq!(converted["profileIdentityUnchanged"],true);
        assert_eq!(converted["actualGameLoadVerified"],false);
        let four=PathBuf::from(converted["archivePath"].as_str().unwrap());
        let m=validate_normalized_zip(&four).unwrap();assert_eq!(m.files.len(),4);
        for row in &before{assert!(m.files.iter().any(|r|r.name==row.name&&r.sha256==row.sha256&&r.bytes==row.bytes));}
        let count=m.files.iter().find(|r|r.name.ends_with("/blobs")).unwrap();
        assert_eq!(count.sha256,v::hex(&Sha256::digest(2u32.to_le_bytes())));
        assert_eq!(v::digest(&input,v::MAX_ARCHIVE,None).unwrap(),input_sha);
        let cloud=t.path().join("mock-cloud");
        assert_eq!(v::publish_normalized_current(&cloud,&four,&mut ||Ok(())).unwrap()["action"],"pushed-archive");
        assert_eq!(v::publish_normalized_current(&cloud,&four,&mut ||Ok(())).unwrap()["action"],"unchanged");
        let cloud_zip=cloud.join(v::CURRENT_ARCHIVE);
        let cloud_sha=v::digest(&cloud_zip,v::MAX_ARCHIVE,None).unwrap();
        let other=make_normalized_fixture(t.path(),7);
        assert!(v::publish_normalized_current(&cloud,&other,&mut ||Ok(())).is_err());
        assert_eq!(v::digest(&cloud_zip,v::MAX_ARCHIVE,None).unwrap(),cloud_sha);
        // Original archive and source runner are now gone apart from this
        // cloud copy. The target checks use only its own initialized profile.
        fs::remove_file(input).unwrap();fs::remove_file(&four).unwrap();
        let stage=tempfile::tempdir().unwrap();let pulled=v::archive(&cloud_zip,None,true,Some(stage.path())).unwrap();
        let target=endpoint(t.path(),"vodka-continued");slot(&target,P,"SARC0015",1,5);
        let local=v::local_manifest(&target.save_root).unwrap();
        let view=FileView{root:stage.path(),rows:&pulled.files,staged:true};
        assert!(verify_restore_views(&view,&FileView{root:&target.save_root,rows:&local,staged:false}).is_ok());
        // No real title/game on this test PC: real install refuses, no changes.
        assert!(v::restore_archive(&target.save_root,&t.path().join("recovery"),&cloud_zip,None,None,None).is_err());
        assert_eq!(v::local_manifest(&target.save_root).unwrap(),local);
        let empty=endpoint(t.path(),"new-empty");
        let mut status=v::sync_status_rows(&[],Some(&pulled)).unwrap();
        v::validate_pull_status(&empty.save_root,&mut status,Some(&pulled));
        assert_eq!(status["canPull"],false);assert!(status["reason"].as_str().unwrap().contains("Initialize"));
        // 4 -> 3 derives nothing and discards only the proven count file.
        let legacy=convert_archive(&cloud_zip,&t.path().join("legacy-export"),false).unwrap();
        assert_eq!(legacy["preservationOnly"],true);
        let path=Path::new(legacy["archivePath"].as_str().unwrap());
        let legacy_stage=tempfile::tempdir().unwrap();
        let restored=read_preserved_archive(path,legacy_stage.path()).unwrap();
        assert_eq!(restored.len(),before.len());for row in before{assert!(restored.iter().any(|r|r.name==row.name&&r.sha256==row.sha256&&r.bytes==row.bytes))}
        assert!(v::archive(path,None,true,None).is_err());
        assert!(convert_archive(&cloud_zip,&t.path().join("same-layout"),true).is_err());
        assert_eq!(v::digest(&cloud_zip,v::MAX_ARCHIVE,None).unwrap(),cloud_sha);
    }
    #[test]fn archive_converter_refuses_wrong_count_and_tampered_zip(){
        let t=tempfile::tempdir().unwrap();let src=endpoint(t.path(),"vodka");
        let path=slot(&src,P,"SARC0015",2,4);
        fs::write(path.join("blobs"),3u32.to_le_bytes()).unwrap();
        let bad=backup_source(&src,&t.path().join("raw-four"),&mut ||Ok(())).unwrap();
        let out=t.path().join("out");
        assert!(convert_archive(Path::new(bad["archivePath"].as_str().unwrap()),&out,false).is_err());
        assert!(fs::read_dir(&out).unwrap().next().is_none());
        let normal=make_normalized_fixture(t.path(),8);
        let mut bytes=fs::read(&normal).unwrap();bytes.truncate(bytes.len()-1);let truncated=t.path().join("truncated.zip");fs::write(&truncated,bytes).unwrap();
        assert!(convert_archive(&truncated,&out,false).is_err());assert!(fs::read_dir(&out).unwrap().next().is_none());
    }
    #[test]fn failed_authentication_is_backup_only(){
        let (_t,s,d,_)=setup();slot(&s,P,"SARC0015",2,4);slot(&d,P,"SARC0015",1,5);
        let reject=|_:&RunnerEndpoint,_:&RunnerEndpoint,_:&[Row],_:&[Row]|Ok(AuthProof::AuthenticationFailed);
        let value=inspect_with(&s,&d,&reject).unwrap().value;
        assert_eq!(value["code"],"payload_unverified");
        assert_eq!(value["canBackup"],true);
        assert_eq!(value["canTransfer"],false);
        assert_eq!(value["fingerprint"],Value::Null);
    }

    #[test]fn victory_three_member_preservation_is_not_a_restore_archive(){
        let t=tempfile::tempdir().unwrap();
        let s=endpoint(t.path(),"victory-family");let d=endpoint(t.path(),"vodka");
        let p=slot(&s,P,"SARC0015",2,4);fs::remove_file(p.join("blobs")).unwrap();
        slot(&d,P,"SARC0015",1,5);
        let before=v::local_manifest_three(&s.save_root).unwrap();
        assert!(v::local_manifest(&s.save_root).is_err());
        let value=check(&s,&d);
        assert_eq!(value["code"],"source_preservation_only");
        assert_eq!(value["preservationOnly"],true);
        assert_eq!(value["canBackup"],true);
        assert_eq!(value["canTransfer"],false);
        let mut guard=||Ok(());
        let safety=t.path().join("preservation-backups");
        let res=backup_source(&s,&safety,&mut guard).unwrap();
        assert_eq!(res["preservationOnly"],true);assert_eq!(res["files"],3);
        let path=Path::new(res["archivePath"].as_str().unwrap());
        assert!(path.exists());assert!(path.file_name().unwrap().to_string_lossy().starts_with("runner-preservation-"));
        assert!(v::archive(path,None,true,None).is_err());
        assert!(v::import_archive(&safety,path).is_err());
        assert!(v::list_snapshots(&safety).unwrap().as_array().unwrap().is_empty());
        assert_eq!(v::local_manifest_three(&s.save_root).unwrap(),before);
        // Reject mixed layouts even for a known three-file adapter; never
        // supply a manufactured blob count or accidentally make it restorable.
        slot(&s,P,"SARC0001",2,6);
        assert_eq!(check(&s,&d)["canBackup"],false);
    }
    #[test]fn three_member_preservation_refuses_unverified_runner_and_changed_member(){
        let t=tempfile::tempdir().unwrap();
        let mut s=endpoint(t.path(),"victory-family");let d=endpoint(t.path(),"vodka");
        let p=slot(&s,P,"SARC0015",2,4);fs::remove_file(p.join("blobs")).unwrap();
        slot(&d,P,"SARC0015",1,5);
        let mut guard=||Ok(());
        let safety=t.path().join("preservation-backups");
        s.runner_id="unknown".into();
        assert_eq!(check(&s,&d)["canBackup"],false);
        assert!(backup_source(&s,&safety,&mut guard).is_err());
        s.runner_id="victory-family".into();
        fs::write(p.join("manifest"),b"invalid manifest").unwrap();
        assert_eq!(check(&s,&d)["canBackup"],false);
        assert!(backup_source(&s,&safety,&mut guard).is_err());
        assert!(fs::read_dir(safety).unwrap().next().is_none());
    }

    #[test]fn source_backup_without_destination(){
        let (_t,s,d,safety)=setup();slot(&s,P,"SARC0015",2,4);
        assert_eq!(check(&s,&d)["canBackup"],true);
        let mut guard=||Ok(());
        let result=backup_source(&s,&safety,&mut guard).unwrap();
        let path=Path::new(result["archivePath"].as_str().unwrap());
        assert!(path.exists());assert_eq!(v::archive(path,result["id"].as_str(),true,None).unwrap().files.len(),4);
    }
}
