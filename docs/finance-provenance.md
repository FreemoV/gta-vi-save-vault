# Finance provenance (0.8.5)

This read-only projection supersedes the earlier 0.8.4 financial-mirror rule. It reads registered inventory containers and corroborates the exact saved values with the game’s statistics and, where present, its shared ledgers. It never writes game data or infers balances from progress, a missing record, or an account’s advertised limit.

## Distinct containers and scope

* Per protagonist, the wallet must be under the identified owner’s registered inventory record and the recognized wallet pocket/currency chain. Its stored value is a personal wallet amount.
* The world inventory (owner code `0xc0000002`) includes Lucia’s separate wallet **and** global property and bank trees. It does not imply Lucia personally owns all cash in that record. Within the registered world `sp_player` root, Jason’s safehouse bed stash is the uniquely identified property-storage → safehouse cash-box → currency row. The game’s Jason stash-stat mirror corroborates that particular box. The box is distinct from mailboxes, other properties’ storage, fence buffers, pending deposits, and other items. No personal stash for Lucia is established by this scope; her stash is unknown, not zero.
* BuckMe checking and Family Savings are shared accounts. Each requires one registered account root under the documented world tree and a supported box/slot layout. The application adds recognized boxes once. It does not add duplicate accounts, unregistered money, unknown slots, extra/modded stacks, pending or NPC accounts. Neither the existence of a saved account nor a zero balance proves it is unlocked or spendable; `bankAccessStatus` remains unknown.
* An existing identified, empty cash container is known zero; a missing/ambiguous/malformed container is unknown. A duplicate child, wrong currency slot, malformed ledger, invalid amount, or unsupported account layout is not interpreted as another account or a zero balance.

## Evidence and conflict handling

`matched` means the independently read, registered amount agrees with a separate supported statistic mirror or ledger. `inventory_only` means the registered chain is identified and no contradictory independent data is available. `mirror_conflict` preserves an independently read inventory amount as such, explicitly marking the discrepancy and excluding it from totals. A null value means no amount was established.

The shared checking and savings ledgers are global sequential histories, not histories to filter by a presumed owner. The final row is accepted only with valid bounded integer data and consistent running arithmetic. A discrepancy in the inactive character’s bank-stat mirror may be marked stale **only** when the saved-active character is independently corroborated, its mirror agrees with the unique registered account, and the final global ledger agrees as well. If the active mirror conflicts, the actor is ambiguous, or the ledger conflicts/is absent while the mirrors disagree, the discrepancy is not dismissed.

The game’s early combined-money counter can include checking and Jason’s bed stash; it is checked against the exact supported independent components but never presented as wallet cash or a separate balance to sum. A stale inactive mirror is not counted as another account.

## Display and exact sums

- Jason’s `personalHeldCashDollars` = his personal wallet + the verified named safehouse bed stash, when both inputs are established and non-conflicting.
- `totalWalletCashDollars` = both distinct personal wallet amounts; a missing wallet never contributes zero.
- `sharedBankBalanceDollars` = checking + Family Savings, each counted once.
- `holdingsSubtotalDollars` = the two wallets + the named bed stash + the two shared accounts, only when all five amounts are established and non-conflicting. It is the subtotal of these listed holdings, **not all property, all in-game wealth, or all accessible funds**.
- Legacy `totalLiquidDollars` is the wallet plus shared-bank subtotal, excluding the bed stash, for compatibility only.

## Public observations (facts only)

- [Save Garage PS5 before/after observations, issue #619](https://github.com/NotHGM/save-garage/issues/619): independent pickup and payment observations identify the named safehouse box, distinct mailboxes/property stores, the empty-box behavior, and shared account structure. Other property and mailbox amounts do not affect the bed-stash statistic.
- [Save Garage pinned money-format observations](https://github.com/NotHGM/save-garage/blob/d0eb3fda972e5bd9cd8600da6db3a061d503a198/engine/money.py): registered inventory chains, account box/slot limits, shared checking ledger and saved counter mirrors. Format facts only; no GPL editor code integrated.
- [Twiggy4K pinned read-only stash observations](https://github.com/Twiggy4K/gta-vi-save-tools/blob/90f54dbe63e001d80c5243e0eadd094b9c9e881d/docs/STASH-RESEARCH.md) and [current findings](https://github.com/Twiggy4K/gta-vi-save-tools/blob/90f54dbe63e001d80c5243e0eadd094b9c9e881d/docs/CURRENT-FINDINGS.md): early bank and stash coexist, combined-money scope changes, inactive stats may be stale, and the checking ledger continues across owner changes.
- [MIT hash database, pinned schema](https://github.com/NotHGM/gta6-hash-database/tree/35ce734666acf316bfef1e82190b55a6ce314ad4/data/save): exact ScriptBankLedger, history/savings history and balance identifiers.

Synthetic tests cover exact nested ownership, wrong owner/parent/slot, duplicate world account, recognized empty container versus missing, unrelated mailbox exclusion, non-double-counting sums, global ledger arithmetic, active conflict, absent ledger, and ambiguous/inactive actor handling. Actual supported local save comparison is read-only and uses private values solely for validation; no save data or actual personal balances are included in source, tests, production artifacts, or this document.
