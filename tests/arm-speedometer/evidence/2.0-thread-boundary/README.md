# Failed native threading boundary run

run.7nbr7Tub / run-1793105493052891902-1210080 /
aarch64-browser-speedometer-1793105523805454741-1210080.
Inputs13 slabreactivation correction with12diagnostics. Same2GiB RAM,
MAP4096/TABLE2048/EXTENT8704, official Speedometer2.0 defaults, physicalStartTest.

Guest passes previous144/480 failure and reaches185/480 (Inferno-TodoMVC),
then generic boundary=native-threads. No mapping failure: lastlive2347mappings,
138559pages (~541MiB),34304cumulativemaps,tables480,noforgottenholes.
GC499/live14259680bytes/cache7935blocks. At32768 backingcreationevents,
slabs1978/518520832bytes, far below previousrun growth. No completedscore.

Source has64 lifetimeTLS quarantine records, never reused beforecomponent-wide
quiescence. This is a candidate cause, not yet confirmed by this genericfatal.
Next image retains quarantine, adds preciseallocationstage/registrycounts and
Google-only256recordcapacity. Actual65thallocation must verify the hypothesis.
