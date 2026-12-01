// Record the upstream result after its own summary becomes visible.
(() => {
    const client = window.benchmarkClient;
    const summary = document.getElementById("summarized-results");
    const start = document.querySelector('button[onclick="startTest()"]');
    if (!client || !summary || !start) return;
    const text = id => document.getElementById(id).textContent;
    const observer = new MutationObserver(() => {
        if (!summary.classList.contains("selected") || !text("result-number")) return;
        observer.disconnect();
        const result = {
            version: "2.0", title: document.title, url: location.href, readyState: document.readyState,
            summaryClass: summary.className, resultNumber: text("result-number"),
            confidence: text("confidence-number"), resultsWithStatistics: text("results-with-statistics"),
            measuredValues: client._measuredValuesList,
            observations: { query: location.search, viewportWidth: innerWidth, viewportHeight: innerHeight,
                devicePixelRatio, iterationCount: client.iterationCount, stepCount: client.stepCount,
                finishedTestCount: client._finishedTestCount, suitesCount: client.suitesCount,
                displayUnit: client.displayUnit }
        };
        fetch("/qualification-result", { method: "POST", body: JSON.stringify(result) });
    });
    observer.observe(summary, { attributes: true, childList: true, subtree: true });
    start.focus();
    if (document.activeElement === start) fetch("/qualification-ready");
})();
