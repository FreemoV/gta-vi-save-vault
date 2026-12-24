//! Yandex Disk REST API, only the user's app:/ folder and immutable current
//! UUID archive names. The uploader/downloader allowlist includes the exact
//! provider family validated by the live Windows pilot of the Python app.
use crate::{cloud::{self as c,CloudSync,Transport,RemoteMeta,Receipt,Digests,HttpBody},
            vault_core::{self as v,VaultResult,VaultError}};
use reqwest::blocking::{Client,Body,RequestBuilder};
use serde_json::Value;
use std::{io::Write,path::Path,collections::BTreeSet,sync::OnceLock};
use regex::Regex;
use sha2::{Digest,Sha256};
use url::Url;
use uuid::Uuid;

pub const SCOPE:&str="cloud_api:disk.app_folder";
const API:&str="https://cloud-api.yandex.net/v1/disk/resources";
const FIELDS:&str="name,path,type,mime_type,size,md5,sha256,created,modified,revision,resource_id";
const PAGE_SIZE:usize=20;

fn name_re()->&'static Regex{static RE:OnceLock<Regex>=OnceLock::new();RE.get_or_init(||Regex::new(r"^vice-city-current-[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}\.zip$").expect("constant regexp"))}
fn uploader_re()->&'static Regex {static RE:OnceLock<Regex>=OnceLock::new();RE.get_or_init(||Regex::new(r"^(?:uploader[0-9a-z-]{1,32}\.dst\.yandex\.net|uploader(?:[0-9][a-z0-9]{0,31})?\.disk\.yandex\.net)$").expect("constant regexp"))}
fn storage_re()->&'static Regex {static RE:OnceLock<Regex>=OnceLock::new();RE.get_or_init(||Regex::new(r"^(?:[a-z0-9][a-z0-9-]{0,62}\.)+storage\.yandex\.net$").expect("constant regexp"))}
fn name(s:&str)->VaultResult<&str>{if !name_re().is_match(s)||s.contains(['\n','\r']){return v::fail("Unexpected Yandex Disk current archive name.")}Ok(s)}
fn path(n:&str)->VaultResult<String>{Ok(format!("app:/{}",name(n)?))}
fn text<'a>(row:&'a Value,k:&str)->VaultResult<&'a str>{row[k].as_str().ok_or_else(||VaultError("Unexpected Yandex Disk object metadata.".into()))}
fn timestamp(s:&str)->VaultResult<&str>{if !(10..=48).contains(&s.len())||chrono::DateTime::parse_from_rfc3339(s).is_err(){return v::fail("Unexpected Yandex Disk object timestamp.")}Ok(s)}
fn folder_path(s:&str)->VaultResult<&str>{let Some(tail)=s.strip_prefix("disk:/")else{return v::fail("Unexpected Yandex Disk app folder metadata.")};if s.len()>4096||tail.split('/').count()<2||tail.split('/').any(|p|p.is_empty()||p=="."||p==".."||p.contains(['\\',':'])||p.chars().any(|c|c.is_control())){return v::fail("Unexpected Yandex Disk app folder metadata.")}Ok(s)}
fn entry_name(row:&Value)->VaultResult<&str>{let s=text(row,"name")?;if !(1..=255).contains(&s.len())||s.contains(['/','\\'])||s.chars().any(|x|x.is_control()){return v::fail("Invalid Yandex Disk app folder listing.")}Ok(s)}
fn md5(s:&str)->VaultResult<&str>{if c::valid_md5(s){Ok(s)}else{v::fail("Unexpected Yandex Disk checksum.")}}
fn sha(s:&str)->VaultResult<&str>{if v::valid_hash(s){Ok(s)}else{v::fail("Unexpected Yandex Disk checksum.")}}
fn metadata(row:&Value)->VaultResult<RemoteMeta>{
    if row["type"]!="file"||!matches!(row["mime_type"].as_str(),Some("application/zip"|"application/octet-stream")){return v::fail("Unexpected file in Yandex Disk current archive listing.")}
    let n=name(text(row,"name")?)?;let p=text(row,"path")?;let (root,base)=p.rsplit_once('/').ok_or_else(||VaultError("Unexpected Yandex Disk object path.".into()))?;folder_path(root)?;if base!=n{return v::fail("Unexpected Yandex Disk object path.")}
    let bytes=row["size"].as_u64().ok_or_else(||VaultError("Unexpected Yandex Disk object size.".into()))?;let modified=timestamp(text(row,"modified")?)?;let created=timestamp(text(row,"created")?)?;
    let version=if row["revision"].is_null(){None}else{Some(row["revision"].as_u64().filter(|n|*n<=i64::MAX as u64).ok_or_else(||VaultError("Unexpected Yandex Disk object revision.".into()))?)};
    let resource=if row["resource_id"].is_null(){None}else{let s=text(row,"resource_id")?;if !(1..=512).contains(&s.len())||!s.bytes().all(|b|(33..=126).contains(&b)){return v::fail("Unexpected Yandex Disk object identifier.")}Some(s)};
    let meta=RemoteMeta{id:n.to_string(),bytes,md5:md5(text(row,"md5")?)?.into(),sha:if row["sha256"].is_null(){None}else{Some(sha(text(row,"sha256")?)?.into())},version,identity:v::hex(&Sha256::digest(serde_json::to_vec(&(p,created,modified,resource,version))?))};c::validate_meta(&meta)?;Ok(meta)
}
#[derive(Clone,Copy,PartialEq,Eq)]enum Role{Api,Upload,Download,Storage}
fn allowed(url:&Url,role:Role)->bool{let Some(host)=url.host_str()else{return false};if url.scheme()!="https"||url.port_or_known_default()!=Some(443)||!url.username().is_empty()||url.password().is_some()||url.fragment().is_some()||!url.path().starts_with('/')||url.path().starts_with("//")||host.len()>253{return false}
    match role{Role::Api=>host=="cloud-api.yandex.net"&&matches!(url.path(),"/v1/disk/resources"|"/v1/disk/resources/upload"|"/v1/disk/resources/download"),Role::Upload=>uploader_re().is_match(host)&&url.path().starts_with("/upload-target/"),Role::Download=>matches!(host,"downloader.dst.yandex.ru"|"downloader.disk.yandex.ru"|"downloader.disk.yandex.net")&&url.path().starts_with("/disk/"),Role::Storage=>storage_re().is_match(host)} }
fn signed(raw:&str,role:Role)->VaultResult<Url>{let lower=raw.to_ascii_lowercase();if raw.is_empty()||raw.len()>8192||raw.bytes().any(|b|!(33..=126).contains(&b))||raw.contains('\\')||["%00","%0a","%0d"].iter().any(|x|lower.contains(x)){return v::fail("Unexpected Yandex Disk storage link; request stopped.")};let url=Url::parse(raw).map_err(|_|VaultError("Unexpected Yandex Disk storage link; request stopped.".into()))?;if !allowed(&url,role){return v::fail("Yandex Disk returned an unrecognized storage host; request stopped.")}Ok(url)}
fn link(row:&Value,method:&str,role:Role)->VaultResult<Url>{if row["method"]!=method||row["templated"]!=false{return v::fail("Unexpected Yandex Disk signed link response.")};signed(text(row,"href")?,role)}

pub struct YandexTransport{client:Client,token:String,root_path:Option<String>}
impl YandexTransport{
    pub fn new(token:&str)->VaultResult<Self>{c::validate_token(token)?;Ok(Self{client:c::http_client()?,token:token.into(),root_path:None})}
    fn api_url(route:&str,params:&[(&str,&str)])->VaultResult<Url>{if !matches!(route,""|"/upload"|"/download"){return v::fail("Unexpected provider API request.")};let mut url=Url::parse(&format!("{API}{route}")).map_err(|_|VaultError("Invalid fixed provider URL.".into()))?;url.query_pairs_mut().extend_pairs(params.iter().copied());Ok(url)}
    fn request(&self,method:reqwest::Method,url:Url,role:Role)->VaultResult<RequestBuilder>{if !allowed(&url,role){return v::fail("Unexpected Yandex Disk request host.")};let mut q=self.client.request(method,url).header("Accept-Encoding","identity").header("User-Agent","ViceCitySaveVault/1");
        if role==Role::Api{q=q.header("Accept","application/json").header("Content-Type","application/json")};if matches!(role,Role::Api|Role::Download){q=q.header("Authorization",format!("OAuth {}",self.token))}Ok(q)}
    fn api_get(&self,route:&str,params:&[(&str,&str)])->VaultResult<Value>{c::strict_json(c::request(self.request(reqwest::Method::GET,Self::api_url(route,params)?,Role::Api)?,&[200],c::MAX_JSON,None,false)?) }
    fn rows(&mut self)->VaultResult<Vec<Value>>{let mut all=vec![];let mut seen=BTreeSet::new();let mut offset=0usize;let mut total=None;let mut root=None::<String>;
        let fields=format!("path,type,_embedded.path,_embedded.offset,_embedded.limit,_embedded.total,{}",FIELDS.split(',').map(|s|format!("_embedded.items.{s}")).collect::<Vec<_>>().join(","));
        for _ in 0..c::MAX_PAGES{let off=offset.to_string();let page=self.api_get("",&[("path","app:/"),("fields",fields.as_str()),("sort","name"),("offset",&off),("limit","20")])?;if page["type"]!="dir"{return v::fail("Unexpected Yandex Disk app folder listing.")}
            let here=folder_path(text(&page,"path")?)?;if root.as_ref().is_some_and(|r|r!=here){return v::fail(c::STALE)}root=Some(here.to_string());
            let Some(embedded)=page.get("_embedded")else{if offset==0{self.root_path=root;return Ok(vec![])}return v::fail("Incomplete Yandex app folder listing.")};
            let page_limit=embedded["limit"].as_u64().filter(|n|(1..=PAGE_SIZE as u64).contains(n)).ok_or_else(||VaultError("Incomplete Yandex Disk app folder listing.".into()))? as usize;
            let page_total=embedded["total"].as_u64().filter(|n|*n<=(PAGE_SIZE*c::MAX_PAGES)as u64).ok_or_else(||VaultError("Incomplete or excessive Yandex Disk app folder listing.".into()))?as usize;
            let items=embedded["items"].as_array().ok_or_else(||VaultError("Incomplete Yandex Disk app folder listing.".into()))?;
            if embedded["path"].as_str()!=Some(here)||embedded["offset"].as_u64()!=Some(offset as u64)||total.is_some_and(|n|n!=page_total)||items.len()>page_limit||offset+items.len()>page_total||(items.is_empty()&&offset<page_total){return v::fail("Incomplete or changed Yandex Disk app folder listing.")};total=Some(page_total);
            for row in items{let n=entry_name(row)?;if !seen.insert(n.to_string()){return v::fail(c::STALE)}if name_re().is_match(n){if row["path"].as_str()!=Some(format!("{here}/{n}").as_str()){return v::fail("Current archive is outside the expected Yandex Disk app folder.")};all.push(row.clone())}else if n.to_ascii_lowercase().starts_with("vice-city-current"){return v::fail("Unrecognized current archive in Yandex Disk. Review the app folder; nothing was removed.")}}
            if all.len()>c::MAX_OBJECTS{return v::fail("Too many current archives in Yandex Disk. Nothing was removed.")};offset+=items.len();if offset==page_total{self.root_path=root;return Ok(all)}
        }v::fail("Yandex Disk listing exceeded its safe pagination limit.")
    }
    fn get_raw(&self,n:&str)->VaultResult<Value>{let p=path(n)?;let row=self.api_get("",&[("path",&p),("fields",FIELDS)])?;let root=self.root_path.as_ref().ok_or_else(||VaultError("Verify the Yandex app folder first.".into()))?;if row["name"]!=n||row["path"].as_str()!=Some(format!("{root}/{n}").as_str()){return v::fail(c::STALE)}Ok(row)}
}
impl Transport for YandexTransport{
    fn name(&self)->&str{"yandex"}
    fn list(&mut self)->VaultResult<Vec<RemoteMeta>>{self.rows()?.iter().map(metadata).collect()}
    fn get(&mut self,id:&str)->VaultResult<RemoteMeta>{metadata(&self.get_raw(id)?)}
    fn download(&mut self,id:&str,sink:&mut dyn Write,limit:u64)->VaultResult<()>{let p=path(id)?;let row=self.api_get("/download",&[("path",&p),("fields","href,method,templated")])?;let url=link(&row,"GET",Role::Download)?;
        match c::request(self.request(reqwest::Method::GET,url,Role::Download)?,&[200],limit.min(c::MAX_ARCHIVE),Some(sink),true)?{HttpBody::Bytes(_)=>Ok(()),HttpBody::Redirect(href)=>{let url=signed(&href,Role::Storage)?;c::request(self.request(reqwest::Method::GET,url,Role::Storage)?,&[200],limit.min(c::MAX_ARCHIVE),Some(sink),false)?;Ok(())}}
    }
    fn create(&mut self,archive:&Path,d:&Digests,guard:&mut dyn FnMut()->VaultResult<()>)->VaultResult<Receipt>{let n=format!("vice-city-current-{}.zip",Uuid::new_v4());let p=path(&n)?;let(source,stamp)=v::open_regular(archive,c::MAX_ARCHIVE,None)?;let finish=source.try_clone()?;
        let row=self.api_get("/upload",&[("path",&p),("overwrite","false"),("fields","href,method,templated")])?;let url=link(&row,"PUT",Role::Upload)?;
        let req=self.request(reqwest::Method::PUT,url,Role::Upload)?.header("Content-Type","application/zip").body(Body::sized(source,d.bytes));guard()?;c::request(req,&[201],0,None,false)?;v::finish_regular(archive,&finish,&stamp,c::MAX_ARCHIVE)?;
        let meta=self.get(&n)?;if !c::same_bytes(&meta,d){return v::fail("Uploaded Yandex Disk archive does not match local data. No prior archive was removed.")};Ok(Receipt{id:n,version:meta.version})
    }
    fn redownload_before_retire(&self)->bool{true}
    fn retire(&mut self,old:&RemoteMeta)->VaultResult<()>{let p=path(&old.id)?;let digest=md5(&old.md5)?;let url=Self::api_url("",&[("path",&p),("md5",digest),("permanently","false"),("force_async","false")])?;c::request(self.request(reqwest::Method::DELETE,url,Role::Api)?,&[204],0,None,false)?;Ok(())}
}
pub type YandexSync=CloudSync<YandexTransport>;
impl CloudSync<YandexTransport>{pub fn new(token:&str)->VaultResult<Self>{Ok(Self::from_transport(YandexTransport::new(token)?))}}

#[cfg(test)]mod tests{
use super::*;
use serde_json::json;
#[test]fn official_yandex_uploader_downloader_hosts_and_malicious_lookalikes(){for ok in ["https://uploader1d.dst.yandex.net:443/upload-target/test","https://uploader111eagcin.disk.yandex.net/upload-target/test","https://uploader.disk.yandex.net/upload-target/test"]{assert!(signed(ok,Role::Upload).is_ok(),"{ok}")}
    for bad in ["https://uploader111eagcin.disk.yandex.net.evil.invalid/upload-target/test","https://uploader111eagcin.disk.yandex.net@evil.invalid/upload-target/test","http://uploader111eagcin.disk.yandex.net/upload-target/test","https://uploader111eagcin.disk.yandex.net:444/upload-target/test","https://uploader111eagcin.disk.yandex.net/other-target/test","https://uploader111eagcin.disk.yandex.net/upload-target/test#frag","https://ordinary.disk.yandex.net/upload-target/test","https://evil.uploader111eagcin.disk.yandex.net/upload-target/test","https://uploader111eagcin.disk.yandex.net/upload-target/%0d%0aevil"]{assert!(signed(bad,Role::Upload).is_err(),"{bad}")}
    assert!(signed("https://downloader.disk.yandex.ru/disk/test",Role::Download).is_ok());assert!(signed("https://downloader.disk.yandex.net/disk/test",Role::Download).is_ok());assert!(signed("https://mds.storage.yandex.net/test",Role::Storage).is_ok());assert!(signed("https://mds.storage.yandex.net.evil.invalid/test",Role::Storage).is_err());assert!(signed("https://downloader.disk.yandex.ru/disk/test",Role::Storage).is_err());}
#[test]fn explicit_app_folder_name_and_trash_md5_request(){let n=format!("vice-city-current-{}.zip",Uuid::new_v4());let p=path(&n).unwrap();assert_eq!(p,format!("app:/{n}"));assert!(path("../arbitrary.zip").is_err());let md5="a".repeat(32);let u=YandexTransport::api_url("",&[("path",&p),("md5",&md5),("permanently","false"),("force_async","false")]).unwrap();assert_eq!(u.host_str(),Some("cloud-api.yandex.net"));assert_eq!(u.path(),"/v1/disk/resources");let fields:BTreeSet<_>=u.query_pairs().map(|(k,v)|(k.to_string(),v.to_string())).collect();assert!(fields.contains(&("path".into(),p)));assert!(fields.contains(&("md5".into(),md5)));assert!(fields.contains(&("permanently".into(),"false".into())));}
#[test]fn yandex_metadata_strict_scope_relative_path_and_integrity(){let n=format!("vice-city-current-{}.zip",Uuid::new_v4());let root="disk:/Apps/Synthetic Vault";let row=json!({"name":n,"path":format!("{root}/{n}"),"type":"file","mime_type":"application/zip","size":100,"md5":"a".repeat(32),"sha256":"b".repeat(64),"created":"2026-12-24T05:30:00+00:00","modified":"2026-12-24T05:30:00+00:00","revision":1,"resource_id":"fake:object"});assert!(metadata(&row).is_ok());for(k,value)in[("name",json!("other.zip")),("path",json!("disk:/other")),("size",json!(c::MAX_ARCHIVE+1)),("type",json!("dir")),("md5",json!("bad")),("revision",json!(true)),("sha256",json!("bad"))]{let mut bad=row.clone();bad[k]=value;assert!(metadata(&bad).is_err(),"{k}")};assert!(folder_path("disk:/Apps/../Other").is_err());}
}
