Same osmidiag02 artifact as failed02; only OS mapping admission changed.
Native smoke passes32MiB segments/128MiBcontent and exactrelease,4096content
pairs,6maps/5unmaps/8192retainedbytes/1creatorcleanup. No publicmalloc override.
Host smaps captures an unrelated measurementconfound: Linux QEMU8GiBresident
RAM is almostall THP; fresh native QEMUresident~1GiB ismostly4KiB. This doesnot
prove the allocationcostgap is allstage2translation. No VMtuning or OSspeedup
claim follows. No Google search was performed in this smoke run.
