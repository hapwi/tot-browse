function () {
    // Collect rendered table text below the fold, but not hidden content, forms,
    // frames, or tables nested inside layout tables. A heading preserves context
    // when a website separates the player-name and numeric columns into tables.
    const visible = node => node.getClientRects().length &&
        !node.closest("[hidden],[inert],[aria-hidden='true']") &&
        getComputedStyle(node).visibility === "visible";
    const clean = value => value.replace(/\s+/g, " ").trim().slice(0, 100);
    const heading = table => {
        for (let region = table, depth = 0; region && depth < 6; region = region.parentElement, depth++) {
            const candidate = region.querySelector(":scope > h1,:scope > h2,:scope > h3,:scope > h4,:scope > header");
            if (candidate && visible(candidate)) return clean(candidate.innerText);
        }
        return "";
    };
    const tables = [];
    let budget = 12000, truncated = false;
    for (const table of document.querySelectorAll("table,[role='table'],[role='grid']")) {
        if (!visible(table) || table.matches("[role='presentation']") || table.querySelector("table,[role='table']")) continue;
        if (tables.length === 20 || budget < 300) { truncated = true; break; }
        const rows = [];
        for (const row of table.querySelectorAll("tr,[role='row']")) {
            if (!visible(row) || row.closest("table,[role='table'],[role='grid']") !== table) continue;
            if (rows.length === 75 || budget < 160) { truncated = true; break; }
            const cells = Array.from(row.children).filter(cell =>
                cell.matches("td,th,[role='cell'],[role='gridcell'],[role='columnheader'],[role='rowheader']") && visible(cell))
                .slice(0, 24).map(cell => {
                    if (cell.querySelector("input,textarea,[contenteditable],iframe,object,embed")) return "[interactive]";
                    return clean(cell.innerText);
                });
            if (cells.some(Boolean)) {
                const row = cells.join(" | ");
                budget -= row.length + 6;
                if (budget < 0) { truncated = true; break; }
                rows.push(row);
            }
        }
        if (rows.length > 1) {
            const label = clean(table.caption?.innerText ?? table.getAttribute("aria-label") ?? "") || heading(table);
            budget -= label.length + 32;
            tables.push({label, rows});
        }
    }
    return {tables, truncated};
}
