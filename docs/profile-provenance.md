# Criminal / psychological profile provenance (0.8.5)

## In-game system, not a diagnosis

The released game's `Jason & Lucia` help menu names five gameplay ratings. See the [actual in-game help captures](https://allthings.how/gta-6-criminal-profile-explained/), the [firsthand PC Gamer playthrough](https://www.pcgamer.com/games/grand-theft-auto/gta-6-criminal-profile-honor-system-explained/) and the [localized Xbox/PS5 menu guide with footage and captures](https://gtanavigator.com/ru/gta-6/gaidy/kriminalnyy-profil). English names: Professional, Hardened, Violent, Psycho, Irredeemable. The Russian in-game system title is «Психологический портрет»; the [localized in-game observations](https://gameta.gg/ru/gta6/guides/criminal-profile-and-focus/) use «Профессионал», «Суровый», «Жестокий», «Безумный», «Неисправимый» (with the appropriate feminine form when used for Lucia). These describe gameplay behaviour of fictional characters, not the player or anyone's actual psychology. This system is separate for each character and unrelated to the shared relationship percentage or the availability of the character tab.

## Read-only saved fields and exact supported-build thresholds

The [pinned Save Garage observations, including measured PS5 tests](https://github.com/NotHGM/save-garage/blob/d0eb3fda972e5bd9cd8600da6db3a061d503a198/engine/player.py#L2218-L2263) document the PlayerCharacter block (code identifier 0x22a87829). The bounded parser accepts the attribute-set array 0xdad204f6 and identifies each record by its explicit owner name hash (field 0xacec22be, joaat of jason or lucia), never its array position. Field 0x177caa16 holds saved temperament score; the distinct field 0x5a5b3473 holds the integer breaking-point/state value. The score is a saved game datum, not a percentage or a 0–4 rank index. The state value is not a rank index either.

The [pinned Kerosene temperament research, 9 December 2026](https://github.com/ACDevkit/Kerosene/blob/5849c67da13de2ee281b96829ecca8304bda4bbd/research/temperament/NOTES.md) documents the game's measured 1.0.2.1 score interval (-100 through +10), the float32 score-to-tier function, and the overriding state 3. That is the same title build for which Save Vault requires its pre-existing exact cryptographic title-image identity gate before returning authenticated detail. The [first live in-game test report](https://github.com/ACDevkit/Kerosene/pull/35) and [independent tier-name check against the actual game UI](https://github.com/ACDevkit/Kerosene/pull/55) corroborate these facts.

| Saved score on 1.0.2.1 (valid non-3 state) | Game rank |
|---|---|
| Greater than -11, up to +10 | Professional |
| Greater than -41, through -11 inclusive | Hardened |
| Greater than -71, through -41 inclusive | Violent |
| -100 through -71 inclusive | Psycho |
| State 3, independent of valid score | Irredeemable |

The comparison uses the game's float32 representation, not a rounded number shown in the UI. PS5 observations independently reported +4 Professional, -24.2/-25/-27 Hardened and a level-3 Irredeemable character remaining held despite a score of +4; these cross-platform observations agree with the supported-build boundaries. State 1 or 2 is not a sixth/seventh rank or a proven named warning stage; only the valid saved count and the documented supported-build rank are shown. Invalid/missing score, invalid/missing state, ambiguous owner, or unsupported build do not get a fabricated rank. The presence of a valid recorded profile is never evidence that a character is unlocked or currently selectable. The app maps these independently documented numerical facts to a rank; it does not claim that the current user's save was directly loaded in the original console game.

No upstream editor/trainer implementation, script natives, memory offsets, executable game code, assets, save files, or modification routines are incorporated in this read-only display. The [MIT stat-base observations](https://github.com/NotHGM/gta6-hash-database/blob/35ce734666acf316bfef1e82190b55a6ce314ad4/data/save/stat_bases.tsv) identify separate temperament event counters and the eight currentlevel attribute rows; none is a documented mirror of the profile score or a mathematical rank formula.

## Verification

Synthetic tests cover exact owner matching in either order, unknown and duplicate identities, bounded scores and integer counts, float32 interval boundaries and adjacent representable values, known score limits, permanent hold precedence, malformed or missing fields, shared relationship separation and unchanged character-access gating. Independent read-only validation through the authenticated current-save reader compared four direct values (two unique actor records). The verified save pair and supported local title image are checked again after parsing. No raw gameplay values, paths, game assets, keys, or decrypted saves are saved in this provenance document or shipped as examples. The app does not edit the profile or game.
