// Page chrome & navigation enhancements:
// - Sidebar brand header with SVG emblem
// - Numbered chapter entries (01..N)
// - Top menu breadcrumb (Section / Chapter)
// - Search shortcut badge & localized tooltips
// - Prev / Next chapter cards

(() => {
    function mountNavigation() {
        const sidebar = document.querySelector("#mdbook-sidebar");
        const chapters = [...document.querySelectorAll(".chapter > .chapter-item > .chapter-link-wrapper > a")];
        if (!sidebar || !chapters.length) return;

        const activeIndex = chapters.findIndex((link) => link.classList.contains("active"));
        const active = activeIndex >= 0 ? chapters[activeIndex] : chapters[0];
        if (active) active.setAttribute("aria-current", "page");

        chapters.forEach((link, idx) => {
            if (!link.querySelector(".chapter-num")) {
                const badge = document.createElement("span");
                badge.className = "chapter-num";
                badge.textContent = String(idx + 1).padStart(2, "0");
                link.prepend(badge);
            }
        });

        const brand = document.createElement("a");
        brand.className = "sidebar-brand";
        brand.href = chapters[0].href;
        brand.setAttribute("aria-label", "ostler 设计说明，返回简介");

        const brandCopy = document.createElement("div");
        brandCopy.className = "brand-copy";
        const title = document.createElement("span");
        title.className = "brand-title";
        title.textContent = "ostler";
        const subtitle = document.createElement("span");
        subtitle.className = "brand-subtitle";
        subtitle.textContent = "设计说明";
        brandCopy.append(title, subtitle);

        brand.append(brandCopy);
        if (window.OstlerFigures && window.OstlerFigures.BRAND_EMBLEM_SVG) {
            const emblemWrap = document.createElement("div");
            emblemWrap.innerHTML = window.OstlerFigures.BRAND_EMBLEM_SVG;
            brand.append(emblemWrap.firstElementChild);
        }
        sidebar.prepend(brand);

        const index = document.createElement("div");
        index.className = "sidebar-index";
        const indexTitle = document.createElement("span");
        indexTitle.textContent = "本书目录";
        const count = document.createElement("span");
        count.textContent = `${chapters.length} 篇`;
        index.append(indexTitle, count);
        brand.after(index);

        let section = "开始";
        if (active) {
            for (let item = active.closest("li").previousElementSibling; item; item = item.previousElementSibling) {
                if (item.classList.contains("part-title")) {
                    section = item.textContent.trim();
                    break;
                }
            }
        }
        const menuTitle = document.querySelector(".menu-title");
        if (menuTitle && active) {
            const group = document.createElement("span");
            group.className = "menu-section";
            group.textContent = section;
            const current = document.createElement("span");
            current.className = "menu-current";
            current.textContent = active.textContent.replace(/^\d+\s*/, "").trim();
            menuTitle.replaceChildren(group, current);
        }

        // Expose context for content-enhance.js
        window.OstlerNavContext = {
            section,
            activeIndex: activeIndex >= 0 ? activeIndex : 0,
            totalCount: chapters.length,
            activeHref: active ? active.getAttribute("href") : location.pathname,
        };

        const tools = document.querySelector(".right-buttons");
        const search = document.getElementById("mdbook-search-toggle");
        const theme = document.getElementById("mdbook-theme-toggle");
        const themeList = document.getElementById("mdbook-theme-list");
        if (tools && search && theme && themeList) {
            const label = document.createElement("span");
            label.className = "search-label";
            label.textContent = "搜索文档";
            const shortcut = document.createElement("kbd");
            shortcut.textContent = "/";
            shortcut.setAttribute("aria-hidden", "true");
            search.append(label, shortcut);
            tools.prepend(search, theme, themeList);
        }

        for (const [selector, label] of [
            ["#mdbook-sidebar-toggle", "切换目录"],
            ["#mdbook-theme-toggle", "切换主题"],
            ["#mdbook-search-toggle", "搜索文档"],
            [".right-buttons a[href$='print.html']", "打印全书"],
        ]) {
            const control = document.querySelector(selector);
            if (control) {
                control.setAttribute("aria-label", label);
                control.setAttribute("title", label);
            }
        }
        const searchbar = document.getElementById("mdbook-searchbar");
        if (searchbar) searchbar.placeholder = "输入关键词搜索文档…";
        sidebar.setAttribute("aria-label", "章节目录");

        for (const link of document.querySelectorAll(".nav-wrapper a")) {
            const match = chapters.find((item) => item.href === link.href);
            const where = document.createElement("span");
            where.className = "nav-where";
            where.textContent = link.classList.contains("next") ? "下一章" : "上一章";
            const copy = document.createElement("span");
            copy.className = "nav-copy";
            copy.append(where);
            if (match) {
                const name = document.createElement("span");
                name.className = "nav-name";
                name.textContent = match.textContent.replace(/^\d+\s*/, "").trim();
                copy.append(name);
                link.setAttribute("aria-label", `${where.textContent}：${name.textContent}`);
            }
            link.append(copy);
        }
    }

    function ready() {
        customElements.whenDefined("mdbook-sidebar-scrollbox").then(mountNavigation);
    }
    if (document.readyState === "loading") {
        document.addEventListener("DOMContentLoaded", ready, { once: true });
    } else {
        ready();
    }
})();
