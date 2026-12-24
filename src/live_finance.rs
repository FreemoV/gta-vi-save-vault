//! Independently written read-only finance projection.
//! Measured facts: PS5 before/after report NotHGM/save-garage issue #619,
//! pinned d0eb3fda money.py introductory documentation; Twiggy4K
//! 90f54dbe docs/STASH-RESEARCH.md, CURRENT-FINDINGS.md and ledger observations.
//! The world inventory bearing owner 0xc0000002 also holds global accounts
//! and property stores; it does not make everything there Lucia's money.
//! No upstream editor/writer is used.
use super::*;

const SP_PLAYER:u32=0x48c58e62;
const BANKS_SLOT:u32=0xc83ae766;
const PROPERTY_STORAGE:u32=0xbad2e902;
const PROPERTY_STORAGE_SLOT:u32=0x7802a00f;
const SAFEHOUSE_BED:u32=0xf03af3b9;
const MAX_LEDGER_ROWS:usize=100;
const LEDGER_CHECKING:&str="$0x1e1e8a08";
const LEDGER_SAVINGS:&str="$0xf4a14422";
const LEDGER_DELTA:&str="$0xa662d8be";
const LEDGER_BALANCE:&str="$0x818f6f6d";
const MATCHED:&str="matched";
const INVENTORY_ONLY:&str="inventory_only";
const CONFLICT:&str="mirror_conflict";

fn initialize(out:&mut Value){
    for who in ["jason","lucia"]{
        let c=&mut out["characters"][who];
        for field in ["stashCashDollars","personalHeldCashDollars","stashEvidence","walletEvidence"]{
            c[field]=Value::Null;
        }
    }
    let f=&mut out["finances"];
    for field in ["checkingEvidence","savingsEvidence","holdingsSubtotalDollars"]{f[field]=Value::Null;}
    f["inactiveBankMirrorStale"]=json!(false);
    // Presence of a balance is not evidence that the bank app is unlocked,
    // unfrozen or spendable at the current stage of the story.
    f["bankAccessStatus"]=json!("unknown");
}

// World root AND exact direct chain, rather than raw item hash presence.
// Only the designated world inventory can prove shared account/bed storage.
fn world(recs:&[InvRecord])->Option<(&InvRecord,&InvItem)>{
    let rec=one(recs.iter().filter(|r|r.owner==Some("lucia")))?;
    let root=one(registered(rec).filter(|i|i.item==SP_PLAYER))?;
    (root.count==1).then_some((rec,root))
}
fn child<'a>(rec:&'a InvRecord,parent:&InvItem,item:u32,slot:u32)->Option<&'a InvItem>{
    let c=one(registered(rec).filter(|i|i.parent==Some(parent.id)&&i.item==item))?;
    (c.id!=parent.id&&c.slot==slot&&c.count==1).then_some(c)
}
fn cash_in<'a>(rec:&'a InvRecord,pocket:&InvItem,slot:u32,cap:u64)->Option<u64>{
    let mut children=registered(rec).filter(|i|i.parent==Some(pocket.id));
    let Some(cash)=children.next() else{return Some(0)};
    // A real empty registered container is zero. Unknown children, duplicates,
    // incorrect currency slots, cycles, nested contents or overflow are not.
    if children.next().is_some()||cash.item!=CASH||cash.id==pocket.id||cash.slot!=slot||
        registered(rec).any(|i|i.parent==Some(cash.id)){return None}
    u64::try_from(cash.count).ok().filter(|v|*v<=cap)
}
fn stash(recs:&[InvRecord])->Option<u64>{
    let (rec,root)=world(recs)?;
    let property=child(rec,root,PROPERTY_STORAGE,PROPERTY_STORAGE_SLOT)?;
    let bed=child(rec,property,SAFEHOUSE_BED,POCKET_SLOT)?;
    // Mailboxes, other properties, garage buffer and pending NPC payments
    // are not this single safehouse's stash, even in the same inventory.
    cash_in(rec,bed,WALLET_CASH_SLOT,20_000)
}
fn shared_account(recs:&[InvRecord],item:u32,pockets:&[(u32,u32,u64)])->Option<u64>{
    let (rec,root)=world(recs)?;
    // Ambiguous secondary account records, even outside the world root,
    // cannot be added or selected simply because one has a balance.
    let account=one(recs.iter().flat_map(|r|registered(r).filter(move|i|i.item==item).map(move|i|(r,i))))?;
    if !std::ptr::eq(account.0,rec){return None}
    let account=child(rec,root,item,BANKS_SLOT)?;
    let mut count=0usize;let mut balance=0u64;let mut seen=HashSet::new();
    for box_item in registered(rec).filter(|i|i.parent==Some(account.id)){
        let (_,slot,cap)=pockets.iter().find(|(k,_,_)|*k==box_item.item)?;
        if box_item.id==account.id||box_item.slot!=POCKET_SLOT||box_item.count!=1||!seen.insert(box_item.item){return None}
        balance=balance.checked_add(cash_in(rec,box_item,*slot,*cap)?)?;
        count+=1;
    }
    // A missing account or pocket layout isn't a confirmed zero.
    (count>0).then_some(balance)
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum Ledger{Missing,Invalid,Balance(u64)}
fn ledger(view:&StoryView,key:&str)->Ledger{
    let Some(block)=view.bank_ledger else{return Ledger::Missing};
    let Some(inner)=block.get(SCRIPT_DATA).and_then(Value::as_object) else{return Ledger::Invalid};
    let Some(list)=inner.get(key) else{return Ledger::Missing};
    let Some(list)=list.as_array() else{return Ledger::Invalid};
    if list.is_empty(){return Ledger::Missing}
    if list.len()>MAX_LEDGER_ROWS{return Ledger::Invalid}
    let mut previous:Option<i64>=None;
    for row in list{
        let Some(balance)=row.get(LEDGER_BALANCE).and_then(Value::as_i64).filter(|v|*v>=0&&*v<=i32::MAX as i64) else{return Ledger::Invalid};
        let Some(delta)=row.get(LEDGER_DELTA).and_then(Value::as_i64).filter(|v|i32::try_from(*v).is_ok()) else{return Ledger::Invalid};
        if previous.is_some_and(|p|p.checked_add(delta)!=Some(balance)){return Ledger::Invalid}
        previous=Some(balance);
    }
    // The global ledger is sequential across owner changes; never select
    // the last entry for a presumed actor.
    previous.map(|v|Ledger::Balance(v as u64)).unwrap_or(Ledger::Missing)
}
fn personal_evidence(amount:Option<u64>,rows:Option<&mut StatsRows>,key:StatKey)->Option<&'static str>{
    let amount=amount?;
    if let Some(rows)=rows{
        if rows.values.contains_key(&key){
            if rows.unsigned(key)==Some(amount){rows.accepted(key);return Some(MATCHED)}
            return Some(CONFLICT)
        }
    }
    Some(INVENTORY_ONLY)
}
fn shared_evidence(amount:Option<u64>,rows:Option<&mut StatsRows>,base:u32,global:Ledger,active:Option<&str>)->(Option<&'static str>,bool){
    let Some(amount)=amount else{return (None,false)};
    let ledger_matches=global==Ledger::Balance(amount);
    let mut conflict=matches!(global,Ledger::Invalid|Ledger::Balance(_))&&!ledger_matches;
    let mut matched=ledger_matches;
    let mut stale=false;
    if let Some(rows)=rows{
        let active_agrees=active.and_then(|id|ACTOR_STATS.iter().find(|(who,_)|*who==id))
            .is_some_and(|(_,owner)|rows.unsigned((base,0,*owner))==Some(amount));
        for (who,owner) in ACTOR_STATS{
            let key=(base,0,owner);
            if !rows.values.contains_key(&key){continue}
            if rows.unsigned(key)==Some(amount){
                rows.accepted(key);matched=true;
            }else if ledger_matches&&active_agrees&&active.is_some_and(|actor|actor!=who){
                // Only an independently matching current ledger + registered
                // inventory + verified active actor's stat can distinguish the
                // stale inactive cache. Do not ignore ambiguous/active conflicts.
                stale=true;
            }else{
                conflict=true;
            }
        }
    }
    (Some(if conflict{CONFLICT}else if matched{MATCHED}else{INVENTORY_ONLY}),stale&&!conflict)
}
fn known(value:&Value,evidence:&Value)->Option<u64>{
    (evidence==MATCHED||evidence==INVENTORY_ONLY).then(||value.as_u64()).flatten()
}
pub(super) fn apply(view:&StoryView,mut rows:Option<&mut StatsRows>,out:&mut Value)->Option<()>{
    initialize(out);
    let list=view.inventory?.get(RECORDS)?.as_array()?;
    if list.len()>MAX_RECORDS{return None}
    let mut recs=Vec::new();
    for row in list{recs.push(parse_record(row)?)}
    for (who,owner) in ACTOR_STATS{
        let c=&mut out["characters"][who];
        if let Some(rec)=one(recs.iter().filter(|r|r.owner==Some(who))){
            c["profileRecorded"]=json!(true);
            let amount=wallet_cash(rec);
            c["walletCashDollars"]=json!(amount);
            c["walletEvidence"]=json!(personal_evidence(amount,rows.as_deref_mut(),(MONEY_NOW_POCKET,0,owner)));
        }
    }
    let stash_cash=stash(&recs);
    out["characters"]["jason"]["stashCashDollars"]=json!(stash_cash);
    out["characters"]["jason"]["stashEvidence"]=json!(personal_evidence(stash_cash,rows.as_deref_mut(),(MONEY_NOW_STASH,0,ACTOR_STATS[0].1)));
    let active=saved_active(view);
    let checking=shared_account(&recs,CHECKING,CHECKING_POCKETS);
    let savings=shared_account(&recs,SAVINGS,SAVINGS_POCKETS);
    let (checking_evidence,checking_stale)=shared_evidence(checking,rows.as_deref_mut(),MONEY_NOW_CHECKING,ledger(view,LEDGER_CHECKING),active);
    let (savings_evidence,savings_stale)=shared_evidence(savings,rows.as_deref_mut(),MONEY_NOW_SAVINGS,ledger(view,LEDGER_SAVINGS),active);
    let f=&mut out["finances"];
    f["checkingBalanceDollars"]=json!(checking);f["checkingEvidence"]=json!(checking_evidence);
    f["savingsBalanceDollars"]=json!(savings);f["savingsEvidence"]=json!(savings_evidence);
    f["inactiveBankMirrorStale"]=json!(checking_stale||savings_stale);
    let j=&out["characters"]["jason"];let l=&out["characters"]["lucia"];
    let jm=known(&j["walletCashDollars"],&j["walletEvidence"]);
    let lm=known(&l["walletCashDollars"],&l["walletEvidence"]);
    let stash=known(&j["stashCashDollars"],&j["stashEvidence"]);
    let checking=known(&out["finances"]["checkingBalanceDollars"],&out["finances"]["checkingEvidence"]);
    let savings=known(&out["finances"]["savingsBalanceDollars"],&out["finances"]["savingsEvidence"]);
    let held=jm.zip(stash).and_then(|(cash,stash)|cash.checked_add(stash));
    let pockets=jm.zip(lm).and_then(|(a,b)|a.checked_add(b));
    let bank=checking.zip(savings).and_then(|(a,b)|a.checked_add(b));
    let total=pockets.zip(bank).and_then(|(a,b)|a.checked_add(b));
    let subtotal=total.zip(stash).and_then(|(a,b)|a.checked_add(b));
    let conflict=[&j["walletEvidence"],&l["walletEvidence"],&j["stashEvidence"],
        &out["finances"]["checkingEvidence"],&out["finances"]["savingsEvidence"]].iter().any(|e|**e==CONFLICT);
    // The game's early combined-money counter may include the shared
    // checking account and Jason's bed stash. It is not a personal-wallet
    // figure or a complete net-worth measure. Accept only exact independent
    // consistency; never publish the raw counter as another amount.
    if let (Some(active),Some(r))=(active,rows.as_deref_mut()){
        if let Some((_,owner))=ACTOR_STATS.iter().find(|(id,_)|*id==active){
            let base=if active=="jason"{held}else{lm};
            if let Some(sum)=base.zip(checking).and_then(|(a,b)|a.checked_add(b)){
                let key=(MONEY_NOW_COMBINED,0,*owner);
                if r.unsigned(key)==Some(sum){r.accepted(key)}
            }
        }
    }
    out["characters"]["jason"]["personalHeldCashDollars"]=json!(held);
    let f=&mut out["finances"];
    f["totalWalletCashDollars"]=json!(pockets);
    f["sharedBankBalanceDollars"]=json!(bank);
    // Legacy compatibility: this sum excludes bed stash; not a headline.
    f["totalLiquidDollars"]=json!(total);
    // Scoped to the five explicit independent amounts, not all game assets.
    f["holdingsSubtotalDollars"]=json!(subtotal);
    if conflict{
        f["balanceStatus"]=json!("conflicting");
        warning(out,"Some saved money mirrors disagree; those inventory amounts are shown with a conflict marker and excluded from totals.");
    }else if subtotal.is_some(){f["balanceStatus"]=json!("complete");}
    else if jm.is_some()||lm.is_some()||stash.is_some()||checking.is_some()||savings.is_some(){f["balanceStatus"]=json!("partial");}
    if checking_stale||savings_stale{
        warning(out,"An inactive character's bank mirror is stale; verified shared inventory and the current global ledger are used once.");
    }
    Some(())
}
