//! Google Drive v3 appDataFolder transport. Only the exact current archive
//! name in the private app space is listed. No in-place updates, arbitrary
//! Drive paths, credential logging, redirects or repeated mutations.
use crate::{cloud::{self as c, CloudSync, Transport, RemoteMeta, Receipt, Candidate, Digests},
            vault_core::{self as v,VaultResult,VaultError}};
use reqwest::blocking::{Client,Body,RequestBuilder};
use serde_json::{Value,json};
use sha2::{Digest,Sha256};
use std::{io::{Read,Write,Cursor},path::Path,collections::{BTreeMap,BTreeSet},time::Duration};
use url::Url;
use uuid::Uuid;

pub const SCOPE:&str="https://www.googleapis.com/auth/drive.appdata";
const API:&str="https://www.googleapis.com/drive/v3/files";
const UPLOAD:&str="https://www.googleapis.com/upload/drive/v3/files";
const FIELDS:&str="id,name,mimeType,size,version,md5Checksum,sha256Checksum,spaces,trashed";
const FRESH_WAIT:[u64;4]=[0,350,700,1400];

fn ident(value:&Value)->VaultResult<String>{let s=value.as_str().ok_or_else(||VaultError("Unexpected Google Drive object identifier.".into()))?;if !(1..=256).contains(&s.len())||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_'){return v::fail("Unexpected Google Drive object identifier.")}Ok(s.into())}
fn integer(v:&Value)->VaultResult<u64>{let text=v.as_str().ok_or_else(||VaultError("Unexpected Google Drive object metadata.".into()))?;if text.is_empty()||text.len()>19||text.starts_with('0')||!text.bytes().all(|b|b.is_ascii_digit()){return v::fail("Unexpected Google Drive object metadata.")}text.parse().map_err(|_|VaultError("Unexpected Google Drive object metadata.".into()))}
fn checksum(vv:&Value,md5:bool)->VaultResult<String>{let s=vv.as_str().ok_or_else(||VaultError("Unexpected Google Drive checksum.".into()))?;if (md5&&!c::valid_md5(s))||(!md5&&!v::valid_hash(s)){return v::fail("Unexpected Google Drive checksum.")}Ok(s.into())}
fn metadata(row:&Value)->VaultResult<RemoteMeta>{
    if !row.is_object()||row["name"]!=v::CURRENT_ARCHIVE||row["spaces"]!=json!(["appDataFolder"])||row["mimeType"]!="application/zip"||row["trashed"]!=false{return v::fail("Unexpected file in the app's private Google Drive archive listing.")}
    let m=RemoteMeta{id:ident(&row["id"])?,bytes:integer(&row["size"])?,md5:checksum(&row["md5Checksum"],true)?,sha:row.get("sha256Checksum").map(|x|checksum(x,false)).transpose()?,version:Some(integer(&row["version"])?),identity:v::hex(&Sha256::digest(b"google-drive-v3:appDataFolder:current-zip"))};c::validate_meta(&m)?;Ok(m)
}
fn new_meta(row:&Value,id:&str,d:&Digests)->VaultResult<(Option<RemoteMeta>,Option<u64>)>{
    if !row.is_object()||ident(&row["id"])?!=id{return v::fail("Unexpected created Google Drive object identifier.")}
    for (field,expected)in[("name",json!(v::CURRENT_ARCHIVE)),("spaces",json!(["appDataFolder"])),("mimeType",json!("application/zip")),("trashed",json!(false))]{if row.get(field).is_some_and(|x|x!=&expected){return v::fail("Unexpected uploaded Google Drive metadata. No prior archive was removed.")}}
    if row.get("size").map(integer).transpose()?.is_some_and(|n|n!=d.bytes)||row.get("md5Checksum").map(|x|checksum(x,true)).transpose()?.is_some_and(|h|h!=d.md5)||row.get("sha256Checksum").map(|x|checksum(x,false)).transpose()?.is_some_and(|h|h!=d.sha){return v::fail("Uploaded Google Drive archive does not match local data. No prior archive was removed.")}
    let rev=row.get("version").map(integer).transpose()?;let complete=["id","name","spaces","mimeType","trashed","size","md5Checksum","version"].iter().all(|k|row.get(k).is_some());Ok((if complete{Some(metadata(row)?)}else{None},rev))
}
fn page_token(vv:&Value)->VaultResult<Option<String>>{if vv.is_null(){return Ok(None)}let s=vv.as_str().ok_or_else(||VaultError("Unexpected Google Drive pagination.".into()))?;if s.is_empty()||s.len()>2048||!s.bytes().all(|b|b.is_ascii_alphanumeric()||b"_.~+/%=:-".contains(&b)){return v::fail("Unexpected Google Drive pagination.")}Ok(Some(s.into()))}

pub struct GoogleTransport {client:Client,token:String}
impl GoogleTransport {
    pub fn new(token:&str)->VaultResult<Self>{c::validate_token(token)?;Ok(Self{client:c::http_client()?,token:token.into()})}
    fn request(&self,method:reqwest::Method,url:Url)->RequestBuilder{self.client.request(method,url).bearer_auth(&self.token).header("Accept-Encoding","identity").header("User-Agent","ViceCitySaveVault/1")}
    fn url(id:Option<&str>,params:&[(&str,&str)])->VaultResult<Url>{let mut url=Url::parse(API).map_err(|_|VaultError("Invalid fixed provider URL.".into()))?;if let Some(id)=id{let valid=ident(&json!(id))?;url.path_segments_mut().map_err(|_|VaultError("Invalid provider path.".into()))?.push(&valid);};url.query_pairs_mut().extend_pairs(params.iter().copied());Ok(url)}
    fn rows(&self)->VaultResult<Vec<Value>>{let mut all=vec![];let mut token=None::<String>;let mut seen=BTreeSet::new();let query=format!("name = '{}' and trashed = false",v::CURRENT_ARCHIVE);let fields=format!("nextPageToken,incompleteSearch,files({FIELDS})");
        for _ in 0..c::MAX_PAGES{let mut params=vec![("spaces","appDataFolder"),("q",query.as_str()),("fields",fields.as_str()),("pageSize","20")];if let Some(t)=token.as_ref(){params.push(("pageToken",t.as_str()))};let url=Self::url(None,&params)?;
            let page=c::strict_json(c::request(self.request(reqwest::Method::GET,url),&[200],c::MAX_JSON,None,false)?)?;if !page.is_object()||page.get("incompleteSearch").is_some_and(|x|x!=false){return v::fail("Incomplete Google Drive listing.")}
            let rows=page["files"].as_array().ok_or_else(||VaultError("Unexpected Google Drive listing.".into()))?;all.extend(rows.iter().cloned());if all.len()>c::MAX_OBJECTS{return v::fail("Too many current archives in Google Drive. Nothing was removed.")}
            token=page_token(&page["nextPageToken"])?;let Some(t)=token.as_ref()else{return Ok(all)};if !seen.insert(t.clone()){return v::fail("Unexpected Google Drive pagination.")}
        }v::fail("Google Drive listing exceeded its safe pagination limit.")
    }
    fn get_raw(&self,id:&str)->VaultResult<Value>{c::strict_json(c::request(self.request(reqwest::Method::GET,Self::url(Some(id),&[("fields",FIELDS)])?),&[200],c::MAX_JSON,None,false)?) }
    fn fresh_list(&mut self,old:&[RemoteMeta],id:&str,d:&Digests)->VaultResult<(Option<RemoteMeta>,Option<u64>)>{let old_by:BTreeMap<_,_>=old.iter().map(|m|(m.id.clone(),m)).collect();let mut seen=BTreeSet::new();let mut new=(None,None);
        for row in self.rows()?{let key=ident(&row["id"])?;if !seen.insert(key.clone()){return v::fail(c::STALE)};if key==id{new=new_meta(&row,id,d)?}else if let Some(prior)=old_by.get(&key){if metadata(&row)?!=**prior{return v::fail(c::STALE)}}else{return v::fail(c::STALE)}}
        if old.iter().any(|m|!seen.contains(&m.id)){return v::fail(c::STALE)}for m in old{if self.get(&m.id)?!=*m{return v::fail(c::STALE)}}Ok(new)
    }
    fn fresh_get(&self,id:&str,d:&Digests)->VaultResult<(Option<RemoteMeta>,Option<u64>)>{match self.get_raw(id){Ok(row)=>new_meta(&row,id,d),Err(e)if e.0==c::STALE=>Ok((None,None)),Err(e)=>Err(e)}}
}
impl Transport for GoogleTransport {
    fn name(&self)->&str{"google"}
    fn list(&mut self)->VaultResult<Vec<RemoteMeta>>{self.rows()?.iter().map(metadata).collect()}
    fn get(&mut self,id:&str)->VaultResult<RemoteMeta>{metadata(&self.get_raw(id)?)}
    fn download(&mut self,id:&str,sink:&mut dyn Write,limit:u64)->VaultResult<()>{c::request(self.request(reqwest::Method::GET,Self::url(Some(id),&[("alt","media")])?),&[200],limit.min(c::MAX_ARCHIVE),Some(sink),false)?;Ok(())}
    fn create(&mut self,path:&Path,d:&Digests,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Receipt>{
        let boundary=format!("vicevault-{}",Uuid::new_v4().simple());let meta=json!({"name":v::CURRENT_ARCHIVE,"parents":["appDataFolder"],"mimeType":"application/zip"});
        let prefix=format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/zip\r\n\r\n").into_bytes();let suffix=format!("\r\n--{boundary}--\r\n").into_bytes();
        let (source,stamp)=v::open_regular(path,c::MAX_ARCHIVE,None)?;let finish=source.try_clone()?;let len=prefix.len()as u64+d.bytes+suffix.len()as u64;let body=Cursor::new(prefix).chain(source).chain(Cursor::new(suffix));let mut url=Url::parse(UPLOAD).map_err(|_|VaultError("Invalid fixed provider URL.".into()))?;url.query_pairs_mut().append_pair("uploadType","multipart").append_pair("fields",FIELDS);
        let req=self.request(reqwest::Method::POST,url).header("Content-Type",format!("multipart/related; boundary=\"{boundary}\"")).body(Body::sized(body,len));guard()?;let row=c::strict_json(c::request(req,&[200,201],c::MAX_JSON,None,false)?)?;v::finish_regular(path,&finish,&stamp,c::MAX_ARCHIVE)?;
        let id=ident(&row["id"])?;let(_,version)=new_meta(&row,&id,d)?;Ok(Receipt{id,version})
    }
    fn retire(&mut self,old:&RemoteMeta)->VaultResult<()>{c::request(self.request(reqwest::Method::DELETE,Self::url(Some(&old.id),&[])?),&[204],0,None,false)?;Ok(())}
    fn settle_created(&mut self,work:&Path,receipt:&Receipt,old:&[RemoteMeta],d:&Digests)->VaultResult<Candidate>{
        if old.iter().any(|m|m.id==receipt.id){return v::fail("Unexpected existing Google Drive object returned. No prior archive was removed.")}let mut high=receipt.version.unwrap_or(0);
        for delay in FRESH_WAIT{if delay!=0{std::thread::sleep(Duration::from_millis(delay))};let(list,lv)=self.fresh_list(old,&receipt.id,d)?;let(got,gv)=self.fresh_get(&receipt.id,d)?;high=high.max(lv.unwrap_or(0)).max(gv.unwrap_or(0));let(Some(list),Some(got))=(list,got)else{continue};if list!=got||got.version!=Some(high){continue}
            let (archive,manifest)=match c::download_bytes(self,work,&receipt.id,d){Ok(r)=>r,Err(e)if e.0==c::STALE=>continue,Err(e)=>return Err(e)};
            let(post,pv)=self.fresh_get(&receipt.id,d)?;high=high.max(pv.unwrap_or(0));let Some(post)=post else{continue};if post.version!=Some(high){continue}
            let(final_list,lv)=self.fresh_list(old,&receipt.id,d)?;let(final_get,gv)=self.fresh_get(&receipt.id,d)?;high=high.max(lv.unwrap_or(0)).max(gv.unwrap_or(0));let(Some(final_list),Some(final_get))=(final_list,final_get)else{continue};
            if final_list==final_get&&final_get.version==Some(high)&&(final_get==post&&post==got||final_get.sha.as_deref()==Some(&d.sha)){return Ok(Candidate{meta:final_get,restore_archive:None,archive,manifest,sha:d.sha.clone()})}
        }v::fail("Google Drive upload exists or may still be settling. Refresh before retrying; no prior archive was removed.")
    }
}
pub type DriveSync=CloudSync<GoogleTransport>;
impl CloudSync<GoogleTransport>{pub fn new(token:&str)->VaultResult<Self>{Ok(Self::from_transport(GoogleTransport::new(token)?))}}

#[cfg(test)]mod tests{
use super::*;
fn row()->Value{json!({"id":"synthetic_id-123","name":v::CURRENT_ARCHIVE,"mimeType":"application/zip","spaces":["appDataFolder"],"trashed":false,"version":"1","size":"100","md5Checksum":"a".repeat(32),"sha256Checksum":"b".repeat(64)})}
#[test]fn google_metadata_scope_and_size_strict(){let r=row();assert!(metadata(&r).is_ok());for(k,value)in[("spaces",json!(["drive"])),("mimeType",json!("application/vnd.google-apps.shortcut")),("id",json!("../../outside")),("trashed",json!(true)),("size",json!((c::MAX_ARCHIVE+1).to_string())),("version",json!(1)),("sha256Checksum",json!("wrong"))]{let mut bad=r.clone();bad[k]=value;assert!(metadata(&bad).is_err(),"{k}")}}
#[test]fn google_receipt_partial_only_new_exact_identity_and_checksum(){let d=Digests{bytes:100,md5:"a".repeat(32),sha:"b".repeat(64)};let partial=json!({"id":"synthetic_id-123","version":"1"});assert_eq!(new_meta(&partial,"synthetic_id-123",&d).unwrap(),(None,Some(1)));let mut r=row();r["version"]=json!("3");assert_eq!(new_meta(&r,"synthetic_id-123",&d).unwrap().0.unwrap().version,Some(3));r["sha256Checksum"]=json!("c".repeat(64));assert!(new_meta(&r,"synthetic_id-123",&d).is_err());assert!(new_meta(&partial,"other-id",&d).is_err())}
#[test]fn fixed_google_paths_and_page_token_no_path_injection(){let u=GoogleTransport::url(Some("synthetic_id-123"),&[("alt","media")]).unwrap();assert_eq!(u.host_str(),Some("www.googleapis.com"));assert_eq!(u.path(),"/drive/v3/files/synthetic_id-123");assert_eq!(u.query(),Some("alt=media"));assert!(GoogleTransport::url(Some("../bad"),&[]).is_err());assert!(page_token(&json!("abc+%/=")).is_ok());assert!(page_token(&json!("https://evil.invalid/?x=1")).is_err());}
}
