//! Bounded interpretation of only ten reviewed arithmetic procedures; no
//! native execution, syscalls, imports, file/network writes, or arbitrary
//! branching. Adaptation of MIT Twiggy4K/gta-vi-save-tools@eca87aa9,
//! research/outer-arithmetic-model.cjs. Typed instruction input is new Rust
//! code using official PE exception directory and iced-x86 decoder.
use super::{framing::{FrameError,TitleImage},ops::{Ops,fields}};
use std::collections::{BTreeMap,BTreeSet};
use iced_x86::{Decoder,DecoderOptions,Instruction,Mnemonic,OpKind,Register};
use zeroize::Zeroizing;
const RAM:usize=4*1024*1024;
const MAX_STEPS:u64=1_000_000;
const MAX_DEPTH:u32=20;
const PROCEDURES:[u32;10]=[0x560ddf0,0x560db40,0x560df50,0x560e140,0x560e6c0,0x560ec40,0x560eef0,0x560f1a0,0x560f320,0x5613250];
#[derive(Clone,Copy,Default)]
struct Flags {zero:bool,unsigned_less:bool,signed_less:bool}
pub(crate) struct Model<'a,'b,M,B,W>{
    title:&'a TitleImage<'b>,ops:&'a Ops<M,B,W>,program:BTreeMap<u64,Instruction>,entries:BTreeSet<u64>,
    mem:Zeroizing<Vec<u8>>,regs:Zeroizing<[u64;16]>,vecs:Zeroizing<[[u8;32];16]>,
    flags:Flags,heap:usize,steps:u64,
}
fn mask(bits:u32)->u64{if bits==64{u64::MAX}else{(1u64<<bits)-1}}
fn bad<T>()->Result<T,FrameError>{Err(FrameError::Unsupported)}
fn gpr(r:Register)->Result<(usize,u32),FrameError>{
    if !r.is_gpr() || matches!(r,Register::AH|Register::BH|Register::CH|Register::DH){return bad()}
    let full=r.full_register().number();
    let bits=(r.size()*8) as u32;
    if full>=16||!matches!(bits,8|16|32|64){return bad()}
    Ok((full,bits))
}
impl<'a,'b,M,B,W> Model<'a,'b,M,B,W> where M:Fn(usize)->Result<u8,FrameError>,B:Fn(usize)->Result<u8,FrameError>,W:Fn(usize)->Result<u16,FrameError>{
    pub(crate) fn new(title:&'a TitleImage<'b>,ops:&'a Ops<M,B,W>)->Result<Self,FrameError>{
        let mut program=BTreeMap::new();let mut entries=BTreeSet::new();
        for rva in PROCEDURES{
            let ip=title.image_base().checked_add(rva as u64).ok_or(FrameError::Arithmetic)?;
            let bytes=title.procedure(rva)?;
            entries.insert(ip);
            let mut decoder=Decoder::with_ip(64,bytes,ip,DecoderOptions::NONE);
            while decoder.can_decode(){
                let inst=decoder.decode();
                if inst.is_invalid()||program.insert(inst.ip(),inst).is_some()||program.len()>25_000{return bad()}
            }
        }
        Ok(Self{title,ops,program,entries,mem:Zeroizing::new(vec![0;RAM]),regs:Zeroizing::new([0;16]),
            vecs:Zeroizing::new([[0;32];16]),flags:Flags::default(),heap:0x10000,steps:0})
    }
    fn reg(&self,r:Register)->Result<u64,FrameError>{let(i,b)=gpr(r)?;Ok(self.regs[i]&mask(b))}
    fn set(&mut self,r:Register,v:u64)->Result<(),FrameError>{
        let(i,b)=gpr(r)?;let v=v&mask(b);self.regs[i]=if b>=32{v}else{(self.regs[i]&!mask(b))|v};Ok(())
    }
    fn addr(&self,i:&Instruction)->Result<u64,FrameError>{
        if matches!(i.segment_prefix(),Register::FS|Register::GS){return bad()}
        if i.is_ip_rel_memory_operand(){return Ok(i.ip_rel_memory_address())}
        let b=if i.memory_base()==Register::None{0}else{self.reg(i.memory_base())?};
        let ix=if i.memory_index()==Register::None{0}else{self.reg(i.memory_index())?};
        Ok(b.wrapping_add(ix.wrapping_mul(i.memory_index_scale()as u64)).wrapping_add(i.memory_displacement64()))
    }
    fn bytes(&self,addr:u64,n:usize)->Result<&[u8],FrameError>{
        if addr>=self.title.image_base(){
            let rva=u32::try_from(addr-self.title.image_base()).map_err(|_|FrameError::Section)?;
            return self.title.read_rva(rva,n)
        }
        let at:usize=addr.try_into().map_err(|_|FrameError::Length)?;
        self.mem.get(at..at.checked_add(n).ok_or(FrameError::Arithmetic)?).ok_or(FrameError::Length)
    }
    fn put_bytes(&mut self,addr:u64,value:&[u8])->Result<(),FrameError>{
        let at:usize=addr.try_into().map_err(|_|FrameError::Length)?;
        let end=at.checked_add(value.len()).ok_or(FrameError::Arithmetic)?;
        self.mem.get_mut(at..end).ok_or(FrameError::Length)?.copy_from_slice(value);
        Ok(())
    }
    fn width(&self,i:&Instruction,op:u32)->Result<u32,FrameError>{
        match i.op_kind(op){
            OpKind::Register=>Ok(gpr(i.op_register(op))?.1),
            OpKind::Memory=>{let b=(i.memory_size().size()*8)as u32;if matches!(b,8|16|32|64){Ok(b)}else{bad()}},
            _=>bad()
        }
    }
    fn read(&self,i:&Instruction,op:u32)->Result<u64,FrameError>{
        match i.op_kind(op){
            OpKind::Register=>self.reg(i.op_register(op)),
            OpKind::Memory=>{
                let n=(self.width(i,op)?/8)as usize;let mut b=[0u8;8];
                b[..n].copy_from_slice(self.bytes(self.addr(i)?,n)?);Ok(u64::from_le_bytes(b))
            }
            OpKind::Immediate8|OpKind::Immediate16|OpKind::Immediate32|OpKind::Immediate64|
            OpKind::Immediate8to16|OpKind::Immediate8to32|OpKind::Immediate8to64|OpKind::Immediate32to64=>Ok(i.immediate(op)),
            _=>bad()
        }
    }
    fn write(&mut self,i:&Instruction,op:u32,v:u64)->Result<(),FrameError>{
        match i.op_kind(op){
            OpKind::Register=>self.set(i.op_register(op),v),
            OpKind::Memory=>{let n=(self.width(i,op)?/8)as usize;self.put_bytes(self.addr(i)?,&v.to_le_bytes()[..n])},
            _=>bad()
        }
    }
    fn vec_read(&self,i:&Instruction,op:u32,n:usize)->Result<Zeroizing<[u8;32]>,FrameError>{
        if !matches!(n,8|16|32){return bad()}
        let mut out=Zeroizing::new([0u8;32]);
        match i.op_kind(op){
            OpKind::Register=>{
                let r=i.op_register(op);if !(r.is_xmm()||r.is_ymm())||r.number()>=16{return bad()}
                out[..n].copy_from_slice(&self.vecs[r.number()][..n])
            }
            OpKind::Memory=>out[..n].copy_from_slice(self.bytes(self.addr(i)?,n)?),
            _=>return bad()
        }
        Ok(out)
    }
    fn vec_write(&mut self,i:&Instruction,op:u32,v:&[u8])->Result<(),FrameError>{
        match i.op_kind(op){
            OpKind::Register=>{
                let r=i.op_register(op);if !(r.is_xmm()||r.is_ymm())||r.number()>=16||v.len()>32{return bad()}
                self.vecs[r.number()].fill(0);self.vecs[r.number()][..v.len()].copy_from_slice(v);Ok(())
            }
            OpKind::Memory=>self.put_bytes(self.addr(i)?,v),
            _=>bad()
        }
    }
    fn compare(&mut self,a:u64,b:u64,bits:u32){
        let m=mask(bits);let a=a&m;let b=b&m;let sign=1u64<<(bits-1);
        self.flags=Flags{zero:a==b,unsigned_less:a<b,signed_less:(a^sign)<(b^sign)};
    }
    fn push(&mut self,v:u64)->Result<(),FrameError>{
        let a=self.reg(Register::RSP)?.checked_sub(8).ok_or(FrameError::Length)?;
        self.set(Register::RSP,a)?;self.put_bytes(a,&v.to_le_bytes())
    }
    fn pop(&mut self)->Result<u64,FrameError>{
        let a=self.reg(Register::RSP)?;
        let value=u64::from_le_bytes(self.bytes(a,8)?.try_into().map_err(|_|FrameError::Length)?);
        self.set(Register::RSP,a.checked_add(8).ok_or(FrameError::Length)?)?;Ok(value)
    }
    fn helper(&mut self,target:u64)->Result<bool,FrameError>{
        let rva=target.checked_sub(self.title.image_base()).ok_or(FrameError::Section)?;
        // Two reviewed no-op calls in this mathematical model; never invoke image code.
        if matches!(rva,0x55ea040|0x5647140){return Ok(true)}
        if !matches!(rva,0x5604380|0x5604460|0x5604580){return Ok(false)}
        let token=self.reg(Register::RCX)?;let f=fields(token);
        let need=f.prefix+f.count+f.tail+4;let n=f.count+f.tail;
        let a=Zeroizing::new(self.bytes(self.reg(Register::RDX)?,need)?.to_vec());
        let addr=self.reg(if rva==0x5604460{Register::R8}else{Register::R9})?;
        let mut out=Zeroizing::new(vec![0;n]);
        if rva==0x5604460{self.ops.unary_word(token,&a,&mut out)?;}
        else{
            let b=Zeroizing::new(self.bytes(self.reg(Register::R8)?,need)?.to_vec());
            if rva==0x5604380{self.ops.binary(token,&a,&b,&mut out)?;}else{self.ops.shifted(token,&a,&b,&mut out)?;}
        }
        self.put_bytes(addr,&out)?;Ok(true)
    }
    fn branch(i:&Instruction)->Result<u64,FrameError>{
        if !matches!(i.op0_kind(),OpKind::NearBranch16|OpKind::NearBranch32|OpKind::NearBranch64){return bad()}
        Ok(i.near_branch_target())
    }
    fn run(&mut self,entry:u64,depth:u32)->Result<(),FrameError>{
        if depth>MAX_DEPTH||!self.entries.contains(&entry){return bad()}
        let mut pc=entry;
        loop{
            self.steps=self.steps.checked_add(1).ok_or(FrameError::Arithmetic)?;
            if self.steps>MAX_STEPS{return bad()}
            let i=*self.program.get(&pc).ok_or(FrameError::Unsupported)?;
            let mut next=i.next_ip();
            use Mnemonic::*;
            match i.mnemonic(){
                Nop|Vzeroupper=>{},
                Push=>{let v=self.read(&i,0)?;self.push(v)?;}
                Pop=>{let v=self.pop()?;self.write(&i,0,v)?;}
                Ret=>{if i.op_count()!=0{return bad()}self.pop()?;return Ok(())}
                Lea=>{let a=self.addr(&i)?;self.write(&i,0,a)?;}
                Mov|Movzx=>{let v=self.read(&i,1)?;self.write(&i,0,v)?;}
                Movsxd=>{let v=(self.read(&i,1)? as u32 as i32 as i64)as u64;self.write(&i,0,v)?;}
                Vmovups|Vmovdqu|Vmovsd=>{
                    if i.op_count()!=2{return bad()}
                    let n=if i.mnemonic()==Vmovsd{8}else if i.op0_register().is_ymm()||i.op1_register().is_ymm(){32}else{16};
                    let v=self.vec_read(&i,1,n)?;self.vec_write(&i,0,&v[..n])?;
                }
                Vpxor=>{
                    if i.op_count()!=3{return bad()}let n=if i.op0_register().is_ymm(){32}else{16};
                    let mut a=self.vec_read(&i,1,n)?;let b=self.vec_read(&i,2,n)?;
                    for k in 0..n{a[k]^=b[k];}self.vec_write(&i,0,&a[..n])?;
                }
                Add|Sub|Xor|And|Or|Inc|Dec=>{
                    let a=self.read(&i,0)?;let b=if i.op_count()==1{1}else{self.read(&i,1)?};
                    let v=match i.mnemonic(){Add|Inc=>a.wrapping_add(b),Sub|Dec=>a.wrapping_sub(b),Xor=>a^b,And=>a&b,Or=>a|b,_=>unreachable!()};
                    let w=self.width(&i,0)?;self.write(&i,0,v)?;self.compare(v,0,w);
                }
                Imul=>{if i.op_count()!=3{return bad()}let v=self.read(&i,1)?.wrapping_mul(self.read(&i,2)?);self.write(&i,0,v)?;}
                Cmp=>{let a=self.read(&i,0)?;let b=self.read(&i,1)?;let w=self.width(&i,0)?;self.compare(a,b,w);}
                Test=>{let a=self.read(&i,0)?&self.read(&i,1)?;let w=self.width(&i,0)?;self.compare(a,0,w);}
                Call=>{let target=Self::branch(&i)?;if !self.helper(target)?{self.push(next)?;self.run(target,depth+1)?;}}
                Jmp=>next=Self::branch(&i)?,
                Je|Jne|Jb|Jae|Ja|Jbe|Jl|Jge=>{
                    let f=self.flags;let take=match i.mnemonic(){Je=>f.zero,Jne=>!f.zero,Jb=>f.unsigned_less,Jae=>!f.unsigned_less,Ja=>!f.zero&&!f.unsigned_less,Jbe=>f.zero||f.unsigned_less,Jl=>f.signed_less,Jge=>!f.signed_less,_=>false};
                    if take{next=Self::branch(&i)?;}
                }
                _=>return bad()
            }
            pc=next;
        }
    }
    pub(crate) fn alloc(&mut self,b:&[u8])->Result<u64,FrameError>{
        let at=self.heap;let end=at.checked_add(b.len()).and_then(|v|v.checked_add(64)).ok_or(FrameError::Arithmetic)?;
        if end>=0x100000{return Err(FrameError::Length)}self.heap=end;self.put_bytes(at as u64,b)?;Ok(at as u64)
    }
    pub(crate) fn call(&mut self,rva:u32,args:&[u64],stack_args:&[u64])->Result<(),FrameError>{
        if args.len()>4||stack_args.len()>8{return bad()}
        self.set(Register::RSP,0x3f0000)?;
        for (&r,&v) in [Register::RCX,Register::RDX,Register::R8,Register::R9].iter().zip(args){self.set(r,v)?;}
        for (i,&v) in stack_args.iter().enumerate(){self.put_bytes(0x3f0020+(i as u64)*8,&v.to_le_bytes())?;}
        self.push(0)?;
        self.run(self.title.image_base().checked_add(rva as u64).ok_or(FrameError::Arithmetic)?,0)
    }
    pub(crate) fn read_result(&self,addr:u64,n:usize)->Result<Zeroizing<Vec<u8>>,FrameError>{
        Ok(Zeroizing::new(self.bytes(addr,n)?.to_vec()))
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn gpr_width(){assert_eq!(gpr(Register::RAX).unwrap().1,64);assert_eq!(gpr(Register::EAX).unwrap().1,32);assert_eq!(gpr(Register::AL).unwrap().1,8);assert_eq!(gpr(Register::R15W).unwrap().1,16);assert!(gpr(Register::AH).is_err());assert!(gpr(Register::XMM0).is_err());}
}