//! Independently implemented read-only criminal profile projection.
//! Format observations: Save Garage d0eb3fda, engine/player.py, measured
//! PS5 saves. Exact 1.0.2.1 score/tier mapping from Kerosene 5849c67,
//! research/temperament/NOTES.md and live game UI reports PR #35/#55.
//! Only observed format and numerical facts, no editor/patching code.
//! A gameplay temperament value is not a real psychological diagnosis,
//! character access state, relationship rank, or prediction of an ending.
use serde_json::{Value,json};

const SETS:&str="$0xdad204f6";
const OWNER:&str="$0xacec22be";
const SCORE:&str="$0x177caa16";
const BREAKS:&str="$0x5a5b3473";
const ACTORS:[u32;2]=[0x257e5bac,0x2fe5af54]; // exact joaat("jason"), joaat("lucia")
const MIN_SCORE:f64=-100.0;
const MAX_SCORE:f64=10.0;
const MAX_BREAKS:u64=3;
const MAX_RECORDS:usize=64;

fn actor_hash(v:&Value)->Option<u32>{
    // Authenticated JSON stores a plain 32-bit ID or typed hexadecimal
    // value. Never infer identity by array position or a similar name.
    if let Some(n)=v.as_u64().and_then(|n|u32::try_from(n).ok()){return Some(n)}
    if let Some(n)=v.as_i64().and_then(|n|i32::try_from(n).ok()){return Some(n as u32)}
    let s=v.as_str().or_else(||{
        let obj=v.as_object()?;
        if obj.keys().any(|k|k!="$data"&&k!="$content"){return None}
        obj.get("$data")?.as_str()
    })?;
    let hex=s.strip_prefix("0x")?;
    if hex.len()!=8||!hex.bytes().all(|b|b.is_ascii_hexdigit()){return None}
    u32::from_str_radix(hex,16).ok()
}
fn score(v:&Value)->Option<f64>{
    v.as_f64().filter(|x|x.is_finite()&&(MIN_SCORE..=MAX_SCORE).contains(x))
}
fn breaks(v:&Value)->Option<u64>{v.as_u64().filter(|n|*n<=MAX_BREAKS)}

fn observed_rank(score:Option<f64>,breaks:Option<u64>)->(Option<&'static str>,Option<&'static str>){
    let (Some(s),Some(level))=(score,breaks)else{return(None,None)};
    // Only authenticated supported build callers can use this projection.
    // The independently documented 1.0.2.1 game mapping uses float32
    // comparisons. State 3 permanently overrides the score; other valid
    // state values are not additional ranks. Their warning labels are not
    // asserted. Recheck input bounds here as well as at the parser boundary.
    if !s.is_finite()||!(MIN_SCORE..=MAX_SCORE).contains(&s)||level>MAX_BREAKS{return(None,None)}
    if level==3{return(Some("irredeemable"),Some("supported_build_hold"))}
    let s=s as f32;
    let rank=if s> -11.0{"professional"}else if s> -41.0{"hardened"}
        else if s> -71.0{"violent"}else{"psycho"};
    (Some(rank),Some("supported_build_thresholds"))
}

fn project(row:&Value)->Option<Value>{
    let s=row.get(SCORE).and_then(score);
    let b=row.get(BREAKS).and_then(breaks);
    if s.is_none()&&b.is_none(){return None}
    let (rank,evidence)=observed_rank(s,b);
    Some(json!({
        "score":s,"minScore":MIN_SCORE,"maxScore":MAX_SCORE,
        "breakingPoints":b,"maxBreakingPoints":MAX_BREAKS,
        "rank":rank,"rankEvidence":evidence
    }))
}

/// The selected authenticated PlayerCharacter block is shared with the
/// relationship reader, but the two scores here are separately owner-bound.
/// A duplicate or unreadable identity does not silently choose another row.
pub(super) fn read_profiles(section:Option<&Value>)->[Option<Value>;2]{
    let empty=[None,None];
    let Some(rows)=section.and_then(|v|v.get(SETS)).and_then(Value::as_array)else{return empty};
    if rows.len()>MAX_RECORDS{return empty}
    let mut matched:[Option<&Value>;2]=[None,None];
    let mut duplicate=[false,false];
    for row in rows{
        if !row.is_object(){return empty}
        let Some(id)=row.get(OWNER).and_then(actor_hash)else{return empty};
        if let Some(i)=ACTORS.iter().position(|&a|a==id){
            if matched[i].replace(row).is_some(){duplicate[i]=true}
        }
    }
    std::array::from_fn(|i|if duplicate[i]{None}else{matched[i].and_then(project)})
}

#[cfg(test)]
mod tests{
    use super::*;
    fn row(id:u32,s:Value,b:Value)->Value{json!({
        OWNER:{"$data":format!("0x{id:08x}")},SCORE:s,BREAKS:b
    })}
    fn block(rows:Vec<Value>)->Value{json!({SETS:rows,"$0xab1347a3":90})}
    #[test]fn exact_owner_and_supported_build_rank_independent_of_order(){
        let v=block(vec![row(ACTORS[1],json!(-24.200001),json!(0)),
            row(ACTORS[0],json!(4.0),json!(0)),row(0x12345678,json!(-100.0),json!(3))]);
        let [j,l]=read_profiles(Some(&v));
        let j=j.unwrap();let l=l.unwrap();
        assert_eq!(j["rank"],"professional");assert_eq!(j["rankEvidence"],"supported_build_thresholds");
        assert_eq!(l["rank"],"hardened");assert_eq!(l["score"],-24.200001);
        assert_eq!(l["breakingPoints"],0);assert_eq!(l["maxBreakingPoints"],3);
        assert_eq!(observed_rank(Some(-25.0),Some(0)).0,Some("hardened"));
        assert_eq!(observed_rank(Some(-27.0),Some(0)).0,Some("hardened"));
    }
    #[test]fn exact_float32_boundaries_and_supported_score_range(){
        for (n,expected) in [
            (10.0,"professional"),(4.0,"professional"),(0.0,"professional"),
            (-10.999999,"professional"),(-11.0,"hardened"),(-11.000001,"hardened"),
            (-25.0,"hardened"),(-40.999996,"hardened"),(-41.0,"violent"),
            (-41.000004,"violent"),(-55.0,"violent"),(-70.999992,"violent"),
            (-71.0,"psycho"),(-71.000008,"psycho"),(-100.0,"psycho")
        ]{for b in 0..=2{
            assert_eq!(observed_rank(Some(n),Some(b)),(Some(expected),Some("supported_build_thresholds")));
        }}
        // At the float32 boundary, the saved representation is rounded
        // before selecting a tier, not rounded visually in the UI.
        assert_eq!(observed_rank(Some(-10.99999999),Some(0)).0,Some("hardened"));
        for n in [-100.01,10.01,f64::INFINITY,f64::NAN]{assert_eq!(observed_rank(Some(n),Some(0)),(None,None))}
        assert_eq!(observed_rank(Some(5.0),Some(4)),(None,None));
        assert_eq!(observed_rank(None,Some(3)),(None,None));
    }
    #[test]fn permanent_hold_wins_over_observed_score_but_invalid_fields_do_not(){
        let v=block(vec![row(ACTORS[0],json!(4.0),json!(3)),row(ACTORS[1],json!(-100.0),json!(4))]);
        let [j,l]=read_profiles(Some(&v));
        let j=j.unwrap();let l=l.unwrap();
        assert_eq!(j["rank"],"irredeemable");assert_eq!(j["rankEvidence"],"supported_build_hold");
        assert_eq!(j["score"],4.0);assert_eq!(j["breakingPoints"],3);
        assert_eq!(l["score"],-100.0);assert!(l["breakingPoints"].is_null()&&l["rank"].is_null());
        let v=block(vec![row(ACTORS[0],json!(11.0),json!(3)),row(ACTORS[1],json!(null),json!(0))]);
        let [j,l]=read_profiles(Some(&v));let j=j.unwrap();let l=l.unwrap();
        assert!(j["score"].is_null()&&j["rank"].is_null());
        assert_eq!(j["breakingPoints"],3);assert_eq!(l["breakingPoints"],0);
        assert!(l["score"].is_null()&&l["rank"].is_null());
    }
    #[test]fn malformed_owner_or_duplicate_cannot_transfer_profile_between_actors(){
        let v=block(vec![row(ACTORS[0],json!(4.0),json!(0)),row(ACTORS[0],json!(-100.0),json!(3)),
            row(ACTORS[1],json!(-27.0),json!(0))]);
        let [j,l]=read_profiles(Some(&v));
        assert!(j.is_none());assert_eq!(l.unwrap()["rank"],"hardened");
        let v=block(vec![row(ACTORS[0],json!(4.0),json!(0)),json!({SCORE:4.0,BREAKS:0})]);
        assert_eq!(read_profiles(Some(&v)),[None,None]);
        let v=block(vec![row(ACTORS[0],json!("4"),json!(0.5))]);
        assert_eq!(read_profiles(Some(&v)),[None,None]);
        assert_eq!(read_profiles(None),[None,None]);
        assert_eq!(read_profiles(Some(&block(vec![row(ACTORS[0],json!(4.0),json!(0));65]))),[None,None]);
    }
}
