//! Vice City Save Vault - read-only normalized views of an authenticated JSAV.
//! No save decoder, filesystem, keys, process access, network or writer here.
//! The caller MUST bind the already strictly parsed story to the current
//! selected SARC slot, verify its ASAV authentication and clear-header date,
//! then pass that date. A user-supplied JSON is not authenticated by this module.
//! Factual schema references (MIT):
//! - Stenda-Group/LeonidaSaveEditor Game/SaveReader.cs blob 7e812c7240232195e5e2c6a2fb121a861f9dff6a,
//!   Game/Weapons.cs blob 8be5f90878f21156c0fd5e7a34c3396cd0ea0d7f,
//!   Game/Money.cs blob 3781a0f69f94e80494578945a1d64eba1b77757e.
//! - ragetools/openrage save/story/mod.rs blob 2eaefb4c225674724389c019d62d6ed8e975b90c,
//!   save/stats/mod.rs blob 7d0d78b33c58ba91c78491eff4bd3399450b7991.
//! - 0x000NULL/gta6-save-editor docs/STORY-SKIP.md blob efe76c3685b64a22e294fed9ed14102977ea03ab,
//!   storyskip.js blob 223de5cc83385af675e5b469d8ef050dd1956030, measured saved active
//!   protagonist fields; https://vicehook.com/save-editor/FORMAT.txt.
//! - Persistent character identities independently corroborated by the
//!   Kerosene team's published game measurements (research/peds/jason-and-lucia).
//! Only identifiers, facts and data-format observations; no upstream code copied.
use serde_json::{Value,json};
use std::collections::{HashMap,HashSet};
use chrono::{DateTime,Utc,SecondsFormat};
#[path="live_metric_catalog.rs"]
mod catalog;
#[path="live_finance.rs"]
mod finance;
#[path="criminal_profile.rs"]
mod criminal_profile;
use catalog::StatKey;

const SOURCE:&str="Authenticated local story save";
const MAX_ROWS:usize=250_000;
const MAX_RECORDS:usize=64;
const MAX_CONTENT:usize=30_000;
const MAX_SAFE_INT:u64=(1u64<<53)-1;

pub struct StoryView<'a>{
    pub stats:Option<&'a Value>,
    pub inventory:Option<&'a Value>,
    pub bank_ledger:Option<&'a Value>,
    pub player_ped:Option<&'a Value>,
    pub initial_spawn:Option<&'a Value>,
    pub character_state:Option<&'a Value>,
    pub physique:Option<&'a Value>,
    pub completion:Option<&'a Value>,
    pub discoveries:Option<&'a Value>,
    pub unlocks:Option<&'a Value>,
    pub relationship:Option<&'a Value>,
}
impl<'a> StoryView<'a>{
    /// Lookup returns only inner field objects, not raw block wrappers.
    pub fn from_lookup(mut code:impl FnMut(u32)->Option<&'a Value>,mut script:impl FnMut(u32)->Option<&'a Value>)->Self{
        Self{
            stats:code(0x0635cbd9),inventory:code(0xd3f59a5e),bank_ledger:script(0x6296c122),
            player_ped:code(0xe528fe31),initial_spawn:script(0xec2a7ce9),
            character_state:script(0x96f1a1c3),physique:script(0x46f14889),
            completion:script(0x5299e475),discoveries:code(0xdbf71c51),
            unlocks:code(0x7f587594),relationship:code(0x22a87829),
        }
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum Kind{Time,Count,Percent,Distance,Dollars}
// Shared normalized field allowlist from the project's previous public-format
// statistics reader. Names and units are unchanged.
const FIELDS:&[((u32,u32,u32), &[&str],Kind)]=&[
    ((0xFCF37417,0x00000000,0x5B5EEFFE), &["totalPlaytimeSeconds"], Kind::Time),
    ((0xFCF37417,0x00000000,0x99B6B6DC), &["togetherPlaytimeSeconds"], Kind::Time),
    ((0xD3526971,0x00000000,0x5B5EEFFE), &["overallPercent"], Kind::Percent),
    ((0xD3526971,0xAE6E9C22,0x5B5EEFFE), &["storyPercent"], Kind::Percent),
    ((0x2494118A,0x00000000,0x5B5EEFFE), &["missions", "optionalTasksCompleted"], Kind::Count),
    ((0xFCF37417,0x00000000,0x25350E5C), &["characters", "jason", "playtimeSeconds"], Kind::Time),
    ((0x6A2101EE,0x151FA137,0x25350E5C), &["characters", "jason", "cardioLevelUps"], Kind::Count),
    ((0x6A2101EE,0xBA36579A,0x25350E5C), &["characters", "jason", "strengthLevelUps"], Kind::Count),
    ((0x6A2101EE,0xE391E9E5,0x25350E5C), &["characters", "jason", "focusLevelUps"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0x25350E5C), &["characters", "jason", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0x25350E5C), &["characters", "jason", "soloMeditations"], Kind::Count),
    ((0xFCF37417,0x00000000,0xB3634B85), &["characters", "lucia", "playtimeSeconds"], Kind::Time),
    ((0x6A2101EE,0x151FA137,0xB3634B85), &["characters", "lucia", "cardioLevelUps"], Kind::Count),
    ((0x6A2101EE,0xBA36579A,0xB3634B85), &["characters", "lucia", "strengthLevelUps"], Kind::Count),
    ((0x6A2101EE,0xE391E9E5,0xB3634B85), &["characters", "lucia", "focusLevelUps"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0xB3634B85), &["characters", "lucia", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0xB3634B85), &["characters", "lucia", "soloMeditations"], Kind::Count),
    ((0xD27AC355,0x36EFDB93,0x5B5EEFFE), &["activities", "distanceMeters", "walking"], Kind::Distance),
    ((0xD27AC355,0x68AB84B5,0x5B5EEFFE), &["activities", "distanceMeters", "running"], Kind::Distance),
    ((0xD27AC355,0x5DA2A411,0x5B5EEFFE), &["activities", "distanceMeters", "swimming"], Kind::Distance),
    ((0xD27AC355,0x8B00064C,0x5B5EEFFE), &["activities", "distanceMeters", "landVehicle"], Kind::Distance),
    ((0xD27AC355,0x001DB47A,0x5B5EEFFE), &["activities", "distanceMeters", "watercraft"], Kind::Distance),
    ((0xD27AC355,0x4538C3B2,0x5B5EEFFE), &["activities", "distanceMeters", "aircraft"], Kind::Distance),
    ((0xD27AC355,0x5B5D91FD,0x5B5EEFFE), &["activities", "distanceMeters", "parachute"], Kind::Distance),
    ((0xD27AC355,0xA2663418,0x5B5EEFFE), &["activities", "distanceMeters", "underwater"], Kind::Distance),
    ((0x85715126,0x612920B7,0x5B5EEFFE), &["activities", "fishCaught"], Kind::Count),
    ((0xE07DDDC2,0x00000000,0x5B5EEFFE), &["activities", "meditationSpotsCompleted"], Kind::Count),
    ((0x2BECC89C,0x00000000,0x5B5EEFFE), &["activities", "gymMemberships"], Kind::Count),
    ((0x0A5C48B6,0x00000000,0x5B5EEFFE), &["activities", "gymExercisesCompleted"], Kind::Count),
    ((0x75E82AEA,0x00000000,0x5B5EEFFE), &["activities", "meditations"], Kind::Count),
    ((0x6B8C17A2,0x612920B7,0x5B5EEFFE), &["activities", "fishingSpeciesCaught"], Kind::Count),
    ((0x692FF164,0x612920B7,0x5B5EEFFE), &["activities", "fishLost"], Kind::Count),
    ((0xD70BB3FC,0x00000000,0x5B5EEFFE), &["activities", "uniqueRacesWon"], Kind::Count),
    ((0x44C9B543,0x3CD8DD9F,0x5B5EEFFE), &["activities", "stuntJumpsCompleted"], Kind::Count),
    ((0x725CE4E1,0x3CD8DD9F,0x5B5EEFFE), &["activities", "stuntJumpsDiscovered"], Kind::Count),
    ((0x44C9B543,0x0A1A8FE7,0x5B5EEFFE), &["activities", "stuntsCompleted"], Kind::Count),
    ((0xA1A4B648,0x00000000,0x5B5EEFFE), &["activities", "challengesCompleted"], Kind::Count),
    ((0x41F14D28,0x57682BAB,0x5B5EEFFE), &["activities", "basketballHoops"], Kind::Count),
    ((0x358351B9,0xA34B1939,0x5B5EEFFE), &["activities", "foodEaten"], Kind::Count),
    ((0x358351B9,0x543652CE,0x5B5EEFFE), &["activities", "drinksConsumed"], Kind::Count),
    ((0x348D8FA4,0x08DCB100,0x5B5EEFFE), &["transport", "taxisTaken"], Kind::Count),
    ((0x348D8FA4,0x1A10B2A1,0x5B5EEFFE), &["transport", "publicTransitTaken"], Kind::Count),
    ((0x348D8FA4,0x2C71251F,0x5B5EEFFE), &["transport", "vehiclesRented"], Kind::Count),
    ((0x348D8FA4,0x57C2E5F7,0x5B5EEFFE), &["transport", "rideshareTrips"], Kind::Count),
    ((0x348D8FA4,0xB6BBEFD4,0x5B5EEFFE), &["transport", "vehicleRecharges"], Kind::Count),
    ((0x348D8FA4,0xF29E8AD2,0x5B5EEFFE), &["transport", "vehicleRefuels"], Kind::Count),
    ((0x348D8FA4,0xEEF65FE1,0x5B5EEFFE), &["transport", "vehiclesRegistered"], Kind::Count),
    ((0xC11DBDDF,0x00000000,0x5B5EEFFE), &["transport", "garagesOwned"], Kind::Count),
    ((0x9AFE26CC,0xDD245B9C,0x5B5EEFFE), &["transport", "standoutVehiclesFound"], Kind::Count),
    ((0xD3526971,0x064B814A,0x5B5EEFFE), &["checklist", "kentonSets"], Kind::Percent),
    ((0xD3526971,0x09055145,0x5B5EEFFE), &["checklist", "collectibleCardSets"], Kind::Percent),
    ((0xD3526971,0x3854E2D1,0x5B5EEFFE), &["checklist", "wainkLocations"], Kind::Percent),
    ((0xD3526971,0x3C1FF692,0x5B5EEFFE), &["checklist", "underwaterDiscoveries"], Kind::Percent),
    ((0xD3526971,0xA224761E,0x5B5EEFFE), &["checklist", "magazinesBooksComics"], Kind::Percent),
    ((0xD3526971,0x8B41AF94,0x5B5EEFFE), &["checklist", "discoveredStyles"], Kind::Percent),
    ((0xD3526971,0x785B43AA,0x5B5EEFFE), &["checklist", "raceChallengeGoldMedals"], Kind::Percent),
    ((0xD3526971,0xE92206E3,0x5B5EEFFE), &["checklist", "videoGames"], Kind::Percent),
    ((0xD3526971,0xDA956BAB,0x5B5EEFFE), &["checklist", "poolOpponents"], Kind::Percent),
    ((0xD3526971,0xEF2D00A2,0x5B5EEFFE), &["checklist", "miniGolf"], Kind::Percent),
    ((0xD3526971,0xED95C41D,0x5B5EEFFE), &["checklist", "droneTrials"], Kind::Percent),
    ((0xD3526971,0x7FDAF325,0x5B5EEFFE), &["checklist", "baseModelVehicles"], Kind::Percent),
    ((0xD3526971,0xE759C3F0,0x5B5EEFFE), &["checklist", "animals"], Kind::Percent),
    ((0xD3526971,0xD70BB3FC,0x5B5EEFFE), &["checklist", "uniqueRaces"], Kind::Percent),
    ((0xD3526971,0xE07DDDC2,0x5B5EEFFE), &["checklist", "meditationSpots"], Kind::Percent),
    ((0xD3526971,0x0A1A8FE7,0x5B5EEFFE), &["checklist", "stunts"], Kind::Percent),
    ((0xD3526971,0xA1A4B648,0x5B5EEFFE), &["checklist", "challenges"], Kind::Percent),
    ((0xD3526971,0x57682BAB,0x5B5EEFFE), &["checklist", "basketballHoops"], Kind::Percent),
    ((0xD3526971,0x9CF7E52D,0x5B5EEFFE), &["checklist", "optionalTasks"], Kind::Percent),
    ((0xD3526971,0x336165A1,0x5B5EEFFE), &["checklist", "gangOperations"], Kind::Percent),
    ((0xD3526971,0xFF8E60AB,0x5B5EEFFE), &["checklist", "bankJobs"], Kind::Percent),
    ((0xD3526971,0x394A10CC,0x5B5EEFFE), &["checklist", "paydayLoanJobs"], Kind::Percent),
    ((0xD3526971,0x03DB1CA3,0x5B5EEFFE), &["checklist", "smashAndGrabs"], Kind::Percent),
    ((0xD3526971,0x9FD5C77F,0x5B5EEFFE), &["checklist", "holdUps"], Kind::Percent),
    ((0xD3526971,0x986F9D9B,0x5B5EEFFE), &["checklist", "narcoticsFenced"], Kind::Percent),
    ((0xD3526971,0x830D57D1,0x5B5EEFFE), &["checklist", "jewelryFenced"], Kind::Percent),
    ((0xD3526971,0xF2100F6E,0x5B5EEFFE), &["checklist", "markedBillsFenced"], Kind::Percent),
    ((0xD3526971,0x45D2D4C4,0x5B5EEFFE), &["checklist", "vehiclesFenced"], Kind::Percent),
    ((0xD3526971,0x7AEE1FA5,0x5B5EEFFE), &["checklist", "vaultsHit"], Kind::Percent),
    ((0xD3526971,0x7F85CC27,0x5B5EEFFE), &["checklist", "standardWeapons"], Kind::Percent),
    ((0xD3526971,0x3568F5FE,0x5B5EEFFE), &["checklist", "shootingRangeGoldMedals"], Kind::Percent),
    ((0xD3526971,0xA49F352B,0x5B5EEFFE), &["checklist", "bretTargetDecks"], Kind::Percent),

];

fn col(v:Option<&Value>)->Option<&[Value]>{
    let v=v?;
    if let Some(a)=v.as_array(){return (a.len()<=MAX_ROWS).then_some(a)}
    let o=v.as_object()?;
    if let Some(a)=o.get("$data").and_then(Value::as_array){return (a.len()<=MAX_ROWS).then_some(a)}
    // Game omits $data in explicitly typed empty columns. Missing columns
    // are not equivalent to empty columns; arbitrary objects aren't either.
    let typ=o.get("$content")?.as_str()?;
    let accepted=["int_array","uint_array","int64_array","uint64_array","short_array","char_array","float_array","bool_array"];
    (o.len()<=2&&!o.contains_key("$data")&&accepted.contains(&typ)).then_some(&[])
}
fn unsigned(v:&Value)->Option<u32>{v.as_u64().and_then(|n|u32::try_from(n).ok())}
fn signed_hash(v:&Value)->Option<u32>{
    unsigned(v).or_else(||v.as_i64().and_then(|n|i32::try_from(n).ok()).map(|n|n as u32))
}
fn hash_value(v:&Value)->Option<u32>{
    if let Some(n)=signed_hash(v){return Some(n)}
    let s=v.as_object()?.get("$data")?.as_str()?;
    let h=s.strip_prefix("0x")?;
    if h.len()!=8||!h.bytes().all(|b|b.is_ascii_hexdigit()){return None}
    u32::from_str_radix(h,16).ok()
}
fn id64(v:&Value)->Option<u64>{v.as_u64().or_else(||v.as_i64().map(|n|n as u64))}
fn set_path(root:&mut Value,path:&[&str],v:Value){
    let mut node=root;
    for key in &path[..path.len()-1]{
        if node.is_null(){*node=json!({})}
        node=&mut node[*key]
    }
    if node.is_null(){*node=json!({})}
    node[path[path.len()-1]]=v;
}
fn metric(v:&Value,kind:Kind)->Option<Value>{
    match kind{
        Kind::Time=>Some(json!(v.as_u64().filter(|n|*n<=MAX_SAFE_INT)? as f64/1000.0)),
        Kind::Count=>Some(json!(v.as_u64().filter(|n|*n<=u32::MAX as u64)?)),
        Kind::Dollars=>Some(json!(v.as_u64().filter(|n|*n<=MAX_SAFE_INT)?)),
        Kind::Percent|Kind::Distance=>{
            let limit=if kind==Kind::Percent{100.0}else{1e12};
            Some(json!(v.as_f64().filter(|n|n.is_finite()&&*n>=0.0&&*n<=limit)?))
        }
    }
}
const DICTIONARIES:[&str;3]=["$0x50983a95","$0x592f1d24","$0xe93457ea"];
const INDEXES:[&str;3]=["$0x92f37a48","$0x4d20ff5b","$0x46be9d78"];
const STAT_VALUE:&str="$0x450ce2f0";

// Keep borrowed values only during the authenticated request. Count unknown
// triples/families without serializing them, exposing raw identifiers, or
// inferring meaning from a base hash with an unverified qualifier/owner.
struct StatsRows<'a>{
    values:HashMap<StatKey,&'a Value>,
    families:HashSet<u32>,
    recognized:HashSet<StatKey>,
    mapped:HashSet<StatKey>,
}
impl StatsRows<'_>{
    fn unsigned(&self,key:StatKey)->Option<u64>{self.values.get(&key)?.as_u64().filter(|n|*n<=MAX_SAFE_INT)}
    fn accepted(&mut self,key:StatKey){if self.values.contains_key(&key){self.recognized.insert(key);self.mapped.insert(key);}}
    fn coverage(&self)->Value{
        let present=self.values.keys().filter(|k|self.recognized.contains(k)).count();
        let families:HashSet<_>=self.mapped.iter().map(|k|k.0).collect();
        json!({"statRows":self.values.len(),"knownRows":self.mapped.len(),
            "unknownRows":self.values.len()-present,"invalidKnownRows":present-self.mapped.len(),
            "statFamilies":self.families.len(),"knownFamilies":families.len(),
            "unmappedFamilies":self.families.len()-families.len(),
            "catalogEntries":catalog::SCREEN.len()})
    }
}
const ACTOR_STATS:[(&str,u32);2]=[("jason",0x25350e5c),("lucia",0xb3634b85)];
const CURRENT_LEVEL:u32=0x29bf0dee;
const ATTR_SUBS:[u32;4]=[0xba36579a,0x151fa137,0xe391e9e5,0x9c0e774c];
const MONEY_NOW_POCKET:u32=0x6cd9e9f2;
const MONEY_NOW_CHECKING:u32=0xf910bc27;
const MONEY_NOW_SAVINGS:u32=0x76ec53b8;
const MONEY_NOW_STASH:u32=0xb2b08393;
const MONEY_NOW_COMBINED:u32=0xfac57990;
fn stat_rows(sec:&Value)->Option<StatsRows<'_>>{
    let sec=sec.as_object()?;
    let dict:Vec<Vec<u32>>=DICTIONARIES.iter().map(|k|col(sec.get(*k))?.iter().map(unsigned).collect::<Option<Vec<_>>>()).collect::<Option<_>>()?;
    let mut recognized:HashSet<StatKey>=FIELDS.iter().map(|f|f.0).chain(catalog::SCREEN.iter().map(|f|f.key)).collect();
    for (_,owner) in ACTOR_STATS{
        for sub in ATTR_SUBS{recognized.insert((CURRENT_LEVEL,sub,owner));}
        for base in [MONEY_NOW_POCKET,MONEY_NOW_CHECKING,MONEY_NOW_SAVINGS]{recognized.insert((base,0,owner));}
    }
    recognized.insert((MONEY_NOW_STASH,0,ACTOR_STATS[0].1));
    let mut values=HashMap::new();let mut families=HashSet::new();
    let mut rows=0usize;
    for table in sec.values().filter_map(Value::as_object){
        if !INDEXES.iter().any(|k|table.contains_key(*k))&&!table.contains_key(STAT_VALUE){continue}
        let ix:Vec<_>=INDEXES.iter().map(|k|col(table.get(*k))).collect::<Option<_>>()?;
        let data=col(table.get(STAT_VALUE))?;
        if ix.iter().any(|v|v.len()!=data.len()){return None}
        rows=rows.checked_add(data.len())?;
        if rows>MAX_ROWS{return None}
        for (i,v) in data.iter().enumerate(){
            let idx=|j:usize|dict[j].get(usize::try_from(ix[j][i].as_u64()?).ok()?).copied();
            let key=(idx(0)?,idx(1)?,idx(2)?);
            families.insert(key.0);
            // Reject duplicates rather than selecting whichever appears last.
            if values.insert(key,v).is_some(){return None}
        }
    }
    Some(StatsRows{values,families,recognized,mapped:HashSet::new()})
}
fn metric_unit(kind:Kind)->&'static str{match kind{
    Kind::Time=>"seconds",Kind::Count=>"count",Kind::Percent=>"percent",Kind::Distance=>"meters",Kind::Dollars=>"dollars"
}}
fn apply_stat_metrics(rows:&mut StatsRows,out:&mut Value){
    let mut direct=HashMap::new();let mut missing=false;
    for (key,path,kind) in FIELDS{
        direct.insert(*key,path.join("."));
        if let Some(v)=rows.values.get(key).and_then(|v|metric(v,*kind)){
            set_path(out,path,v);rows.accepted(*key);
        }else{missing=true;}
    }
    let mut groups=Vec::new();
    for (id,ru,en) in catalog::GROUPS{
        let mut metrics=Vec::new();
        for f in catalog::SCREEN.iter().filter(|f|f.group==*id){
            if let Some(v)=rows.values.get(&f.key).and_then(|v|metric(v,f.kind)){
                metrics.push(json!({"id":f.id,"labelRu":f.ru,"labelEn":f.en,"scope":f.scope,
                    "unit":metric_unit(f.kind),"value":v,"directPath":direct.get(&f.key)}));
                rows.accepted(f.key);
            }
        }
        if !metrics.is_empty(){groups.push(json!({"id":id,"titleRu":ru,"titleEn":en,"metrics":metrics}));}
    }
    out["metricGroups"]=json!(groups);
    if !rows.mapped.is_empty(){out["sourceSections"]["statistics"]=json!("available");}
    if missing{warning(out,"Some game counters are absent or invalid; missing is not zero.")}
}
fn warning(out:&mut Value,msg:&str){out["warnings"].as_array_mut().expect("static warnings array").push(json!(msg));}
fn blank(timestamp:&str)->Value{
    let mut out=json!({"schemaVersion":1,"source":SOURCE,"dataOrigin":"authenticated_local_save","verifiedSaveTimestamp":timestamp,
        "importedAt":Utc::now().to_rfc3339_opts(SecondsFormat::Secs,true),"reportedExportedAt":null,
        "storyPercent":null,"overallPercent":null,"totalPlaytimeSeconds":null,"togetherPlaytimeSeconds":null,
        "characters":{"jason":{},"lucia":{}},"activities":{"distanceMeters":{}},"transport":{},
        "checklist":{"optionalTasks":null},"missions":{"optionalTasksCompleted":null,"storyMissions":null,"sideMissions":null,
        "storyMissionsReportedCompleted":null,"storyMissionsReportedTotal":null,"sideMissionsReportedCompleted":null,"sideMissionsReportedTotal":null,
        "completedContentRecords":null,"storyCompletionRecords":null,"otherCompletionRecords":null},
        "progressCategories":null,"progressMissing":null,"activeCharacter":null,"metricGroups":[],"coverage":null,
        "discoverySummary":null,"unlockSummary":null,"finances":{"checkingBalanceDollars":null,"savingsBalanceDollars":null,"accountFrozen":null,
            "totalWalletCashDollars":null,"sharedBankBalanceDollars":null,"totalLiquidDollars":null,"balanceStatus":null},
        "relationship":null,"warnings":[],"sourceSections":{"statistics":"unavailable","inventory":"unavailable","savedActiveCharacter":"unavailable",
        "characterState":"unavailable","physique":"unavailable","completion":"unavailable","discoveries":"unavailable","unlocks":"unavailable","relationship":"unavailable","criminalProfile":"unavailable"}});
    for (_,path,_) in FIELDS{set_path(&mut out,path,Value::Null)}
    for id in ["jason","lucia"]{
        let c=&mut out["characters"][id];
        c["walletCashDollars"]=Value::Null;
        c["savedActive"]=Value::Null;
        c["playedBefore"]=Value::Null; // deprecated: recorded time is not controlled play
        c["recordedPlaytime"]=Value::Null;
        c["hasRecordedData"]=json!(false);
        c["accessStatus"]=json!("unknown");
        c["accessEvidence"]=Value::Null;
        c["showProfile"]=json!(false);
        c["profileRecorded"]=Value::Null;
        c["physique"]=Value::Null; // obsolete unlabeled representation
        c["attributes"]=json!({"strength":null,"cardio":null,"focus":null,"weight":null});
        c["appearance"]=Value::Null;
        c["criminalProfile"]=Value::Null;
        c["bankPremium"]=Value::Null;
        c["availability"]=json!({"status":"unknown","evidence":null});
    }
    out
}
fn owner_id(v:&Value)->Option<&'static str>{
    match signed_hash(v)?{0xc0000003=>Some("jason"),0xc0000002=>Some("lucia"),_=>None}
}
fn persist_id(v:&Value)->Option<&'static str>{
    match hash_value(v)?{0x072b3ff4=>Some("jason"),0xd058819f=>Some("lucia"),_=>None}
}
const SCRIPT_DATA:&str="$0x45a134ec";
fn script_inner(v:Option<&Value>)->Option<&Value>{v?.get(SCRIPT_DATA)}
fn saved_active(view:&StoryView)->Option<&'static str>{
    let ped=persist_id(view.player_ped?.get("$0x4e97df33")?)?;
    // Primary MIT source storyskip.js place() confirms the spawn's inner
    // structured record, not a direct field of the script block. Compare
    // both documented saved protagonist IDs, including signed encoding.
    let spawn=script_inner(view.initial_spawn)?.get("$0xdee94c27")?;
    let last=persist_id(spawn.get("$0x72f469e2")?)?;
    (ped==last).then_some(ped)
}

const RECORDS:&str="$0x789bdd41";
const OWNER_ID:&str="$0x3e226822";
const MAIN:&str="$0xfc8f2620";
const PARENTS:&str="$0xd558e4da";
const REGISTERED:&str="$0xabb1e011";
const IDS:&str="$0xb4bfeab1";
const PARENT_INDEX:&str="$0xc5730137";
const ITEM:&str="$0xbe8e255c";
const SLOT:&str="$0x12ae4287";
const COUNT:&str="$0xe3fead7a";
const CASH:u32=0x7c407083;
const WALLET:u32=0x7b78a969;
const WALLET_POCKET:u32=0xed7f9a66;
const WALLET_CASH_SLOT:u32=0xf8248dc6;
const POCKET_SLOT:u32=0x58dd14da;
const CHECKING:u32=0x33d93b8c;
const SAVINGS:u32=0x3cc125de;
// Measured slot and pocket pairs documented by both OpenRage and Leonida.
// An unknown bank layout or pocket is refused, not blindly added to a sum.
const CHECKING_POCKETS:&[(u32,u32,u64)]=&[(0x26457c8e,6837455,15000),(0x33894998,0x81cc2559,85000),(0x00fc0216,0x9e5f7b71,400000),(0xdb44180c,0x33aff5cf,1500000)];
const SAVINGS_POCKETS:&[(u32,u32,u64)]=&[(0xcfefdcf1,0x937a1270,5000),(0xb84a2da6,0x788d0627,95000),(0xa61b8949,0xa4373f43,400000),(0x6ab81283,0x8d339a67,500000),(0x88e64edf,0x3afc3978,1_000_000)];
struct InvItem{id:u64,parent:Option<u64>,item:u32,slot:u32,count:i64,registered:bool}
struct InvRecord{owner:Option<&'static str>,items:Vec<InvItem>}
fn one<T>(mut it:impl Iterator<Item=T>)->Option<T>{
    let first=it.next()?;it.next().is_none().then_some(first)
}
fn parse_record(v:&Value)->Option<InvRecord>{
    let owner=v.get(OWNER_ID).and_then(owner_id);
    let main=v.get(MAIN)?.as_object()?;
    let parents=col(v.get(PARENTS))?.iter().map(id64).collect::<Option<Vec<_>>>()?;
    let codes=col(v.get(REGISTERED))?.iter().map(Value::as_u64).collect::<Option<Vec<_>>>()?;
    let code_set:HashSet<_>=codes.iter().copied().collect();
    if code_set.len()!=codes.len(){return None}
    let ids=col(main.get(IDS))?;let pidx=col(main.get(PARENT_INDEX))?;
    let keys=col(main.get(ITEM))?;let slots=col(main.get(SLOT))?;let counts=col(main.get(COUNT))?;
    if [pidx.len(),keys.len(),slots.len(),counts.len()].iter().any(|n|*n!=ids.len()){return None}
    let mut seen=HashSet::new();let mut items=Vec::with_capacity(ids.len());
    for i in 0..ids.len(){
        let id=id64(&ids[i])?;
        if !seen.insert(id){return None}
        // Parent table indices not pointing to known items must not prove
        // a wallet chain. The game's root/sentinel can have no parent.
        let parent=pidx[i].as_u64().and_then(|j|usize::try_from(j).ok()).and_then(|j|parents.get(j).copied());
        items.push(InvItem{id,parent,item:signed_hash(&keys[i])?,slot:signed_hash(&slots[i])?,
            count:counts[i].as_i64()?,registered:code_set.contains(&(((i as u64)<<4)|1))});
    }
    Some(InvRecord{owner,items})
}
fn registered(rec:&InvRecord)->impl Iterator<Item=&InvItem>{rec.items.iter().filter(|i|i.registered)}
fn pocket_cash(rec:&InvRecord,pocket:&InvItem,slot:u32,cap:u64)->Option<u64>{
    let candidates:Vec<_>=registered(rec).filter(|i|i.parent==Some(pocket.id)&&i.item==CASH).collect();
    if candidates.is_empty(){
        // Verified extant empty wallet/bank pocket is known zero; the game
        // drops its cash row at zero. Missing root/pocket remains unknown.
        return Some(0)
    }
    let item=one(candidates.into_iter())?;
    if item.slot!=slot{return None}
    u64::try_from(item.count).ok().filter(|n|*n<=cap)
}
fn wallet_cash(rec:&InvRecord)->Option<u64>{
    let wallet=one(registered(rec).filter(|i|i.item==WALLET))?;
    let pocket=one(registered(rec).filter(|i|i.item==WALLET_POCKET&&i.parent==Some(wallet.id)&&i.slot==POCKET_SLOT))?;
    pocket_cash(rec,pocket,WALLET_CASH_SLOT,20_000)
}
fn apply_chars(view:&StoryView,out:&mut Value)->Option<()>{
    let list=script_inner(view.character_state)?.get("$0x30aa3b16")?.as_array()?;
    if list.len()>MAX_RECORDS{return None}
    for owner in ["jason","lucia"]{
        let row=one(list.iter().filter(|r|r.get("$0xdba48883").and_then(persist_id)==Some(owner)));
        if let Some(row)=row{
            let c=&mut out["characters"][owner];
            c["profileRecorded"]=json!(true);
            // Only confirmed flag bit 2: premium bank card. No flag here
            // has been established as the alternate-character unlock.
            c["bankPremium"]=json!(row.get("$0x13964c2c").and_then(hash_value).map(|v|v&2!=0));
        }
    }
    Some(())
}
// Measured game-written records: NotHGM/save-garage d0eb3fda, docs/physique-notes.md
// and dev_notes/body_153.md. The previous unlabeled slots were wrong: body
// encoding is 4 * muscle + weight, and 62d12a89 is cardio sessions, not a level.
// These are factual observations, not the GPL editor's code or write algorithm.
fn apply_attributes(view:&StoryView,rows:&mut StatsRows,out:&mut Value)->Option<()>{
    let records=script_inner(view.physique)?.as_object()?;
    if records.len()>MAX_RECORDS{return None}
    let mut conflict=false;
    for ((who,owner),record_key,strength_max) in [(ACTOR_STATS[0],"$0x6e3c5198",3u64),(ACTOR_STATS[1],"$0x149f1b42",4u64)]{
        let Some(record)=records.get(record_key).and_then(Value::as_object) else{continue};
        let get=|k:&str|record.get(k).and_then(Value::as_u64);
        let body_ok=get("$0x2c4379f2").zip(get("$0x1f03ac22")).zip(get("$0x98a91935"))
            .is_some_and(|((strength,weight),body)| strength<=strength_max && weight<=3 && body==strength*4+weight);
        for (name,field,sub,max,meter) in [
            ("strength","$0x2c4379f2",ATTR_SUBS[0],strength_max,Some("$0x9e5680ec")),
            ("cardio","$0x381bd0ae",ATTR_SUBS[1],3,Some("$0x62d12a89")),
            ("focus","$0xd3de8c6b",ATTR_SUBS[2],3,None),
            ("weight","$0x1f03ac22",ATTR_SUBS[3],3,None)]{
            let key=(CURRENT_LEVEL,sub,owner);
            let Some(level)=get(field).filter(|n|*n<=max) else{continue};
            if rows.unsigned(key)!=Some(level)||((name=="strength"||name=="weight")&&!body_ok){conflict=true;continue;}
            let sessions=(level<max).then(||meter.and_then(get).filter(|n|*n<=2)).flatten();
            rows.accepted(key);
            out["characters"][who]["attributes"][name]=json!({
                "level":level,"maxLevel":max,"sessionsTowardNext":sessions,"verifiedBy":"matching_save_fields"
            });
        }
    }
    if conflict{warning(out,"Some character levels disagree between saved copies or body state; those levels are withheld.")}
    Some(())
}
fn completion_counts(view:&StoryView)->Option<(usize,usize)>{
    let list=script_inner(view.completion)?.get("$0x7ed0c5af")?.as_array()?;
    if list.len()>MAX_CONTENT{return None}
    let mut seen=HashSet::new();let mut story=0usize;
    for e in list{
        let id=hash_value(e.get("$0xea0ddfb4")?)?;
        let group=e.get("$0x56a4ee91")?.as_u64().filter(|n|*n<=255)?;
        if !seen.insert(id){return None}
        if group==1{story+=1}
    }
    Some((list.len(),story))
}
fn discovery_counts(view:&StoryView)->Option<(usize,usize)>{
    let categories=view.discoveries?.get("$0x1b02caf4")?.as_array()?;
    if categories.len()>128{return None}
    let mut groups=HashSet::new();let mut count=0usize;
    for c in categories{
        let group=c.get("$0x53786a88")?.as_i64().filter(|x|*x>=0&&*x<=255)?;
        if !groups.insert(group){return None}
        let list=col(c.get("$0x872289a1"))?;let levels=col(c.get("$0x4b621302"))?;
        if list.len()!=levels.len(){return None}
        let mut seen=HashSet::new();
        for (id,level) in list.iter().zip(levels){
            if !seen.insert(hash_value(id)?)||level.as_i64().is_none(){return None}
        }
        count=count.checked_add(list.len())?;
        if count>MAX_CONTENT{return None}
    }
    Some((categories.len(),count))
}
fn unlock_summary(view:&StoryView)->Option<(usize,usize,usize,Option<bool>)>{
    let v=view.unlocks?;
    let keys=col(v.get("$0xc17a88eb"))?;let states=col(v.get("$0xd681b464"))?;
    if keys.len()!=states.len()||keys.len()>MAX_CONTENT{return None}
    let mut seen=HashSet::new();let(mut on,mut off,mut other)=(0,0,0);let mut frozen=None;
    for (key,state) in keys.iter().zip(states){
        let key=hash_value(key)?;let state=state.as_i64().filter(|v|*v>=0&&*v<=255)?;
        if !seen.insert(key){return None}
        match state{15=>on+=1,9=>off+=1,_=>other+=1}
        if key==0x35fbea7b{frozen=match state{15=>Some(true),9=>Some(false),_=>None}}
    }
    Some((on,off,other,frozen))
}
fn relationship(view:&StoryView)->Option<Value>{
    let v=view.relationship?;
    // The relationship fields live in the PlayerCharacter block. Measured
    // PS5 reports and project author's saved-record comparisons in #640
    // (19–23 Dec 2026) support score 0..100 and stored level 0..3, not 4.
    // Individual relationshipJason/Lucia semantics are only inferred;
    // do not display them as personal scores.
    let score=|k:&str|v.get(k).and_then(Value::as_f64).filter(|n|n.is_finite()&&*n>=0.0&&*n<=100.0);
    let primary=score("$0xab1347a3");
    let cap=score("$0x41319109");
    let level=v.get("$0x650b110b").and_then(Value::as_u64).filter(|n|*n<=3);
    let locked=v.get("$0x5a51aa09").and_then(Value::as_bool);
    (primary.is_some()||level.is_some()).then(||json!({"gameScore":primary,"jasonScore":null,"luciaScore":null,
        "level":level,"maxLevel":3,"scriptCap":cap,"locked":locked}))
}
/// Normative returned values contain only allowlisted scalar summaries,
/// never raw JSAV, identifiers, item lists, names of missions, positions,
/// appearance hashes or spoilers. Each section is independently fallible.
/// Timestamp must be independently authenticated by caller; this parser
/// alone cannot associate a document with a chosen slot.
pub fn extract_verified(view:StoryView,verified_saved_utc:&str)->Option<Value>{
    let t=DateTime::parse_from_rfc3339(verified_saved_utc).ok()?.with_timezone(&Utc);
    if t.timestamp()<1_577_836_800||t>Utc::now()+chrono::TimeDelta::hours(24){return None}
    let mut out=blank(&t.to_rfc3339_opts(SecondsFormat::Micros,true));
    let mut rows=view.stats.and_then(stat_rows);
    if let Some(r)=rows.as_mut(){apply_stat_metrics(r,&mut out)}
    else{warning(&mut out,"The saved statistics section did not match the supported layout.")}
    if finance::apply(&view,rows.as_mut(),&mut out).is_some(){out["sourceSections"]["inventory"]=json!("available")}
    if apply_chars(&view,&mut out).is_some(){out["sourceSections"]["characterState"]=json!("available")}
    if let Some(r)=rows.as_mut(){
        if apply_attributes(&view,r,&mut out).is_some()&&["jason","lucia"].iter().any(|id|
            out["characters"][*id]["attributes"].as_object().is_some_and(|a|a.values().any(|v|!v.is_null()))){
            out["sourceSections"]["physique"]=json!("available");
        }
        out["coverage"]=r.coverage();
        if r.coverage()["unknownRows"].as_u64().is_some_and(|n|n>0){
            warning(&mut out,"Unmapped statistics are intentionally not shown as game metrics.");
        }
    }
    // Read the two independent owner-bound gameplay temperament records
    // from PlayerCharacter (shared section with relationship, not shared
    // values). No score, hold or rank is evidence of character access.
    for (owner,profile) in ["jason","lucia"].into_iter().zip(criminal_profile::read_profiles(view.relationship)){
        if let Some(profile)=profile{
            out["characters"][owner]["criminalProfile"]=profile;
            out["sourceSections"]["criminalProfile"]=json!("available");
        }
    }
    if let Some(id)=saved_active(&view){
        out["activeCharacter"]=json!(id);
        out["sourceSections"]["savedActiveCharacter"]=json!("available");
        for owner in ["jason","lucia"]{out["characters"][owner]["savedActive"]=json!(owner==id)}
    }
    for owner in ["jason","lucia"]{
        let c=&mut out["characters"][owner];
        if c["playtimeSeconds"].as_f64().is_some_and(|n|n>0.0){c["recordedPlaytime"]=json!(true)}
        let active=c["savedActive"]==true;
        let explicit=c["availability"]["status"]=="unlocked";
        if active{
            c["accessStatus"]=json!("saved_active");
            c["accessEvidence"]=json!("Matched saved protagonist fields");
        }else if explicit{
            c["accessStatus"]=json!("unlocked");
            c["accessEvidence"]=c["availability"]["evidence"].clone();
        }
        // Positive time, nonzero cash, record existence and physique do NOT
        // establish the user's controlled or currently selectable character.
        let recorded=c["profileRecorded"]==true||c["playtimeSeconds"].is_number()||c["walletCashDollars"].is_number()||c["stashCashDollars"].is_number()
            ||c["bankPremium"].is_boolean()||c["criminalProfile"].is_object()||c["attributes"].as_object().is_some_and(|a|a.values().any(|v|!v.is_null()))
            ||["cardioLevelUps","strengthLevelUps","focusLevelUps","gymExercisesCompleted","soloMeditations"].iter().any(|k|c[*k].is_number());
        c["hasRecordedData"]=json!(recorded);
        c["showProfile"]=json!(active||explicit);
    }
    if let Some((total,story))=completion_counts(&view){
        out["sourceSections"]["completion"]=json!("available");
        out["missions"]["completedContentRecords"]=json!(total);
        out["missions"]["storyCompletionRecords"]=json!(story);
        out["missions"]["otherCompletionRecords"]=json!(total-story);
        warning(&mut out,"Completion records are not a complete list or total of all missions. Other records are not necessarily side missions.");
    }
    if let Some((categories,records))=discovery_counts(&view){
        out["sourceSections"]["discoveries"]=json!("available");
        out["discoverySummary"]=json!({"recordedCategories":categories,"discoveryRecords":records});
    }
    if let Some((on,off,other,frozen))=unlock_summary(&view){
        out["sourceSections"]["unlocks"]=json!("available");
        out["unlockSummary"]=json!({"unlockedRecords":on,"lockedRecords":off,"unclassifiedRecords":other,"scope":"recognized unlock block only"});
        out["finances"]["accountFrozen"]=json!(frozen);
    }
    if let Some(r)=relationship(&view){out["sourceSections"]["relationship"]=json!("available");out["relationship"]=r}
    warning(&mut out,"Saved active character and recorded playtime do not establish whether the other protagonist is currently selectable.");
    Some(out)
}

#[cfg(test)]
mod tests{
 use super::*;
 fn view<'a>(code:&'a HashMap<u32,Value>,script:&'a HashMap<u32,Value>)->StoryView<'a>{
     StoryView::from_lookup(|k|code.get(&k),|k|script.get(&k))
 }
 fn get(code:HashMap<u32,Value>,script:HashMap<u32,Value>)->Value{
     extract_verified(view(&code,&script),"2025-01-02T03:04:05Z").unwrap()
 }
 fn stats(rows:&[((u32,u32,u32),Value)])->Value{
     let mut d=[Vec::<u32>::new(),Vec::new(),Vec::new()];
     let mut ix=[Vec::<usize>::new(),Vec::new(),Vec::new()];
     let mut values=Vec::new();
     for (key,value) in rows{
         for (j,h) in [key.0,key.1,key.2].into_iter().enumerate(){
             let index=match d[j].iter().position(|v|*v==h){Some(i)=>i,None=>{d[j].push(h);d[j].len()-1}};
             ix[j].push(index);
         }
         values.push(value.clone());
     }
     let mut doc=json!({});
     for (j,key) in DICTIONARIES.iter().enumerate(){doc[*key]=json!({"$content":"int_array","$data":d[j]})}
     doc["$0x12345678"]=json!({(INDEXES[0]):{"$data":ix[0]},(INDEXES[1]):{"$data":ix[1]},
         (INDEXES[2]):{"$data":ix[2]},(STAT_VALUE):values});
     doc["$0x00000000"]=json!({(INDEXES[0]):{"$content":"int_array"},(INDEXES[1]):{"$content":"int_array"},
         (INDEXES[2]):{"$content":"int_array"},(STAT_VALUE):{"$content":"int64_array"}});
     doc
 }
 fn wrapped(rows:Value)->Value{json!({(SCRIPT_DATA):rows})}
 fn inventory_record(owner:Value,rows:&[(u64,Option<usize>,u32,u32,i64)],registered:&[usize])->Value{
     let ids:Vec<_>=rows.iter().map(|r|r.0).collect();
     let parent:Vec<_>=rows.iter().map(|r|r.1.map_or(u32::MAX as u64,|i|i as u64)).collect();
     let keys:Vec<_>=rows.iter().map(|r|r.2).collect();
     let slots:Vec<_>=rows.iter().map(|r|r.3).collect();
     let counts:Vec<_>=rows.iter().map(|r|r.4).collect();
     let codes:Vec<_>=registered.iter().map(|i|(i<<4)|1).collect();
     json!({(OWNER_ID):owner,(PARENTS):{"$data":ids},(REGISTERED):{"$data":codes},(MAIN):{
         (IDS):{"$data":ids},(PARENT_INDEX):{"$data":parent},(ITEM):{"$data":keys},(SLOT):{"$data":slots},(COUNT):{"$data":counts}
     }})
 }
 fn wallet(owner:Value,amount:Option<i64>)->Value{
     let mut rows=vec![(101,None,WALLET,0,1),(102,Some(0),WALLET_POCKET,POCKET_SLOT,1)];
     if let Some(n)=amount{rows.push((103,Some(1),CASH,WALLET_CASH_SLOT,n))}
     let registered:Vec<_>=(0..rows.len()).collect();
     inventory_record(owner,&rows,&registered)
 }
 fn code_inv(rows:Vec<Value>)->Value{json!({(RECORDS):rows})}

 #[test]fn allowlist_exact_provenance_active_and_zero(){
   let rows=[((0xfcf37417,0,0x25350e5c),json!(12_345)),((0xfcf37417,0,0xb3634b85),json!(0)),
       ((0xd3526971,0xae6e9c22,0x5b5eeffe),json!(20.5)),((0xd3526971,0,0x5b5eeffe),json!(11.0)),
       ((0,0,0),json!("DO NOT LEAK"))];
   let p=0x072b3ff4u32;
   let code=HashMap::from([(0x0635cbd9,stats(&rows)),(0xe528fe31,json!({"$0x4e97df33":p})),(0xd3f59a5e,code_inv(vec![wallet(json!(-1073741822),None),wallet(json!(0xc0000003u32),Some(125))]))]);
   let script=HashMap::from([(0xec2a7ce9,wrapped(json!({"$0xdee94c27":{"$0x72f469e2":p}})))]);
   let r=get(code,script);
   assert_eq!(r["dataOrigin"],"authenticated_local_save");
   assert_eq!(r["verifiedSaveTimestamp"],"2025-01-02T03:04:05.000000Z");
   assert_eq!(r["activeCharacter"],"jason");assert_eq!(r["storyPercent"],20.5);assert_eq!(r["overallPercent"],11.0);
   assert_eq!(r["characters"]["jason"]["playtimeSeconds"],12.345);
   assert_eq!(r["characters"]["lucia"]["playtimeSeconds"],0.0);
   assert_eq!(r["characters"]["jason"]["walletCashDollars"],125);
   assert_eq!(r["characters"]["lucia"]["walletCashDollars"],0);
   assert_eq!(r["characters"]["jason"]["showProfile"],true);
   assert_eq!(r["characters"]["jason"]["accessStatus"],"saved_active");
   assert_eq!(r["characters"]["lucia"]["showProfile"],false);
   assert_eq!(r["characters"]["lucia"]["hasRecordedData"],true);
   assert!(r["characters"]["lucia"]["recordedPlaytime"].is_null());
   assert!(r["characters"]["lucia"]["playedBefore"].is_null());
   assert_eq!(r["characters"]["jason"]["availability"]["status"],"unknown");
   assert_eq!(r["characters"]["lucia"]["availability"]["status"],"unknown");
   assert!(!r.to_string().contains("DO NOT LEAK"));assert!(!r.to_string().contains("c0000003"));
 }
 #[test]fn missing_wallet_not_zero_and_owner_is_not_position(){
   let row=inventory_record(json!(0x12345678u32),&[(11,None,WALLET,0,1),(12,Some(0),WALLET_POCKET,POCKET_SLOT,1),(13,Some(1),CASH,WALLET_CASH_SLOT,33)],&[0,1,2]);
   let code=HashMap::from([(0xd3f59a5e,code_inv(vec![row,wallet(json!(-1073741822),Some(90))]))]);
   let r=get(code,HashMap::new());
   assert!(r["characters"]["jason"]["walletCashDollars"].is_null());
   assert_eq!(r["characters"]["lucia"]["walletCashDollars"],90);
   assert_eq!(r["characters"]["lucia"]["showProfile"],false);
 }
 #[test]fn duplicate_owner_cash_rows_wrong_chain_reject(){
   let code=HashMap::from([(0xd3f59a5e,code_inv(vec![wallet(json!(0xc0000003u32),Some(100)),wallet(json!(-1073741821),Some(50)),
       inventory_record(json!(0xc0000002u32),&[(11,None,WALLET,0,1),(12,Some(0),WALLET_POCKET,POCKET_SLOT,1),(13,Some(1),CASH,WALLET_CASH_SLOT,10),(14,Some(1),CASH,WALLET_CASH_SLOT,5)],&[0,1,2,3])]))]);
   let r=get(code,HashMap::new());
   assert!(r["characters"]["jason"]["walletCashDollars"].is_null());assert!(r["characters"]["lucia"]["walletCashDollars"].is_null());
   let code=HashMap::from([(0xd3f59a5e,code_inv(vec![inventory_record(json!(0xc0000003u32),&[(11,None,WALLET,0,1),(12,None,WALLET_POCKET,POCKET_SLOT,1),(13,Some(1),CASH,WALLET_CASH_SLOT,10)],&[0,1,2])]))]);
   assert!(get(code,HashMap::new())["characters"]["jason"]["walletCashDollars"].is_null());
 }
 #[test]fn unregistered_cash_is_not_game_balance(){
   let code=HashMap::from([(0xd3f59a5e,code_inv(vec![inventory_record(json!(0xc0000003u32),
       &[(11,None,WALLET,0,1),(12,Some(0),WALLET_POCKET,POCKET_SLOT,1),(13,Some(1),CASH,WALLET_CASH_SLOT,10)],&[0,1])]))]);
   assert_eq!(get(code,HashMap::new())["characters"]["jason"]["walletCashDollars"],0);
 }
 #[test]fn malformed_owner_columns_and_slot_fail_closed(){
   let mut row=wallet(json!(0xc0000003u32),Some(4));
   row[MAIN][COUNT]["$data"]=json!([1]);
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![row]))]),HashMap::new());
   assert!(r["characters"]["jason"]["walletCashDollars"].is_null());
   let row=inventory_record(json!(0xc0000003u32),&[(11,None,WALLET,0,1),(12,Some(0),WALLET_POCKET,POCKET_SLOT,1),(13,Some(1),CASH,22,10)],&[0,1,2]);
   assert!(get(HashMap::from([(0xd3f59a5e,code_inv(vec![row]))]),HashMap::new())["characters"]["jason"]["walletCashDollars"].is_null());
 }
 #[test]fn active_character_conflict_never_guess(){
   let code=HashMap::from([(0xe528fe31,json!({"$0x4e97df33":0x072b3ff4u32}))]);
   let script=HashMap::from([(0xec2a7ce9,wrapped(json!({"$0xdee94c27":{"$0x72f469e2":0xd058819fu32}})))]);
   let r=get(code,script);
   assert!(r["activeCharacter"].is_null());assert_eq!(r["characters"]["jason"]["showProfile"],false);
 }
 #[test]fn saved_actor_requires_documented_nested_spawn_not_raw_guess(){
   let id=0xd058819fu32;
   let ped=HashMap::from([(0xe528fe31,json!({"$0x4e97df33":id}))]);
   let direct=HashMap::from([(0xec2a7ce9,wrapped(json!({"$0x72f469e2":id})))]);
   assert!(get(ped.clone(),direct)["activeCharacter"].is_null());
   let nested=HashMap::from([(0xec2a7ce9,wrapped(json!({"$0xdee94c27":{"$0x72f469e2":id as i32}})))]);
   let r=get(ped,nested);
   assert_eq!(r["activeCharacter"],"lucia");assert_eq!(r["characters"]["lucia"]["showProfile"],true);
   assert_eq!(r["characters"]["jason"]["showProfile"],false);
   assert_eq!(r["characters"]["lucia"]["availability"]["status"],"unknown");
 }
 #[test]fn positive_playtime_not_unlock_and_duplicate_metrics_rejected(){
   let key=(0xfcf37417,0,0xb3634b85);
   let r=get(HashMap::from([(0x0635cbd9,stats(&[(key,json!(1000))]))]),HashMap::new());
   assert_eq!(r["characters"]["lucia"]["showProfile"],false);assert_eq!(r["characters"]["lucia"]["recordedPlaytime"],true);
   assert!(r["characters"]["lucia"]["playedBefore"].is_null());assert_eq!(r["characters"]["lucia"]["hasRecordedData"],true);
   assert_eq!(r["characters"]["lucia"]["accessStatus"],"unknown");
   assert_eq!(r["characters"]["lucia"]["availability"]["status"],"unknown");
   let dup=get(HashMap::from([(0x0635cbd9,stats(&[(key,json!(1000)),(key,json!(1000))])),(0xd3f59a5e,code_inv(vec![wallet(json!(0xc0000003u32),Some(15))]))]),HashMap::new());
   assert!(dup["characters"]["lucia"]["playtimeSeconds"].is_null());assert_eq!(dup["characters"]["jason"]["walletCashDollars"],15);
 }
 // The designated c0000002 world record contains the separate Lucia
 // wallet, shared accounts and Jason's named bed stash.
 fn world_fixture(stash:Option<i64>,checking:Option<i64>,savings:Option<i64>)->Value{
   let mut rows=vec![
       (100,None,0x48c58e62,0,1),
       (101,None,WALLET,0xc83ae766,1),(102,Some(1),WALLET_POCKET,POCKET_SLOT,1),
       (103,Some(0),0xbad2e902,0x7802a00f,1),(104,Some(3),0xf03af3b9,POCKET_SLOT,1),
       (105,Some(3),0x809f0363,POCKET_SLOT,1),(106,Some(5),CASH,0xce548cf5,999),
       (107,Some(0),CHECKING,0xc83ae766,1),(108,Some(7),0x33894998,POCKET_SLOT,1),
       (109,Some(0),SAVINGS,0xc83ae766,1),(110,Some(9),0x88e64edf,POCKET_SLOT,1)
   ];
   for (amount,id,parent,slot) in [(stash,111,4,WALLET_CASH_SLOT),(checking,112,8,0x81cc2559),(savings,113,10,0x3afc3978)]{
       if let Some(n)=amount{rows.push((id,Some(parent),CASH,slot,n))}
   }
   let reg:Vec<_>=(0..rows.len()).collect();
   inventory_record(json!(0xc0000002u32),&rows,&reg)
 }
 #[test]fn bank_unique_and_unknown_pocket_not_sum(){
   let row=world_fixture(None,Some(2000),None);
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![row.clone()]))]),HashMap::new());
   assert_eq!(r["finances"]["checkingBalanceDollars"],2000);
   assert_eq!(r["finances"]["checkingEvidence"],"inventory_only");
   assert_eq!(r["finances"]["savingsBalanceDollars"],0);
   let mut bad=row;bad[MAIN][ITEM]["$data"][8]=json!(0x11111111);
   assert!(get(HashMap::from([(0xd3f59a5e,code_inv(vec![bad]))]),HashMap::new())["finances"]["checkingBalanceDollars"].is_null());
 }
 #[test]fn safehouse_is_exact_world_property_not_lucia_or_mailboxes(){
   let row=world_fixture(Some(42),None,None);
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![row.clone()]))]),HashMap::new());
   assert_eq!(r["characters"]["jason"]["stashCashDollars"],42);
   assert_eq!(r["characters"]["jason"]["stashEvidence"],"inventory_only");
   assert!(r["characters"]["lucia"]["stashCashDollars"].is_null());
   // Other property box and mailbox cash ignored. A present empty box is zero.
   let empty=get(HashMap::from([(0xd3f59a5e,code_inv(vec![world_fixture(None,None,None)]))]),HashMap::new());
   assert_eq!(empty["characters"]["jason"]["stashCashDollars"],0);
   let missing=get(HashMap::from([(0xd3f59a5e,code_inv(vec![wallet(json!(0xc0000002u32),None)]))]),HashMap::new());
   assert!(missing["characters"]["jason"]["stashCashDollars"].is_null());
   // Wrong owner, wrong parent, wrong currency slot, or duplicate world record
   // cannot produce a confirmed stash or aggregate.
   let mut wrong_owner=row.clone();wrong_owner[OWNER_ID]=json!(0xc0000003u32);
   let mut wrong_parent=row.clone();wrong_parent[MAIN][PARENT_INDEX]["$data"][4]=json!(0);
   let mut wrong_slot=row.clone();wrong_slot[MAIN][SLOT]["$data"][11]=json!(0xce548cf5u32);
   for invalid in [wrong_owner,wrong_parent,wrong_slot]{
       let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![invalid]))]),HashMap::new());
       assert!(r["characters"]["jason"]["stashCashDollars"].is_null());
   }
   let duplicate=get(HashMap::from([(0xd3f59a5e,code_inv(vec![row.clone(),row]))]),HashMap::new());
   assert!(duplicate["characters"]["jason"]["stashCashDollars"].is_null());
 }
 #[test]fn completion_discovery_and_unlock_counts_no_spoilers(){
   let code=HashMap::from([(0xdbf71c51,json!({"$0x1b02caf4":[{"$0x53786a88":1,"$0x872289a1":{"$data":[1,2]},"$0x4b621302":{"$data":[1,1]}}]})),
       (0x7f587594,json!({"$0xc17a88eb":{"$data":[0x35fbea7bu32,12,13]},"$0xd681b464":{"$data":[9,15,2]}}))]);
   let script=HashMap::from([(0x5299e475,wrapped(json!({"$0x7ed0c5af":[{"$0xea0ddfb4":{"$data":"0xabcdaaaa"},"$0x56a4ee91":1},{"$0xea0ddfb4":{"$data":"0xabcdbbbb"},"$0x56a4ee91":3}]})))]);
   let r=get(code,script);assert_eq!(r["missions"]["completedContentRecords"],2);
   assert_eq!(r["missions"]["storyCompletionRecords"],1);assert_eq!(r["missions"]["otherCompletionRecords"],1);
   assert!(r["missions"]["storyMissions"].is_null());assert!(r["missions"]["sideMissions"].is_null());
   assert_eq!(r["discoverySummary"]["recordedCategories"],1);assert_eq!(r["discoverySummary"]["discoveryRecords"],2);
   assert_eq!(r["unlockSummary"]["unlockedRecords"],1);assert_eq!(r["unlockSummary"]["unclassifiedRecords"],1);
   assert_eq!(r["finances"]["accountFrozen"],false);assert!(!r.to_string().contains("abcdaaaa"));
 }
 #[test]fn malformed_and_duplicate_records_unknown_not_zero(){
   let script=HashMap::from([(0x5299e475,wrapped(json!({"$0x7ed0c5af":[{"$0xea0ddfb4":{"$data":"0xabcdaaaa"},"$0x56a4ee91":1},{"$0xea0ddfb4":{"$data":"0xabcdaaaa"},"$0x56a4ee91":1}]})))]);
   let code=HashMap::from([(0xdbf71c51,json!({"$0x1b02caf4":[{"$0x53786a88":1,"$0x872289a1":{"$data":[2]},"$0x4b621302":{"$data":[]}}]})),
       (0x7f587594,json!({"$0xc17a88eb":{"$data":[1,1]},"$0xd681b464":{"$data":[15,9]}}))]);
   let r=get(code,script);assert!(r["missions"]["completedContentRecords"].is_null());assert!(r["discoverySummary"].is_null());assert!(r["unlockSummary"].is_null());
 }
 #[test]fn named_levels_require_correct_owner_record_and_matching_counter(){
   let state=wrapped(json!({"$0x30aa3b16":[{"$0xdba48883":{"$data":"0x072b3ff4"},"$0x13964c2c":2},
       {"$0xdba48883":{"$data":"0xd058819f"},"$0x13964c2c":0}]}));
   // Real record keys; old incorrect ones are deliberately ignored.
   let physique=wrapped(json!({"$0x6e3c5198":{
       "$0x2c4379f2":2,"$0x381bd0ae":1,"$0xd3de8c6b":0,"$0x1f03ac22":1,"$0x98a91935":9,
       "$0x9e5680ec":2,"$0x62d12a89":0},
       "$0x149f1b42":{"$0x2c4379f2":4,"$0x381bd0ae":3,"$0xd3de8c6b":2,"$0x1f03ac22":0,
        "$0x98a91935":16,"$0x9e5680ec":2,"$0x62d12a89":3},
       "$0x257e5bac":{"$0x2c4379f2":3}}));
   let data=stats(&[
      ((CURRENT_LEVEL,ATTR_SUBS[0],ACTOR_STATS[0].1),json!(2)),
      ((CURRENT_LEVEL,ATTR_SUBS[1],ACTOR_STATS[0].1),json!(1)),
      ((CURRENT_LEVEL,ATTR_SUBS[2],ACTOR_STATS[0].1),json!(0)),
      ((CURRENT_LEVEL,ATTR_SUBS[3],ACTOR_STATS[0].1),json!(1)),
      ((CURRENT_LEVEL,ATTR_SUBS[0],ACTOR_STATS[1].1),json!(4)),
      ((CURRENT_LEVEL,ATTR_SUBS[1],ACTOR_STATS[1].1),json!(3)),
      ((CURRENT_LEVEL,ATTR_SUBS[2],ACTOR_STATS[1].1),json!(2)),
      ((CURRENT_LEVEL,ATTR_SUBS[3],ACTOR_STATS[1].1),json!(0)),
   ]);
   let r=get(HashMap::from([(0x0635cbd9,data)]),HashMap::from([(0x96f1a1c3,state),(0x46f14889,physique)]));
   let j=&r["characters"]["jason"];let l=&r["characters"]["lucia"];
   assert_eq!(j["bankPremium"],true);assert_eq!(l["bankPremium"],false);
   assert_eq!(j["attributes"]["strength"]["level"],2);assert_eq!(j["attributes"]["strength"]["maxLevel"],3);
   assert_eq!(j["attributes"]["strength"]["sessionsTowardNext"],2);
   assert_eq!(j["attributes"]["cardio"]["level"],1);assert_eq!(j["attributes"]["cardio"]["sessionsTowardNext"],0);
   assert_eq!(j["attributes"]["focus"]["level"],0);assert!(j["attributes"]["focus"]["sessionsTowardNext"].is_null());
   assert_eq!(j["attributes"]["weight"]["level"],1);
   assert_eq!(l["attributes"]["strength"]["level"],4);assert_eq!(l["attributes"]["strength"]["maxLevel"],4);
   assert!(l["attributes"]["strength"]["sessionsTowardNext"].is_null());
   assert_eq!(l["attributes"]["cardio"]["level"],3);assert!(l["attributes"]["cardio"]["sessionsTowardNext"].is_null());
   assert!(j["physique"].is_null()&&l["physique"].is_null());
   assert_eq!(j["showProfile"],false);assert_eq!(l["showProfile"],false);
   assert_eq!(r["coverage"]["knownRows"],8);assert_eq!(r["coverage"]["unknownRows"],0);
 }
 #[test]fn edited_or_inconsistent_levels_are_withheld_independently(){
   let p=wrapped(json!({"$0x6e3c5198":{"$0x2c4379f2":4,"$0x1f03ac22":2,"$0x98a91935":18,
       "$0x381bd0ae":1,"$0x62d12a89":99,"$0xd3de8c6b":2},
       "$0x149f1b42":{"$0x2c4379f2":2,"$0x1f03ac22":1,"$0x98a91935":0,"$0x381bd0ae":0}}));
   let data=stats(&[
       ((CURRENT_LEVEL,ATTR_SUBS[0],ACTOR_STATS[0].1),json!(4)),
       ((CURRENT_LEVEL,ATTR_SUBS[3],ACTOR_STATS[0].1),json!(2)),
       ((CURRENT_LEVEL,ATTR_SUBS[1],ACTOR_STATS[0].1),json!(1)),
       ((CURRENT_LEVEL,ATTR_SUBS[2],ACTOR_STATS[0].1),json!(1)),
       ((CURRENT_LEVEL,ATTR_SUBS[0],ACTOR_STATS[1].1),json!(2)),
       ((CURRENT_LEVEL,ATTR_SUBS[3],ACTOR_STATS[1].1),json!(1)),
       ((CURRENT_LEVEL,ATTR_SUBS[1],ACTOR_STATS[1].1),json!(0))]);
   let r=get(HashMap::from([(0x0635cbd9,data)]),HashMap::from([(0x46f14889,p)]));
   let j=&r["characters"]["jason"]["attributes"];let l=&r["characters"]["lucia"]["attributes"];
   assert!(j["strength"].is_null()&&j["weight"].is_null()&&j["focus"].is_null());
   assert_eq!(j["cardio"]["level"],1);assert!(j["cardio"]["sessionsTowardNext"].is_null());
   assert!(l["strength"].is_null()&&l["weight"].is_null());assert_eq!(l["cardio"]["level"],0);
   assert_eq!(r["coverage"]["knownRows"],2);assert_eq!(r["coverage"]["invalidKnownRows"],5);
 }
 #[test]fn verified_wallet_total_and_shared_bank_never_double_count(){
   let j=wallet(json!(0xc0000003u32),Some(125));
   let world=world_fixture(Some(333),Some(2000),Some(5000));
   let data=stats(&[
       ((MONEY_NOW_POCKET,0,ACTOR_STATS[0].1),json!(125)),
       ((MONEY_NOW_POCKET,0,ACTOR_STATS[1].1),json!(0)),
       ((MONEY_NOW_STASH,0,ACTOR_STATS[0].1),json!(333)),
       ((MONEY_NOW_CHECKING,0,ACTOR_STATS[0].1),json!(2000)),
       ((MONEY_NOW_CHECKING,0,ACTOR_STATS[1].1),json!(2000)),
       ((MONEY_NOW_SAVINGS,0,ACTOR_STATS[0].1),json!(5000)),
       ((MONEY_NOW_SAVINGS,0,ACTOR_STATS[1].1),json!(5000))]);
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![j.clone(),world.clone()])),(0x0635cbd9,data)]),HashMap::new());
   let f=&r["finances"];
   assert_eq!(f["totalWalletCashDollars"],125);assert_eq!(f["sharedBankBalanceDollars"],7000);
   assert_eq!(f["totalLiquidDollars"],7125);assert_eq!(f["holdingsSubtotalDollars"],7458);
   assert_eq!(r["characters"]["jason"]["personalHeldCashDollars"],458);
   assert!(r["characters"]["lucia"]["personalHeldCashDollars"].is_null());
   assert_eq!(f["balanceStatus"],"complete");assert_eq!(f["bankAccessStatus"],"unknown");
   let conflict=stats(&[
       ((MONEY_NOW_POCKET,0,ACTOR_STATS[0].1),json!(125)),((MONEY_NOW_POCKET,0,ACTOR_STATS[1].1),json!(0)),
       ((MONEY_NOW_SAVINGS,0,ACTOR_STATS[0].1),json!(5000)),((MONEY_NOW_SAVINGS,0,ACTOR_STATS[1].1),json!(1))]);
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![j.clone(),world])),(0x0635cbd9,conflict)]),HashMap::new());
   assert_eq!(r["finances"]["totalWalletCashDollars"],125);
   assert_eq!(r["finances"]["savingsBalanceDollars"],5000);
   assert_eq!(r["finances"]["savingsEvidence"],"mirror_conflict");
   assert!(r["finances"]["totalLiquidDollars"].is_null()&&r["finances"]["holdingsSubtotalDollars"].is_null());
   assert_eq!(r["finances"]["balanceStatus"],"conflicting");
   let r=get(HashMap::from([(0xd3f59a5e,code_inv(vec![j]))]),HashMap::new());
   assert!(r["finances"]["totalWalletCashDollars"].is_null());
 }
 fn money_ledger(checking:Value,savings:Value)->Value{
   wrapped(json!({"$0x1e1e8a08":checking,"$0xf4a14422":savings}))
 }
 fn ledger_row(delta:i64,balance:i64)->Value{json!({"$0xa662d8be":delta,"$0x818f6f6d":balance})}
 fn bank_mirrors(active_jason:u64,inactive_lucia:u64)->Value{stats(&[
   ((MONEY_NOW_POCKET,0,ACTOR_STATS[0].1),json!(30)),
   ((MONEY_NOW_POCKET,0,ACTOR_STATS[1].1),json!(0)),
   ((MONEY_NOW_STASH,0,ACTOR_STATS[0].1),json!(100)),
   ((MONEY_NOW_CHECKING,0,ACTOR_STATS[0].1),json!(10)),
   ((MONEY_NOW_CHECKING,0,ACTOR_STATS[1].1),json!(10)),
   ((MONEY_NOW_SAVINGS,0,ACTOR_STATS[0].1),json!(active_jason)),
   ((MONEY_NOW_SAVINGS,0,ACTOR_STATS[1].1),json!(inactive_lucia)),
   ((MONEY_NOW_COMBINED,0,ACTOR_STATS[0].1),json!(140))])}
 #[test]fn stale_inactive_bank_mirror_requires_verified_actor_global_ledger_and_inventory(){
   let inv=code_inv(vec![wallet(json!(0xc0000003u32),Some(30)),world_fixture(Some(100),Some(10),Some(500))]);
   let id=0x072b3ff4u32;
   let code=HashMap::from([(0xd3f59a5e,inv.clone()),(0x0635cbd9,bank_mirrors(500,0)),
       (0xe528fe31,json!({"$0x4e97df33":id}))]);
   let spawn=wrapped(json!({"$0xdee94c27":{"$0x72f469e2":id}}));
   let good=money_ledger(json!([ledger_row(30,30),ledger_row(-20,10)]),json!([ledger_row(500,500)]));
   let r=get(code.clone(),HashMap::from([(0x6296c122,good.clone()),(0xec2a7ce9,spawn.clone())]));
   assert_eq!(r["finances"]["savingsBalanceDollars"],500);assert_eq!(r["finances"]["savingsEvidence"],"matched");
   assert_eq!(r["finances"]["inactiveBankMirrorStale"],true);
   assert_eq!(r["finances"]["holdingsSubtotalDollars"],640);
   assert_eq!(r["characters"]["jason"]["personalHeldCashDollars"],130);
   // No corroborated actor AND no current global ledger are both blockers.
   let ambiguous=get(code.clone(),HashMap::from([(0x6296c122,good.clone())]));
   let no_ledger=get(code.clone(),HashMap::from([(0xec2a7ce9,spawn.clone())]));
   let mut wrong_actor=code.clone();wrong_actor.insert(0x0635cbd9,bank_mirrors(0,500));
   let active_conflict=get(wrong_actor,HashMap::from([(0x6296c122,good),(0xec2a7ce9,spawn.clone())]));
   let bad=money_ledger(json!([ledger_row(30,30),ledger_row(-20,10)]),json!([ledger_row(500,500),ledger_row(1,500)]));
   let bad_ledger=get(code,HashMap::from([(0x6296c122,bad),(0xec2a7ce9,spawn)]));
   for q in [ambiguous,no_ledger,active_conflict,bad_ledger]{
       assert_eq!(q["finances"]["savingsBalanceDollars"],500);
       assert_eq!(q["finances"]["savingsEvidence"],"mirror_conflict");
       assert_eq!(q["finances"]["inactiveBankMirrorStale"],false);
       assert!(q["finances"]["sharedBankBalanceDollars"].is_null()&&q["finances"]["holdingsSubtotalDollars"].is_null());
   }
 }
 #[test]fn criminal_profile_record_does_not_unlock_character_or_replace_shared_relationship(){
     let mut code=HashMap::new();
     code.insert(0x22a87829,json!({
        "$0xdad204f6":[{"$0xacec22be":{"$data":"0x2fe5af54"},"$0x177caa16":-25.0,"$0x5a5b3473":0},
                        {"$0xacec22be":{"$data":"0x257e5bac"},"$0x177caa16":4.0,"$0x5a5b3473":3}],
        "$0xab1347a3":75,"$0x650b110b":2
     }));
     let out=get(code,HashMap::new());
     assert_eq!(out["sourceSections"]["criminalProfile"],"available");
     assert_eq!(out["characters"]["jason"]["criminalProfile"]["rank"],"irredeemable");
     assert_eq!(out["characters"]["lucia"]["criminalProfile"]["rank"],"hardened");
     assert_eq!(out["characters"]["lucia"]["hasRecordedData"],true);
     assert_eq!(out["characters"]["lucia"]["showProfile"],false);
     assert_eq!(out["characters"]["jason"]["showProfile"],false);
     assert_eq!(out["relationship"]["gameScore"],75.0);
     assert_eq!(out["relationship"]["level"],2);
 }
 #[test]fn relation_level_is_bounded_and_speculative_personal_scores_not_shown(){
   let r=get(HashMap::from([(0x22a87829,json!({"$0xab1347a3":95,"$0x41319109":100,"$0x650b110b":3,
       "$0x5a51aa09":true,"$0x4dd72bd6":80,"$0x3ad16e12":80}))]),HashMap::new());
   assert_eq!(r["relationship"]["gameScore"],95.0);assert_eq!(r["relationship"]["level"],3);
   assert_eq!(r["relationship"]["maxLevel"],3);assert_eq!(r["relationship"]["locked"],true);
   assert!(r["relationship"]["jasonScore"].is_null()&&r["relationship"]["luciaScore"].is_null());
   let r=get(HashMap::from([(0x22a87829,json!({"$0xab1347a3":100,"$0x650b110b":4}))]),HashMap::new());
   assert!(r["relationship"]["level"].is_null());
 }
 #[test]fn catalog_exact_triples_unique_ids_bounds_units_and_coverage(){
   let keys:HashSet<_>=catalog::SCREEN.iter().map(|f|f.key).collect();
   let ids:HashSet<_>=catalog::SCREEN.iter().map(|f|f.id).collect();
   assert_eq!(keys.len(),catalog::SCREEN.len());assert_eq!(ids.len(),catalog::SCREEN.len());
   assert_eq!(catalog::SCREEN.len(),333);
   let direct:HashMap<_,_>=FIELDS.iter().map(|f|(f.0,f.2)).collect();
   for f in catalog::SCREEN{
      if let Some(kind)=direct.get(&f.key){assert_eq!(*kind,f.kind)}
      assert!(catalog::GROUPS.iter().any(|g|g.0==f.group));
      assert!(["overall","jason","lucia","together"].contains(&f.scope));
   }
   let data=stats(&[
       ((0xd5188146,0,0x5b5eeffe),json!(1234)),
       ((0xfcf37417,0,0x25350e5c),json!(12345)),
       ((0xd3526971,0x9cf7e52d,0x5b5eeffe),json!(2.97)),
       ((0x9752184e,0x3a0eb4fd,0x25350e5c),json!(4)),
       ((0x9752184e,0x3a0eb4fd,0x12345678),json!(999)), // unknown owner, not inferred
       ((0xd3526971,0x336165a1,0x5b5eeffe),json!(101)), // invalid percent
       ((0x0213173c,0x125b4637,0x5b5eeffe),json!(-1)), // invalid negative count
       ((0x875b5e28,0xdd245b9c,0x5b5eeffe),json!(12345678)) // ID not a scalar metric
    ]);
   let r=get(HashMap::from([(0x0635cbd9,data)]),HashMap::new());
   assert_eq!(r["coverage"]["statRows"],8);
   assert_eq!(r["coverage"]["knownRows"],4);
   assert_eq!(r["coverage"]["invalidKnownRows"],2);
   assert_eq!(r["coverage"]["unknownRows"],2);
   assert_eq!(r["checklist"]["optionalTasks"],2.97);
   assert!(r["checklist"]["gangOperations"].is_null());
   let ms:Vec<_>=r["metricGroups"].as_array().unwrap().iter().flat_map(|g|g["metrics"].as_array().unwrap()).collect();
   assert_eq!(ms.len(),4);
   assert!(ms.iter().any(|m|m["value"]==12.345&&m["unit"]=="seconds"&&m["directPath"]=="characters.jason.playtimeSeconds"));
   assert!(ms.iter().any(|m|m["value"]==1234&&m["unit"]=="dollars"&&m["directPath"].is_null()));
   assert!(!ms.iter().any(|m|m["value"]==999||m["value"]==12345678));
 }
 #[test]fn all_allowlisted_fields_have_unique_keys_and_targets(){
   let keys:HashSet<_>=FIELDS.iter().map(|f|f.0).collect();
   let paths:HashSet<_>=FIELDS.iter().map(|f|f.1).collect();
   assert_eq!(keys.len(),FIELDS.len());assert_eq!(paths.len(),FIELDS.len());assert_eq!(FIELDS.len(),81);
 }
 #[test]fn invalid_timestamp_not_authenticated_label(){
   assert!(extract_verified(StoryView::from_lookup(|_|None,|_|None),"not a time").is_none());
 }
}
