# bug-1105: two wall-clock canvas tests fail under the full suite's load and pass alone

Last updated: 2026-10-18
Effort: small (<1h)
Severity: LOW
Class: Test (flaky under load)

Status: Open
Regression Test: the two tests themselves, under `scripts/test-full.sh`

Found by the bug-staging-24 coordinator: the full tier on main `7bb985ed8`
(`~/.cache/mfb-full-suite/runs/7bb985ed8eae.result`, exit 101, 355 binaries reached) failed
two tests; the full tier on the previous main `0dc51751f` passed both.

| test | assertion |
|---|---|
| `rt_canvas_autopaint::the_project_option_sets_how_long_a_flash_lasts` | `left: ["1", "3"]`, `right: ["1"]` (the paint held for `canvasAutoPaintMS` 10000 had moved on by the end of a 1500 ms sleep) |
| `rt_canvas_pointer::the_graphics_thread_reads_each_scripted_pointer_state` | `left: ["10,20,0,1", "0,0,0,0", "0,0,0,0"]`, `right: ["10,20,0,1", "30,40,1,1", "0,0,0,0"]` (one scripted pointer state was never read) |

Both decide on wall-clock time. The run was at load average about 55 (the full suite
beside a coordinator gate and agent builds); bs24-agent-a saw the autopaint test fail once
under a load of 30 to 60 and pass alone.

**Not reproduced alone:** each test run by name 5 times on `0dc51751f` and 5 times on
bug-staging-24 (which holds the canvas changes of `7bb985ed8`), load average 17 to 69:
10 of 10 passes on each (`/tmp/bs24-flake.sh`). So no change of that batch is shown to
cause it; what is left is the tests' timing margin under the suite's parallel binaries.

**The single correct behavior a fix produces:** both tests pass in every full-tier run
(they decide on the program's own frame/state sequence, not on how long a sleep lasted),
or they wait on an event rather than a duration.

## 2026-10-18: a third test, the same way (full tier on main `079395542`)

`~/.cache/mfb-full-suite/runs/07939554299f.result` (exit 101, 357 binaries) failed one test,
`rt_compress_throughput::crc32_and_inflate_run_within_their_bounds_of_a_native_copy`:
"crc took 22.22x the reference copy (bound 18.5); runs [1198000, 1146000, 1484000,
1537000, 1400000] ns, reference runs [119000, 63000, 63000, 80000, 62000] ns". The
reference copy itself varied 1.9x inside that one run. No change on main between the last
green full tier and this one touches `compress`. Run by name on that commit for 10 min at
load average 31 to 37: 3 of 3 passes (each run builds its programs, about 200 s). The two
canvas tests above passed in this run. The class is the same: a wall-clock bound that the
full suite's parallel binaries can push over; the fix for all three is the same kind (a
bound that does not depend on contention, or a test that runs alone).

## 2026-10-18: a fourth (full tier on main `c60f81037`)

`rt_field_map_fifo_removal_flat::removing_the_oldest_key_of_a_field_is_flat_in_the_window_size`
failed: "state-map: W=500: 19.13 ms; W=4000: 102.89 ms; x5.4" against "flat is <= x3". Batch
`c60f81037` (1098, 1099, 832, 846, 847) touches no map removal. Run on that commit for 10 min
at load 25 to 29: 4 of 4 passes. Same class as the three above.

Also (full-suite record of main c6286e619, 2026-11-01, load 35-72): `rt_map_fifo_removal_flat::removing_the_oldest_key_is_flat_in_the_window_size`
("map: W=500: 0.71 ms; W=4000: 2.22 ms; x3.1", bound x3) - the map twin of the listed field-map test.

Also (full-suite record of main 796b01e13, 2026-11-01): `rt_compress_bounds::decode_time_is_linear_in_output_size`,
"decoding 4n took 11.45x as long as n (limit 4.4)", with the 4n runs spread 27-150 ms (noise, load 25-45).
