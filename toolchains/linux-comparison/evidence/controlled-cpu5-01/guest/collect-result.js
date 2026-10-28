return (() => {
            const summary = document.getElementById('summarized-results');
            const result = document.getElementById('result-number')?.textContent;
            const client = globalThis.benchmarkClient;
            const measured = client?._measuredValuesList;
            if (!summary?.classList.contains('selected') || !result ||
                !/^(?:\d+(?:\.\d*)?|\.\d+)(?:e[+-]?\d+)?$/i.test(result) || !Number.isFinite(Number(result)) ||
                !Array.isArray(measured) || measured.length !== 10 ||
                client.iterationCount !== 10 || client.suitesCount !== 16 ||
                client.stepCount !== 480 || client._finishedTestCount !== 480 ||
                client.displayUnit !== 'runs/min' ||
                !measured.every(value => Number.isFinite(value.score) && value.score > 0 &&
                    Number.isFinite(value.total) && value.total > 0 && value.tests))
                return undefined;
            return JSON.stringify({version:'2.0',title:document.title,url:location.href,
                readyState:document.readyState,summaryClass:summary.className,
                resultNumber:result,measuredValues:measured,
                confidence:document.getElementById('confidence-number')?.textContent,
                resultsWithStatistics:document.getElementById('results-with-statistics')?.textContent,
                observations:{query:location.search,viewportWidth:innerWidth,
                    viewportHeight:innerHeight,devicePixelRatio:devicePixelRatio,
                    iterationCount:client.iterationCount,stepCount:client.stepCount,
                    finishedTestCount:client._finishedTestCount,suitesCount:client.suitesCount,
                    displayUnit:client.displayUnit}});
        })();
