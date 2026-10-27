# Failed physical partition capacity run

run.ypGlVXYJ / run-1793103262585985255-800908 /
aarch64-browser-speedometer-1793103289278195615-800908.
Candidate10 corrected, genuine inputs11 with aligned native allocations,
unchanged official Speedometer2.0 default workload and2GiB RAM.

Aligned native write/read/unmap/reuse smoke passes. The final allocation requests
19pages and fails with Allocation(Capacity):4096 partition extents,224153 free
pages,206151 largest free run. Last mapping metric:27968 maps,3744 live,
214855 physical pages. This is metadata capacity, not physical OOM.
Both occupied leases and free fragments consume partition entries; matching
this limit to4096 mapping intentions does not accommodate fragmentation.
Final guest screenshot shows Flight-TodoMVC143/480. No completed benchmark or score. Full immutable provenance and guest logs are
retained in target/remote-evidence/spark-3/run.ypGlVXYJ and the remote checkout.
