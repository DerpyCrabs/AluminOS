# Genuine ARM browser startup

Spark3 KVM run.mzQDKysK, invocation run-1793090036875418439-2518266,
guest aarch64-browser-1793090061037500301-2518266. Focused command:
`scripts/remote.sh run --target aarch64 --case browser`. Exit0.

Production genuine inputs-04, ARM stat fix, native TLS/HTTP nonce-bound fixture.
Full raster baseline passes and parent visually inspected display.png. QMP
RESUME to clean quit12.677423seconds. No physical input in this startup gate.
This proves initial real native rendering, not Google/search/Speedometer.
Subsequent ARM open flag corrections are not part of this run snapshot.

Failed earlier attempts remain separately in target/remote-evidence:
run.YsPj6nXt final link, run.nnlf2dFt stack guard, run.fy02ZwNN diagnostic
stack guard. The diagnostic caller identified Core::System::stat overwriting
the128-byte ARM caller destination with the144-byte x86 layout. Neither TLS
nor stack protection was disabled. Full immutable source/build/archive/server
evidence remains in the remote run and local target/remote-evidence.
