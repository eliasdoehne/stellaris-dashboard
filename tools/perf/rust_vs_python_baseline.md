# Independent Serving-Layer Baseline: Python (`master`) vs. Rust (`rust_server/`)

- **Platform:** Windows-11-10.0.26300-SP0
- **Output DB dir:** `C:\Users\elias\PycharmProjects\stellaris-dashboard\output`
- **Startup / Ready time:** Python `3842 ms` vs. Rust `527 ms`
- **Base RSS:** Python `254.9 MB` vs. Rust `44.7 MB`
- **Peak RSS:** Python `970.8 MB` vs. Rust `142.3 MB`

## Benchmarked Databases

| Game | Saves | Systems | `country_data` | `budget_item` | Events |
|---|---:|---:|---:|---:|---:|
| `gundersenresearchsociety_509756073` | 1968 | 587 | 132871 | 2300599 | 38031 |
| `unitednationsofearth3_769114477` | 1440 | 788 | 123492 | 1755274 | 23651 |
| `oracularityofnoerm_-240218793` | 992 | 787 | 78704 | 1157420 | 17811 |
| `federatedtheianpreservers2_1811767534` | 174 | 799 | 15000 | 46548 | 4829 |

## Parity Checks

| Game | Check | Result | Detail |
|---|---|---|---|
| `(global)` | index game-card count | PASS | py=10 rs=10 |
| `(global)` | activity chip 204 steady-state | PASS | py_status=200 rs_status=204 |
| `gundersenresearchsociety_509756073` | overview KPI values | PASS | 12 KPIs matched exactly |
| `gundersenresearchsociety_509756073` | codex item count | PASS | py=63 rs=63 |
| `gundersenresearchsociety_509756073` | ledger notable years/rows | PASS | years py=18/rs=18 rows py=122/rs=122 |
| `gundersenresearchsociety_509756073` | galaxy geometry parity | PASS | sys db=587/py=587/rs=587 hl py=853/rs=853 rs_ridges=1788 rs_polys=587 |
| `gundersenresearchsociety_509756073` | graphs Budget plot count | PASS | py=11 rs=11 |
| `unitednationsofearth3_769114477` | overview KPI values | PASS | 12 KPIs matched exactly |
| `unitednationsofearth3_769114477` | codex item count | PASS | py=77 rs=77 |
| `unitednationsofearth3_769114477` | ledger notable years/rows | PASS | years py=25/rs=25 rows py=127/rs=127 |
| `unitednationsofearth3_769114477` | galaxy geometry parity | PASS | sys db=788/py=788/rs=788 hl py=1127/rs=1127 rs_ridges=2423 rs_polys=788 |
| `unitednationsofearth3_769114477` | graphs Budget plot count | PASS | py=13 rs=13 |
| `oracularityofnoerm_-240218793` | overview KPI values | PASS | 12 KPIs matched exactly |
| `oracularityofnoerm_-240218793` | codex item count | PASS | py=39 rs=39 |
| `oracularityofnoerm_-240218793` | ledger notable years/rows | PASS | years py=27/rs=27 rows py=124/rs=124 |
| `oracularityofnoerm_-240218793` | galaxy geometry parity | PASS | sys db=787/py=787/rs=787 hl py=1127/rs=1127 rs_ridges=2420 rs_polys=787 |
| `oracularityofnoerm_-240218793` | graphs Budget plot count | PASS | py=14 rs=14 |
| `federatedtheianpreservers2_1811767534` | overview KPI values | PASS | 12 KPIs matched exactly |
| `federatedtheianpreservers2_1811767534` | codex item count | PASS | py=20 rs=20 |
| `federatedtheianpreservers2_1811767534` | ledger notable years/rows | PASS | years py=5/rs=5 rows py=14/rs=14 |
| `federatedtheianpreservers2_1811767534` | galaxy geometry parity | PASS | sys db=799/py=799/rs=799 hl py=1161/rs=1161 rs_ridges=2456 rs_polys=799 |
| `federatedtheianpreservers2_1811767534` | graphs Budget plot count | PASS | py=8 rs=8 |

## Endpoint Latency & Transfer Size

| Game | Endpoint | Py cold (ms) | Rs cold (ms) | Speedup (cold) | Py p50 (ms) | Rs p50 (ms) | Speedup (p50) | Py wire (KB) | Rs wire (KB) | Py RSS (MB) | Rs RSS (MB) |
|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `(global)` | index / | 16.1 | 12.7 | 1.3x | 2.4 | 0.6 | 4.3x | 35.2 | 35.7 | 255.0 | 44.7 |
| `(global)` | activity chip (py 200 vs rs 204) | 1.4 | 0.7 | 1.9x | 0.5 | 0.1 | 3.8x | 0.4 | 0.0 | 255.0 | 44.7 |
| `gundersenresearchsociety_509756073` | overview (10y) | 88.0 | 34.8 | 2.5x | 22.4 | 2.8 | 8.1x | 84.5 | 80.9 | 255.4 | 49.0 |
| `gundersenresearchsociety_509756073` | overview (all) | 34.1 | 20.9 | 1.6x | 20.3 | 2.8 | 7.2x | 84.4 | 80.9 | 255.4 | 49.7 |
| `gundersenresearchsociety_509756073` | codex | 18.3 | 14.3 | 1.3x | 7.1 | 0.7 | 10.8x | 40.6 | 40.2 | 255.4 | 50.3 |
| `gundersenresearchsociety_509756073` | ledger notable | 258.8 | 81.9 | 3.2x | 142.3 | 60.2 | 2.4x | 113.4 | 109.9 | 257.5 | 57.0 |
| `gundersenresearchsociety_509756073` | ledger headlines | 128.4 | 72.0 | 1.8x | 105.1 | 58.0 | 1.8x | 106.2 | 102.5 | 257.5 | 56.8 |
| `gundersenresearchsociety_509756073` | ledger everything | 373.2 | 80.5 | 4.6x | 259.0 | 69.8 | 3.7x | 155.8 | 153.6 | 258.5 | 57.1 |
| `gundersenresearchsociety_509756073` | ledger oldest | 179.4 | 64.8 | 2.8x | 153.8 | 61.2 | 2.5x | 139.1 | 138.2 | 258.5 | 58.8 |
| `gundersenresearchsociety_509756073` | ledger focus=player | 154.7 | 26.8 | 5.8x | 116.0 | 9.4 | 12.3x | 115.7 | 106.8 | 258.6 | 58.8 |
| `gundersenresearchsociety_509756073` | ledger search 'Emp' | 365.3 | 82.0 | 4.5x | 1.9 | 0.6 | 3.4x | 2.4 | 2.5 | 258.6 | 61.8 |
| `gundersenresearchsociety_509756073` | preview country | 76.1 | 23.3 | 3.3x | 51.0 | 8.5 | 6.0x | 3.8 | 4.1 | 258.6 | 62.0 |
| `gundersenresearchsociety_509756073` | galaxy shell | 43.3 | 19.7 | 2.2x | 2.5 | 0.3 | 7.5x | 20.8 | 19.8 | 258.7 | 62.1 |
| `gundersenresearchsociety_509756073` | timeline shell | 24.7 | 2.3 | 10.8x | 3.1 | 0.4 | 7.8x | 28.0 | 21.3 | 258.7 | 62.1 |
| `gundersenresearchsociety_509756073` | galaxy payload (py geom vs rs map.json.gz) | 148.3 | 29.3 | 5.1x | 9.1 | 0.3 | 33.8x | 243.9 | 42.1 | 259.2 | 62.3 |
| `gundersenresearchsociety_509756073` | galaxy slider step (py /data vs rs client-side) | 35.3 | 0.0 | - | 27.1 | 0.0 | - | 110.3 | 0.0 | 259.3 | 62.3 |
| `gundersenresearchsociety_509756073` | graphs tab=Budget | 7362.5 | 25.4 | 290.1x | 143.4 | 0.2 | 682.8x | 660.3 | 23.7 | 584.0 | 64.4 |
| `gundersenresearchsociety_509756073` | graphs tab=Economy | 810.6 | 111.0 | 7.3x | 796.4 | 0.3 | 2654.5x | 4387.6 | 370.9 | 609.5 | 74.0 |
| `gundersenresearchsociety_509756073` | graphs tab=Demographics | 91.0 | 38.4 | 2.4x | 74.9 | 0.2 | 340.5x | 320.2 | 9.4 | 608.7 | 74.0 |
| `gundersenresearchsociety_509756073` | graphs tab=Pops | 265.1 | 36.9 | 7.2x | 252.5 | 0.2 | 1052.2x | 1076.7 | 74.9 | 614.2 | 74.1 |
| `gundersenresearchsociety_509756073` | graphs tab=Planets | 136.0 | 64.7 | 2.1x | 124.6 | 0.2 | 541.8x | 548.0 | 15.2 | 616.6 | 74.1 |
| `gundersenresearchsociety_509756073` | graphs tab=Science | 219.3 | 56.0 | 3.9x | 195.9 | 0.2 | 851.7x | 1026.0 | 61.3 | 622.5 | 74.6 |
| `gundersenresearchsociety_509756073` | graphs tab=Military | 234.1 | 52.2 | 4.5x | 216.3 | 0.2 | 983.0x | 1332.1 | 38.4 | 629.0 | 74.6 |
| `gundersenresearchsociety_509756073` | graphs tab=Victory | 310.7 | 64.1 | 4.8x | 286.1 | 0.2 | 1300.3x | 1515.8 | 120.9 | 638.5 | 75.7 |
| `gundersenresearchsociety_509756073` | graphs tab=Markets | 92.1 | 13.8 | 6.7x | 90.6 | 0.3 | 301.9x | 283.1 | 9.5 | 644.0 | 75.8 |
| `unitednationsofearth3_769114477` | overview (10y) | 58.4 | 30.0 | 1.9x | 29.6 | 3.0 | 9.8x | 86.0 | 82.7 | 645.4 | 81.4 |
| `unitednationsofearth3_769114477` | overview (all) | 43.9 | 22.1 | 2.0x | 31.1 | 3.5 | 9.0x | 86.1 | 82.9 | 645.4 | 82.1 |
| `unitednationsofearth3_769114477` | codex | 21.0 | 15.5 | 1.4x | 5.2 | 0.7 | 7.8x | 45.0 | 44.8 | 645.4 | 82.1 |
| `unitednationsofearth3_769114477` | ledger notable | 197.7 | 61.1 | 3.2x | 114.6 | 38.4 | 3.0x | 121.8 | 120.9 | 646.5 | 86.6 |
| `unitednationsofearth3_769114477` | ledger headlines | 97.9 | 62.9 | 1.6x | 79.0 | 36.4 | 2.2x | 115.0 | 114.2 | 646.6 | 86.6 |
| `unitednationsofearth3_769114477` | ledger everything | 310.4 | 61.1 | 5.1x | 238.4 | 45.1 | 5.3x | 243.2 | 240.2 | 587.5 | 88.8 |
| `unitednationsofearth3_769114477` | ledger oldest | 146.6 | 51.4 | 2.9x | 117.0 | 38.2 | 3.1x | 134.9 | 133.3 | 588.1 | 88.1 |
| `unitednationsofearth3_769114477` | ledger focus=player | 162.2 | 23.6 | 6.9x | 118.8 | 7.9 | 15.1x | 169.9 | 156.0 | 588.5 | 88.1 |
| `unitednationsofearth3_769114477` | ledger search 'Emp' | 390.2 | 74.2 | 5.3x | 2.0 | 0.6 | 3.3x | 1.9 | 2.0 | 588.5 | 91.6 |
| `unitednationsofearth3_769114477` | preview country | 82.0 | 24.8 | 3.3x | 57.9 | 7.7 | 7.5x | 4.3 | 4.5 | 588.7 | 92.0 |
| `unitednationsofearth3_769114477` | galaxy shell | 25.2 | 16.6 | 1.5x | 2.5 | 0.4 | 6.8x | 20.7 | 19.7 | 588.7 | 92.0 |
| `unitednationsofearth3_769114477` | timeline shell | 19.9 | 18.5 | 1.1x | 2.9 | 0.4 | 7.3x | 27.9 | 21.2 | 588.7 | 92.0 |
| `unitednationsofearth3_769114477` | galaxy payload (py geom vs rs map.json.gz) | 180.4 | 15.4 | 11.7x | 12.0 | 0.3 | 41.3x | 326.6 | 52.9 | 589.1 | 92.0 |
| `unitednationsofearth3_769114477` | galaxy slider step (py /data vs rs client-side) | 45.9 | 0.0 | - | 51.6 | 0.0 | - | 123.2 | 0.0 | 530.7 | 92.0 |
| `unitednationsofearth3_769114477` | graphs tab=Budget | 6898.7 | 70.5 | 97.9x | 482.3 | 0.2 | 2097.1x | 3221.6 | 108.9 | 823.2 | 99.8 |
| `unitednationsofearth3_769114477` | graphs tab=Economy | 1108.5 | 117.0 | 9.5x | 1106.8 | 0.3 | 3162.2x | 6427.7 | 387.3 | 858.8 | 103.4 |
| `unitednationsofearth3_769114477` | graphs tab=Demographics | 292.6 | 97.0 | 3.0x | 271.4 | 0.2 | 1356.8x | 1807.7 | 44.9 | 858.9 | 103.5 |
| `unitednationsofearth3_769114477` | graphs tab=Pops | 1032.1 | 104.8 | 9.8x | 1010.7 | 0.5 | 2021.4x | 5987.2 | 439.1 | 878.2 | 106.2 |
| `unitednationsofearth3_769114477` | graphs tab=Planets | 370.3 | 74.7 | 5.0x | 349.5 | 0.3 | 1294.6x | 1985.7 | 102.4 | 881.6 | 106.3 |
| `unitednationsofearth3_769114477` | graphs tab=Science | 294.6 | 74.5 | 4.0x | 277.1 | 0.2 | 1154.6x | 1582.3 | 64.4 | 889.9 | 106.3 |
| `unitednationsofearth3_769114477` | graphs tab=Military | 312.6 | 51.7 | 6.0x | 290.9 | 0.2 | 1454.2x | 1673.3 | 28.0 | 908.1 | 106.3 |
| `unitednationsofearth3_769114477` | graphs tab=Victory | 414.2 | 84.8 | 4.9x | 400.3 | 0.3 | 1429.5x | 2253.9 | 128.8 | 935.0 | 107.7 |
| `unitednationsofearth3_769114477` | graphs tab=Markets | 207.0 | 29.5 | 7.0x | 185.5 | 0.2 | 927.4x | 890.4 | 31.3 | 951.9 | 107.7 |
| `oracularityofnoerm_-240218793` | overview (10y) | 39.9 | 10.5 | 3.8x | 23.9 | 2.6 | 9.1x | 82.4 | 78.7 | 952.0 | 110.8 |
| `oracularityofnoerm_-240218793` | overview (all) | 37.4 | 19.6 | 1.9x | 22.7 | 2.4 | 9.3x | 67.6 | 65.3 | 952.0 | 111.1 |
| `oracularityofnoerm_-240218793` | codex | 24.0 | 17.7 | 1.4x | 4.3 | 0.6 | 7.2x | 31.6 | 31.6 | 952.0 | 111.1 |
| `oracularityofnoerm_-240218793` | ledger notable | 130.7 | 50.0 | 2.6x | 87.4 | 29.8 | 2.9x | 117.8 | 117.1 | 952.3 | 114.4 |
| `oracularityofnoerm_-240218793` | ledger headlines | 83.1 | 45.8 | 1.8x | 67.8 | 28.5 | 2.4x | 109.5 | 108.7 | 952.3 | 114.4 |
| `oracularityofnoerm_-240218793` | ledger everything | 198.7 | 49.8 | 4.0x | 148.3 | 33.9 | 4.4x | 127.3 | 125.6 | 953.5 | 115.5 |
| `oracularityofnoerm_-240218793` | ledger oldest | 125.5 | 43.8 | 2.9x | 103.7 | 30.0 | 3.5x | 126.0 | 124.0 | 953.5 | 115.6 |
| `oracularityofnoerm_-240218793` | ledger focus=player | 127.3 | 24.4 | 5.2x | 90.4 | 6.4 | 14.1x | 127.5 | 116.6 | 953.5 | 115.6 |
| `oracularityofnoerm_-240218793` | ledger search 'Emp' | 316.3 | 85.0 | 3.7x | 2.1 | 0.7 | 2.9x | 3.2 | 3.3 | 959.1 | 118.8 |
| `oracularityofnoerm_-240218793` | preview country | 61.6 | 19.5 | 3.2x | 41.5 | 6.0 | 6.9x | 3.6 | 3.8 | 959.1 | 119.1 |
| `oracularityofnoerm_-240218793` | galaxy shell | 26.8 | 16.2 | 1.7x | 2.6 | 0.4 | 6.9x | 20.6 | 19.6 | 959.2 | 119.1 |
| `oracularityofnoerm_-240218793` | timeline shell | 4.2 | 16.3 | 0.3x | 3.1 | 0.3 | 9.6x | 27.8 | 21.1 | 959.2 | 119.1 |
| `oracularityofnoerm_-240218793` | galaxy payload (py geom vs rs map.json.gz) | 178.3 | 28.3 | 6.3x | 12.0 | 0.3 | 34.4x | 326.0 | 51.2 | 960.9 | 119.1 |
| `oracularityofnoerm_-240218793` | galaxy slider step (py /data vs rs client-side) | 44.4 | 0.0 | - | 24.9 | 0.0 | - | 79.6 | 0.0 | 961.2 | 119.1 |
| `oracularityofnoerm_-240218793` | graphs tab=Budget | 6024.1 | 68.3 | 88.2x | 493.3 | 0.2 | 2055.5x | 3184.4 | 112.7 | 913.0 | 128.6 |
| `oracularityofnoerm_-240218793` | graphs tab=Economy | 566.1 | 106.3 | 5.3x | 545.9 | 0.3 | 1949.7x | 3137.5 | 314.1 | 925.6 | 131.7 |
| `oracularityofnoerm_-240218793` | graphs tab=Demographics | 202.0 | 83.1 | 2.4x | 185.7 | 0.2 | 844.0x | 1151.1 | 36.2 | 926.4 | 131.7 |
| `oracularityofnoerm_-240218793` | graphs tab=Pops | 686.5 | 90.8 | 7.6x | 673.4 | 0.3 | 2040.5x | 3792.3 | 295.0 | 939.6 | 132.9 |
| `oracularityofnoerm_-240218793` | graphs tab=Planets | 211.4 | 73.4 | 2.9x | 196.5 | 0.2 | 935.7x | 1038.5 | 91.7 | 940.8 | 132.9 |
| `oracularityofnoerm_-240218793` | graphs tab=Science | 162.1 | 61.8 | 2.6x | 137.9 | 0.2 | 656.9x | 778.2 | 54.2 | 947.7 | 132.9 |
| `oracularityofnoerm_-240218793` | graphs tab=Military | 171.1 | 63.7 | 2.7x | 156.0 | 0.2 | 678.1x | 928.7 | 34.4 | 952.6 | 132.9 |
| `oracularityofnoerm_-240218793` | graphs tab=Victory | 215.4 | 70.3 | 3.1x | 193.0 | 0.2 | 839.3x | 1073.8 | 102.6 | 957.7 | 132.1 |
| `oracularityofnoerm_-240218793` | graphs tab=Markets | 200.5 | 28.2 | 7.1x | 185.1 | 0.2 | 881.5x | 874.0 | 51.8 | 968.2 | 132.1 |
| `federatedtheianpreservers2_1811767534` | overview (10y) | 37.6 | 19.2 | 2.0x | 10.3 | 1.8 | 5.8x | 81.6 | 78.2 | 968.4 | 132.1 |
| `federatedtheianpreservers2_1811767534` | overview (all) | 26.0 | 12.8 | 2.0x | 10.1 | 1.9 | 5.2x | 78.2 | 75.1 | 968.4 | 132.1 |
| `federatedtheianpreservers2_1811767534` | codex | 18.8 | 12.9 | 1.5x | 3.4 | 0.5 | 7.3x | 25.1 | 25.4 | 968.4 | 132.1 |
| `federatedtheianpreservers2_1811767534` | ledger notable | 66.0 | 27.0 | 2.4x | 24.5 | 7.4 | 3.3x | 35.8 | 35.6 | 968.5 | 132.9 |
| `federatedtheianpreservers2_1811767534` | ledger headlines | 39.1 | 10.4 | 3.7x | 18.1 | 7.3 | 2.5x | 28.5 | 28.8 | 968.5 | 132.9 |
| `federatedtheianpreservers2_1811767534` | ledger everything | 114.0 | 21.9 | 5.2x | 84.7 | 9.0 | 9.4x | 106.7 | 107.0 | 968.6 | 132.9 |
| `federatedtheianpreservers2_1811767534` | ledger oldest | 59.6 | 27.0 | 2.2x | 24.3 | 7.6 | 3.2x | 36.2 | 35.9 | 968.6 | 132.9 |
| `federatedtheianpreservers2_1811767534` | ledger focus=player | 50.0 | 18.6 | 2.7x | 19.7 | 1.7 | 11.6x | 32.5 | 31.7 | 968.9 | 132.9 |
| `federatedtheianpreservers2_1811767534` | ledger search 'Emp' | 249.2 | 73.4 | 3.4x | 2.0 | 0.5 | 4.0x | 1.9 | 1.9 | 969.4 | 138.0 |
| `federatedtheianpreservers2_1811767534` | preview country | 35.2 | 17.9 | 2.0x | 14.1 | 1.5 | 9.3x | 5.3 | 5.1 | 969.4 | 138.0 |
| `federatedtheianpreservers2_1811767534` | galaxy shell | 26.8 | 17.6 | 1.5x | 2.4 | 0.3 | 7.8x | 20.8 | 19.8 | 969.4 | 138.0 |
| `federatedtheianpreservers2_1811767534` | timeline shell | 20.1 | 17.4 | 1.2x | 3.1 | 0.3 | 9.0x | 28.1 | 21.4 | 969.4 | 138.0 |
| `federatedtheianpreservers2_1811767534` | galaxy payload (py geom vs rs map.json.gz) | 175.7 | 26.6 | 6.6x | 12.1 | 0.2 | 57.5x | 332.7 | 49.2 | 970.6 | 138.0 |
| `federatedtheianpreservers2_1811767534` | galaxy slider step (py /data vs rs client-side) | 36.2 | 0.0 | - | 17.9 | 0.0 | - | 44.2 | 0.0 | 970.8 | 138.0 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Budget | 1682.4 | 28.9 | 58.1x | 104.7 | 0.2 | 523.4x | 501.1 | 19.6 | 921.1 | 138.7 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Economy | 157.7 | 40.7 | 3.9x | 143.3 | 0.2 | 573.2x | 829.4 | 72.0 | 925.0 | 141.0 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Demographics | 81.3 | 31.7 | 2.6x | 60.3 | 0.2 | 273.9x | 236.7 | 7.0 | 925.6 | 142.3 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Pops | 183.2 | 31.4 | 5.8x | 168.5 | 0.2 | 802.4x | 687.4 | 69.6 | 927.7 | 142.3 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Planets | 95.2 | 36.9 | 2.6x | 81.0 | 0.2 | 405.0x | 319.9 | 18.3 | 928.7 | 142.3 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Science | 62.4 | 19.4 | 3.2x | 44.9 | 0.4 | 121.2x | 220.3 | 12.4 | 928.9 | 142.3 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Military | 59.7 | 32.9 | 1.8x | 38.5 | 0.3 | 142.4x | 198.9 | 4.9 | 929.3 | 141.7 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Victory | 68.6 | 37.7 | 1.8x | 56.0 | 0.2 | 254.5x | 298.5 | 25.0 | 929.3 | 140.0 |
| `federatedtheianpreservers2_1811767534` | graphs tab=Markets | 65.2 | 17.3 | 3.8x | 38.2 | 0.2 | 181.8x | 130.0 | 1.4 | 929.9 | 140.0 |
