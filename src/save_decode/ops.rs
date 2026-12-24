//! Port of arithmetic primitives from Twiggy4K/gta-vi-save-tools MIT,
//! commit eca87aa91a3d42cbcc593c1380f77db89d374376,
//! research/encoded-trailer-ops.cjs. No proprietary data or static key material.
//! Not a decoder: these bounded primitives require caller-owned local tables.
use super::framing::FrameError;
use zeroize::Zeroizing;
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) struct Fields{pub(crate) offset:usize,pub(crate) prefix:usize,pub(crate) count:usize,pub(crate) tail:usize}
pub(crate) fn fields(t:u64)->Fields{
    Fields{offset:(t&0x3fffff)as usize,prefix:((t>>22)&0x3fff)as usize,count:((t>>36)&0x3fff)as usize,tail:(t>>50)as usize}
}
pub(crate) fn unpack3(input:&[u8],count:usize)->Result<Vec<u8>,FrameError>{
    if count>1_000_000||count.checked_mul(3).ok_or(FrameError::Arithmetic)?.div_ceil(8)>input.len(){return Err(FrameError::Length)}
    let mut out=vec![0;count];
    for(i,v)in out.iter_mut().enumerate(){
        let bit=i*3;let at=bit/8;let shift=bit%8;
        let x=u16::from(input[at])|(u16::from(*input.get(at+1).unwrap_or(&0))<<8);
        *v=((x>>shift)&7)as u8;
    }
    Ok(out)
}
pub(crate) struct Ops<M,B,W>{pub(crate) map:M,pub(crate) byte:B,pub(crate) word:W}
fn get(input:&[u8],i:usize)->Result<usize,FrameError>{input.get(i).map(|v|*v as usize).ok_or(FrameError::Length)}
fn put(output:&mut[u8],i:usize,v:usize)->Result<(),FrameError>{
    *output.get_mut(i).ok_or(FrameError::Length)?=(v&7)as u8;Ok(())
}
impl<M,B,W> Ops<M,B,W> where M:Fn(usize)->Result<u8,FrameError>,B:Fn(usize)->Result<u8,FrameError>,W:Fn(usize)->Result<u16,FrameError>{
    fn mapped(&self,at:usize,i:usize)->Result<usize,FrameError>{Ok((self.map)(at.checked_add(i).ok_or(FrameError::Arithmetic)?)? as usize)}
    fn byte(&self,i:usize)->Result<usize,FrameError>{Ok((self.byte)(i)? as usize)}
    fn word(&self,i:usize)->Result<usize,FrameError>{Ok((self.word)(i)? as usize)}
    pub(crate) fn binary(&self,t:u64,a:&[u8],b:&[u8],out:&mut[u8])->Result<(),FrameError>{
        let f=fields(t);let mut carry=0;
        for i in 0..f.count{
            carry=self.byte((((self.mapped(f.offset,i)?<<3)^get(b,i)?)<<8)^get(a,i)?^(carry&0xf8))?;
            put(out,i,carry)?;
        }
        for i in 0..f.tail{
            let j=f.count+i;
            carry=self.byte((((self.mapped(f.offset,j)?<<3)^get(b,j)?)<<8)^(carry&0xf8))?;
            put(out,j,carry)?;
        }
        Ok(())
    }
    pub(crate) fn shifted(&self,t:u64,a:&[u8],b:&[u8],out:&mut[u8])->Result<(),FrameError>{
        let f=fields(t);let mut carry=0;
        for j in 0..f.prefix+f.count{
            carry=self.byte((((self.mapped(f.offset,j)?<<3)^get(b,j)?)<<8)^get(a,j)?^(carry&0xf8))?;
            if j>=f.prefix{put(out,j-f.prefix,carry)?;}
        }
        for i in 0..f.tail{
            carry=self.byte((self.mapped(f.offset,f.prefix+f.count+i)?<<11)^(carry&0xf8))?;
            put(out,f.count+i,carry)?;
        }
        Ok(())
    }
    pub(crate) fn unary_word(&self,t:u64,a:&[u8],out:&mut[u8])->Result<(),FrameError>{
        let f=fields(t);let mut carry=0;
        for j in 0..f.prefix+f.count{
            carry=self.word((self.mapped(f.offset,j)?<<12)^get(a,j)?^(carry&0xff8))?;
            if j>=f.prefix{put(out,j-f.prefix,carry)?;}
        }
        for i in 0..f.tail{
            carry=self.word((self.mapped(f.offset,f.prefix+f.count+i)?<<12)^get(a,2+i)?^carry)?;
            put(out,f.count+i,carry)?;
        }
        Ok(())
    }
    // Operation selectors are MIT program constants, not runtime keyed material.
    pub(crate) fn decode_word<N>(&self,input:&[u8],nibble:N)->Result<u32,FrameError>
    where N:Fn(usize)->Result<u8,FrameError>{
        if input.len()<18{return Err(FrameError::Length)}
        let mut first=Zeroizing::new([0u8;32]);let mut work=Zeroizing::new([0u8;32]);let mut a=Zeroizing::new([0u8;4]);let mut b=Zeroizing::new([0u8;4]);
        self.binary(0x12000004624,input,input,&mut *first)?;
        self.unary_word(0xc00f000c047aa,&*first,&mut *work)?;
        let mut out=0u32;
        for i in 0..8{
            self.binary(0x4000003b48,&*work,&*work,&mut *a)?;
            if i<7{
                let input=Zeroizing::new(*work);
                self.shifted(0x80100008066bb,&*input,&*input,&mut *work)?;
            }
            self.binary(0x40000060e8,&*a,&*a,&mut *b)?;
            let n=nibble(((b[3]as usize)<<3)^(b[2]as usize))?;
            let digit=if i&1!=0 {n>>4}else{n&15};
            out|=(digit as u32)<<(i*4);
        }
        Ok(out)
    }
}
pub(crate) fn parse_setup(input:&[u8])->Result<[u8;0x218],FrameError>{
    if input.len()!=277{return Err(FrameError::Length)}
    let mut state=[0u8;0x218];let mut at=0;
    state[..8].copy_from_slice(&input[..8]);at+=8;
    for i in 0..4{
        state[8+i*66..8+(i+1)*66].copy_from_slice(&unpack3(&input[at..at+25],66)?);at+=25;
    }
    state[0x110..0x118].copy_from_slice(&input[at..at+8]);at+=8;
    for i in 0..8{
        state[0x118+i*18..0x118+(i+1)*18].copy_from_slice(&unpack3(&input[at..at+7],18)?);at+=7;
    }
    state[0x1a8]=u8::from(input[at]==1);at+=1;
    state[0x1a9..0x1e9].copy_from_slice(&input[at..at+64]);at+=64;
    state[0x1f0..0x1f8].copy_from_slice(&input[at..at+8]);at+=8;
    state[0x1f8..0x218].copy_from_slice(&input[at..at+32]);at+=32;
    if at!=277{return Err(FrameError::Length)}
    Ok(state)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn token(prefix:u64,count:u64,tail:u64,off:u64)->u64{off|(prefix<<22)|(count<<36)|(tail<<50)}
    fn fixture()->Ops<impl Fn(usize)->Result<u8,FrameError>,impl Fn(usize)->Result<u8,FrameError>,impl Fn(usize)->Result<u16,FrameError>>{
        Ops{map:|_|Ok(0),byte:|i:usize|Ok(((i&7usize)+((i>>8)&7usize)+((i>>3)&1usize))as u8),word:|i:usize|Ok(((i&7usize)+((i>>3)&1usize))as u16)}
    }
    #[test]fn token_fields(){assert_eq!(fields(token(1234,5678,12345,0x3abcde)),Fields{offset:0x3abcde,prefix:1234,count:5678,tail:12345});}
    #[test]fn unpack_alignment(){let values:Vec<_>=(0..258).map(|i|((i*5)&7)as u8).collect();let mut packed=vec![0u8;(258usize*3).div_ceil(8)];
        for(i,v)in values.iter().enumerate(){for bit in 0..3{if v&(1<<bit)!=0{let at=i*3+bit;packed[at/8]|=1<<(at%8);}}}assert_eq!(unpack3(&packed,258).unwrap(),values);assert!(unpack3(&[0],3).is_err());}
    #[test]fn binary_carry(){let mut o=[0;3];fixture().binary(token(0,3,0,0),&[7,0,5],&[7,0,1],&mut o).unwrap();assert_eq!(o,[6,1,6]);}
    #[test]fn shifted_carry(){let mut o=[255;2];fixture().shifted(token(1,2,0,0),&[7,0,5],&[7,0,1],&mut o).unwrap();assert_eq!(o,[1,6]);}
    #[test]fn unary_tail(){let seen=std::cell::RefCell::new(Vec::new());let ops=Ops{map:|_|Ok(0),byte:|_|Ok(0),word:|i|{seen.borrow_mut().push(i);Ok(i as u16)}};let mut o=[0;2];ops.unary_word(token(1,1,1,0),&[1,2,4],&mut o).unwrap();assert_eq!(seen.into_inner(),[1,2,6]);assert_eq!(o,[2,6]);}
    #[test]fn bounds(){assert!(fixture().binary(token(0,2,0,0),&[1],&[1,2],&mut[0;2]).is_err());assert!(fixture().shifted(token(0,2,0,0),&[1,2],&[1,2],&mut[0;1]).is_err());}
    #[test]fn expanded_setup(){let input=[255;277];let state=parse_setup(&input).unwrap();assert!(state[8..0x110].iter().all(|v|*v==7));assert!(state[0x118..0x1a8].iter().all(|v|*v==7));assert_eq!(state[0x1a8],0);assert!(parse_setup(&input[..276]).is_err());}
}