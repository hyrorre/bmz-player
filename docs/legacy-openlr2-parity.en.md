# LR2 and OpenLR2 parity

This document records a comparison of BMZ Player's LR2 mode with OpenLR2: chart loading, judgement, gauges and the CustomIR submission were compared for the stated targets and conditions, and no difference was found there. Parity outside those conditions is not guaranteed.
It is written for operators of IRs that accept OpenLR2 CustomIR scores, such as Stellaverse, to decide whether BMZ scores can be treated on the same basis.
The Japanese original is [legacy-openlr2-parity.md](legacy-openlr2-parity.md). The LR2 rules are in [rule.md](rule.md#lr2) (Japanese), the tools in [scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md) and the history of the work in the [work notes](../notes/2026/2026-11-23-legacy-comparison.md).

## Result

The original results below are separate from the [DP FLIP comparison](#dp-flip-comparison).

BMZ was compared with the unmodified OpenLR2 library at zero tolerance. Within the compared scope, no difference caused by BMZ was found. Conditions outside that scope have not been checked.

| Comparison | Size | Equal | Different |
|---|---:|---:|---:|
| New real play (judge calls recorded by an instrumented OpenLR2) | 1 play, 2,028 judgements | 2,028 judgements, EX 3,760 | 0 |
| Saved replays (judgements, mines, gauges, submission) | 234 plays | 232 | 0 |
| Chart loading (every chart in song.db) | 98,051 charts | 98,036 | 11 (key mode only) |
| Generated charts and plays (judgements, mines, gauges, submission) | 6,500 charts | 6,095 | 0 |

- The 2 remaining saved replays are outside the comparison: one is played on the P-ATTACK gauge, which BMZ does not have, and one is a play of a `#LNMODE 2` chart.
- 4 of the remaining charts cannot be loaded by OpenLR2 itself: two charts on which `ParseBmsFile` crashes with an access violation (3 files, since one chart is in two places) and one file whose BPM is 0, which makes every time infinite. The 11 key mode differences are explained under [Known differences](#known-differences-and-undefined-behaviour).
- The remaining 405 generated charts are ones OpenLR2 itself cannot play, plays longer than one hour, charts without notes, and OpenLR2's undefined behaviour.

## Method

### The OpenLR2 oracle

The reference is a console program linked against the OpenLR2 library (`OpenLR2Lib.lib`) built from the unmodified v261101 (4ae445ad) source (`scripts/legacy-compare/openlr2_oracle.cpp`).
When the comparisons in the tables of this document were run (except the DP FLIP comparison and the comparison of the IR submission), the oracle was not linked against v261101 but against the library of an OpenLR2 research tree (`local/battle-link`, 1a2d086, with changes for battles). The oracle rebuilt on the unmodified v261101 gives the same standard output for the saved replays and the generated inputs (except inputs on which OpenLR2's undefined behaviour makes one oracle give different output from run to run).
The [additional DP FLIP comparison](#dp-flip-comparison) used a Linux build of the loader and judgement code. All builds call these functions without a window or audio.

- `ParseBmsFile`: chart loading, arrangement, judge windows and gauge tables
- `ProcNoteOnTiming`: every lane each millisecond, scratch first, then keys. Before it, as `ProcGame` does, the invisible notes earlier than the poll are passed and the lane's last keysound (`noteVal`) is recorded (no other object is processed)
- `LogGraphPlayData` / `LogGraphPlayerDataToEnd` / `CheckClear`: graphs and the clear type
- `PLAYSCORE::EncodeGhostData`: the ghost

Judgements and mine hits are taken from the replay hooks in `ApplyJudgeNote` / `ApplyJudgeMine`, so they come in the order OpenLR2 itself records them.
Given the inputs of a saved replay, the oracle reproduced all 984 judgements OpenLR2 had saved, in order.

### BMZ

The BMZ side is a runner built on the same chart loader, LR2 judge engine, gauges and score code as the player (`crates/bmz-gameplay/examples/legacy_compare.rs`).
As in the player's LR2 mode, it judges each lane in order every millisecond and applies each lane's judgements and mine hits to the score and gauges in turn.
The CustomIR fields are built from the judgement events by the comparison tool (`Lr2ScoreRecorder` in `crates/bmz-gameplay/examples/legacy_compare/lr2_score.rs`). It is not part of the product code, so it is not evidence of what BMZ sends to an IR; that is compared in [Comparison of the IR submission](#comparison-of-the-ir-submission).

### What was compared

| Comparison | Content |
|---|---|
| New real play | An instrumented OpenLR2 recorded the time and input actually passed to `ProcNoteOnTiming`; the same calls were given to BMZ and every judgement compared |
| Saved replays | The inputs of 234 saved replays were given to both the oracle and BMZ |
| Chart loading | For every SP/DP chart in song.db: note count, judge windows, gauge tables, the time (in µs) of every note, LN end and mine, the time of every BGM, BGA, BPM and STOP event, and the BPM after each BPM change |
| Generated charts and plays | Random charts and key inputs given to both; 6,500 charts over four seeds |

For saved replays and generated plays, the following are compared at zero tolerance:

- the poll time, lane and value of every judgement
- the poll time, lane and damage of every mine hit
- after each poll: the gauges (double precision), EX, combo, max combo, judgement counts and notes processed
- the time play closes
- every CustomIR submission field below

Compared directly with the judgements OpenLR2 saved, only 158 of the 234 replays match.
OpenLR2 saves inputs with one timer (41) but judges with another (142), so the actual judge times cannot be recovered from a saved replay.
The oracle mismatches the 76 others in exactly the same way, and BMZ matches the oracle on all 234.
BMZ's correctness is therefore shown against the oracle and against the instrumented real play.

## CustomIR submission

On the result screen OpenLR2 passes `IRScoreV1` to the CustomIR module (`LR2_customir.cpp`). The fields decided by the play, and their status:

| Field | Source in OpenLR2 | Status |
|---|---|---|
| Early/late PGREAT to POOR, combo breaks, FAST / SLOW, notes played (total and 20 lanes) | per-branch counts in `ProcSinglenote` / `ProcLongnote` | equal |
| Notes per lane (mines included) | `bmsobj_note[lane].count` | equal |
| Max combo, score, EX, rate | `ApplyJudgeNote` | equal |
| Final value of all six gauges | `ApplyJudgeNote` / `ApplyJudgeMine`, zeroed at the end of play | equal |
| Clear type | `CheckClear` | equal |
| Note count, `song_runtime` | `ParseBmsFile` | equal |
| Graphs (six gauges, combo, EX; 1000 samples each) | `LogGraphPlayData` / `LogGraphPlayerDataToEnd` | equal |
| Ghost | `PLAYSCORE::EncodeGhostData` | equal |
| Rate graph | the personal best / target score | not compared (not a result of the play) |
| Song data, settings, input device | song list and settings | not compared (not a result of the play) |

LR2 counts these differently from BMZ's own score, so BMZ builds the submission separately with LR2's rules:

- A PGREAT is never FAST / SLOW. A passed POOR is a late POOR and a combo break; an EMPTY POOR is an early POOR and not a note.
- A long note counts GREAT to BAD as FAST / SLOW when its head is hit, and is scored at its end with the head's early/late.
- All six gauges move whichever gauge was chosen. If play ends with notes left, all six become 0.

BMZ does not submit to Stellaverse yet.
An implementation of the CustomIR submission can start from `lr2_score.rs`. Feed every judgement event and mine hit of an LR2 play to `Lr2ScoreRecorder`, call `log_graph` after each poll and `finish` at the end, and you get exactly the values compared here.

## Comparison of the IR submission

The comparisons above do not go through `GameSession` or the code that assembles a submission. The values BMZ would send to an IR are made by the player's own functions (`GameSession`, `play_score_submission` and `score_as_sent`, which converts the lamps LR2 does not have) and compared with the oracle's values for the same chart and inputs: judgement counts, EX, BP, CB, max combo, note count, lamp and gauge, the ways of writing `#TOTAL`, GAS and G-BATTLE. It also checks that a 2P arrangement option left over in a single play does not change the 1P arrangement.

The oracle does not run `SaveResult`, which needs the database and the network, so `minbp`, the condition for saving a play and the result gauge with GAS are compared using copies of OpenLR2's expressions. The sources and the steps are in [scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md#lr2-irの送信値の比較) (Japanese). Charts with a negative BPM are not part of this comparison, because the oracle does not mirror the judging clock.

Results for 11,882 cases (random, seed 1, including 18 made by hand). No difference is left without a known cause. Not only the totals but every judgement (time, lane, judgement, early / late) is compared.

| Comparison | Cases | Equal | Known difference | Saved by neither | Unexplained difference | Excluded |
|---|---:|---:|---:|---:|---:|---:|
| Submission values (5 / 7 / 10 / 14 keys, with early exits and mines) | 4,000 | 2,281 | 1,177 | 539 | 0 | 3 |
| Reading `#TOTAL` (9 note counts × 36 ways of writing) | 324 | 324 | 0 | 0 | 0 | 0 |
| Plays for each way of writing `#TOTAL` | 2,700 | 1,505 | 893 | 302 | 0 | 0 |
| GAS | 2,600 | 1,325 | 1,264 | 8 | 0 | 3 |
| G-BATTLE (5 / 7 keys) | 1,600 | 738 | 340 | 159 | 0 | 363 |
| Single plays with each 2P arrangement option (5 / 7 keys) | 640 | 354 | 153 | 98 | 0 | 35 |
| Made by hand | 18 | 5 | 10 | 3 | 0 | 0 |

The known differences have these forms. One play can show two of them.

| Form | Cases | Difference |
|---|---:|---|
| A press at an offset of 0 ms | 3,799 | BMZ counts it as FAST, OpenLR2 as late. The total of each judgement is the same. Each of these judgements was also checked to be a press at the very time of a note in OpenLR2 |
| More notes processed than the chart has | 25 | BMZ's BP does not go below 0; OpenLR2's `minbp` can be negative |
| A gauge that BMZ's GAS setting cannot choose | 35 | SelectToUnder, HardToGroove, Continue and BestClear with a raised lower limit can end only on some gauges. BMZ's lamp is the best lamp among those gauges by OpenLR2's final HP |

With GAS, BestClear gives the same lamp as OpenLR2. The lamp was lower in 6 of 500 cases for BestClear with the lower limit set to EASY / NORMAL, 4 of 500 for SelectToUnder, 11 of 300 for HardToGroove and 14 of 300 for Continue. It was never higher.
Mine hits are added to OpenLR2's empty POOR before it is compared with BMZ's.

Of the 404 excluded cases, BMZ does not send 295 to BMS-IR (261 G-BATTLE plays whose arrangement is not made OpenLR2's way and 34 single plays with S-RANDOM on 1P and RANDOM on 2P), 100 have an arrangement of BMZ's own, 8 are plays where OpenLR2 reads outside an array (see the known differences below) and 1 chart is longer than an hour. A play that reads outside an array can change from run to run or crash, so it is excluded as soon as BMZ detects the read.
OpenLR2 neither saves nor sends a play without a single GOOD or better, or without any processed note. Single songs under BMZ's LR2 rule do the same. "Saved by neither" counts the plays where only this condition was checked; their values are not compared.

## Scope

| Area | Covered |
|---|---|
| Keys | 5, 7, 10 and 14 keys (SP/DP) |
| DP FLIP | All pairs of normal, MIRROR, RANDOM, S-RANDOM and S-RANDOM-EX on 10 and 14 keys with synthetic input and no fixed key |
| Arrangement | normal, MIRROR, RANDOM (including a fixed key), S-RANDOM (SP and DP: one side, both sides, combined with RANDOM) and S-RANDOM-EX (the scratch is placed too, `randSC`) |
| Gauges | GROOVE, HARD, DEATH, EASY |
| Charts | BMS / BME / BML: LN channels, `#LNOBJ`, mines, invisible notes, `#RANDOM`, extended BPM, STOP, measure length |
| Play | single songs |
| [IR submission comparison](#comparison-of-the-ir-submission) only | GAS and the player's side of G-BATTLE on 5 and 7 keys |

Not covered:

- other arrangements such as SPIRAL, H-RANDOM and RANDOM-EX, assist options, playback speed
- charts where OpenLR2 cannot finish its S-RANDOM placement (no lane is left for an object): OpenLR2 keeps redrawing and never ends, so BMZ detects them and does not use OpenLR2's placement. The comparison tools check that an oracle that does not finish in time and BMZ's detection correspond one to one
- playing on P-ATTACK / G-ATTACK (BMZ has no such gauges; the values of both gauges in the submission are equal on plays with the other gauges)
- the final lamp of a course, the gauge a grade course forces, maniac options, and all aspects of GAS and battle modes except the IR submission values listed above. The gauges of course stages are compared by `fuzz.py --course` ([Japanese section](legacy-openlr2-parity.md#コースのステージの比較))
- PMS (9 keys), BMSON, CN / HCN of `#LNMODE`
- BMZ extensions (dynamic `#CONDITIONAL`, POTION, FREE ZONE, HLN, `#CNOBJ` / `#HCNOBJ` / `#HLNOBJ`) and long notes that the LN setting turns into CN / HCN. OpenLR2 has no such features, so they are outside this comparison. Their LR2 behaviour is BMZ's own specification in [legacy-judge.md](legacy-judge.md) (Japanese), and BMZ's tests guarantee it. The same tests check that adding an extension to a chart does not change the times or judgements of its plain notes. For a chart with a dynamic `#CONDITIONAL`, BMZ's tests check that the times of its notes and events, the stored order of its lanes and its note count match the chart written statically with the branches chosen. A chart written statically is compared with OpenLR2 like any other chart

### Levels of verification

What has been checked falls into three levels.

| Level | Content |
|---|---|
| Checked by the comparison tools | The targets in the table above. The outputs of the oracle and the BMZ runner were compared at zero tolerance. The CustomIR fields are the ones `Lr2ScoreRecorder` of the comparison tools builds from the judgement events |
| Checked down to the application's display and stored values | The clear type decided at the result (FULL COMBO on a full combo) and the normal SCORE passed to skins. Tests through the application's own path confirm the same values as OpenLR2's formulas (`CheckClear`, the score in `ApplyJudgeNote`). Other screen values and the score storage do not pass through the comparison tools and have not been compared with OpenLR2 one by one |
| Kept as BMZ's own behaviour | BMZ extensions, 24K / 48K, PMS, BMSON, battle modes (except the IR submission values listed above), assist options, courses (except the gauges and clear conditions of the LR2 rule), the result CB and score storage follow BMZ's own specification. Only serious problems are fixed, such as a play that does not end, a note total that disagrees with the scored notes, or inconsistent judgements or gauges |

## DP FLIP comparison

We tested both FLIP settings on shared 10-key and 14-key charts. Each side used normal, MIRROR, RANDOM, S-RANDOM or S-RANDOM-EX.
We ran all 100 configurations with LR2 seeds 1, 7, 391 and 32766. OpenLR2 and BMZ received the same chart, seed and input in each run.
The comparison covered lane order and timing, long note ends, scratches, mines, judgements, gauges, EX score, combos, early failure time, clear type and CustomIR fields at zero tolerance.

| Comparison | Runs | Equal | Different | Excluded |
|---|---:|---:|---:|---:|
| Shared charts, FLIP off | 200 | 200 | 0 | 0 |
| Shared charts, FLIP on | 200 | 200 | 0 | 0 |
| Additional generated DP charts, FLIP on | 200 | 134 | 0 | 66 |

The 400 runs on the shared charts produced 3,318 judgements. Of the 200 runs with FLIP on, 128 used S-RANDOM or S-RANDOM-EX on at least one side.
In 54 additional cases OpenLR2 timed out during placement and BMZ detected the blocked draw. Another 11 had nonfinite times at BPM 0.
One case produced different judgements after an out-of-bounds lane read in OpenLR2. We excluded this undefined result from the match count.

For this comparison we built OpenLR2 v261101's loader and judgement code on Linux. We linked the UCRT sort and enlarged the encoding buffer for long ASCII lines to match Windows behaviour.
The inputs were synthetic. We also checked BMZ's own play preparation against the OpenLR2 lane tables for all 100 configurations.
For each shared chart, BMZ's gameplay session with FLIP enabled also matched the reference judgements, mine hits, gauge, EX score, combo and clear type before assist restrictions.
The [work notes](../notes/2026/2026-12-27-lr2-battle-dp-flip.md) give the setup and commands in Japanese.

## Known differences and undefined behaviour

### CB of the result

The CB on BMZ's result is a value for the record. On a FAILED play, the notes that were not processed are added to it. OpenLR2 shows the combo breaks that actually happened. The two values differ on a play that ended early. BMZ keeps its own behaviour.

### Key mode

For 11 of the 98,051 charts, BMZ's key mode differs from `mode` in song.db: BMZ has 5 keys, song.db 7 keys.

- 10 of them have no note channel at all, and one has only the scratch channel (16).
- OpenLR2's `ParseBMSMETA` (`LR2_songmanage.cpp`) gives 5 keys for them, as BMZ does.
- This song.db may carry values registered before OpenLR2. The cause has not been confirmed.
- The 10 charts without notes produce no judgements. On the scratch-only chart, OpenLR2 plays with song.db's 7 keys, so the lane layout may differ.

### Polling interval

OpenLR2's `ProcGame` does nothing until 2 ms have passed since its previous run (`POLLGAP` in `Scene04_Play.cpp`). In a real play the polling times depend on the machine and its load, and whole milliseconds can be skipped. BMZ's LR2 and the comparison oracle both poll every millisecond.

OpenLR2 processes the first note of each lane once per poll, so the same key press can give a different result depending on whether a poll falls in between.

| Example (notes at 2000 ms and 2200 ms on one lane, one press at 2202 ms) | Note at 2000 ms | Note at 2200 ms |
|---|---|---|
| A poll at 2201 ms | missed, POOR at 2201 ms | PGREAT by the press at 2202 ms |
| 2200 ms is followed by 2202 ms | POOR; handling the miss at 2202 ms consumes the press | no press is left; missed, POOR later |

- BMZ's LR2 gives the result of the first row.
- This comparison checks that both give the same result for the same 1 ms polling. A real OpenLR2 play whose polling skipped a millisecond can differ, as in the example.
- The new real play was compared by feeding the judge calls the instrumented OpenLR2 recorded, so it checks the result at the polling times of that play.

### D-BATTLE and BATTLE AS

D-BATTLE and BATTLE AS are outside this comparison. In DBATTLE, OpenLR2 copies only notes, invisible notes and long notes to the 2P side while loading, and does not copy mines. BMZ copies the first side's chart as loaded.

### Undefined behaviour in OpenLR2

OpenLR2 keeps each lane's notes in a buffer of 100 slots and may judge the free slots as notes at -1 ms (a lane of only mines, or the judgements that follow a BAD on the last note). BMZ reproduces these judgements too.

A chart with a dynamic `#CONDITIONAL` is outside this comparison: BMZ applies neither the free slots nor the processed-note cap to it, because the last object of a lane and the count of scored notes are not decided before the branches are evaluated. The times are matched to OpenLR2 branch by branch, but this handling does not change.

Once the free slots run out, OpenLR2 reads past the buffer. The result changes from run to run; the output can be corrupted or the program can crash from heap corruption.
BMZ detects the same situation and marks it, and the comparison excludes such plays as undefined. 14 of the 6,500 generated plays were affected; it is rare in real charts.

### Arguments of `#RANDOM` and `#IF`

OpenLR2 finds `#RANDOM` and `#IF` by prefix and reads the argument with C's `atol`. On lines such as `#RANDOM 2 x`, `#RANDOM 1.0`, `#RANDOM2`, `#IF1` and `#IFEND`, the branch chosen and the random numbers consumed differ from OpenLR2's. Resolving branches is done by the loader shared by all rules. Changing it for LR2 alone would make the chart information in song select and the other rules disagree on the branch, so it is not matched.

### Lines that start with a comma

OpenLR2 strips a leading comma before reading a line (`,#00111:01` becomes a data line). BMZ does not read such a line. This is the behaviour of the loader shared by all rules, and it is not matched.

### Charts that cannot be compared

- Charts OpenLR2 itself cannot load (`ParseBmsFile` crashes with an access violation on two charts)
- Charts whose BPM becomes 0, giving infinite or NaN times in OpenLR2
- Charts without notes. OpenLR2 does not set judge windows or gauge tables, so only object times are compared, not plays.

## Reproducing

This needs a folder holding the OpenLR2 source with its prebuilt libraries, and an OpenLR2 song.db with saved replays.
Run the commands from the repository root. Details of each are in [scripts/legacy-compare/README.md](../scripts/legacy-compare/README.md).

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\legacy-compare\build_openlr2_oracle.ps1 -SourceDirectory <tree with the unmodified v261101 built>
```

```powershell
cargo build -p bmz-gameplay --example legacy_compare --locked --offline
```

```powershell
python scripts/legacy-compare/oracle_vs_bmz.py --results .local/legacy-parity-mines --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/oracle-vs-bmz-submission --tolerance 0 --openlr2 <OpenLR2 folder>
```

```powershell
python scripts/legacy-compare/loader_vs_oracle.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/loader-all --jobs 10 --openlr2 <OpenLR2 folder>
```

```powershell
python scripts/legacy-compare/fuzz.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --runner target\debug\examples\legacy_compare.exe --output .local/fuzz-1 --count 500 --seed 1 --jobs 10
```

`--openlr2` takes the OpenLR2 install folder (the one with `LR2files`); the environment variable `OPENLR2_DIR` works too, and `OPENLR2_SOURCE_DIR` replaces `-SourceDirectory`.
`--results` takes the directory where `compare.py` listed the saved replays. The generated plays use seeds 1 to 4 with 500, 1,000, 2,000 and 3,000 charts for the table above.

### The Air -GOD- judgement test

`legacy_matches_openlr2_recorded_judgement_of_air_god` (bmz-gameplay) checks the 3,418 judgements OpenLR2 recorded. The chart is a third party's and the replay is a personal play, so the CSV files are not in the repository. The test runs only when the environment variable `BMZ_LEGACY_AIR_GOD_DIR` names the folder with the CSV files, and is skipped otherwise.

Make the CSV files from the OpenLR2 oracle and the saved replay. `--chart` is `air7god.bme` and `--replay` is the `.lr2rep` of that play.

```powershell
python scripts/legacy-compare/air_god_csv.py --oracle .local/openlr2-oracle/openlr2_oracle.exe --chart <path of air7god.bme> --replay <path of the .lr2rep> --output <output folder>
$env:BMZ_LEGACY_AIR_GOD_DIR = '<output folder>'
cargo test --package bmz-gameplay --lib air_god
```

The output is `air_god_notes.csv` (the note times loaded without RANDOM), `air_god_presses.csv` (the key presses) and `air_god_judgements.csv` (the recorded judgements).
