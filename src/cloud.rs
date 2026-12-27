//! Provider-neutral immutable remote-current workflow. Providers only receive
//! already validated ZIPs, not arbitrary game or account paths. All metadata
//! returned to the local UI is whitelisted and opaque.
use crate::vault_core::{self as v, VaultResult, VaultError, SyncExpectation, SyncBaseline, Manifest, Row};
use serde::{Serialize,Deserialize};
use serde_json::{Value,json};
use std::{path::{Path,PathBuf},fs::{self,OpenOptions},io::{Read,Write},collections::BTreeSet};
use sha2::{Digest,Sha256};
use md5::Md5;
use uuid::Uuid;
use tempfile::Builder;
use reqwest::blocking::{Client,RequestBuilder};
use reqwest::{redirect::Policy,header::{CONTENT_ENCODING,CONTENT_LENGTH,LOCATION}};
use serde::de::{self,MapAccess,Visitor,SeqAccess};
use std::{fmt,time::Duration};

pub const MAX_ARCHIVE:u64=5*1024*1024;
pub const MAX_JSON:u64=256*1024;
pub const MAX_OBJECTS:usize=8;
pub const MAX_PAGES:usize=8;
pub(crate) const STALE:&str="Cloud versions changed. Refresh and review the current progress again.";
pub(crate) const UNKNOWN:&str="Provider request could not be completed. Refresh before retrying; an upload may already exist.";

pub(crate) fn http_client()->VaultResult<Client>{Client::builder().https_only(true).redirect(Policy::none()).referer(false).retry(reqwest::retry::never()).no_proxy().timeout(Duration::from_secs(30)).connect_timeout(Duration::from_secs(10)).build().map_err(|_|VaultError("Could not initialize provider HTTPS client.".into()))}
pub(crate) fn validate_token(s:&str)->VaultResult<()> {if s.is_empty()||s.len()>8192||!s.bytes().all(|c|c.is_ascii_alphanumeric()||b"._~+/-=".contains(&c)){return v::fail("Sign in to the selected cloud provider again.")}Ok(())}
pub(crate) enum HttpBody { Bytes(Vec<u8>), Redirect(String) }
pub(crate) fn request(req:RequestBuilder,success:&[u16],limit:u64,mut sink:Option<&mut dyn Write>,allow_storage_redirect:bool)->VaultResult<HttpBody>{
    let mut res=req.send().map_err(|_|VaultError(UNKNOWN.into()))?;let code=res.status().as_u16();
    if allow_storage_redirect&&code==302{let location=res.headers().get(LOCATION).and_then(|v|v.to_str().ok()).filter(|s|!s.is_empty()).ok_or_else(||VaultError("Provider download redirect did not contain a storage link.".into()))?;return Ok(HttpBody::Redirect(location.to_string()))}
    if code==202{return v::fail("Cloud operation is pending, not confirmed. Wait and refresh before retrying.")}
    if !success.contains(&code){return match code{401|403=>v::fail("Cloud access denied. Check authorization and the app-folder permission."),404|409|412=>v::fail(STALE),300..=399=>v::fail("Unexpected provider redirect. Request stopped."),_=>v::fail(UNKNOWN)}}
    if res.headers().get(CONTENT_ENCODING).is_some_and(|x|x.to_str().ok()!=Some("identity")){return v::fail("Unexpected encoded provider response.")}
    let declared=match res.headers().get(CONTENT_LENGTH){Some(x)=>{let text=x.to_str().map_err(|_|VaultError("Invalid provider response length.".into()))?;if text.is_empty()||!text.bytes().all(|b|b.is_ascii_digit()){return v::fail("Invalid provider response length.")}let n=text.parse::<u64>().map_err(|_|VaultError("Invalid provider response length.".into()))?;if n>limit{return v::fail("Provider response exceeds permitted size.")};Some(n)},None=>None};
    let mut out=vec![];let mut total=0u64;let mut buf=vec![0u8;v::CHUNK];loop{let max=(limit-total+1).min(v::CHUNK as u64)as usize;let n=res.read(&mut buf[..max]).map_err(|_|VaultError(UNKNOWN.into()))?;if n==0{break}total+=n as u64;if total>limit{return v::fail("Provider response exceeds permitted size.")};if let Some(dest)=sink.as_deref_mut(){dest.write_all(&buf[..n])?}else{out.extend_from_slice(&buf[..n])}}
    if declared.is_some_and(|n|n!=total){return v::fail("Incomplete provider response. Refresh before continuing.")}Ok(HttpBody::Bytes(out))
}
struct StrictValue(Value);
struct StrictVisitor;
impl<'de> Visitor<'de> for StrictVisitor{
    type Value=StrictValue;
    fn expecting(&self,f:&mut fmt::Formatter)->fmt::Result{f.write_str("bounded JSON without duplicate keys")}
    fn visit_bool<E:de::Error>(self,x:bool)->Result<Self::Value,E>{Ok(StrictValue(json!(x)))}
    fn visit_i64<E:de::Error>(self,x:i64)->Result<Self::Value,E>{Ok(StrictValue(json!(x)))}
    fn visit_u64<E:de::Error>(self,x:u64)->Result<Self::Value,E>{Ok(StrictValue(json!(x)))}
    fn visit_f64<E:de::Error>(self,x:f64)->Result<Self::Value,E>{serde_json::Number::from_f64(x).map(|n|StrictValue(Value::Number(n))).ok_or_else(||E::custom("invalid number"))}
    fn visit_str<E:de::Error>(self,x:&str)->Result<Self::Value,E>{Ok(StrictValue(json!(x)))}
    fn visit_string<E:de::Error>(self,x:String)->Result<Self::Value,E>{Ok(StrictValue(json!(x)))}
    fn visit_none<E:de::Error>(self)->Result<Self::Value,E>{Ok(StrictValue(Value::Null))}
    fn visit_unit<E:de::Error>(self)->Result<Self::Value,E>{Ok(StrictValue(Value::Null))}
    fn visit_seq<A:SeqAccess<'de>>(self,mut seq:A)->Result<Self::Value,A::Error>{let mut out=vec![];while let Some(v)=seq.next_element::<StrictValue>()?{out.push(v.0)}Ok(StrictValue(Value::Array(out)))}
    fn visit_map<A:MapAccess<'de>>(self,mut map:A)->Result<Self::Value,A::Error>{let mut out=serde_json::Map::new();while let Some((k,v))=map.next_entry::<String,StrictValue>()?{if out.insert(k,v.0).is_some(){return Err(de::Error::custom("duplicate JSON field"))}}Ok(StrictValue(Value::Object(out)))}
}
impl<'de> Deserialize<'de> for StrictValue{fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{d.deserialize_any(StrictVisitor)}}
pub(crate) fn strict_json(body:HttpBody)->VaultResult<Value>{match body{HttpBody::Bytes(raw)=>Ok(serde_json::from_slice::<StrictValue>(&raw).map_err(|_|VaultError("Unreadable or ambiguous provider JSON response.".into()))?.0),HttpBody::Redirect(_)=>v::fail("Unexpected provider redirect.")}}

#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
pub(crate) struct RemoteMeta {
    pub id:String,pub bytes:u64,pub md5:String,pub sha:Option<String>,pub version:Option<u64>,
    /// Provider-specific immutable metadata identity (never raw in UI).
    pub identity:String,
}
#[derive(Debug,Clone,PartialEq,Eq)]pub(crate) struct Digests{pub bytes:u64,pub sha:String,pub md5:String}
#[derive(Debug,Clone)]pub(crate) struct Receipt{pub id:String,pub version:Option<u64>}
#[derive(Debug,Clone)]pub(crate) struct Candidate{pub meta:RemoteMeta,pub archive:PathBuf,pub restore_archive:Option<PathBuf>,pub manifest:Manifest,pub sha:String}
impl Candidate {
    pub fn revision(&self)->String{v::hex(&Sha256::digest(serde_json::to_vec(&(&self.meta,&self.sha)).expect("serialize verified metadata")))}
    fn summary(&self)->Value{let mut r=v::summary(&self.manifest.files,Some(&self.manifest.created_at));r["revision"]=json!(self.revision());r["autoConverted"]=json!(self.restore_archive.is_some());if self.restore_archive.is_some(){r["createdAt"]=Value::Null;}r}
    fn for_restore(&self)->&Path{self.restore_archive.as_deref().unwrap_or(&self.archive)}
}
pub(crate) fn file_digests(path:&Path)->VaultResult<Digests>{let(mut f,st)=v::open_regular(path,MAX_ARCHIVE,None)?;let mut size=0u64;let mut sha=Sha256::new();let mut md5=Md5::new();let mut buf=vec![0u8;v::CHUNK];loop{let n=f.read(&mut buf)?;if n==0{break}size+=n as u64;if size>MAX_ARCHIVE{return v::fail("Current archive exceeds the 5 MiB direct-provider limit.")};sha.update(&buf[..n]);md5.update(&buf[..n]);}v::finish_regular(path,&f,&st,MAX_ARCHIVE)?;Ok(Digests{bytes:size,sha:v::hex(&sha.finalize()),md5:v::hex(&md5.finalize())})}
pub(crate) fn valid_md5(s:&str)->bool{s.len()==32&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
pub(crate) fn validate_meta(m:&RemoteMeta)->VaultResult<()> {if m.id.is_empty()||m.id.len()>256||m.bytes<22||m.bytes>MAX_ARCHIVE||!valid_md5(&m.md5)||m.sha.as_ref().is_some_and(|s|!v::valid_hash(s))||!v::valid_hash(&m.identity){return v::fail("Unexpected provider object metadata.")}Ok(())}
pub(crate) fn same_bytes(m:&RemoteMeta,d:&Digests)->bool{m.bytes==d.bytes&&m.md5==d.md5&&m.sha.as_ref().is_none_or(|h|h==&d.sha)}

pub(crate) trait Transport {
    fn name(&self)->&str;
    fn list(&mut self)->VaultResult<Vec<RemoteMeta>>;
    fn get(&mut self,id:&str)->VaultResult<RemoteMeta>;
    fn download(&mut self,id:&str,sink:&mut dyn Write,limit:u64)->VaultResult<()>;
    fn create(&mut self,archive:&Path,digest:&Digests,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Receipt>;
    fn retire(&mut self,old:&RemoteMeta)->VaultResult<()>;
    fn redownload_before_retire(&self)->bool{false}
    fn settle_created(&mut self,work:&Path,receipt:&Receipt,previous:&[RemoteMeta],expected:&Digests)->VaultResult<Candidate>{
        if previous.iter().any(|m|m.id==receipt.id){return v::fail("Unexpected existing provider object returned. No prior archive was removed.")}
        let fresh=self.get(&receipt.id)?;validate_meta(&fresh)?;if fresh.id!=receipt.id||!same_bytes(&fresh,expected){return v::fail("Uploaded archive does not match local data. No prior archive was removed.")}
        let candidate=download_checked(self,work,&fresh)?;if candidate.sha!=expected.sha{return v::fail("Uploaded archive differs in its bytes. No prior archive was removed.")}
        let mut allowed=previous.to_vec();allowed.push(fresh);check_remote(self,&allowed)?;Ok(candidate)
    }
}
pub(crate) fn list_checked<T:Transport+?Sized>(t:&mut T)->VaultResult<Vec<RemoteMeta>>{
    let mut list=t.list()?;if list.len()>MAX_OBJECTS{return v::fail("Too many current provider archives. Nothing was removed.")}
    let mut seen=BTreeSet::new();for m in &list{validate_meta(m)?;if !seen.insert(m.id.clone()){return v::fail("Duplicate provider object in listing. Refresh before continuing.")}}
    list.sort_by(|a,b|a.id.cmp(&b.id));Ok(list)
}
pub(crate) fn check_remote<T:Transport+?Sized>(t:&mut T,expected:&[RemoteMeta])->VaultResult<()> {let mut rows=expected.to_vec();rows.sort_by(|a,b|a.id.cmp(&b.id));if list_checked(t)?!=rows{return v::fail(STALE)}for m in &rows{if t.get(&m.id)?!=*m{return v::fail(STALE)}}Ok(())}
pub(crate) fn download_bytes<T:Transport+?Sized>(t:&mut T,work:&Path,id:&str,expected:&Digests)->VaultResult<(PathBuf,Manifest)> {
    let path=work.join(format!("object-{}.zip",Uuid::new_v4().simple()));let mut f=OpenOptions::new().write(true).create_new(true).open(&path)?;
    t.download(id,&mut f,expected.bytes)?;f.sync_all()?;drop(f);if file_digests(&path)?!=*expected{return v::fail("Uploaded archive differs in its bytes. No prior archive was removed.")};let m=v::archive(&path,None,true,None)?;Ok((path,m))
}
pub(crate) fn download_checked<T:Transport+?Sized>(t:&mut T,work:&Path,meta:&RemoteMeta)->VaultResult<Candidate>{
    if t.get(&meta.id)?!=*meta{return v::fail(STALE)}let path=work.join(format!("object-{}.zip",Uuid::new_v4().simple()));let mut f=OpenOptions::new().write(true).create_new(true).open(&path)?;
    t.download(&meta.id,&mut f,meta.bytes)?;f.sync_all()?;drop(f);let digest=file_digests(&path)?;if !same_bytes(meta,&digest){return v::fail("Provider archive checksum mismatch or incomplete download. Nothing was replaced.")};let (manifest,restore_archive)=match v::archive(&path,None,true,None){
        Ok(m)=>(m,None),
        Err(original)=>match crate::runner_transfer::normalize_cloud_backup(&path,work){
            Ok((converted,m))=>(m,Some(converted)),
            Err(_)=>return Err(original)
        }
    };
    if t.get(&meta.id)?!=*meta{return v::fail(STALE)};Ok(Candidate{meta:meta.clone(),archive:path,restore_archive,manifest,sha:digest.sha})
}
fn local_root(save:&Path)->VaultResult<PathBuf>{let root=v::local_path(save)?;v::scope(&root,"save")?;v::ensure_dir(&root,false)?;Ok(root)}
fn local_unchanged(root:&Path,expected:&Option<String>)->VaultResult<Vec<Row>>{let rows=v::local_manifest(root)?;if &v::optional_hash(&rows)!=expected{return v::fail("Local progress changed since preview. Refresh and confirm again.")};Ok(rows)}
fn status_for(local:&[Row],candidates:&[Candidate])->VaultResult<Value>{
    let one=if candidates.len()==1{Some(&candidates[0])}else{None};let mut r=v::sync_status_rows(local,one.map(|c|&c.manifest))?;
    r["cloudRevision"]=json!(one.map(Candidate::revision));r["candidates"]=json!([]);r["canResolve"]=json!(false);
    if let Some(c)=one{
        r["cloud"]["autoConverted"]=json!(c.restore_archive.is_some());
        if c.restore_archive.is_some(){r["cloud"]["createdAt"]=Value::Null;}
        if let Ok(Some((date,revision)))=crate::runner_transfer::archive_story_info(c.for_restore(),&c.manifest.files){
            r["cloud"]["latestStoryAt"]=json!(date);r["cloud"]["storyRevision"]=json!(revision);
        }
    }
    if candidates.len()>1{let mut list:Vec<_>=candidates.iter().map(Candidate::summary).collect();list.sort_by(|a,b|b["createdAt"].as_str().cmp(&a["createdAt"].as_str()).then(b["revision"].as_str().cmp(&a["revision"].as_str())));
        r["state"]=json!("blocked");r["canPush"]=json!(false);r["canPull"]=json!(false);r["canResolve"]=json!(candidates.len()<MAX_OBJECTS&&candidates.iter().all(|c|c.restore_archive.is_none()));r["candidates"]=json!(list);r["reason"]=json!("Multiple verified cloud progress archives exist. Review the versions, choose which one to keep. None was removed.");}
    Ok(r)
}
fn with_blocked(reason:String)->Value{let mut r=v::blocked(reason);r["cloudRevision"]=Value::Null;r["canResolve"]=json!(false);r["candidates"]=json!([]);r}
fn check_expected(status:&Value,e:&SyncExpectation)->VaultResult<()>{if status["candidates"].as_array().is_some_and(|c|!c.is_empty()){return v::fail("Multiple cloud archives require explicit version selection first.")};v::check_expected(status,e)?;
    if e.cloud_revision.as_ref().is_some_and(|x|!v::valid_hash(x))||status["cloudRevision"].as_str()!=e.cloud_revision.as_deref(){return v::fail(STALE)}Ok(())}

pub struct CloudSync<T>{pub(crate) transport:T}
#[allow(private_bounds)] // Transport implementations remain internal to the trusted native backend.
impl<T:Transport> CloudSync<T>{
    pub(crate) fn from_transport(transport:T)->Self{Self{transport}}
    fn temp(&self)->VaultResult<tempfile::TempDir>{let base=std::env::temp_dir();v::ensure_dir(&base,false)?;Ok(Builder::new().prefix("vicevault-cloud-").tempdir_in(base)?)}
    fn inspect(&mut self,root:&Path,work:&Path)->VaultResult<(Value,Vec<Row>,Vec<Candidate>)>{let local=v::local_manifest(root)?;let old=list_checked(&mut self.transport)?;let mut candidates=vec![];for m in &old{candidates.push(download_checked(&mut self.transport,work,m)?)}check_remote(&mut self.transport,&old)?;let mut status=status_for(&local,&candidates)?;v::validate_pull_status(root,&mut status,if candidates.len()==1{Some(&candidates[0].manifest)}else{None});Ok((status,local,candidates))}
    pub fn status(&mut self,save:&Path)->Value{match (||->VaultResult<Value>{let root=local_root(save)?;let work=self.temp()?;Ok(self.inspect(&root,work.path())?.0)})(){Ok(r)=>r,Err(e)=>with_blocked(e.0)}}
    fn create_verified(&mut self,work:&Path,archive:&Path,previous:&[RemoteMeta],guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Candidate>{if fs::symlink_metadata(archive)?.len()>MAX_ARCHIVE{return v::fail("Current archive exceeds the 5 MiB direct-provider limit. Use a local archive for larger saves.")};let dig=file_digests(archive)?;check_remote(&mut self.transport,previous)?;let receipt=self.transport.create(archive,&dig,guard)?;self.transport.settle_created(work,&receipt,previous,&dig)}
    fn retire_verified(&mut self,work:&Path,old:&Candidate,fresh:&Candidate,remaining:&[RemoteMeta],before:Option<(&Path,&Option<String>)>,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<()>{
        check_remote(&mut self.transport,remaining)?;
        if self.transport.redownload_before_retire(){if download_checked(&mut self.transport,work,&old.meta)?.sha!=old.sha||download_checked(&mut self.transport,work,&fresh.meta)?.sha!=fresh.sha{return v::fail(STALE)}}
        if let Some((root,expected))=before{local_unchanged(root,expected)?;}
        check_remote(&mut self.transport,remaining)?;guard()?;self.transport.retire(&old.meta)
    }
    /// Publish an immutable converted archive without relying on the old
    /// runner. This operation creates the initial current version only;
    /// a conflicting existing cloud object is never retired or overwritten.
    pub(crate) fn publish_normalized_guarded(&mut self,source:&Path,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{
        let work=self.temp()?;let staged=work.path().join("normalized.zip");
        let (mut original,stamp)=v::open_regular(source,MAX_ARCHIVE,None)?;
        let mut dest=OpenOptions::new().write(true).create_new(true).open(&staged)?;
        v::stream(&mut original,Some(&mut dest),MAX_ARCHIVE)?;
        v::finish_regular(source,&original,&stamp,MAX_ARCHIVE)?;dest.sync_all()?;drop(dest);
        let m=crate::runner_transfer::validate_normalized_zip(&staged)?;
        let dig=file_digests(&staged)?;
        let previous=list_checked(&mut self.transport)?;
        if !previous.is_empty(){
            if previous.len()==1{
                let old=download_checked(&mut self.transport,work.path(),&previous[0])?;
                check_remote(&mut self.transport,&previous)?;
                if old.manifest.kind=="runner-normalized"&&old.sha==dig.sha{
                    return Ok(json!({"action":"unchanged","cloud":v::summary(&old.manifest.files,Some(&old.manifest.created_at)),
                        "cloudRevision":old.revision(),"sourceRunnerRequired":false}))
                }
            }
            return v::fail("A different cloud archive already exists. Nothing was replaced. Keep both versions and use explicit synchronization after restoring to a compatible target.")
        }
        let fresh=self.create_verified(work.path(),&staged,&previous,guard)?;
        check_remote(&mut self.transport,&[fresh.meta.clone()])?;
        if fresh.manifest.kind!="runner-normalized"||fresh.sha!=dig.sha||fresh.manifest.files!=m.files{
            return v::fail("Uploaded archive changed. Keep the original converted ZIP; no cloud object was retired.")
        }
        Ok(json!({"action":"pushed-archive","cloud":v::summary(&fresh.manifest.files,Some(&fresh.manifest.created_at)),
            "cloudRevision":fresh.revision(),"sourceRunnerRequired":false}))
    }
    pub fn push(&mut self,save:&Path,e:&SyncExpectation,b:&SyncBaseline,confirm:bool)->VaultResult<Value>{self.push_guarded(save,e,b,confirm,&mut ||Ok(()))}
    // Re-observe the game host immediately before provider mutations. A guard
    // failure after create retains both confirmed objects for explicit review.
    pub fn push_guarded(&mut self,save:&Path,e:&SyncExpectation,b:&SyncBaseline,confirm:bool,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{let root=local_root(save)?;let key=PathBuf::from(format!("vicevault-remote-{}",self.transport.name()));let _guard=v::operation(&[&root,&key])?;let work=self.temp()?;
        let (mut status,_,candidates)=self.inspect(&root,work.path())?;check_expected(&status,e)?;v::check_push(&status,e,b,confirm,true)?;if status["state"]=="same"{status["action"]=json!("unchanged");return Ok(status)}
        let previous:Vec<_>=candidates.iter().map(|c|c.meta.clone()).collect();let (archive,m)=v::built_archive(&root,work.path(),"manual",None)?;if Some(v::content_hash(&m.files))!=e.local_hash{return v::fail("Local progress changed since preview.")};local_unchanged(&root,&e.local_hash)?;
        let fresh=self.create_verified(work.path(),archive.path(),&previous,guard)?;local_unchanged(&root,&e.local_hash)?;let mut remaining=previous.clone();remaining.push(fresh.meta.clone());
        if let Some(old)=candidates.first(){self.retire_verified(work.path(),old,&fresh,&remaining,Some((&root,&e.local_hash)),guard)?}
        check_remote(&mut self.transport,std::slice::from_ref(&fresh.meta))?;let rows=local_unchanged(&root,&e.local_hash)?;let mut r=status_for(&rows,&[fresh])?;r["action"]=json!("pushed");Ok(r)
    }
    pub fn pull(&mut self,save:&Path,safety:&Path,e:&SyncExpectation,confirm:bool)->VaultResult<Value>{self.pull_guarded(save,safety,e,confirm,&mut ||Ok(()))}
    // Recheck the process after verified downloads and right before any local
    // installation. Unlike push, pull never mutates the selected cloud.
    pub fn pull_guarded(&mut self,save:&Path,safety:&Path,e:&SyncExpectation,confirm:bool,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Value>{if !confirm{return v::fail("Confirm applying the selected cloud copy after closing the game.")};let root=local_root(save)?;let safety=v::local_path(safety)?;v::scope(&safety,"local safety")?;v::distinct(&root,&safety)?;
        let key=PathBuf::from(format!("vicevault-remote-{}",self.transport.name()));let _guard=v::operation(&[&root,&safety,&key])?;let work=self.temp()?;let(mut status,local,candidates)=self.inspect(&root,work.path())?;check_expected(&status,e)?;
        if status["canPull"]!=true{return v::fail(status["reason"].as_str().unwrap_or("No verified cloud progress exists."))}if status["state"]=="same"{status["action"]=json!("unchanged");status["safetySnapshot"]=Value::Null;status["changedFiles"]=json!(0);return Ok(status)}
        if !local.is_empty(){v::ensure_dir(&safety,true)?;v::distinct(&root,&safety)?};let candidate=&candidates[0];let mut recheck=||{local_unchanged(&root,&e.local_hash)?;check_remote(&mut self.transport,std::slice::from_ref(&candidate.meta))?;
            if self.transport.redownload_before_retire()&&download_checked(&mut self.transport,work.path(),&candidate.meta)?.sha!=candidate.sha{return v::fail(STALE)}guard()};
        let restored=v::restore_archive(&root,&safety,candidate.for_restore(),None,Some(e),Some(&mut recheck))?;
        let mut r=match check_remote(&mut self.transport,std::slice::from_ref(&candidate.meta)).and_then(|_|status_for(&v::local_manifest(&root)?,&candidates)){Ok(r)=>r,Err(_)=>with_blocked("Local import finished; cloud changed or became unavailable. Refresh before synchronizing again.".into())};
        r["action"]=json!(if restored["unchanged"]==true{"unchanged"}else{"pulled"});r["safetySnapshot"]=restored.get("previousId").cloned().unwrap_or(Value::Null);r["changedFiles"]=restored["changedFiles"].clone();Ok(r)
    }
    pub fn resolve(&mut self,save:&Path,expected:&[String],keep:&str,confirm:bool)->VaultResult<Value>{if !confirm||!(2..MAX_OBJECTS).contains(&expected.len())||expected.iter().any(|x|!v::valid_hash(x))||!expected.iter().any(|x|x==keep)||expected.iter().collect::<BTreeSet<_>>().len()!=expected.len(){return v::fail("Refresh and explicitly confirm the complete verified cloud version selection.")}
        let root=local_root(save)?;let key=PathBuf::from(format!("vicevault-remote-{}",self.transport.name()));let _guard=v::operation(&[&root,&key])?;let work=self.temp()?;let(status,_,candidates)=self.inspect(&root,work.path())?;
        let observed:BTreeSet<_>=candidates.iter().map(Candidate::revision).collect();if status["canResolve"]!=true||observed!=expected.iter().cloned().collect(){return v::fail(STALE)}
        let selected=candidates.iter().find(|c|c.revision()==keep).ok_or_else(||VaultError(STALE.into()))?;let previous:Vec<_>=candidates.iter().map(|c|c.meta.clone()).collect();
        let fresh=self.create_verified(work.path(),&selected.archive,&previous,&mut ||Ok(()))?;let mut remaining=previous;remaining.push(fresh.meta.clone());let mut ordered:Vec<_>=candidates.iter().collect();ordered.sort_by_key(|c|c.meta==selected.meta);
        for old in ordered{self.retire_verified(work.path(),old,&fresh,&remaining,None,&mut ||Ok(()))?;remaining.retain(|m|m!=&old.meta)}check_remote(&mut self.transport,std::slice::from_ref(&fresh.meta))?;
        let mut r=status_for(&v::local_manifest(&root)?,&[fresh])?;r["action"]=json!("resolved");Ok(r)
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::collections::BTreeMap;
    #[derive(Default)]struct Fake{objects:BTreeMap<String,(RemoteMeta,Vec<u8>)>,retired:BTreeMap<String,Vec<u8>>,creates:usize,deletes:usize,mode:u8,key:String}
    impl Fake{fn add(&mut self,bytes:Vec<u8>)->RemoteMeta{let id=Uuid::new_v4().simple().to_string();let m=RemoteMeta{id:id.clone(),bytes:bytes.len()as u64,md5:v::hex(&Md5::digest(&bytes)),sha:Some(v::hex(&Sha256::digest(&bytes))),version:Some(1),identity:v::hex(&Sha256::digest(b"fake app space"))};self.objects.insert(id,(m.clone(),bytes));m}}
    impl Transport for Fake{
        fn name(&self)->&str{&self.key}
        fn list(&mut self)->VaultResult<Vec<RemoteMeta>>{Ok(self.objects.values().map(|(m,_)|m.clone()).collect())}
        fn get(&mut self,id:&str)->VaultResult<RemoteMeta>{self.objects.get(id).map(|(m,_)|m.clone()).ok_or_else(||VaultError(STALE.into()))}
        fn download(&mut self,id:&str,sink:&mut dyn Write,limit:u64)->VaultResult<()>{let bytes=&self.objects.get(id).ok_or_else(||VaultError(STALE.into()))?.1;if bytes.len()as u64>limit{return v::fail("oversized fake download")}sink.write_all(bytes)?;Ok(())}
        fn create(&mut self,p:&Path,_:&Digests,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Receipt>{guard()?;self.creates+=1;let old=self.objects.keys().next().cloned();let bytes=fs::read(p)?;let created=self.add(bytes.clone());match self.mode{1=>return v::fail("synthetic upload response lost"),2=>{self.add(bytes);},3=>{if let Some(old)=old{self.objects.get_mut(&old).unwrap().0.version=Some(2);}},4=>{self.objects.get_mut(&created.id).unwrap().1[0]^=1;},_=>{}}Ok(Receipt{id:created.id,version:created.version})}
        fn retire(&mut self,old:&RemoteMeta)->VaultResult<()>{if self.get(&old.id)?!=*old{return v::fail(STALE)};self.deletes+=1;let (_,data)=self.objects.remove(&old.id).unwrap();self.retired.insert(old.id.clone(),data);if self.mode==5{return v::fail("synthetic delete reply lost")}Ok(())}
        fn redownload_before_retire(&self)->bool{true}
    }
    struct Fixture{_work:tempfile::TempDir,save:PathBuf,safety:PathBuf,sync:CloudSync<Fake>}
    impl Fixture{fn new()->Self{let work=tempfile::tempdir().unwrap();let save=work.path().join("save-area");let safety=work.path().join("safe-area");fs::create_dir(&save).unwrap();let fake=Fake{key:format!("offline-fake-{}",Uuid::new_v4().simple()),..Fake::default()};Self{_work:work,save,safety,sync:CloudSync::from_transport(fake)}}fn put(&self,data:&[u8]){fs::write(self.save.join("slot.sav"),data).unwrap()}fn push(&mut self,b:&SyncBaseline,confirm:bool)->VaultResult<Value>{let s=self.sync.status(&self.save);self.sync.push(&self.save,&observed(&s),b,confirm)}}
    #[test]fn legacy_cloud_object_normalizes_automatically_without_mutating_provider(){
        let mut f=Fixture::new();let d=tempfile::tempdir().unwrap();
        let _four=crate::runner_transfer::tests::make_normalized_fixture(d.path(),8);
        let raw=std::fs::read_dir(d.path().join("raw")).unwrap().filter_map(Result::ok)
            .map(|x|x.path()).find(|p|p.extension().and_then(|x|x.to_str())==Some("zip")).unwrap();
        let bytes=fs::read(&raw).unwrap();let m=f.sync.transport.add(bytes.clone());let old=f.sync.transport.objects.clone();
        let candidate=download_checked(&mut f.sync.transport,d.path(),&m).unwrap();
        assert!(candidate.restore_archive.is_some());assert_eq!(candidate.manifest.files.len(),4);
        assert_eq!(fs::read(&candidate.archive).unwrap(),bytes);
        let count=candidate.manifest.files.iter().find(|r|r.name.ends_with("/blobs")).unwrap();
        assert_eq!(count.sha256,v::hex(&Sha256::digest(2u32.to_le_bytes())));
        let one=f.sync.status(&f.save);let two=f.sync.status(&f.save);
        assert_eq!(one["cloud"]["autoConverted"],true);assert_eq!(one["cloud"]["hash"],two["cloud"]["hash"]);assert_eq!(one["cloudRevision"],two["cloudRevision"]);
        assert!(one["cloud"]["latestStoryAt"].is_string());
        assert_eq!(one["canPull"],false); // A completely empty root has no verified native identity.
        assert_eq!(f.sync.transport.objects,old);assert_eq!(f.sync.transport.creates,0);assert_eq!(f.sync.transport.deletes,0);
    }
    #[test]fn normalized_archive_provider_publish_without_old_runner_never_retires_cloud(){
        let mut f=Fixture::new();let d=tempfile::tempdir().unwrap();
        let source=crate::runner_transfer::tests::make_normalized_fixture(d.path(),8);
        let before=v::digest(&source,v::MAX_ARCHIVE,None).unwrap();
        let result=f.sync.publish_normalized_guarded(&source,&mut ||Ok(())).unwrap();
        assert_eq!(result["action"],"pushed-archive");assert_eq!(result["sourceRunnerRequired"],false);
        assert_eq!(f.sync.transport.creates,1);assert_eq!(f.sync.transport.deletes,0);
        let same=f.sync.publish_normalized_guarded(&source,&mut ||Ok(())).unwrap();
        assert_eq!(same["action"],"unchanged");assert_eq!(f.sync.transport.creates,1);
        let different=crate::runner_transfer::tests::make_normalized_fixture(d.path(),9);
        assert!(f.sync.publish_normalized_guarded(&different,&mut ||Ok(())).is_err());
        assert_eq!(f.sync.transport.creates,1);assert_eq!(f.sync.transport.deletes,0);
        assert_eq!(v::digest(&source,v::MAX_ARCHIVE,None).unwrap(),before);
        let remote=list_checked(&mut f.sync.transport).unwrap();assert_eq!(remote.len(),1);
        let downloaded=download_checked(&mut f.sync.transport,d.path(),&remote[0]).unwrap();
        assert_eq!(downloaded.sha,before);assert_eq!(downloaded.manifest.kind,"runner-normalized");
    }
    fn observed(s:&Value)->SyncExpectation{SyncExpectation{local_hash:s["local"]["hash"].as_str().map(String::from),cloud_hash:s["cloud"]["hash"].as_str().map(String::from),cloud_revision:s["cloudRevision"].as_str().map(String::from)}}
    fn baseline(s:&Value)->SyncBaseline{SyncBaseline{hash:s["cloud"]["hash"].as_str().map(String::from),revision:s["cloudRevision"].as_str().map(String::from)}}

    #[test]fn immutable_cloud_push_noop_baseline_and_exact_retire(){let mut f=Fixture::new();f.put(b"A");let first=f.push(&SyncBaseline::default(),false).unwrap();assert_eq!(first["state"],"same");assert_eq!(f.sync.transport.creates,1);assert_eq!(f.push(&baseline(&first),false).unwrap()["action"],"unchanged");let old=f.sync.transport.objects.keys().next().unwrap().clone();f.put(b"B");assert!(f.push(&SyncBaseline::default(),false).is_err());let next=f.push(&baseline(&first),false).unwrap();assert_eq!(next["state"],"same");assert_eq!(f.sync.transport.creates,2);assert_eq!(f.sync.transport.deletes,1);assert!(f.sync.transport.retired.contains_key(&old));assert_eq!(f.sync.transport.objects.len(),1);assert!(!f.safety.exists());}
    #[test]fn guarded_remote_push_stops_before_upload_and_before_retire(){
        let mut f=Fixture::new();f.put(b"A");
        let mut calls=0;let mut blocked=||{calls+=1;v::fail("synthetic game restarted before upload")};
        let e=observed(&f.sync.status(&f.save));
        assert!(f.sync.push_guarded(&f.save,&e,&SyncBaseline::default(),false,&mut blocked).is_err());
        assert_eq!(calls,1);assert_eq!(f.sync.transport.creates,0);assert_eq!(f.sync.transport.deletes,0);
        let first=f.push(&SyncBaseline::default(),false).unwrap();let b=baseline(&first);
        let old=f.sync.transport.objects.clone();
        let same=observed(&f.sync.status(&f.save));let mut never=||->VaultResult<()>{panic!("unchanged cannot mutate")};
        assert_eq!(f.sync.push_guarded(&f.save,&same,&b,false,&mut never).unwrap()["action"],"unchanged");
        f.put(b"B");let e=observed(&f.sync.status(&f.save));let mut blocked=||v::fail("synthetic game restarted before replacement upload");
        assert!(f.sync.push_guarded(&f.save,&e,&b,false,&mut blocked).is_err());
        assert_eq!(f.sync.transport.objects,old);assert_eq!(f.sync.transport.creates,1);assert_eq!(f.sync.transport.deletes,0);
        let mut calls=0;let mut restart_after_create=||{calls+=1;if calls==1{Ok(())}else{v::fail("synthetic game restarted before retirement")}};
        assert!(f.sync.push_guarded(&f.save,&e,&b,false,&mut restart_after_create).is_err());
        assert_eq!(calls,2);assert_eq!(f.sync.transport.creates,2);assert_eq!(f.sync.transport.deletes,0);
        assert_eq!(f.sync.transport.objects.len(),2);for (id,data) in old{assert_eq!(f.sync.transport.objects[&id],data);}
        assert_eq!(f.sync.status(&f.save)["canResolve"],true);assert_eq!(fs::read(f.save.join("slot.sav")).unwrap(),b"B");
    }
    #[test]fn lost_create_preserves_both_and_clone_resolution_is_explicit(){let mut f=Fixture::new();f.put(b"A");let first=f.push(&SyncBaseline::default(),false).unwrap();f.put(b"B");f.sync.transport.mode=1;assert!(f.push(&baseline(&first),false).is_err());f.sync.transport.mode=0;assert_eq!(f.sync.transport.creates,2);assert_eq!(f.sync.transport.deletes,0);let status=f.sync.status(&f.save);assert_eq!(status["canResolve"],true);assert_eq!(status["canPull"],false);let list=status["candidates"].as_array().unwrap();let expected:Vec<_>=list.iter().map(|c|c["revision"].as_str().unwrap().to_string()).collect();let keep=list.iter().find(|c|c["hash"]==first["cloud"]["hash"]).unwrap()["revision"].as_str().unwrap();assert!(f.sync.resolve(&f.save,&expected,keep,false).is_err());let result=f.sync.resolve(&f.save,&expected,keep,true).unwrap();assert_eq!(result["cloud"]["hash"],first["cloud"]["hash"]);assert_eq!(f.sync.transport.objects.len(),1);assert_eq!(f.sync.transport.deletes,2);}
    #[test]fn concurrent_object_or_old_changed_or_corrupt_fresh_prevent_delete(){for mode in [2,3,4]{let mut f=Fixture::new();f.put(b"A");let first=f.push(&SyncBaseline::default(),false).unwrap();f.put(b"B");f.sync.transport.mode=mode;assert!(f.push(&baseline(&first),false).is_err());assert_eq!(f.sync.transport.creates,2);assert_eq!(f.sync.transport.deletes,0);assert!(f.sync.transport.objects.len()>=2)}}
    #[test]fn stale_revision_even_same_bytes_blocks_expected_operation(){let mut f=Fixture::new();f.put(b"A");let first=f.push(&SyncBaseline::default(),false).unwrap();let old=observed(&first);f.sync.transport.objects.values_mut().next().unwrap().0.version=Some(2);f.put(b"B");assert!(f.sync.push(&f.save,&old,&baseline(&first),true).is_err());assert_eq!(f.sync.transport.creates,1);assert!(f.push(&baseline(&first),false).is_err());}
    #[test]fn lost_delete_response_no_mutation_retry(){let mut f=Fixture::new();f.put(b"A");let first=f.push(&SyncBaseline::default(),false).unwrap();f.put(b"B");f.sync.transport.mode=5;assert!(f.push(&baseline(&first),false).is_err());assert_eq!(f.sync.transport.creates,2);assert_eq!(f.sync.transport.deletes,1);assert_eq!(f.sync.transport.objects.len(),1);assert_eq!(f.sync.status(&f.save)["state"],"same")}
    #[test]fn provider_clean_pull_guard_fails_closed_before_import(){
        let mut f=Fixture::new();f.put(b"cloud");f.push(&SyncBaseline::default(),false).unwrap();
        let old=f.sync.transport.objects.clone();
        let fresh=f.save.parent().unwrap().join("fresh-pc");fs::create_dir(&fresh).unwrap();
        let status=f.sync.status(&fresh);let e=observed(&status);
        assert_eq!(status["state"],"cloud_only");assert_eq!(status["canPush"],false);
        let mut calls=0;
        let mut running=||{calls+=1;v::fail("synthetic game restarted before import")};
        assert!(f.sync.pull_guarded(&fresh,&f.safety,&e,true,&mut running).is_err());
        assert_eq!(calls,1);assert!(fs::read_dir(&fresh).unwrap().next().is_none());
        assert_eq!(f.sync.transport.objects,old);assert_eq!(f.sync.transport.deletes,0);
        let r=f.sync.pull_guarded(&fresh,&f.safety,&e,true,&mut ||Ok(())).unwrap();
        assert_eq!(r["state"],"same");assert_eq!(fs::read(fresh.join("slot.sav")).unwrap(),b"cloud");
        assert_eq!(f.sync.transport.objects,old);assert_eq!(f.sync.transport.deletes,0);
    }
    #[test]fn provider_pull_into_initialized_profile_without_source_or_prior_save(){
        let mut f=Fixture::new();
        let profile="0009000000000001/00000000-0000-0000-0000-00007952987a";
        let prefix=format!("{profile}/Player~abcdef1234567890/v1");
        for leaf in ["0","1","blobs","manifest"]{let dest=f.save.join(format!("{prefix}/{leaf}"));fs::create_dir_all(dest.parent().unwrap()).unwrap();fs::write(dest,b"cloud save").unwrap();}
        let first=f.push(&SyncBaseline::default(),false).unwrap();
        let old=f.sync.transport.objects.clone();
        let fresh=f.save.parent().unwrap().join("fresh-runner");fs::create_dir_all(fresh.join(profile)).unwrap();
        let status=f.sync.status(&fresh);assert_eq!(status["state"],"cloud_only");assert_eq!(status["canPush"],false);assert_eq!(status["canPull"],true);
        assert!(f.sync.push(&fresh,&observed(&status),&SyncBaseline::default(),true).is_err());
        assert_eq!(f.sync.transport.objects,old);
        let foreign=f.save.parent().unwrap().join("foreign-runner");fs::create_dir_all(foreign.join("0009000000000002/00000000-0000-0000-0000-00007952987a")).unwrap();
        let blocked=f.sync.status(&foreign);assert_eq!(blocked["canPull"],false);assert_eq!(blocked["canPush"],false);
        assert!(f.sync.pull(&foreign,&f.safety,&observed(&blocked),true).is_err());
        let res=f.sync.pull(&fresh,&f.safety,&observed(&status),true).unwrap();
        assert_eq!(res["state"],"same");assert_eq!(res["cloudRevision"],first["cloudRevision"]);assert_eq!(res["changedFiles"],4);
        for leaf in ["0","1","blobs","manifest"]{assert_eq!(fs::read(fresh.join(format!("{prefix}/{leaf}"))).unwrap(),b"cloud save");}
        assert!(!f.safety.exists());assert_eq!(f.sync.transport.objects,old);assert_eq!(f.sync.transport.creates,1);assert_eq!(f.sync.transport.deletes,0);
    }
    #[test]fn provider_pull_empty_then_existing_with_local_safety(){let mut f=Fixture::new();f.put(b"cloud");let first=f.push(&SyncBaseline::default(),false).unwrap();let fresh=f.save.parent().unwrap().join("empty-save");fs::create_dir(&fresh).unwrap();let state=f.sync.status(&fresh);assert_eq!(state["state"],"cloud_only");assert!(f.sync.pull(&fresh,&f.safety,&observed(&state),false).is_err());let result=f.sync.pull(&fresh,&f.safety,&observed(&state),true).unwrap();assert_eq!(result["verifiedEqual"],Value::Null);assert_eq!(result["state"],"same");assert_eq!(result["cloudRevision"],first["cloudRevision"]);assert_eq!(fs::read(fresh.join("slot.sav")).unwrap(),b"cloud");assert!(!f.safety.exists());f.put(b"local");let state=f.sync.status(&f.save);let result=f.sync.pull(&f.save,&f.safety,&observed(&state),true).unwrap();assert_eq!(result["state"],"same");assert!(result["safetySnapshot"].is_string());assert_eq!(v::list_snapshots(&f.safety).unwrap()[0]["kind"],"pre-restore");assert_eq!(f.sync.transport.deletes,0);}
    #[test]fn strict_json_rejects_duplicate_fields_and_null_ok(){assert!(strict_json(HttpBody::Bytes(br#"{"files":[],"files":[]}"#.to_vec())).is_err());assert!(strict_json(HttpBody::Bytes(br#"{"a":{"b":1,"b":2}}"#.to_vec())).is_err());assert_eq!(strict_json(HttpBody::Bytes(br#"{"a":null,"b":[true,0,"s"]}"#.to_vec())).unwrap(),json!({"a":null,"b":[true,0,"s"]}));}
}
