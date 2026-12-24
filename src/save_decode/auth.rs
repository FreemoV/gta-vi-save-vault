//! Private vendor-independent dynamic authentication check, adapted from MIT
//! Twiggy4K/gta-vi-save-tools@eca87aa9 research/{trailer-generator,
//! trailer-table-loader,encoded-word-encoder,trailer-state,sha256-continuation}.
//! Reads exact hash-gated local title bytes, all temporary material in memory.
//! No public tag-generation API, no bundled tables, no raw state output.
use super::{framing::{FrameError,TitleImage,Frame},ops::{Ops,unpack3,parse_setup},model::Model};
use zeroize::Zeroizing;
use std::io::{self,Write,Cursor};
use sha2::{compress256,digest::generic_array::GenericArray};
const ENCODE:[u64;8]=[0x1200000311b,0x12000005ada,0x1200000165e,0x12000001c25,0x12000006781,0x120000045d1,0x1200000203a,0x1200000650d];
const NORMALIZE:[u64;8]=[0x40012000000c39,0x40012000001215,0x400120000043da,0x40012000004b94,0x40012000003ec6,0x40012000005f00,0x40012000002385,0x400120000023e8];
const CAP:usize=0x90000;
struct BoundedWriter(Zeroizing<Vec<u8>>);
impl Write for BoundedWriter{
    fn write(&mut self,buf:&[u8])->io::Result<usize>{if buf.len()>CAP-self.0.len(){return Err(io::Error::other("bounded output exceeded"))}self.0.extend_from_slice(buf);Ok(buf.len())}
    fn flush(&mut self)->io::Result<()>{Ok(())}
}
fn read_byte(title:&TitleImage<'_>,base:u32,index:usize)->Result<u8,FrameError>{
    let rva=base.checked_add(index.try_into().map_err(|_|FrameError::Arithmetic)?).ok_or(FrameError::Arithmetic)?;
    Ok(title.read_rva(rva,1)?[0])
}
fn tables(title:&TitleImage<'_>)->Result<(Zeroizing<Vec<u8>>,Zeroizing<Vec<u8>>),FrameError>{
    let mut a=Zeroizing::new(title.read_rva(0x5f459b0,0x20000)?.to_vec());
    let m=a.iter().fold(0u8,|x,b|x^b);for v in a.iter_mut(){*v^=m;}
    let packed=title.read_rva(0x5f659b0,0x4f4c5)?;
    let mut input=Zeroizing::new(Vec::with_capacity(packed.len()+8));input.extend_from_slice(&packed[..5]);
    input.extend_from_slice(&(CAP as u64).to_le_bytes());input.extend_from_slice(&packed[5..]);
    let mut out=BoundedWriter(Zeroizing::new(Vec::with_capacity(CAP)));
    lzma_rs::lzma_decompress_with_options(&mut Cursor::new(&*input),&mut out,&lzma_rs::decompress::Options{memlimit:Some(32*1024*1024),..Default::default()}).map_err(|_|FrameError::Unsupported)?;
    if out.0.len()!=CAP{return Err(FrameError::Length)}
    let m=out.0.chunks_exact(2).fold(0u16,|x,b|x^u16::from_le_bytes([b[0],b[1]]));
    for v in out.0.chunks_exact_mut(2){let w=u16::from_le_bytes([v[0],v[1]])^m;v.copy_from_slice(&w.to_le_bytes());}
    Ok((a,out.0))
}
fn continuation(input:&[u8],initial:&[u32;8],processed:u64)->Result<Zeroizing<[u8;32]>,FrameError>{
    if processed%64!=0||input.len()>64*1024*1024{return Err(FrameError::Length)}
    let mut s=Zeroizing::new(*initial);
    let mut chunks=input.chunks_exact(64);
    for chunk in &mut chunks{compress256(&mut s,&[GenericArray::clone_from_slice(chunk)]);}
    let rem=chunks.remainder();let final_len=if rem.len()<56{64}else{128};let mut last=Zeroizing::new([0u8;128]);
    last[..rem.len()].copy_from_slice(rem);last[rem.len()]=0x80;
    let bits=processed.checked_add(input.len()as u64).and_then(|v|v.checked_mul(8)).ok_or(FrameError::Arithmetic)?;
    last[final_len-8..final_len].copy_from_slice(&bits.to_be_bytes());
    for block in last[..final_len].chunks_exact(64){compress256(&mut s,&[GenericArray::clone_from_slice(block)]);}
    let mut out=Zeroizing::new([0u8;32]);for(i,v)in s.iter().enumerate(){out[i*4..i*4+4].copy_from_slice(&v.to_be_bytes());}
    Ok(out)
}
fn encode_word<M,B,W>(ops:&Ops<M,B,W>,title:&TitleImage<'_>,value:u32,slot:u64)->Result<Zeroizing<[u8;18]>,FrameError>
where M:Fn(usize)->Result<u8,FrameError>,B:Fn(usize)->Result<u8,FrameError>,W:Fn(usize)->Result<u16,FrameError>{
    let mut shares=Zeroizing::new([[0u8;40];2]);
    for(k,base)in [0x5fbde10u32,0x5fbe110].iter().copied().enumerate(){
        let mut raw=Zeroizing::new([0u8;24]);let mut pieces=Zeroizing::new([0u8;32]);let mut joined=Zeroizing::new([0u8;24]);
        for i in 0..4{for j in 0..3{
            let b=read_byte(title,base,(((value>>(8*i))&255)*3)as usize+j)?;
            raw[6*i+2*j]=b&7;raw[6*i+2*j+1]=b>>3;
        }}
        for i in 0..4{
            let t=match(k,i==0){(0,true)=>0x60000059f7,(0,false)=>0x6000005274,(_,true)=>0x6000002182,(_,false)=>0x6000001602};
            let at=if i==0{0}else{8+6*(i-1)};
            ops.binary(t,&raw[6*i..],&raw[6*i..],&mut pieces[at..])?;
        }
        joined[..6].copy_from_slice(&pieces[..6]);
        for i in 1..4{joined[6+4*(i-1)..10+4*(i-1)].copy_from_slice(&pieces[10+6*(i-1)..14+6*(i-1)]);}
        ops.shifted(if k==0{0x40012000004770}else{0x40012000001eb0},&*joined,&*joined,&mut shares[k])?;
    }
    let mut sum=Zeroizing::new([0u8;40]);let mut normalized=Zeroizing::new([0u8;40]);let mut encoded=Zeroizing::new([0u8;18]);
    ops.binary(0x22000002590,&shares[0],&shares[1],&mut *sum)?;
    ops.unary_word(0xc01f000c0684c,&*sum,&mut *normalized)?;
    ops.binary(slot,&*normalized,&*normalized,&mut *encoded)?;
    Ok(encoded)
}
pub(crate) fn verify(frame:&Frame<'_>,title:&TitleImage<'_>)->Result<(),FrameError>{
    let (a,b)=tables(title)?;
    let ops=Ops{map:|i|read_byte(title,0x5fb4e80,i),byte:|i|a.get(i).copied().ok_or(FrameError::Length),
        word:|i:usize|{let at=i.checked_mul(2).ok_or(FrameError::Arithmetic)?;let w=b.get(at..at.checked_add(2).ok_or(FrameError::Arithmetic)?).ok_or(FrameError::Length)?;Ok(u16::from_le_bytes([w[0],w[1]]))}};
    let setup_payload=title.read_rva(0x66fd190,378)?;
    let setup=Zeroizing::new(parse_setup(&setup_payload[4..281])?);
    if u64::from_le_bytes(setup[..8].try_into().map_err(|_|FrameError::Length)?)!=64||
       setup[0x110..0x118].iter().any(|b|*b!=0)||setup[0x1f0..0x1f8].iter().any(|b|*b!=0){return Err(FrameError::Unsupported)}
    let mut state=Zeroizing::new([0u32;8]);
    for i in 0..8{
        let mut work=Zeroizing::new([0u8;40]);let v=&setup[0x118+i*18..0x118+(i+1)*18];
        ops.shifted(NORMALIZE[i],v,v,&mut *work)?;
        state[i]=ops.decode_word(&*work,|i|read_byte(title,0x5fbddd0,i))?;
    }
    let inner=continuation(frame.covered,&state,64)?;
    let suffix=Zeroizing::new(unpack3(&setup_payload[281..378],258)?);
    let mut vm=Model::new(title,&ops)?;
    let mut words=Zeroizing::new([0u8;144]);
    for i in 0..8{
        let w=u32::from_be_bytes(inner[i*4..(i+1)*4].try_into().map_err(|_|FrameError::Length)?);
        words[i*18..(i+1)*18].copy_from_slice(&*encode_word(&ops,title,w,ENCODE[i])?);
    }
    let words_at=vm.alloc(&*words)?;let packed_at=vm.alloc(&[0;512])?;
    vm.call(0x5613250,&[words_at,32,packed_at],&[])?;
    let packed=vm.read_result(packed_at,130)?;
    let mut inner_encoded=Zeroizing::new([0u8;130]);let mut work=Zeroizing::new([0u8;386]);let mut input=Zeroizing::new([0u8;386]);
    ops.binary(0x82000004636,&packed,&packed,&mut *inner_encoded)?;
    work[128..].copy_from_slice(&suffix);work[127]=3;
    ops.binary(0x40008200000408e,&*inner_encoded,&*work,&mut *input)?;
    let input_at=vm.alloc(&*input)?;let out_at=vm.alloc(&[0;256])?;
    vm.call(0x560f320,&[input_at,0x145fbee90,out_at],&[])?;
    let encoded=vm.read_result(out_at,130)?;
    let mut normalized=Zeroizing::new([0u8;130]);
    ops.unary_word(0xc07f000c044c5,&encoded,&mut *normalized)?;
    let mut aa=Zeroizing::new([0u8;4]);let mut bb=Zeroizing::new([0u8;4]);let mut out=Zeroizing::new([0u8;32]);
    for i in 0..64{
        ops.binary(0x4000001d73,&*normalized,&*normalized,&mut *aa)?;
        if i<63{let copy=Zeroizing::new(*normalized);ops.shifted(0x8080000804d9c,&*copy,&*copy,&mut *normalized)?;}
        ops.binary(0x4000001eac,&*aa,&*aa,&mut *bb)?;
        let v=read_byte(title,0x5fbf020,((bb[3]as usize)<<3)^(bb[2]as usize))?;
        let digit=if i&1!=0{v>>4}else{v&15};out[i>>1]^=digit<<((i&1)*4);
    }
    out.reverse();
    let diff=out.iter().zip(frame.tag).fold(0u8,|x,(a,b)|x|(a^b));
    if diff!=0{return Err(FrameError::Authentication)}
    Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    use sha2::{Digest,Sha256};
    #[test]fn generic_standard_sha_continuation(){
        let iv=[0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19];
        for n in [0,1,55,56,63,64,65,1234]{
            let b=vec![7u8;n];let x=continuation(&b,&iv,0).unwrap();
            assert_eq!(x.as_ref(),Sha256::digest(&b).as_slice());
        }
    }
    #[test]fn capped_output(){let mut x=BoundedWriter(Zeroizing::new(Vec::new()));assert!(x.write_all(&vec![0;CAP+1]).is_err());}
}