//! Exact-build local PE and ASAV v2 framing, read-only.
//! Factual layout references: MIT ragetools/openrage@5f5c0d5,
//! crates/io/or-io/src/gta6/save/{mod,codec/mod,crypto/mod}.rs.
//! This module authenticates the exact supported title alongside frame bounds. The
//! read operation returns only a transient verified PlainStory.
use sha2::{Digest,Sha256};
use std::fmt;
const MAX_IMAGE:usize=256*1024*1024;
const MAX_SAVE:usize=64*1024*1024;
const H:usize=0x170;
const TAG:usize=32;
const SUPPORTED_IMAGE_SHA256:&str="e95020b2fa4a721db3df59fdecf75621730ac559d8835252f6c3b658d5a08993";
const EXPECTED_IMAGE_SIZE:usize=120181760;
#[derive(Clone, Copy, PartialEq, Eq,Debug)]
pub enum FrameError { Build, Header, Length, Section, Arithmetic, Authentication, Unsupported, DecodedStructure(super::PlainError) }
impl fmt::Display for FrameError {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{write!(f,"Encrypted save validation failed: {self:?}")}
}
impl std::error::Error for FrameError {}
fn span(b:&[u8],at:usize,n:usize)->Result<&[u8],FrameError>{
    b.get(at..at.checked_add(n).ok_or(FrameError::Arithmetic)?).ok_or(FrameError::Length)
}
fn u16_at(b:&[u8],at:usize)->Result<u16,FrameError>{Ok(u16::from_le_bytes(span(b,at,2)?.try_into().map_err(|_|FrameError::Length)?))}
fn u32_at(b:&[u8],at:usize)->Result<u32,FrameError>{Ok(u32::from_le_bytes(span(b,at,4)?.try_into().map_err(|_|FrameError::Length)?))}
fn u64_at(b:&[u8],at:usize)->Result<u64,FrameError>{Ok(u64::from_le_bytes(span(b,at,8)?.try_into().map_err(|_|FrameError::Length)?))}
struct Section {rva:u32,raw:usize,raw_len:usize,virtual_len:u32}
pub struct TitleImage<'a>{bytes:&'a[u8],base:u64,sections:Vec<Section>,exception_dir:Option<(u32,usize)>}
impl<'a> TitleImage<'a>{
    pub fn from_supported(bytes:&'a[u8])->Result<Self,FrameError>{
        if bytes.len()!=EXPECTED_IMAGE_SIZE || bytes.len()>MAX_IMAGE ||
           format!("{:x}",Sha256::digest(bytes))!=SUPPORTED_IMAGE_SHA256 {return Err(FrameError::Build)}
        Self::parse_image(bytes)
    }
    fn parse_image(bytes:&'a[u8])->Result<Self,FrameError>{
        if bytes.get(..2)!=Some(b"MZ"){return Err(FrameError::Build)}
        let pe=u32_at(bytes,0x3c)? as usize;
        if span(bytes,pe,4)?!=b"PE\0\0" || u16_at(bytes,pe+4)?!=0x8664{return Err(FrameError::Build)}
        let count=u16_at(bytes,pe+6)? as usize;
        let opt_len=u16_at(bytes,pe+20)? as usize;
        if !(1..=96).contains(&count)||opt_len<0x70{return Err(FrameError::Build)}
        let opt=pe.checked_add(24).ok_or(FrameError::Arithmetic)?;
        span(bytes,opt,opt_len)?;
        if u16_at(bytes,opt)?!=0x20b{return Err(FrameError::Build)}
        let base=u64_at(bytes,opt+24)?;
        let exception_dir=if opt_len>=144 && u32_at(bytes,opt+108)?>3{Some((u32_at(bytes,opt+136)?,u32_at(bytes,opt+140)? as usize))}else{None};
        let table=opt.checked_add(opt_len).ok_or(FrameError::Arithmetic)?;
        span(bytes,table,count.checked_mul(40).ok_or(FrameError::Arithmetic)?)?;
        let mut sections=Vec::with_capacity(count);
        for i in 0..count {
            let at=table+i*40;
            let virt=u32_at(bytes,at+8)?;
            let rva=u32_at(bytes,at+12)?;
            let raw_len=u32_at(bytes,at+16)? as usize;
            let raw=u32_at(bytes,at+20)? as usize;
            if raw_len>0{span(bytes,raw,raw_len)?;}
            let end=rva.checked_add(virt.max(raw_len.try_into().map_err(|_|FrameError::Arithmetic)?)).ok_or(FrameError::Arithmetic)?;
            for s in &sections{
                let s:&Section=s;
                let other_end=s.rva.checked_add(s.virtual_len.max(s.raw_len.try_into().map_err(|_|FrameError::Arithmetic)?)).ok_or(FrameError::Arithmetic)?;
                if rva<other_end && s.rva<end{return Err(FrameError::Section)}
            }
            sections.push(Section{rva,raw,raw_len,virtual_len:virt});
        }
        Ok(Self{bytes,base,sections,exception_dir})
    }
    pub fn image_base(&self)->u64{self.base}
    /// Windows PE32+ exception directory contains sorted RUNTIME_FUNCTION
    /// entries. Never execute the image; decode only exact named procedure ranges.
    pub(crate) fn procedure(&self,rva:u32)->Result<&'a[u8],FrameError>{
        let (table,n)=self.exception_dir.ok_or(FrameError::Section)?;
        if n==0||n>32*1024*1024||n%12!=0{return Err(FrameError::Section)}
        let rows=self.read_rva(table,n)?;
        let mut found=None;
        for row in rows.chunks_exact(12){
            if u32_at(row,0)?==rva{
                let end=u32_at(row,4)?;
                let len=end.checked_sub(rva).ok_or(FrameError::Arithmetic)? as usize;
                if len==0||len>64*1024||found.is_some(){return Err(FrameError::Section)}
                found=Some(self.read_rva(rva,len)?);
            }
        }
        found.ok_or(FrameError::Section)
    }
    // Internal only: users get no raw title memory or codec material.
    pub(crate) fn read_rva(&self,rva:u32,n:usize)->Result<&'a[u8],FrameError>{
        for s in &self.sections{
            if let Some(delta)=rva.checked_sub(s.rva){
                let delta=delta as usize;
                if delta<s.raw_len && n<=s.raw_len-delta{
                    return span(self.bytes,s.raw.checked_add(delta).ok_or(FrameError::Arithmetic)?,n)
                }
            }
        }
        Err(FrameError::Section)
    }
}
/// Structural information only, not a claim that the save is authentic.
pub struct Frame<'a>{
    pub(crate) covered:&'a[u8],
    pub(crate) body:&'a[u8],
    pub(crate) tag:&'a[u8],
    pub(crate) decoded_len:usize,
    pub(crate) packed_len:usize,
}
fn signed_joaat(data:&[u8],seed:u32)->u32{
    let mut h=seed;
    for &b in data{
        h=h.wrapping_add((b as i8 as i32) as u32);
        h=h.wrapping_add(h<<10);h^=h>>6;
    }
    h=h.wrapping_add(h<<3);h^=h>>11;h.wrapping_add(h<<15)
}
impl<'a> Frame<'a>{
    pub fn inspect(bytes:&'a[u8])->Result<Self,FrameError>{
        if bytes.len()<H+TAG+16 || bytes.len()>MAX_SAVE{return Err(FrameError::Length)}
        if bytes.get(..4)!=Some(b"ASAV")||u32_at(bytes,4)?!=2||u32_at(bytes,8)?!=1||u32_at(bytes,12)?!=3||u32_at(bytes,20)?!=H as u32{return Err(FrameError::Header)}
        let mut header=[0u8;H];
        header.copy_from_slice(span(bytes,0,H)?);
        let expected=u32_at(bytes,0x160)?;
        header[0x160..0x164].fill(0);
        if signed_joaat(&header,0x4bf672ed)!=expected{return Err(FrameError::Header)}
        let end:usize=u64_at(bytes,0x168)?.try_into().map_err(|_|FrameError::Length)?;
        let body_len=end.checked_sub(H+TAG).ok_or(FrameError::Length)?;
        if end!=bytes.len() || body_len==0||body_len%16!=0{return Err(FrameError::Length)}
        let packed_len=(u32_at(bytes,24)? as usize).checked_sub(H).ok_or(FrameError::Length)?;
        let decoded_len=(u32_at(bytes,28)? as usize).checked_sub(H).ok_or(FrameError::Length)?;
        if packed_len==0 || decoded_len<16 || decoded_len>super::MAX_BYTES||packed_len>=body_len||body_len-packed_len>16{return Err(FrameError::Length)}
        Ok(Self{covered:&bytes[..end-TAG],body:&bytes[H..end-TAG],tag:&bytes[end-TAG..],decoded_len,packed_len})
    }
    pub fn body_length(&self)->usize{self.body.len()}
    pub fn decoded_length(&self)->usize{self.decoded_len}
    /// Exact dynamic authenticator must succeed before body parsing.
    /// No caller-supplied verifier or bypass.
    pub fn authenticated_read(&self,title:&TitleImage<'_>)->Result<super::PlainStory,FrameError>{
        let plain=super::body::authenticated_plain(self,title)?;
        super::PlainStory::parse(&plain).map_err(FrameError::DecodedStructure)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn frame()->Vec<u8>{
        let mut b=vec![0;H+16+TAG];
        b[..4].copy_from_slice(b"ASAV");
        for (at,value) in [(4,2u32),(8,1),(12,3),(20,H as u32),(24,(H+10)as u32),(28,(H+32)as u32)]{b[at..at+4].copy_from_slice(&value.to_le_bytes())}
        let n=b.len()as u64;b[0x168..0x170].copy_from_slice(&n.to_le_bytes());
        let h=signed_joaat(&b[..H],0x4bf672ed);b[0x160..0x164].copy_from_slice(&h.to_le_bytes());b
    }
    #[test]fn bounds_only(){let b=frame();let f=Frame::inspect(&b).unwrap();assert_eq!(f.body_length(),16);assert_eq!(f.packed_len,10); assert_eq!(f.decoded_length(),32);assert_eq!(f.covered.len(),H+16);assert_eq!(f.tag.len(),32);}
    #[test]fn rejects_advertised_plaintext_expansion_before_allocate(){
        let mut b=frame();
        let size=(H+super::super::MAX_BYTES+1)as u32;
        b[28..32].copy_from_slice(&size.to_le_bytes());
        b[0x160..0x164].fill(0);
        let h=signed_joaat(&b[..H],0x4bf672ed);b[0x160..0x164].copy_from_slice(&h.to_le_bytes());
        assert!(matches!(Frame::inspect(&b),Err(FrameError::Length)));
    }
    #[test]fn header_tamper(){let mut b=frame();b[0x30]^=1;assert!(matches!(Frame::inspect(&b),Err(FrameError::Header)));}
    #[test]fn truncation(){let mut b=frame();b.pop();assert!(Frame::inspect(&b).is_err());}
    #[test]fn unknown_build(){assert!(matches!(TitleImage::from_supported(&[0;32]),Err(FrameError::Build)));}
    #[test]fn no_unauthenticated_decode(){
        let b=frame();let f=Frame::inspect(&b).unwrap();
        let image=TitleImage{bytes:&[],base:0,sections:vec![],exception_dir:None};
        assert!(f.authenticated_read(&image).is_err());
    }
}