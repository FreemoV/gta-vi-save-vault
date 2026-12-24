//! Read-only parser for an already plaintext JSAV v3 file.
//! Factual layout: ragetools/openrage@5f5c0d5, crates/io/or-io/src/gta6/save/mod.rs,
//! and Leonida/docs/saves.md@d381c1a. This independently written parser does
//! not decode ASAV, run a title image, access files, or establish authenticity.
//! Consumers must tie the supplied bytes to their selected active save source.
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use serde::de::{self, MapAccess, SeqAccess, Visitor};
use serde::Deserialize;
use serde_json::{Number, Value, value::RawValue};
use zeroize::Zeroize;
use sha2::{Digest, Sha256};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_BLOCKS: usize = 4096;
const ENTRY_BYTES: usize = 20;
// Enforce aggregate and local JSON budgets before serde can allocate any
// containers or decoded strings. Scanner has no heap allocation and does not
// interpret values; serde subsequently enforces exact JSON grammar and UTF-8.
const MAX_JSON_NODES:usize=300_000;
const MAX_CONTAINER_ENTRIES:usize=65_536;
const MAX_STRING_TOKEN:usize=512*1024;
const MAX_DEPTH:usize=96;
struct Scan<'a>{bytes:&'a[u8],i:usize,nodes:usize}
impl<'a> Scan<'a>{
    fn peek(&self)->Option<u8>{self.bytes.get(self.i).copied()}
    fn ws(&mut self){while matches!(self.peek(),Some(b' '|b'\t'|b'\r'|b'\n')){self.i+=1}}
    fn step(&mut self,c:u8)->Result<(),PlainError>{self.ws();if self.peek()!=Some(c){return Err(PlainError::Json)}self.i+=1;Ok(())}
    fn node(&mut self)->Result<(),PlainError>{self.nodes+=1;if self.nodes>MAX_JSON_NODES{Err(PlainError::Limit)}else{Ok(())}}
    fn string(&mut self)->Result<(),PlainError>{
        self.step(b'"')?;let start=self.i;
        loop{
            if self.i-start>MAX_STRING_TOKEN{return Err(PlainError::Limit)}
            match self.peek().ok_or(PlainError::Json)?{
                b'"'=>{self.i+=1;return Ok(())},
                b'\\'=>{self.i+=1;let _=self.peek().ok_or(PlainError::Json)?;self.i+=1;},
                0..=31=>return Err(PlainError::Json),
                _=>self.i+=1
            }
        }
    }
    fn value(&mut self,depth:usize)->Result<(),PlainError>{
        if depth>MAX_DEPTH{return Err(PlainError::Limit)}
        self.ws();self.node()?;
        match self.peek().ok_or(PlainError::Json)?{
            b'"'=>self.string(),
            b'{'|b'['=>{
                let object=self.peek()==Some(b'{');
                let end=if object{b'}'}else{b']'};self.i+=1;self.ws();
                if self.peek()==Some(end){self.i+=1;return Ok(())}
                let mut entries=0usize;
                loop{
                    entries+=1;
                    if entries>MAX_CONTAINER_ENTRIES{return Err(PlainError::Limit)}
                    if object{self.node()?;self.string()?;self.step(b':')?;}
                    self.value(depth+1)?;self.ws();
                    match self.peek(){
                        Some(c) if c==end=>{self.i+=1;return Ok(())},
                        Some(b',')=>self.i+=1,
                        _=>return Err(PlainError::Json)
                    }
                }
            },
            _=>{
                // Only bound scalar token length; strict serde parsing will
                // reject invalid number/literal spellings, escapes and grammar.
                let start=self.i;
                while let Some(c)=self.peek(){
                    if matches!(c,b' '|b'\t'|b'\r'|b'\n'|b','|b']'|b'}'){break}
                    self.i+=1;
                    if self.i-start>128{return Err(PlainError::Limit)}
                }
                if self.i==start{return Err(PlainError::Json)}
                Ok(())
            }
        }
    }
}
fn preflight(bytes:&[u8])->Result<(),PlainError>{
    if bytes.len()>MAX_BYTES{return Err(PlainError::Limit)}
    let mut scan=Scan{bytes,i:0,nodes:0};scan.value(0)?;scan.ws();
    if scan.i!=bytes.len(){return Err(PlainError::Json)}
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group { Code, Script }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainError { Format, Limit, Index, Padding, Text, Json, Identity, Duplicate }
impl fmt::Display for PlainError {
    fn fmt(&self, f:&mut fmt::Formatter<'_>)->fmt::Result { write!(f, "Plain JSAV validation failed: {self:?}") }
}
impl std::error::Error for PlainError {}

pub struct PlainStory {
    sha256: String,
    blocks: BTreeMap<(Group,u32), Value>,
    code_count: usize,
    script_count: usize,
    quarantined_count: usize,
}
fn word(b:&[u8], at:usize)->Result<u32, PlainError> {
    Ok(u32::from_le_bytes(b.get(at..at.checked_add(4).ok_or(PlainError::Limit)?)
        .ok_or(PlainError::Index)?.try_into().map_err(|_|PlainError::Index)?))
}
fn parse_hash(s:&str)->Option<u32>{
    let d=s.strip_prefix("$0x")?;
    if d.len()!=8 || !d.bytes().all(|b|b.is_ascii_hexdigit()) {return None;}
    u32::from_str_radix(d,16).ok()
}
// serde_json::Value alone silently accepts duplicate map keys. Build a strict
// nested representation using the default serde_json recursion limit.
struct Unique(Value);
impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value=Unique;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {f.write_str("a JSON value with unique keys")}
            fn visit_bool<E:de::Error>(self,v:bool)->Result<Unique,E>{Ok(Unique(Value::Bool(v)))}
            fn visit_i64<E:de::Error>(self,v:i64)->Result<Unique,E>{Ok(Unique(Value::Number(Number::from(v))))}
            fn visit_u64<E:de::Error>(self,v:u64)->Result<Unique,E>{Ok(Unique(Value::Number(Number::from(v))))}
            fn visit_f64<E:de::Error>(self,v:f64)->Result<Unique,E>{
                Number::from_f64(v).map(|v|Unique(Value::Number(v))).ok_or_else(||E::custom("nonfinite"))
            }
            fn visit_str<E:de::Error>(self,v:&str)->Result<Unique,E>{Ok(Unique(Value::String(v.to_owned())))}
            fn visit_string<E:de::Error>(self,v:String)->Result<Unique,E>{Ok(Unique(Value::String(v)))}
            fn visit_none<E:de::Error>(self)->Result<Unique,E>{Ok(Unique(Value::Null))}
            fn visit_unit<E:de::Error>(self)->Result<Unique,E>{Ok(Unique(Value::Null))}
            fn visit_seq<A:SeqAccess<'de>>(self,mut a:A)->Result<Unique,A::Error>{
                let mut out=Vec::new();
                while let Some(v)=a.next_element::<Unique>()? {out.push(v.0);}
                Ok(Unique(Value::Array(out)))
            }
            fn visit_map<A:MapAccess<'de>>(self,mut a:A)->Result<Unique,A::Error>{
                let mut out=serde_json::Map::new();
                while let Some((k,v))=a.next_entry::<String,Unique>()?{
                    if out.insert(k,v.0).is_some(){return Err(de::Error::custom("duplicate key"));}
                }
                Ok(Unique(Value::Object(out)))
            }
        }
        d.deserialize_any(V)
    }
}
fn strict_json(bytes:&[u8])->Result<Value,PlainError>{
    preflight(bytes)?;
    std::str::from_utf8(bytes).map_err(|_|PlainError::Text)?;
    let v:Unique=serde_json::from_slice(bytes).map_err(|e|if e.is_data()&&e.to_string().starts_with("duplicate key"){PlainError::Duplicate}else{PlainError::Json})?;
    Ok(v.0)
}


fn raw_blocks<'de,D:serde::Deserializer<'de>>(d:D)->Result<Vec<&'de RawValue>,D::Error>{
    struct B;
    impl<'de> Visitor<'de> for B{
        type Value=Vec<&'de RawValue>;
        fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("bounded story block array")}
        fn visit_seq<A:SeqAccess<'de>>(self,mut a:A)->Result<Self::Value,A::Error>{
            let mut out=Vec::with_capacity(a.size_hint().unwrap_or(0).min(MAX_BLOCKS));
            while let Some(v)=a.next_element::<&'de RawValue>()?{
                if out.len()>=MAX_BLOCKS{return Err(de::Error::custom("block budget exceeded"))}
                out.push(v);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(B)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStory<'a>{
    #[serde(rename="CodeSaveBlocks",borrow,deserialize_with="raw_blocks")] code:Vec<&'a RawValue>,
    #[serde(rename="ScriptSaveBlocks",borrow,deserialize_with="raw_blocks")] script:Vec<&'a RawValue>,
}
// Reject duplicates at schema/index wrapper level. Nested duplicate keys are
// handled separately: the entire affected block is quarantined, never last-wins.
struct RawMap<'a>(BTreeMap<String,&'a RawValue>);
impl<'de> Deserialize<'de> for RawMap<'de>{
    fn deserialize<D:serde::Deserializer<'de>>(d:D)->Result<Self,D::Error>{
        struct R;
        impl<'de> Visitor<'de> for R{
            type Value=RawMap<'de>;
            fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("unique wrapper object")}
            fn visit_map<A:MapAccess<'de>>(self,mut a:A)->Result<Self::Value,A::Error>{
                let mut out=BTreeMap::new();
                while let Some((k,v))=a.next_entry::<String,&'de RawValue>()?{
                    if !out.is_empty(){return Err(de::Error::custom("wrapper must be singleton"));} out.insert(k,v);
                }
                Ok(RawMap(out))
            }
        }
        d.deserialize_map(R)
    }
}
fn raw_singleton(s:&str)->Result<(String,&RawValue),PlainError>{
    let RawMap(mut m)=serde_json::from_str::<RawMap<'_>>(s).map_err(|_|PlainError::Identity)?;
    if m.len()!=1{return Err(PlainError::Identity)}
    m.pop_first().ok_or(PlainError::Identity)
}
fn wipe(v:&mut Value){
    match v{
        Value::String(s)=>s.zeroize(),
        Value::Array(a)=>for item in a.iter_mut(){wipe(item)},
        Value::Object(o)=>for(mut k,mut item)in std::mem::take(o){k.zeroize();wipe(&mut item)},
        _=>{}
    }
    *v=Value::Null;
}
impl Drop for PlainStory{
    fn drop(&mut self){for v in self.blocks.values_mut(){wipe(v)}self.sha256.zeroize();}
}
impl PlainStory {
    pub fn parse(bytes:&[u8])->Result<Self,PlainError> {
        if bytes.len()>MAX_BYTES {return Err(PlainError::Limit);}
        if bytes.get(..4)!=Some(b"JSAV") || word(bytes,4)?!=3 {return Err(PlainError::Format);}
        let code_count=word(bytes,8)? as usize;
        let script_count=word(bytes,12)? as usize;
        let count=code_count.checked_add(script_count).ok_or(PlainError::Limit)?;
        if count==0 || count>MAX_BLOCKS {return Err(PlainError::Limit);}
        let index_end=16+count*ENTRY_BYTES;
        let body_start=(index_end+15)&!15usize;
        if bytes.get(index_end..body_start).filter(|p|p.iter().all(|b|*b==0)).is_none(){
            return Err(PlainError::Padding);
        }
        if bytes.len()%16!=0 {return Err(PlainError::Padding);}
        let body=bytes.get(body_start..).ok_or(PlainError::Index)?;
        let text_len=body.iter().rposition(|b|*b!=0).map(|i|i+1).ok_or(PlainError::Json)?;
        if body.len()-text_len>16 {return Err(PlainError::Padding);}
        let end=body_start+text_len;
        preflight(&bytes[body_start..end])?;
        let text=std::str::from_utf8(&bytes[body_start..end]).map_err(|_|PlainError::Text)?;
        let doc:RawStory<'_>=serde_json::from_str(text).map_err(|_|PlainError::Json)?;
        let code=&doc.code;let script=&doc.script;
        if code.len()!=code_count || script.len()!=script_count {return Err(PlainError::Identity);}
        let mut blocks=BTreeMap::new();
        let mut seen=HashSet::new();
        let mut quarantined_count=0;
        let mut group_hashes=[None,None];
        let mut previous_end=body_start;
        for (i,expected) in code.iter().chain(script).enumerate(){
            let e=16+i*ENTRY_BYTES;
            let hash=word(bytes,e)?;
            let start=word(bytes,e+12)? as usize;
            let size=word(bytes,e+16)? as usize;
            let block_end=start.checked_add(size).ok_or(PlainError::Index)?;
            if start<previous_end || size==0 || block_end>end {return Err(PlainError::Index);}
            // The interval must itself parse as the corresponding object. This rejects
            // pointers into delimiters, forged duplicate/overlapping ranges, or a stale index.
            let indexed=std::str::from_utf8(&bytes[start..block_end]).map_err(|_|PlainError::Text)?;
            if indexed.trim()!=expected.get().trim(){return Err(PlainError::Identity);}
            let (g,inner)=raw_singleton(indexed)?;
            let (k,data)=raw_singleton(inner.get())?;
            let gid=parse_hash(&g).ok_or(PlainError::Identity)?;
            if parse_hash(&k)!=Some(hash){return Err(PlainError::Identity);}
            let grp=if i<code_count{0}else{1};
            match group_hashes[grp]{
                Some(previous) if previous!=gid => return Err(PlainError::Identity),
                None => group_hashes[grp]=Some(gid),
                _=>{}
            }
            let category=if grp==0{Group::Code}else{Group::Script};
            if !seen.insert((category,hash)){return Err(PlainError::Identity);}
            match strict_json(data.get().as_bytes()){
                Ok(v) if v.is_object()=>{blocks.insert((category,hash),v);}
                Err(PlainError::Duplicate)=>{quarantined_count+=1;}
                _=>return Err(PlainError::Json)
            }
            previous_end=block_end;
        }
        if let [Some(a),Some(b)]=group_hashes {if a==b{return Err(PlainError::Identity);}}
        Ok(Self {
            sha256: format!("{:x}",Sha256::digest(bytes)),
            blocks,code_count,script_count,quarantined_count
        })
    }
    pub fn code_len(&self)->usize{self.code_count}
    pub fn script_len(&self)->usize{self.script_count}
    pub fn quarantined_len(&self)->usize{self.quarantined_count}
    pub fn block(&self,group:Group,hash:u32)->Option<&Value>{self.blocks.get(&(group,hash))}
}

#[cfg(test)]
mod tests{
    use super::*;
    fn fixture()->Vec<u8>{fixture_with(br#"{"$0x11223344":{"$0x00000005":{"coins":13}}}"#)}
    fn fixture_with(code:&[u8])->Vec<u8>{
        let mut b=vec![0u8;64];
        b[0..4].copy_from_slice(b"JSAV"); b[4..8].copy_from_slice(&3u32.to_le_bytes());
        b[8..12].copy_from_slice(&1u32.to_le_bytes());b[12..16].copy_from_slice(&1u32.to_le_bytes());
        let blocks=[code,
                    br#"{"$0x55667788":{"$0x00000006":{"found":true}}}"#.as_slice()];
        for (i,part) in blocks.iter().enumerate(){
           b.extend_from_slice(if i==0 {br#"{"CodeSaveBlocks":["#.as_slice()} else {br#"],"ScriptSaveBlocks":["#.as_slice()});
           let start=b.len() as u32;
           b.extend_from_slice(part);
           let at=16+i*20;
           for (j,w) in [5+i as u32,1,0,start,part.len() as u32].iter().enumerate(){b[at+j*4..at+j*4+4].copy_from_slice(&w.to_le_bytes());}
        }
        b.extend_from_slice(b"]}");
        b.resize((b.len()+15)&!15,0);
        b
    }
    #[test]fn valid(){ let b=fixture();let p=PlainStory::parse(&b).unwrap();
    assert_eq!(p.code_len(),1);assert_eq!(p.script_len(),1);assert_eq!(p.block(Group::Code,5).unwrap()["coins"],13);
    assert_eq!(p.sha256.len(),64);assert!(p.block(Group::Script,5).is_none());}
    #[test]fn duplicate_nested_quarantines_only_affected_block(){
        let b=fixture_with(br#"{"$0x11223344":{"$0x00000005":{"coins":1,"coins":13}}}"#);
        let p=PlainStory::parse(&b).unwrap();
        assert_eq!(p.quarantined_len(),1);assert!(p.block(Group::Code,5).is_none());
        assert_eq!(p.block(Group::Script,6).unwrap()["found"],true);
    }
    #[test]fn duplicate_wrapper_rejected(){
        let b=fixture_with(br#"{"$0x11223344":{"$0x00000005":{},"$0x00000005":{}}}"#);
        assert!(PlainStory::parse(&b).is_err());
    }
    #[test]fn preflight_rejects_excessive_array_before_serde(){
        let text=format!("[{}]",vec!["0";MAX_CONTAINER_ENTRIES+1].join(","));
        assert!(matches!(preflight(text.as_bytes()),Err(PlainError::Limit)));
    }
    #[test]fn preflight_rejects_aggregate_nodes_across_small_arrays(){
        let part=format!("[{}]",vec!["0";30_000].join(","));
        let text=format!("[{}]",vec![part;11].join(","));
        assert!(matches!(preflight(text.as_bytes()),Err(PlainError::Limit)));
    }
    #[test]fn preflight_rejects_deep_and_long_tokens(){
        let deep=format!("{}0{}","[".repeat(MAX_DEPTH+1),"]".repeat(MAX_DEPTH+1));
        assert!(matches!(preflight(deep.as_bytes()),Err(PlainError::Limit)));
        let string=format!("\"{}\"", "a".repeat(MAX_STRING_TOKEN+1));
        assert!(matches!(preflight(string.as_bytes()),Err(PlainError::Limit)));
        let scalar="0".repeat(129);
        assert!(matches!(preflight(scalar.as_bytes()),Err(PlainError::Limit)));
    }
    #[test]fn scanner_rejects_invalid_structure_and_accepts_escaped_delimiters(){
        assert!(preflight(br#"{"a":[1,{"b":"\"{}[],"},null]}"#).is_ok());
        for v in [b"[1,".as_slice(),b"{\"a\":1,}",b"[] []",b"[[1]]]",b"{\"x\" 1}"]{assert!(preflight(v).is_err());}
        assert!(strict_json(b"[falsee]").is_err()); // exact parser remains authority
    }
    #[test]fn raw_block_array_cap_before_push(){
        let doc=format!("{{\"CodeSaveBlocks\":[{}],\"ScriptSaveBlocks\":[]}}",vec!["{}";MAX_BLOCKS+1].join(","));
        assert!(serde_json::from_str::<RawStory>(&doc).is_err());
    }
    #[test]fn no_asav(){assert!(PlainStory::parse(b"ASAV").is_err());}
    #[test]fn index_overflow(){let mut b=fixture();b[8..12].copy_from_slice(&u32::MAX.to_le_bytes());assert!(PlainStory::parse(&b).is_err());}
    #[test]fn overlap(){let mut b=fixture();let x=b[28..32].to_vec();b[48..52].copy_from_slice(&x);assert!(PlainStory::parse(&b).is_err());}
    #[test]fn mismatched_index_id(){let mut b=fixture();b[16]=9;assert!(PlainStory::parse(&b).is_err());}
    #[test]fn bad_utf8(){let mut b=fixture();let at=word(&b,28).unwrap() as usize;b[at+5]=0xff;assert!(PlainStory::parse(&b).is_err());}
    #[test]fn duplicates(){assert!(strict_json(br#"{"a":{"x":1,"x":2}}"#).is_err());}
    #[test]fn bad_padding(){let mut b=fixture();b[56]=9;assert!(PlainStory::parse(&b).is_err());}
    #[test]fn no_mutation(){let b=fixture();let orig=b.clone();let _=PlainStory::parse(&b);assert_eq!(b,orig);}
}

pub mod framing;

mod ops;

mod model;

mod auth;

mod body;


