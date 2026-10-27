# Narrow initial cwd correction (2026-10-27)

The original capabilities-frozen-0068 archive remains unchanged. No VM code is
included. configure_browser now stages the owned cwd canonical file_path and
search permission before publishing cwd/config. The existing actual-export test
starts at /res/fonts/.. and requires /res before its existing Chdir coverage.
Spark3 red failed on the original spelling; green passed (one test, 12 filtered).
No broad rerun, new x86 claim, local build/test or guest run.

Before browser configuration or successful Chdir, GetCwd retains Config.cwd's
startup spelling; callers needing canonical capability-backed cwd must configure
browser first. This delta does not change the accepted small Cxx activation API.

## Recovered provenance

provenance/acpi_host.rs.txt was copied read-only from the retained Spark3 fixture
/home/crab/Projects/AluminOS-runs/personality-backend-0060/source/kernel/src/acpi_host.rs.
SHA256 3cd9b28a2762153e34b5142e5267dd2b4becde40836f35293fd421ccbbc244d3
matches frozen evidence/tested.sha256 exactly. It is historical source, not a
replacement for current Host and not evidence for the later VM bridge.

ADR0068's 10507b22d720f40d466bb66ea8ba1756dd06d0c5bf1be3c2424f117375e0790f
is explicitly recorded as backend_sha256 in frozen evidence/resource-api.txt.
It was not an undefined.txt hash. ADR wording now makes that distinction explicit.
The retained Spark3 undefined.txt equals the current closure hash
 ea11659df40e15ea54e5f4b29a54fd0ba31c0081c229beb9fadffed8025f7250.
The original frozen eight-pending record remains the original closure evidence;
no new source identity is retroactively claimed for that earlier command.
