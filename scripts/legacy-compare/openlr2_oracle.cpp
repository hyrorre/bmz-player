// Headless OpenLR2 judgement oracle.
//
// Links the unmodified OpenLR2Lib (judgement, BMS loader, gauges) and drives
// ProcNoteOnTiming exactly as Scene04_Play's polling loop does, but on a
// deterministic 1 ms clock and with no window, audio or skin. Given a chart,
// play options and key edges, it prints every judgement, mine hit and the
// resulting score/gauge state, so the same input can be replayed through BMZ
// LR2 and the two outputs compared line by line. The passing of invisible
// notes is applied as ProcGame does; the other objects are not processed.
//
// Input (stdin, one directive per line):
//   chart <path>            BMS file (UTF-8 path)
//   keymode <5|7|9|10|14>     BMSMETA keymode
//   random <p1> [p2]        OPTION_RANDOM_* (0 off, 1 mirror, 2 random, 3 s-random)
//   seed <n>                LR2 random seed (non-zero)
//   gauge <0..5>            GROOVE HARD DEATH EASY P-ATTACK G-ATTACK
//   randfix <p1> [p2]       fixed key for RANDOM (replay op 105/155)
//   randsc <p1> [p2]        scratch randomisation (replay op 106/156; S-RANDOM moves the scratch)
//   dpflip <0|1>            DP side flip (replay op 206)
//   course <0|2>            stage of a course (0) or grade course (2); default is a single song
//   hp <h0..h5>             HP of the six gauges carried from the previous course stage
//   single_load <0|1>       course only: load the chart as a single song and play it with the
//                           course's damage table (prints H,coursenotes). OpenLR2's course
//                           loading can order the objects of a lane differently; this compares
//                           the gauges on the same notes.
//   end <ms>                last poll (default: last object + 3000 ms)
//   columns <0|1>           debug: print X lines when a column's IR counts change
//   gas <0|1>               gauge auto shift (`config.play.m_gas`)
//   stop <ms>               the player gives up: the poll of <ms> and later do not judge
//   lr2ir <0|1>             print the LR2IR / save / GAS / mine lines after the CustomIR ones
//   ghostbattle <0|1>       load the chart as a G-BATTLE does (the 1P options on both sides;
//                           the 2P lanes take no input)
//   e <ms> <lane> <1|0>     key edge (press/release) on OpenLR2 lane 0..19
// Edges must be sorted by time. Several edges of one lane in one poll are
// passed as separate calls in order, as BMZ does.
//
// Output (stdout, CSV):
//   H,<key>,<value>                      header (totals, judge widths, ...)
//   N,<lane>,<index>,<realTiming>,<realTiming_ln>,<mine>,<bmsTiming>,<wav>
//   O,<index>,<op>,<realTiming>,<val>    with `objects 1`: loaded objects
//   T,<index>,<BPM>,<realtime>           with `objects 1`: BPM timeline
//   J,<ms>,<lane>,<judge 0..5>           in ApplyJudgeNote order
//   M,<ms>,<lane>,<damage>               in ApplyJudgeMine order
//   S,<ms>,<hp0..hp5>,<ex>,<combo>,<maxcombo>,<jc0..jc5>,<note_current>
//   E,<ms>,<closed|end|stopped>
//   H,total_from_groove,<TOTAL>          with `lr2ir 1`: the TOTAL the gauge was built from
//   R,lr2ir,<clear>,<exscore>,<pg>,<gr>,<gd>,<bd>,<pr>,<maxcombo>,<minbp>,<totalnotes>,<note_current>
//   R,save,<0|1>                          with `lr2ir 1`: whether the play is saved and sent
//   R,mines,<hits>                        with `lr2ir 1`
//   R,gas,<gauge chosen>,<gauge at end>,<result gauge>,<clearType>    with `lr2ir 1`
//   R,<field>,<values...>                after E: the play part of the
//   G,<graph>,<1000 samples>             CustomIR IRScoreV1
//   X,<ms>,<lane>,<15 IR counts>         with `columns 1`
#include "../LR2/Engine.h"
#include "../LR2/Scene04_Play.h"
#include "../LR2/LR2_bmsload.h"
#include "../LR2/LR2_replay.h"
#include "../LR2/LR2_statplay.h"

#include <cstdio>
#include <cstring>
#include <cstdlib>
#include <iostream>
#include <memory>
#include <sstream>
#include <string>
#include <vector>

namespace {
struct Edge {
    int ms, lane, press;
};

void print_state(game& g, int ms) {
    const auto& p = g.gameplay.player[0];
    std::printf("S,%d", ms);
    for (int i = 0; i < 6; ++i) std::printf(",%.17g", p.HP[i]);
    std::printf(",%d,%d,%d", static_cast<int>(p.exscore), p.now_combo, p.max_combo);
    for (int i = 0; i < 6; ++i) std::printf(",%d", p.judgecount[i]);
    std::printf(",%d\n", p.note_current);
}

void print_stats(const char* name, const EXTENDEDPLAYERSTATS& s, unsigned total) {
    std::printf("R,%s,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u\n", name, s.epg, s.lpg, s.egr, s.lgr, s.egd,
                s.lgd, s.ebd, s.lbd, s.epr, s.lpr, s.cb, s.fast, s.slow, s.noteCount, total);
}

void print_stats_line(int ms, int lane, const EXTENDEDPLAYERSTATS& s) {
    std::printf("X,%d,%d,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u,%u\n", ms, lane, s.epg, s.lpg, s.egr, s.lgr, s.egd,
                s.lgd, s.ebd, s.lbd, s.epr, s.lpr, s.cb, s.fast, s.slow, s.noteCount);
}

// The result gauge with gauge auto shift. `GetBestClearedGauge` is a static
// function of LR2_statplay.cpp (v261101: lines 214-240), so its single-song
// branch (not a course, not autoplay, not G-ATTACK) is copied here.
int best_cleared_gauge(const game& g) {
    const auto& player = g.gameplay.player[PLAYER_1];
    const int chosen = g.config.play.gaugeType[PLAYER_1];
    if (chosen == OPTION_GAUGE_GATTACK) return OPTION_GAUGE_GATTACK;
    constexpr int order[] = {OPTION_GAUGE_PATTACK, OPTION_GAUGE_DEATH, OPTION_GAUGE_HARD, OPTION_GAUGE_GROOVE,
                             OPTION_GAUGE_EASY};
    for (const int gauge : order) {
        const bool groove = gauge == OPTION_GAUGE_GROOVE || gauge == OPTION_GAUGE_EASY;
        if (player.HP[gauge] >= (groove ? 80.0 : 2.0)) return gauge;
    }
    return OPTION_GAUGE_EASY;
}

// The values SaveResult sends to LR2IR for one play (v261101 LR2_statplay.cpp
// lines 994-999: `minbp`), whether Main.cpp calls SaveResult at all (lines
// 1733-1751, single play), and the mine hit count.
void print_lr2ir(game& g, int gauge_at_end) {
    const auto& p = g.gameplay.player[PLAYER_1];
    const int minbp = p.judgecount[2] + p.judgecount[1] +
                      (p.totalnotes != p.note_current ? p.totalnotes - p.note_current : 0);
    std::printf("R,lr2ir,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d,%d\n", p.clearType, static_cast<int>(p.exscore),
                p.judgecount[5], p.judgecount[4], p.judgecount[3], p.judgecount[2], p.judgecount[1], p.max_combo,
                minbp, p.totalnotes, p.note_current);
    const bool saved = p.note_current != 0 && p.judgecount[3] + p.judgecount[4] + p.judgecount[5] != 0;
    std::printf("R,save,%d\n", saved ? 1 : 0);
    std::printf("R,mines,%d\n", p.judgecount[0]);
    std::printf("R,gas,%d,%d,%d,%d\n", g.config.play.gaugeType[PLAYER_1], gauge_at_end, p.gaugeType, p.clearType);
}

void print_samples(const char* name, const int* values) {
    std::printf("G,%s", name);
    for (int i = 0; i < 1000; ++i) std::printf(",%d", values[i]);
    std::printf("\n");
}

// The end of Scene04_Play and the result scene for a single song or course stage: gauges
// drop to 0 when notes are left, the graphs are filled to the end and the
// clear is decided. Then the fields IRScoreInternal copies from the play.
void print_submission(game& g, bool lr2ir) {
    auto& p = g.gameplay.player[PLAYER_1];
    if (p.totalnotes > p.note_current)
        for (int gauge = 0; gauge < 6; ++gauge) p.HP[gauge] = 0;
    LogGraphPlayerDataToEnd(&g.gameplay.statgraph[PLAYER_1], &p);
    const int gauge_at_end = p.gaugeType;
    if (g.config.play.m_gas) p.gaugeType = best_cleared_gauge(g);
    CheckClear(&p, p.gaugeType, g.gameplay.isCourse);
    print_stats("total", p.extendedStats, p.totalnotes);
    for (int lane = 0; lane < 20; ++lane) {
        char name[16];
        std::snprintf(name, sizeof name, "col%d", lane);
        print_stats(name, p.extendedColumnStats[lane], g.gameplay.bmsobj_note[lane].count);
    }
    std::printf("R,score,%d,%d,%d,%d,%.17g,%d,%d\n", p.max_combo, p.gaugeType, p.score, p.exscore, p.rate,
                p.clearType, p.totalnotes);
    std::printf("R,hp");
    for (int gauge = 0; gauge < 6; ++gauge) std::printf(",%.17g", p.HP[gauge]);
    std::printf("\nR,runtime,%.17g\n", g.gameplay.song_runtime);
    const auto& graph = g.gameplay.statgraph[PLAYER_1];
    for (int gauge = 0; gauge < 6; ++gauge) {
        char name[8];
        std::snprintf(name, sizeof name, "hp%d", gauge);
        print_samples(name, graph.hp[gauge].data());
    }
    print_samples("combo", graph.combo);
    print_samples("exscore", graph.exscore);
    if (g.gameplay.p1Score.judge_queue_len > 0) {
        const CSTR ghost = g.gameplay.p1Score.EncodeGhostData();
        std::printf("R,ghost,%s\n", ghost.body ? ghost.body : "");
    } else {
        std::printf("R,ghost,\n");
    }
    if (lr2ir) print_lr2ir(g, gauge_at_end);
}

int fail(const char* message) {
    std::fprintf(stderr, "openlr2_oracle: %s\n", message);
    return 2;
}
}  // namespace

int main() {
    std::string chart;
    int keymode = 0, random1 = 0, random2 = 0, seed = 0, gauge = 0, end_ms = -1;
    int randfix1 = 0, randfix2 = 0, randsc1 = 0, randsc2 = 0, dpflip = 0, dump_objects = 0, columns = 0;
    int gas = 0, stop_ms = -1, lr2ir = 0, ghostbattle = 0;
    int course = -1, single_load = 0;
    std::vector<double> start_hp;
    std::vector<Edge> edges;
    for (std::string line; std::getline(std::cin, line);) {
        std::istringstream in(line);
        std::string key;
        in >> key;
        if (key == "chart") {
            std::getline(in >> std::ws, chart);
        } else if (key == "keymode") {
            in >> keymode;
        } else if (key == "random") {
            in >> random1;
            if (!(in >> random2)) random2 = 0;
        } else if (key == "seed") {
            in >> seed;
        } else if (key == "randfix") {
            in >> randfix1;
            if (!(in >> randfix2)) randfix2 = 0;
        } else if (key == "randsc") {
            in >> randsc1;
            if (!(in >> randsc2)) randsc2 = 0;
        } else if (key == "dpflip") {
            in >> dpflip;
        } else if (key == "gauge") {
            in >> gauge;
        } else if (key == "course") {
            in >> course;
            if (course != 0 && course != 2) return fail("course must be 0 or 2");
        } else if (key == "hp") {
            for (double value = 0; in >> value;) start_hp.push_back(value);
            if (start_hp.size() != 6) return fail("hp needs six values");
        } else if (key == "single_load") {
            in >> single_load;
        } else if (key == "columns") {
            in >> columns;
        } else if (key == "gas") {
            in >> gas;
        } else if (key == "stop") {
            in >> stop_ms;
        } else if (key == "lr2ir") {
            in >> lr2ir;
        } else if (key == "ghostbattle") {
            in >> ghostbattle;
        } else if (key == "objects") {
            in >> dump_objects;
        } else if (key == "end") {
            in >> end_ms;
        } else if (key == "e") {
            Edge e{};
            in >> e.ms >> e.lane >> e.press;
            if (e.lane < 0 || e.lane >= 20) return fail("lane out of range");
            if (!edges.empty() && e.ms < edges.back().ms) return fail("edges must be sorted");
            edges.push_back(e);
        } else if (!key.empty() && key[0] != '#') {
            return fail("unknown directive");
        }
    }
    // A 9-key S-RANDOM draw can exceed the reference loader's lane table.
    if (keymode == 9 && (random1 >= 3 || random2 >= 3)) return fail("unsafe 9-key random mode");
    if (chart.empty() || keymode == 0 || seed == 0) return fail("chart, keymode and seed are required");

    if (single_load && course < 0) return fail("single_load needs a course");
    // A new game with the chart loaded, as a stage of the course or as a single song.
    const auto load = [&](bool as_course) {
        auto g = std::make_unique<game>();
        g->gameplay.courseType = as_course ? course : -1;
        g->gameplay.isCourse = as_course;
        g->gameplay.isAutoplay = 0;
        g->config.play.random[PLAYER_1] = random1;
        g->config.play.random[PLAYER_2] = random2;
        g->config.play.gaugeType[PLAYER_1] = gauge;
        g->config.play.gaugeType[PLAYER_2] = gauge;
        g->config.play.randFix[PLAYER_1] = randfix1;
        g->config.play.randFix[PLAYER_2] = randfix2;
        g->config.play.randSC[PLAYER_1] = randsc1;
        g->config.play.randSC[PLAYER_2] = randsc2;
        g->config.play.dpFlip = dpflip;
        g->config.play.battle = OPTION_BATTLE_OFF;
        g->config.play.m_gas = gas != 0;
        // A G-BATTLE plays its own side with the opponent's options on both sides
        // (Scene04_Play, `random[P2] = random[P1]`).
        if (ghostbattle) g->config.play.random[PLAYER_2] = g->config.play.random[PLAYER_1];
        InitGameplay(&g->gameplay, &g->config.play);
        g->gameplay.randomseed = seed;

        BMSMETA meta{};
        meta.keymode = keymode;
        CSTR path;
        path.assign(chart.c_str());
        // A course stage is loaded from the course's file list.
        if (as_course) {
            g->gameplay.courseStageNow = 0;
            g->gameplay.courseStageCount = 1;
            g->gameplay.courseFilepath[0].assign(chart.c_str());
        }
        // Scene04_Play (v261101 lines 1905-1935) loads a G-BATTLE as a BATTLE and
        // restores the option afterwards.
        if (ghostbattle) {
            g->gameplay.ghostBattle = 1;
            g->config.play.battle = OPTION_BATTLE_BATTLE;
        }
        ParseBmsFile(&g->gameplay, path, &g->audio, &g->config, &meta, 0, 0);
        g->config.play.battle = OPTION_BATTLE_OFF;
        return g;
    };
    auto g = load(course >= 0 && !single_load);
    int course_notes = 0;
    if (single_load) {
        // Never destroyed: the loader's buffers are left to the process exit.
        auto* loaded = load(true).release();
        auto& from = loaded->gameplay.player[PLAYER_1];
        auto& to = g->gameplay.player[PLAYER_1];
        course_notes = from.totalnotes;
        std::memcpy(&to.judge_damage, &from.judge_damage, sizeof(to.judge_damage));
        g->gameplay.courseType = course;
        g->gameplay.isCourse = 1;
        for (int i = 0; i < 6; ++i) to.HP[i] = 100.0;
    }
    // InitGameplay keeps the HP of the previous stage; set it here instead.
    for (size_t i = 0; i < start_hp.size(); ++i) g->gameplay.player[PLAYER_1].HP[i] = start_hp[i];

    // Record judgements through the normal replay hooks in ApplyJudgeNote /
    // ApplyJudgeMine; status 1 is "recording".
    AllocReplayBuffer(&g->gameplay.replay);
    g->gameplay.replay.status = 1;
    InitTimer(&g->timer1);
    SetManualTimerFlag(&g->timer1, 1);
    SetManualTimer(&g->timer1, 0);
    SetTimeLapse(41, &g->timer1);

    const auto& p = g->gameplay.player[0];
    std::printf("H,keymode,%d\nH,seed,%d\nH,randomseed,%d\nH,totalnotes,%d\nH,gaugeType,%d\n", keymode, seed,
                g->gameplay.randomseed, p.totalnotes, p.gaugeType);
    if (single_load) std::printf("H,coursenotes,%d\n", course_notes);
    for (int i = 1; i <= 5; ++i) std::printf("H,judgetime%d,%d\n", i, p.judgetime[i]);
    // The loader keeps the TOTAL in a local; GROOVE's PGREAT gain is TOTAL / notes.
    if (lr2ir && p.totalnotes > 0)
        std::printf("H,total_from_groove,%lld\n",
                    static_cast<long long>(p.judge_damage[0][5] * static_cast<double>(p.totalnotes) + 0.5));
    for (int gtype = 0; gtype < 6; ++gtype)
        for (int j = 0; j < 6; ++j) std::printf("H,damage%d_%d,%.17g\n", gtype, j, p.judge_damage[gtype][j]);

    // Debug aid: every loaded object in time order (op after conversion).
    if (dump_objects) {
        for (int i = 0; i < g->gameplay.bmsobj.count; ++i) {
            const auto& n = g->gameplay.bmsobj.notes[i];
            std::printf("O,%d,%d,%.17g,%.17g\n", i, n.op, n.realTiming, n.val);
        }
        // The BPM timeline, in the order the loader's clock built it.
        for (int i = 0; i < g->gameplay.bpmt_count; ++i) {
            const auto& t = g->gameplay.bpmt_data[i];
            std::printf("T,%d,%.17g,%.17g\n", i, t.BPM, t.realtime);
        }
    }

    double last = 0;
    for (int lane = 0; lane < 20; ++lane) {
        const auto& column = g->gameplay.bmsobj_note[lane];
        for (int i = 0; i < column.count; ++i) {
            const auto& n = column.notes[i];
            std::printf("N,%d,%d,%.17g,%.17g,%d,%.17g,%d\n", lane, i, n.realTiming, n.realTiming_ln, n.mine,
                        n.bmsTiming, static_cast<int>(n.val));
            if (n.realTiming > last) last = n.realTiming;
            if (n.realTiming_ln > last) last = n.realTiming_ln;
        }
    }
    for (int i = 0; i < g->gameplay.bmsobj_line.count; ++i) {
        const auto& n = g->gameplay.bmsobj_line.notes[i];
        std::printf("L,%d,%.17g\n", i, n.realTiming);
    }
    if (end_ms < 0) end_ms = static_cast<int>(last) + 3000;
    print_state(*g, -1);

    bool held[20]{};
    // ProcGame passes the loaded objects whose time is before the poll before it
    // polls the lanes. Only an invisible note (op 30..49) changes what a lane
    // judges: it records the lane's last keysound, `noteVal`, and a lane with one
    // does not judge the free slot after its last object (ProcNoteOnTiming).
    int object_cursor = 0;
    size_t cursor = 0;
    int emitted = 0;
    const char* reason = "end";
    int ms = 0;
    for (; ms <= end_ms; ++ms) {
        // Scene04_Play checks the gauge before each lane poll.
        const int gt = g->gameplay.player[PLAYER_1].gaugeType;
        if (g->gameplay.player[PLAYER_1].HP[gt] < 2.0) {
            reason = "closed";
            break;
        }
        if (stop_ms >= 0 && ms >= stop_ms) {
            reason = "stopped";
            break;
        }
        SetManualTimer(&g->timer1, ms);
        while (object_cursor < g->gameplay.bmsobj.count &&
               g->gameplay.bmsobj.notes[object_cursor].realTiming < ms) {
            const auto& object = g->gameplay.bmsobj.notes[object_cursor++];
            if (object.op >= 30 && object.op < 50) g->gameplay.bmsobj_note[object.op - 30].noteVal = object.val;
        }
        const size_t start = cursor;
        while (cursor < edges.size() && edges[cursor].ms <= ms) ++cursor;
        const int before = g->gameplay.replay.count;
        // Scene04_Play does not poll the 2P lanes during a G-BATTLE.
        for (int lane = 0; lane < (ghostbattle ? 10 : 20); ++lane) {
            bool any = false;
            for (size_t i = start; i < cursor; ++i) {
                if (edges[i].lane != lane) continue;
                any = true;
                held[lane] = edges[i].press != 0;
                const int count = g->gameplay.replay.count;
                ProcNoteOnTiming(g.get(), lane, held[lane] ? 1 : 3, ms, 0);
                for (int r = count; r < g->gameplay.replay.count; ++r) {
                    const auto& d = g->gameplay.replay.data[r];
                    if (d.op == 210 || d.op == 211) std::printf("J,%d,%d,%d\n", ms, lane, d.value);
                    else if (d.op == 214 || d.op == 215) std::printf("M,%d,%d,%d\n", ms, lane, d.value);
                }
            }
            if (!any) {
                const int count = g->gameplay.replay.count;
                ProcNoteOnTiming(g.get(), lane, held[lane] ? 2 : 0, ms, 0);
                for (int r = count; r < g->gameplay.replay.count; ++r) {
                    const auto& d = g->gameplay.replay.data[r];
                    if (d.op == 210 || d.op == 211) std::printf("J,%d,%d,%d\n", ms, lane, d.value);
                    else if (d.op == 214 || d.op == 215) std::printf("M,%d,%d,%d\n", ms, lane, d.value);
                }
            }
        }
        if (g->gameplay.replay.count != before) {
            print_state(*g, ms);
            ++emitted;
        }
        if (columns) {
            static unsigned last[20][2];
            for (int lane = 0; lane < 20; ++lane) {
                const auto& c = g->gameplay.player[PLAYER_1].extendedColumnStats[lane];
                const unsigned sum[2] = {c.epg + c.lpg + c.egr + c.lgr + c.egd + c.lgd + c.ebd + c.lbd + c.epr + c.lpr,
                                         c.fast + c.slow};
                if (sum[0] == last[lane][0] && sum[1] == last[lane][1]) continue;
                last[lane][0] = sum[0];
                last[lane][1] = sum[1];
                print_stats_line(ms, lane, c);
            }
        }
        // Scene04_Play logs the graphs after the lane polls of each loop.
        LogGraphPlayData(&g->gameplay.statgraph[PLAYER_1], &g->gameplay.player[PLAYER_1], ms,
                         static_cast<int>(g->gameplay.song_runtime));
    }
    std::printf("E,%d,%s\n", ms, reason);
    print_submission(*g, lr2ir != 0);
    return 0;
}
