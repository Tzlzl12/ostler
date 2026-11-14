const MARK = `<svg viewBox="0 0 200 248" fill="none" aria-hidden="true">
  <path d="M24 198c28 22 124 22 152 0" stroke="currentColor" stroke-width="1" opacity=".35"/>
  <path d="M36 28h92c10 0 16 7 16 16v108" stroke="currentColor" stroke-width="1.7"/>
  <path d="M36 28v124" stroke="currentColor" stroke-width="1.7"/>
  <path d="M36 152h78" stroke="currentColor" stroke-width="1.7"/>
  <rect x="54" y="52" width="58" height="22" rx="2" stroke="currentColor" stroke-width="1.3"/>
  <path d="M62 63h22" stroke="currentColor" stroke-width="1.2" opacity=".7"/>
  <rect x="98" y="96" width="62" height="26" rx="2" fill="currentColor" opacity=".1" stroke="currentColor" stroke-width="1.35"/>
  <path d="M108 109h24" stroke="currentColor" stroke-width="1.2"/>
  <rect x="132" y="142" width="46" height="18" rx="2" stroke="currentColor" stroke-width="1.1" opacity=".55"/>
  <circle cx="48" cy="63" r="3.2" fill="currentColor"/>
  <path d="M154 118c18 4 28 16 30 32" stroke="currentColor" stroke-width="1.1" opacity=".45"/>
</svg>`;

function mountOpening() {
    const main = document.querySelector("#mdbook-content main");
    if (!main || main.querySelector(".opening-mark")) return;
    const mark = document.createElement("div");
    mark.className = "opening-mark";
    mark.setAttribute("aria-hidden", "true");
    mark.innerHTML = MARK;
    main.prepend(mark);
}

function mountSide() {
    const box = document.querySelector(".sidebar-scrollbox");
    if (!box || box.querySelector(".side-mark")) return;
    const mark = document.createElement("div");
    mark.className = "side-mark";
    mark.setAttribute("aria-hidden", "true");
    mark.innerHTML = MARK;
    box.prepend(mark);
}

function labelNav() {
    for (const link of document.querySelectorAll(".nav-wrapper a")) {
        if (link.querySelector(".nav-copy")) continue;
        const match = [...document.querySelectorAll("#mdbook-sidebar a, .sidebar a")].find(
            (item) => item.href === link.href,
        );
        const copy = document.createElement("span");
        copy.className = "nav-copy";
        const where = document.createElement("span");
        where.className = "nav-where";
        where.textContent = link.classList.contains("next") ? "下一章" : "上一章";
        copy.append(where);
        if (match) {
            const name = document.createElement("span");
            name.className = "nav-name";
            name.textContent = match.textContent.trim();
            copy.append(name);
        }
        link.append(copy);
    }
}

function mount() {
    mountOpening();
    mountSide();
    labelNav();
}

mount();
document.addEventListener("DOMContentLoaded", mount);
let tries = 0;
const timer = setInterval(() => {
    mount();
    tries += 1;
    if (tries > 20) clearInterval(timer);
}, 100);
