#!/usr/bin/env python3
"""Split the emulation thread's CPU time from two runs of one game.

Measurement only; this branch is not for merge.

    split.py DIRECTORY KEY [KEY ...]

Reads DIRECTORY/KEY.timed.err and DIRECTORY/KEY.untimed.err: the stderr of a
run with the timers on and of one with PINCH64_NO_PROFILE=1, both with
PINCH64_FIELD_CPU=1. Counts from field 300 to the last field.

Shares are of the untimed run's emulation-thread CPU time. Regions inside the
machine loop are timed with the time stamp counter, so they hold any time the
thread was off the CPU there. The loop's own off-CPU time is printed: if it
is more than a few percent of the loop, do not read those shares as CPU time.
"""

import ast
import re
import sys

FIRST = 300


def load(path):
    fields, slots, final = [], [], None
    with open(path, errors="replace") as lines:
        for line in lines:
            if line.startswith("fieldcpu "):
                fields.append([int(word) for word in line.split()[1:]])
            elif line.startswith("fieldprofile "):
                slots.append(ast.literal_eval(line.split(" ", 2)[2]))
            elif line.startswith("profile ticks"):
                final = line
    if len(fields) <= FIRST + 1 or len(slots) != len(fields) or final is None:
        raise SystemExit(f"{path}: needs more than {FIRST + 1} fields and the final profile line")
    rate = re.search(r"ticks (\d+) over ns (\d+)", final)
    last = len(fields) - 1
    return {
        "thread": fields[last][0] - fields[FIRST][0],
        "wall": fields[last][1] - fields[FIRST][1],
        "others": fields[last][4] - fields[FIRST][4],
        "slots": [slots[last][at] - slots[FIRST][at] for at in range(len(slots[last]))],
        "ticks_per_ns": int(rate.group(1)) / int(rate.group(2)),
        "fields": last - FIRST,
    }


def split(directory, key):
    timed = load(f"{directory}/{key}.timed.err")
    plain = load(f"{directory}/{key}.untimed.err")
    slot = timed["slots"]

    def ns(at):
        return slot[at] / timed["ticks_per_ns"]

    bursts, steps, rsp_runs, syncs = slot[6], slot[7], slot[16], slot[17]
    pairs = (bursts + steps) + bursts + steps + rsp_runs + 3 * syncs
    over = timed["thread"] - plain["thread"]
    each = max(over, 0) / pairs
    whole = plain["thread"]

    interpreter = ns(1)
    cpu_other = (ns(0) - ns(1) - each * bursts) + ns(3)
    engine = [ns(10), ns(11), ns(12)]
    outside = [ns(13) - ns(10), ns(14) - ns(11), ns(15) - ns(12)]
    total = sum(outside)
    outside = [part - each * rsp_runs * (part / total) for part in outside]
    intake = ns(18)
    loop_wall, loop_cpu = ns(5), slot[25]
    draw_cpu, publish_cpu, field_cpu = slot[19], slot[20], slot[21]
    draw_wall, publish_wall, field_wall = ns(22), ns(23), ns(24)
    bookkeeping = (ns(4) - ns(8) - ns(9)) + (ns(5) - ns(0) - ns(3) - ns(4)) + ns(9)
    host_rest = field_cpu - loop_cpu - draw_cpu - publish_cpu
    outside_fields = timed["thread"] - field_cpu
    graphics = engine[0] + outside[0] + draw_cpu + publish_cpu

    def share(part):
        return f"{100 * part / whole:5.1f}%"

    def per_field(part):
        return f"{part / timed['fields'] / 1e6:6.2f}"

    def plain_field(part):
        return f"{part / plain['fields'] / 1e6:6.2f}"

    off_loop = loop_wall - loop_cpu
    off_draw = draw_wall - draw_cpu
    off_publish = publish_wall - publish_cpu
    off_field = field_wall - field_cpu
    print(f"== {key}: {plain['fields']} fields untimed, {timed['fields']} timed")
    print(
        f"ms per field, untimed: thread {plain_field(plain['thread'])}"
        f"  other threads {plain_field(plain['others'])}  wall {plain_field(plain['wall'])}"
    )
    print(
        f"ms per field, timed:   thread {per_field(timed['thread'])}"
        f"  other threads {per_field(timed['others'])}  wall {per_field(timed['wall'])}"
        f"  (timers add {100 * over / plain['thread']:.1f}% to the thread, {each:.0f} ns a pair)"
    )
    print("share of the untimed thread's CPU time:")
    print(f"  CPU interpreter and compiled CPU code   {share(interpreter)}")
    print(f"  other CPU-side stepping                 {share(cpu_other)}")
    print(f"  RSP graphics tasks: engine              {share(engine[0])}")
    print(f"  RSP graphics tasks: outside the engine  {share(outside[0])}")
    print(f"    of which RDP command intake           {share(intake)} (all tasks)")
    print(f"  RSP audio tasks: engine                 {share(engine[1])}")
    print(f"  RSP audio tasks: outside the engine     {share(outside[1])}")
    print(f"  RSP other tasks                         {share(engine[2] + outside[2])}")
    print(f"  loop bookkeeping                        {share(bookkeeping)}")
    print(f"  host draw (CPU)                         {share(draw_cpu)}")
    print(f"  host publish (CPU)                      {share(publish_cpu)}")
    print(f"  rest of the field on the host (CPU)     {share(host_rest)}")
    print(f"  outside fields                          {share(outside_fields)}")
    parts = interpreter + cpu_other + sum(engine) + sum(outside) + bookkeeping
    parts += draw_cpu + publish_cpu + host_rest + outside_fields
    print(f"  sum of the rows above, without intake   {share(parts)}")
    print("  (over 100% by the timers' own cost that the correction does not remove)")
    print(f"  GRAPHICS PATH: RSP graphics, draw, publish  {share(graphics)}")
    print("ms per field the thread was off the CPU, timed run:")
    print(
        f"  machine loop {per_field(off_loop)} ({100 * off_loop / loop_wall:.1f}% of the loop)"
        f"  draw {per_field(off_draw)}  publish {per_field(off_publish)}"
        f"  rest of the field {per_field(off_field - off_loop - off_draw - off_publish)}"
        f"  whole field {per_field(off_field)}"
    )
    print(f"  loop runs {slot[26] / timed['fields']:.1f} a field")
    if len(slot) > 154:
        inside(slot, ns, per_field, timed["fields"])


PHASES = [
    "rotate the frame context",
    "take the commands",
    "sync: read the machine's RDRAM and compare",
    "sync: get RDRAM access from the renderer",
    "sync: write, release and hidden RDRAM",
    "enqueue the commands",
    "extend: flush, and run the machine to a joined draw",
    "publish: get RDRAM access from the renderer",
    "publish: read back and release",
    "publish: read hidden RDRAM",
    "publish: compare and build the writes",
    "publish: read TMEM",
    "publish: give the machine the result",
]
SITES = ["draw", "publish", "scan-out", "early hand-off"]


def inside(slot, ns, per_field, fields):
    """Print where each host step that calls the renderer spends its time."""
    print("inside the renderer calls, ms per field in the timed run, as CPU and off the CPU:")
    for site, name in enumerate(SITES):
        print(f"  {name}: {slot[150 + site] / fields:.1f} calls a field")
        cpu_sum = wall_sum = 0
        for at, label in enumerate(PHASES):
            base = 32 + 2 * (site * len(PHASES) + at)
            cpu, wall = slot[base], ns(base + 1)
            cpu_sum += cpu
            wall_sum += wall
            if cpu or wall:
                print(f"    {label:<52} {per_field(cpu)} {per_field(wall - cpu)}")
        print(f"    {'sum of the phases':<52} {per_field(cpu_sum)} {per_field(wall_sum - cpu_sum)}")
        if name == "scan-out":
            cpu, wall = slot[27], ns(28)
            print(f"    {'whole scan-out, with the phases above':<52} {per_field(cpu)} {per_field(wall - cpu)}")
    print(f"  early hand-offs that needed no memory sync: {slot[154] / fields:.1f} a field")


def main():
    if len(sys.argv) < 3:
        raise SystemExit(__doc__)
    for key in sys.argv[2:]:
        split(sys.argv[1], key)


if __name__ == "__main__":
    main()
