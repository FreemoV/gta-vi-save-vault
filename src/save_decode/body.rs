//! Authenticated read-only body implementation, adapted from MIT Twiggy4K
//! gta-vi-save-tools@eca87aa9 research/{protection-model,story-body-codec,lz4-block}
//! and format facts in MIT ragetools/openrage@5f5c0d5 save/{crypto,codec}.
//! All transform data comes from the exact fingerprinted local image.
//! No static keys, checksums beyond public framing, write/encode API or output
//! file. Only invoked after dynamic authentication succeeds.
use super::framing::{FrameError,Frame,TitleImage};
use zeroize::Zeroizing;
const MAX:usize=64*1024*1024;
fn u32le(x:&[u8])->Result<u32,FrameError>{Ok(u32::from_le_bytes(x.try_into().map_err(|_|FrameError::Length)?))}
fn u64le(x:&[u8])->Result<u64,FrameError>{Ok(u64::from_le_bytes(x.try_into().map_err(|_|FrameError::Length)?))}
struct Transform<'a>{
    input:&'a[u8],mix:&'a[u8],output:&'a[u8],rounds:Zeroizing<[u32;60]>,counter:Zeroizing<[u8;16]>,
}
impl<'a> Transform<'a>{
    fn new(title:&'a TitleImage<'a>)->Result<Self,FrameError>{
        let mut found=None;
        for i in 0..24{
            let row=title.read_rva(0x66e5900+i*24,24)?;
            if u64le(&row[..8])?==((0xc3u64<<32)|(3u64<<24)){
                let rva=u64le(&row[8..16])?.checked_sub(title.image_base()).ok_or(FrameError::Section)?;
                let rva=u32::try_from(rva).map_err(|_|FrameError::Section)?;
                if found.is_some()||u64le(&row[16..24])?!=4340{return Err(FrameError::Unsupported)}
                found=Some(rva);
            }
        }
        let d=title.read_rva(found.ok_or(FrameError::Unsupported)?,4340)?;
        if u32le(&d[..4])?!=0x57aa38aa{return Err(FrameError::Unsupported)}
        let mut rounds=Zeroizing::new([0u32;60]);
        for(i,v)in rounds.iter_mut().enumerate(){*v=u32le(&d[4+i*4..8+i*4])?;}
        let input=title.read_rva(0x60c0be0,4096)?;
        let mix=title.read_rva(0x60c1be0,16384)?;
        let output=&d[244..4340];
        let counter=Zeroizing::new(title.read_rva(0x62fda90,16)?.try_into().map_err(|_|FrameError::Length)?);
        Ok(Self{input,mix,output,rounds,counter})
    }
    fn block(&self,counter:&[u8;16])->Zeroizing<[u8;16]>{
        let pick=|x:u32,row:usize|((x>>(24-row*8))&255)as usize;
        let mut state=Zeroizing::new([0u32;4]);
        for col in 0..4{
            let mut w=0u32;
            for row in 0..4{let i=col*4+row;w=(w<<8)|u32::from(self.input[i*256+counter[i]as usize]);}
            state[col]=w^self.rounds[col];
        }
        for round in 1..=13{
            let mut next=Zeroizing::new([0u32;4]);
            for col in 0..4{
                let mut w=self.rounds[round*4+col];
                for row in 0..4{
                    let src=(col+row)&3;
                    let at=((src*4+row)*256+pick(state[src],row))*4;
                    w^=u32::from_le_bytes([self.mix[at],self.mix[at+1],self.mix[at+2],self.mix[at+3]]);
                }
                next[col]=w;
            }
            *state=*next;
        }
        let mut out=Zeroizing::new([0u8;16]);
        for col in 0..4{for row in 0..4{let i=col*4+row;out[i]=self.output[i*256+pick(state[(col+row)&3],row)];}}
        out
    }
    fn decode(&self,cipher:&[u8])->Result<Zeroizing<Vec<u8>>,FrameError>{
        if cipher.is_empty()||cipher.len()>MAX||cipher.len()%16!=0{return Err(FrameError::Length)}
        let mut ctr=Zeroizing::new(*self.counter);let mut out=Zeroizing::new(Vec::with_capacity(cipher.len()));
        for chunk in cipher.chunks_exact(16){
            let stream=self.block(&ctr);out.extend(chunk.iter().zip(stream.iter()).map(|(a,b)|a^b));
            for b in ctr.iter_mut().rev(){*b=b.wrapping_add(1);if *b!=0{break}}
        }
        Ok(out)
    }
}
fn lz4(input:&[u8],limit:usize)->Result<Zeroizing<Vec<u8>>,FrameError>{
    if input.is_empty()||limit>MAX{return Err(FrameError::Length)}
    fn byte(input:&[u8],ip:&mut usize)->Result<u8,FrameError>{let b=*input.get(*ip).ok_or(FrameError::Length)?;*ip+=1;Ok(b)}
    fn length(input:&[u8],ip:&mut usize,mut n:usize,limit:usize)->Result<usize,FrameError>{
        if n==15{loop{let v=byte(input,ip)? as usize;n=n.checked_add(v).ok_or(FrameError::Arithmetic)?;if n>limit{return Err(FrameError::Length)}if v!=255{break}}}
        Ok(n)
    }
    let mut ip=0usize;let mut out=Zeroizing::new(Vec::with_capacity(limit));
    while ip<input.len(){
        let token=byte(input,&mut ip)?;
        let literals=length(input,&mut ip,(token>>4)as usize,limit)?;
        if literals>input.len()-ip || literals>limit-out.len(){return Err(FrameError::Length)}
        out.extend_from_slice(&input[ip..ip+literals]);ip+=literals;
        if ip==input.len(){return if out.len()==limit{Ok(out)}else{Err(FrameError::Length)}}
        let offset=usize::from(byte(input,&mut ip)?)|(usize::from(byte(input,&mut ip)?)<<8);
        if offset==0||offset>out.len(){return Err(FrameError::Length)}
        let n=length(input,&mut ip,(token&15)as usize,limit)?.checked_add(4).ok_or(FrameError::Arithmetic)?;
        if n>limit-out.len(){return Err(FrameError::Length)}
        for _ in 0..n{let b=out[out.len()-offset];out.push(b);}
    }
    Err(FrameError::Length)
}
pub(crate) fn authenticated_plain(frame:&Frame<'_>,title:&TitleImage<'_>)->Result<Zeroizing<Vec<u8>>,FrameError>{
    // Auth precedes transform construction and any decoded bytes.
    super::auth::verify(frame,title)?;
    let transform=Transform::new(title)?;
    let padded=transform.decode(frame.body)?;
    let pad=*padded.last().ok_or(FrameError::Length)? as usize;
    if !(1..=16).contains(&pad)||padded.len()<pad||padded[padded.len()-pad..].iter().any(|b|*b as usize!=pad){return Err(FrameError::Authentication)}
    let packed_len=padded.len()-pad;
    if packed_len!=frame.packed_len{return Err(FrameError::Authentication)}
    lz4(&padded[..packed_len],frame.decoded_len)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn lz4_literal(){assert_eq!(lz4(&[0x30,1,2,3],3).unwrap().as_slice(),[1,2,3]);}
    #[test]fn lz4_overlap(){assert_eq!(lz4(&[0x10,b'a',1,0,0x10,b'b'],6).unwrap().as_slice(),b"aaaaab");}
    #[test]fn lz4_bounds(){assert!(lz4(&[0x30,1],3).is_err());assert!(lz4(&[0x30,1,2,3],2).is_err());assert!(lz4(&[0,0,0],4).is_err());assert!(lz4(&[0xf0,255],10).is_err());}
}