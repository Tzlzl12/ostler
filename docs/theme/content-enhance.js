// Focused content enhancements following the 80/20 rule:
// 1. Clean chapter header banner with right-side SVG schematic
// 2. Dynamic compiler turning `A → B → C` text blocks into SVG blueprint flowcharts
// 3. SVG phase state-machine strip above the instance lifecycle table
// 4. Subtle dictionary-style lead term emphasis & at most 1 critical pitfall note per page

(() => {
    function detectChapterKey(rawHref, map) {
        const cleaned = (rawHref || "").split("#")[0].split("?")[0].replace(/^\.\.\//, "").replace(/^\.\//, "");
        for (const key of Object.keys(map)) {
            if (cleaned.endsWith(`${key}.html`) || cleaned === key) {
                return key;
            }
        }
        return null;
    }

    // 1. Clean Chapter Hero Banner
    function mountChapterHero(main) {
        const h1 = main.querySelector("h1");
        const figures = window.OstlerFigures;
        if (!h1 || !figures || main.querySelector(".chapter-hero")) return;

        const ctx = window.OstlerNavContext || {
            section: "章节",
            activeIndex: 0,
            totalCount: 14,
            activeHref: location.pathname,
        };

        const key = detectChapterKey(ctx.activeHref, figures.CHAPTER_HERO_SVGS);
        const spec = (key && figures.CHAPTER_HERO_SVGS[key]) || figures.generateProceduralHero(main, ctx.activeIndex);
        const num = String(ctx.activeIndex + 1).padStart(2, "0");
        const total = String(ctx.totalCount).padStart(2, "0");

        const hero = document.createElement("header");
        hero.className = "chapter-hero";

        const copy = document.createElement("div");
        copy.className = "chapter-hero-copy";

        const eyebrow = document.createElement("div");
        eyebrow.className = "chapter-eyebrow";
        eyebrow.innerHTML = `<span class="eyebrow-badge">${spec.id}</span><span class="eyebrow-sep">·</span><span class="eyebrow-section">${ctx.section}</span><span class="eyebrow-count">${num} / ${total}</span>`;

        const caption = document.createElement("div");
        caption.className = "chapter-caption";
        caption.textContent = spec.caption;

        h1.before(hero);
        copy.append(eyebrow, h1, caption);

        const art = document.createElement("div");
        art.className = "chapter-hero-art";
        art.setAttribute("aria-hidden", "true");
        art.innerHTML = spec.svg;

        hero.append(copy, art);
    }

    // 2. Dynamic `A → B` Text Codeblock -> SVG Flowchart Compiler
    function escapeXml(str) {
        return str
            .replace(/&/g, "&amp;")
            .replace(/</g, "&lt;")
            .replace(/>/g, "&gt;")
            .replace(/"/g, "&quot;");
    }

    function parseFlowSteps(rawText) {
        const lines = rawText
            .split(/\r?\n/)
            .map((l) => l.trim())
            .filter(Boolean);

        const steps = [];
        for (const line of lines) {
            const parts = line.split(/\s*(?:→|->)\s*/).filter(Boolean);
            for (const part of parts) {
                const match = part.match(/^(.+?)(?:[（(](.+?)[）)])?$/);
                const title = (match ? match[1] : part).trim();
                const note = match && match[2] ? match[2].trim() : "";
                steps.push({ title, note });
            }
        }
        return steps;
    }

    function buildDynamicFlowSvg(steps) {
        const groups = [];
        const prepSteps = [];
        let i = 0;
        while (i < steps.length) {
            const curr = steps[i];
            const next = steps[i + 1];
            if (
                next &&
                (curr.title.includes("入队") || curr.note.includes("入队")) &&
                /^drive\b/i.test(next.title)
            ) {
                groups.push({ type: "pair", enqueue: curr, drive: next });
                i += 2;
            } else if (groups.length === 0) {
                prepSteps.push(curr);
                i += 1;
            } else {
                groups.push({ type: "single", step: curr });
                i += 1;
            }
        }

        if (groups.some((g) => g.type === "pair")) {
            const hasPrep = prepSteps.length > 0;
            const svgW = 640;
            const pairY = hasPrep ? 102 : 14;
            const svgH = pairY + 122;

            let prepSvg = "";
            if (hasPrep) {
                const count = prepSteps.length;
                const gap = 22;
                const boxW = Math.floor((svgW - 48 - gap * (count - 1)) / count);
                const nodes = prepSteps
                    .map((s, idx) => {
                        const x = 24 + idx * (boxW + gap);
                        const arrow =
                            idx < count - 1
                                ? `<path d="M${x + boxW} 56H${x + boxW + gap - 4}" stroke="currentColor" stroke-width="1.25" marker-end="url(#ostler-arrow)"/>`
                                : "";
                        return `
                            <rect x="${x}" y="38" width="${boxW}" height="36" rx="4" fill="var(--bg)" stroke="currentColor" stroke-width="1.25"/>
                            <text x="${x + boxW / 2}" y="53" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="10.5" font-weight="600">${idx + 1}. ${escapeXml(s.title)}</text>
                            <text x="${x + boxW / 2}" y="66" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" opacity="0.65">${escapeXml(s.note || "静态准备")}</text>
                            ${arrow}
                        `;
                    })
                    .join("");

                prepSvg = `
                    <rect x="12" y="14" width="616" height="72" rx="6" fill="currentColor" fill-opacity="0.035" stroke="currentColor" stroke-opacity="0.24" stroke-dasharray="4 3"/>
                    <text x="24" y="30" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" font-weight="600" opacity="0.7">PHASE 1 · 静态准备与编译登记（不执行插件代码）</text>
                    ${nodes}
                `;
            }

            const gCount = groups.length;
            const gGap = 20;
            const cardW = Math.floor((svgW - 48 - gGap * (gCount - 1)) / gCount);
            const cardY = pairY + 28;

            const cardsSvg = groups
                .map((g, idx) => {
                    const x = 24 + idx * (cardW + gGap);
                    const arrow =
                        idx < gCount - 1
                            ? `<path d="M${x + cardW} ${cardY + 39}H${x + cardW + gGap - 4}" stroke="currentColor" stroke-width="1.25" marker-end="url(#ostler-arrow)"/>`
                            : "";
                    if (g.type === "pair") {
                        return `
                            <rect x="${x}" y="${cardY}" width="${cardW}" height="78" rx="5" fill="var(--bg)" stroke="currentColor" stroke-width="1.25"/>
                            <line x1="${x}" y1="${cardY + 38}" x2="${x + cardW}" y2="${cardY + 38}" stroke="currentColor" stroke-opacity="0.25"/>
                            <circle cx="${x + 14}" cy="${cardY + 19}" r="3" fill="currentColor" opacity="0.55"/>
                            <circle cx="${x + 14}" cy="${cardY + 58}" r="4" fill="currentColor"/>
                            <text x="${x + 25}" y="${cardY + 23}" fill="currentColor" font-family="var(--mono-font)" font-size="10.5" font-weight="600">${escapeXml(g.enqueue.title)}</text>
                            <text x="${x + cardW - 10}" y="${cardY + 23}" text-anchor="end" fill="currentColor" font-family="var(--mono-font)" font-size="9" opacity="0.65">${escapeXml(g.enqueue.note || "→ Operation")}</text>
                            <text x="${x + 25}" y="${cardY + 62}" fill="currentColor" font-family="var(--mono-font)" font-size="10.5" font-weight="700">${escapeXml(g.drive.title)}()</text>
                            <text x="${x + cardW - 10}" y="${cardY + 62}" text-anchor="end" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" opacity="0.85">${escapeXml(g.drive.note || "推进执行")}</text>
                            ${arrow}
                        `;
                    }
                    return `
                        <rect x="${x}" y="${cardY}" width="${cardW}" height="78" rx="5" fill="var(--bg)" stroke="currentColor" stroke-width="1.25"/>
                        <text x="${x + cardW / 2}" y="${cardY + 36}" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="11" font-weight="600">${escapeXml(g.step.title)}</text>
                        <text x="${x + cardW / 2}" y="${cardY + 54}" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" opacity="0.7">${escapeXml(g.step.note)}</text>
                        ${arrow}
                    `;
                })
                .join("");

            return `<div class="arch-diagram" role="img" aria-label="流程架构图">
                <div class="arch-diagram-bar">
                    <span class="arch-diagram-tag">LIFECYCLE // QUEUE &amp; DRIVE PIPELINE</span>
                    <span class="arch-diagram-note">入队回执与宿主驱动分离</span>
                </div>
                <svg class="arch-svg" viewBox="0 0 ${svgW} ${svgH}" fill="none" xmlns="http://www.w3.org/2000/svg">
                    <defs>
                        <marker id="ostler-arrow" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                            <path d="M 1 1.5 L 8 5 L 1 8.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
                        </marker>
                    </defs>
                    ${prepSvg}
                    <rect x="12" y="${pairY}" width="616" height="118" rx="6" fill="currentColor" fill-opacity="0.05" stroke="currentColor" stroke-opacity="0.3"/>
                    <text x="24" y="${pairY + 18}" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" font-weight="600" opacity="0.78">PHASE 2 · 入队回执（Operation）与宿主显式推进（drive）</text>
                    ${cardsSvg}
                </svg>
            </div>`;
        }

        const perRow = Math.min(4, Math.max(2, steps.length));
        const rows = Math.ceil(steps.length / perRow);
        const svgW = 640;
        const rowH = 66;
        const svgH = rows * rowH + 24;
        const gap = 22;
        const boxW = Math.floor((svgW - 48 - gap * (perRow - 1)) / perRow);

        const nodesSvg = steps
            .map((s, idx) => {
                const r = Math.floor(idx / perRow);
                const c = idx % perRow;
                const x = 24 + c * (boxW + gap);
                const y = 18 + r * rowH;
                const hasNextInRow = idx < steps.length - 1 && Math.floor((idx + 1) / perRow) === r;
                const arrow = hasNextInRow
                    ? `<path d="M${x + boxW} ${y + 22}H${x + boxW + gap - 4}" stroke="currentColor" stroke-width="1.25" marker-end="url(#ostler-arrow)"/>`
                    : "";
                return `
                    <rect x="${x}" y="${y}" width="${boxW}" height="44" rx="4.5" fill="var(--bg)" stroke="currentColor" stroke-width="1.25"/>
                    <text x="${x + boxW / 2}" y="${y + (s.note ? 19 : 26)}" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="10.5" font-weight="600">${idx + 1}. ${escapeXml(s.title)}</text>
                    ${s.note ? `<text x="${x + boxW / 2}" y="${y + 34}" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" opacity="0.68">${escapeXml(s.note)}</text>` : ""}
                    ${arrow}
                `;
            })
            .join("");

        return `<div class="arch-diagram" role="img" aria-label="流程架构图">
            <div class="arch-diagram-bar">
                <span class="arch-diagram-tag">FLOW // EXECUTION SEQUENCE</span>
                <span class="arch-diagram-note">共 ${steps.length} 个阶段</span>
            </div>
            <svg class="arch-svg" viewBox="0 0 ${svgW} ${svgH}" fill="none" xmlns="http://www.w3.org/2000/svg">
                <defs>
                    <marker id="ostler-arrow" viewBox="0 0 10 10" refX="7" refY="5" markerWidth="6" markerHeight="6" orient="auto-start-reverse">
                        <path d="M 1 1.5 L 8 5 L 1 8.5" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
                    </marker>
                </defs>
                ${nodesSvg}
            </svg>
        </div>`;
    }

    function compileArrowCodeblocks(main) {
        for (const code of main.querySelectorAll("pre > code")) {
            const text = code.textContent.trim();
            if ((text.includes("→") || text.includes("->")) && text.split(/\r?\n/).length >= 2) {
                const steps = parseFlowSteps(text);
                if (steps.length >= 3) {
                    const pre = code.closest("pre");
                    if (pre) {
                        const wrapper = document.createElement("div");
                        wrapper.innerHTML = buildDynamicFlowSvg(steps);
                        pre.replaceWith(wrapper.firstElementChild);
                    }
                }
            }
        }
    }

    // 3. Phase Lifecycle Strip above the `阶段 | 意思` table
    function mountPhaseTableStrip(main) {
        const figures = window.OstlerFigures;
        if (!figures || !figures.PHASE_STRIP_SVG) return;

        for (const table of main.querySelectorAll("table")) {
            const headers = [...table.querySelectorAll("thead th, thead td")].map((h) => h.textContent.trim());
            if (headers[0] === "阶段") {
                const wrapper = table.closest(".table-wrapper");
                if (wrapper && !wrapper.querySelector(".phase-flow-strip")) {
                    const strip = document.createElement("div");
                    strip.className = "phase-flow-strip";
                    strip.setAttribute("aria-hidden", "true");
                    strip.innerHTML = figures.PHASE_STRIP_SVG;
                    wrapper.prepend(strip);
                }
            }
        }
    }

    // 4. Subtle Typography Polish (No noisy boxes!)
    // - Dictionary-style lead `code` term accent
    // - Clean left-rail numbered stepper on ordered lists
    // - At most 1 critical pitfall callout per page
    function enhanceTypography(main) {
        for (const p of main.querySelectorAll("p")) {
            const first = p.firstChild;
            if (
                first &&
                first.nodeType === Node.ELEMENT_NODE &&
                first.tagName === "CODE" &&
                /^[A-Za-z_][A-Za-z0-9_:]*$/.test(first.textContent.trim())
            ) {
                const next = first.nextSibling;
                if (next && next.nodeType === Node.TEXT_NODE && /^(是|只|可选|在\s|假定|用完|决定|回答)/.test(next.textContent.trimStart())) {
                    first.classList.add("term-lead");
                }
            }
        }

        for (const ol of main.querySelectorAll("ol")) {
            if (!ol.closest("nav") && ol.children.length >= 3) {
                ol.classList.add("clean-stepper");
            }
        }

        // Highlight at most ONE critical runtime rule per chapter so it truly stands out
        const CRITICAL_RE = /^(不能在唯一负责推进的那个线程上|中间任何一次，如果只等\s*Operation|计划不是预约|不要靠解析错误文本来分支|它也不是沙箱)/;
        for (const p of main.querySelectorAll("p")) {
            if (p.closest("blockquote")) continue;
            if (CRITICAL_RE.test(p.textContent.trim())) {
                p.classList.add("key-note");
                break;
            }
        }
    }

    function runEnhancements() {
        const main = document.querySelector(".content main");
        if (!main) return;
        mountChapterHero(main);
        compileArrowCodeblocks(main);
        mountPhaseTableStrip(main);
        enhanceTypography(main);
    }

    function ready() {
        customElements.whenDefined("mdbook-sidebar-scrollbox").then(runEnhancements);
    }
    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", ready, { once: true });
    } else {
        ready();
    }
})();
