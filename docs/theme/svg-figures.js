// Pure SVG assets and procedural fallback templates for ostler docs.
// Edit this file when you want to tweak or add chapter illustrations.

window.OstlerFigures = (() => {
    const BRAND_EMBLEM_SVG = `<svg class="brand-emblem" viewBox="0 0 88 88" fill="none" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
        <g stroke="currentColor" stroke-width="1.35">
            <rect x="10" y="10" width="68" height="68" rx="10" stroke-opacity="0.32"/>
            <rect x="22" y="22" width="44" height="44" rx="6" stroke-dasharray="3 2.5" stroke-opacity="0.55"/>
            <circle cx="44" cy="44" r="10" fill="currentColor" fill-opacity="0.18"/>
            <circle cx="44" cy="44" r="3.5" fill="currentColor" stroke="none"/>
            <path d="M44 10V22M44 66V78M10 44H22M66 44H78" stroke-opacity="0.45"/>
        </g>
    </svg>`;

    const PHASE_STRIP_SVG = `<svg viewBox="0 0 620 52" fill="none" xmlns="http://www.w3.org/2000/svg">
        <g stroke="currentColor" stroke-width="1.25">
            <line x1="58" y1="22" x2="562" y2="22" stroke-opacity="0.35" stroke-dasharray="3 2.5"/>
            <rect x="16" y="10" width="92" height="24" rx="12" fill="var(--bg)"/>
            <rect x="142" y="10" width="92" height="24" rx="12" fill="var(--bg)"/>
            <rect x="268" y="8" width="96" height="28" rx="14" fill="currentColor" fill-opacity="0.14" stroke-width="1.5"/>
            <rect x="398" y="10" width="92" height="24" rx="12" fill="var(--bg)"/>
            <rect x="520" y="10" width="84" height="24" rx="12" fill="var(--bg)" stroke-dasharray="2.5 2"/>
        </g>
        <text x="62" y="25" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9.5">Initializing</text>
        <text x="188" y="25" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9.5">Ready</text>
        <text x="316" y="25" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="10" font-weight="700">● Running</text>
        <text x="444" y="25" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9.5">Stopping</text>
        <text x="562" y="25" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" opacity="0.75">Ended</text>
        <text x="316" y="46" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" opacity="0.7">仅在整批激活进入 Running 后对外开放调用</text>
    </svg>`;

    const CHAPTER_HERO_SVGS = {
        "intro": {
            id: "SPEC // 01",
            caption: "HOST · KERNEL · PLUGINS",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="6" y="10" width="96" height="68" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="18" y="28" width="72" height="38" rx="3" stroke-dasharray="3 2.5"/>
                    <circle cx="18" cy="19" r="2" fill="currentColor" stroke="none"/>
                    <circle cx="26" cy="19" r="2" fill="currentColor" stroke="none" opacity="0.45"/>
                    <path d="M90 39H142M142 49H90" stroke-width="1.35"/>
                    <path d="M137 35L142 39L137 43M95 45L90 49L95 53" stroke-width="1.35" stroke-linecap="round" stroke-linejoin="round"/>
                    <rect x="148" y="12" width="78" height="28" rx="3.5" fill="currentColor" fill-opacity="0.07"/>
                    <rect x="148" y="48" width="78" height="28" rx="3.5" stroke-opacity="0.55"/>
                    <circle cx="160" cy="26" r="3" fill="currentColor" stroke="none"/>
                    <circle cx="160" cy="62" r="3" stroke-width="1.25"/>
                    <line x1="170" y1="26" x2="212" y2="26" stroke-width="1.5" stroke-linecap="round"/>
                    <line x1="170" y1="62" x2="202" y2="62" stroke-width="1.5" stroke-linecap="round" stroke-opacity="0.6"/>
                </g>
                <text x="54" y="51" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="10" font-weight="600" letter-spacing="0.06em">KERNEL</text>
            </svg>`
        },
        "design/problem": {
            id: "SPEC // 02",
            caption: "SEPARATE COMPILATION · ABI BOUNDARY",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="8" y="16" width="76" height="56" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="156" y="16" width="76" height="56" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <line x1="120" y1="6" x2="120" y2="82" stroke-dasharray="3 3" stroke-opacity="0.65"/>
                    <rect x="97" y="32" width="46" height="24" rx="3" fill="var(--bg)" stroke-width="1.35"/>
                    <path d="M84 44H97M143 44H156" stroke-width="1.35"/>
                    <circle cx="30" cy="36" r="5" stroke-opacity="0.7"/>
                    <rect x="44" y="31" width="24" height="10" rx="1.5" stroke-opacity="0.7"/>
                    <path d="M178 31L186 41H170L178 31Z" stroke-opacity="0.7"/>
                    <circle cx="204" cy="36" r="5" stroke-dasharray="2 2"/>
                </g>
                <text x="46" y="59" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" opacity="0.75">rustc #A</text>
                <text x="194" y="59" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" opacity="0.75">rustc #B</text>
                <text x="120" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">BYTES</text>
            </svg>`
        },
        "design/boundary": {
            id: "SPEC // 03",
            caption: "OPAQUE PAYLOAD · NO AMBIENT I/O",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="14" y="14" width="212" height="60" rx="5" fill="currentColor" fill-opacity="0.03"/>
                    <rect x="28" y="28" width="54" height="32" rx="3" fill="currentColor" fill-opacity="0.08"/>
                    <rect x="93" y="28" width="54" height="32" rx="3" fill="currentColor" fill-opacity="0.08"/>
                    <rect x="158" y="28" width="54" height="32" rx="3" stroke-dasharray="2.5 2" stroke-opacity="0.5"/>
                    <path d="M177 37L193 51M193 37L177 51" stroke-width="1.4" stroke-linecap="round" stroke-opacity="0.7"/>
                </g>
                <text x="55" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9" font-weight="600">CAP/FN</text>
                <text x="120" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9" font-weight="600">[u8]</text>
                <text x="185" y="23" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.6">FS / NET</text>
            </svg>`
        },
        "design/kernel": {
            id: "SPEC // 04",
            caption: "SINGLE AUTHORITY · EXPLICIT DRIVE",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="74" y="12" width="92" height="64" rx="5" fill="currentColor" fill-opacity="0.06"/>
                    <circle cx="120" cy="44" r="18" stroke-dasharray="3 2.5"/>
                    <circle cx="120" cy="44" r="5" fill="currentColor"/>
                    <path d="M16 26H64M16 44H64M16 62H64" stroke-linecap="round"/>
                    <circle cx="28" cy="26" r="2.5" fill="currentColor"/>
                    <circle cx="44" cy="44" r="2.5" fill="currentColor"/>
                    <circle cx="34" cy="62" r="2.5" fill="currentColor"/>
                    <rect x="180" y="18" width="46" height="14" rx="2.5" stroke-opacity="0.65"/>
                    <rect x="180" y="37" width="46" height="14" rx="2.5" stroke-opacity="0.65"/>
                    <rect x="180" y="56" width="46" height="14" rx="2.5" stroke-opacity="0.65"/>
                    <path d="M166 25H180M166 44H180M166 63H180" stroke-opacity="0.65"/>
                </g>
                <text x="120" y="23" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" font-weight="600" letter-spacing="0.08em">STATE</text>
            </svg>`
        },
        "design/three-steps": {
            id: "SPEC // 05",
            caption: "INSTALL · ALLOW · ACTIVATE",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="10" y="20" width="58" height="48" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="91" y="20" width="58" height="48" rx="4" fill="currentColor" fill-opacity="0.06"/>
                    <rect x="172" y="20" width="58" height="48" rx="4" fill="currentColor" fill-opacity="0.1"/>
                    <path d="M68 44H87M149 44H168" stroke-width="1.35"/>
                    <path d="M83 40L88 44L83 48M164 40L169 44L164 48" stroke-linecap="round" stroke-linejoin="round"/>
                    <circle cx="39" cy="37" r="6"/>
                    <path d="M36 37L38.5 39.5L43 34.5" stroke-linecap="round" stroke-linejoin="round"/>
                    <rect x="111" y="31" width="18" height="12" rx="2"/>
                    <circle cx="201" cy="37" r="6" fill="currentColor" fill-opacity="0.25"/>
                    <circle cx="201" cy="37" r="2.5" fill="currentColor"/>
                </g>
                <text x="39" y="58" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" font-weight="600">1.INSTALL</text>
                <text x="120" y="58" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" font-weight="600">2.ALLOW</text>
                <text x="201" y="58" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" font-weight="600">3.START</text>
            </svg>`
        },
        "names": {
            id: "SPEC // 06",
            caption: "IDENTITY · ALIAS · HANDLE ID",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="12" y="14" width="74" height="24" rx="3" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="12" y="50" width="74" height="24" rx="3" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="154" y="14" width="74" height="24" rx="3" fill="currentColor" fill-opacity="0.09"/>
                    <rect x="154" y="50" width="74" height="24" rx="3" fill="currentColor" fill-opacity="0.09"/>
                    <path d="M86 26C116 26 124 62 154 62" stroke-dasharray="3 2.5"/>
                    <path d="M86 62C116 62 124 26 154 26"/>
                    <circle cx="86" cy="26" r="2.5" fill="currentColor"/>
                    <circle cx="86" cy="62" r="2.5" fill="currentColor"/>
                    <circle cx="154" cy="26" r="2.5" fill="currentColor"/>
                    <circle cx="154" cy="62" r="2.5" fill="currentColor"/>
                </g>
                <text x="49" y="29" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5">PackageId</text>
                <text x="49" y="65" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5">Alias</text>
                <text x="191" y="29" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">InstanceId</text>
                <text x="191" y="65" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">ArtifactId</text>
            </svg>`
        },
        "types": {
            id: "SPEC // 07",
            caption: "PHASE MACHINE · TYPE TAXONOMY",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <line x1="24" y1="44" x2="216" y2="44" stroke-opacity="0.4"/>
                    <circle cx="32" cy="44" r="8" fill="var(--bg)"/>
                    <circle cx="88" cy="44" r="8" fill="var(--bg)"/>
                    <circle cx="144" cy="44" r="10" fill="currentColor" fill-opacity="0.16"/>
                    <circle cx="144" cy="44" r="4" fill="currentColor"/>
                    <circle cx="204" cy="44" r="8" fill="var(--bg)" stroke-dasharray="2.5 2"/>
                </g>
                <text x="32" y="68" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.75">Init</text>
                <text x="88" y="68" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.75">Ready</text>
                <text x="144" y="68" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">Running</text>
                <text x="204" y="68" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.75">Ended</text>
            </svg>`
        },
        "startup": {
            id: "SPEC // 08",
            caption: "ENQUEUE · DRIVE · WAIT",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="10" y="24" width="60" height="40" rx="3.5" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="90" y="24" width="60" height="40" rx="3.5" fill="currentColor" fill-opacity="0.08"/>
                    <rect x="170" y="24" width="60" height="40" rx="3.5" fill="currentColor" fill-opacity="0.13"/>
                    <path d="M70 44H88M150 44H168" stroke-width="1.35"/>
                    <path d="M84 40L89 44L84 48M164 40L169 44L164 48" stroke-linecap="round" stroke-linejoin="round"/>
                </g>
                <text x="40" y="42" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">install</text>
                <text x="40" y="54" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">ArtifactId</text>
                <text x="120" y="42" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">activate</text>
                <text x="120" y="54" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">Operation</text>
                <text x="200" y="42" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">drive()</text>
                <text x="200" y="54" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">InstanceId</text>
            </svg>`
        },
        "calls": {
            id: "SPEC // 09",
            caption: "QUEUE · BUDGET · NON-REENTRANT",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="12" y="24" width="90" height="40" rx="3.5" fill="currentColor" fill-opacity="0.03"/>
                    <line x1="42" y1="24" x2="42" y2="64" stroke-opacity="0.45"/>
                    <line x1="72" y1="24" x2="72" y2="64" stroke-opacity="0.45"/>
                    <rect x="18" y="32" width="18" height="24" rx="2" fill="currentColor" fill-opacity="0.15"/>
                    <rect x="48" y="32" width="18" height="24" rx="2" fill="currentColor" fill-opacity="0.09"/>
                    <path d="M102 44H138" stroke-width="1.35"/>
                    <path d="M133 40L138 44L133 48" stroke-linecap="round" stroke-linejoin="round"/>
                    <rect x="142" y="16" width="84" height="56" rx="5" fill="currentColor" fill-opacity="0.07"/>
                    <circle cx="184" cy="44" r="14" stroke-dasharray="4 2"/>
                    <path d="M184 35V44L190 48" stroke-linecap="round"/>
                </g>
                <text x="57" y="17" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">INSTANCE QUEUE</text>
                <text x="184" y="11" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">BUDGET SLICE</text>
            </svg>`
        },
        "lifecycle": {
            id: "SPEC // 10",
            caption: "REVERSE STOP · BATCH ROLLBACK",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="16" y="18" width="68" height="24" rx="3" fill="currentColor" fill-opacity="0.08"/>
                    <rect x="156" y="18" width="68" height="24" rx="3" fill="currentColor" fill-opacity="0.04"/>
                    <path d="M84 26H156" stroke-width="1.25"/>
                    <path d="M151 22L156 26L151 30" stroke-linecap="round" stroke-linejoin="round"/>
                    <path d="M156 58H84" stroke-width="1.25" stroke-dasharray="3 2.5"/>
                    <path d="M89 54L84 58L89 62" stroke-linecap="round" stroke-linejoin="round"/>
                    <rect x="16" y="48" width="68" height="22" rx="3" stroke-opacity="0.5"/>
                    <rect x="156" y="48" width="68" height="22" rx="3" stroke-opacity="0.8"/>
                </g>
                <text x="50" y="33" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">1. Provider</text>
                <text x="190" y="33" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">2. Consumer</text>
                <text x="190" y="62" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8" font-weight="600">stop #1</text>
                <text x="50" y="62" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">stop #2</text>
            </svg>`
        },
        "config": {
            id: "SPEC // 11",
            caption: "POLICY · RUNTIME CONFIG · LIMITS",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="18" y="12" width="204" height="18" rx="3" fill="currentColor" fill-opacity="0.11"/>
                    <rect x="18" y="35" width="204" height="18" rx="3" fill="currentColor" fill-opacity="0.06"/>
                    <rect x="18" y="58" width="204" height="18" rx="3" fill="currentColor" fill-opacity="0.03"/>
                </g>
                <text x="30" y="24" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">BehaviorPolicy</text>
                <text x="210" y="24" text-anchor="end" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.7">COMPILE / HOST</text>
                <text x="30" y="47" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">RuntimeConfig</text>
                <text x="210" y="47" text-anchor="end" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.7">CANDIDATES &amp; ROOTS</text>
                <text x="30" y="70" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">Limits</text>
                <text x="210" y="70" text-anchor="end" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.7">KERNEL CEILING</text>
            </svg>`
        },
        "authoring": {
            id: "SPEC // 12",
            caption: "RUST SOURCE → WASM + MANIFEST",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="12" y="20" width="72" height="48" rx="4" fill="currentColor" fill-opacity="0.05"/>
                    <path d="M84 44H126" stroke-width="1.35"/>
                    <path d="M121 40L126 44L121 48" stroke-linecap="round" stroke-linejoin="round"/>
                    <rect x="132" y="14" width="96" height="60" rx="4" stroke-dasharray="3 2" fill="currentColor" fill-opacity="0.03"/>
                    <rect x="142" y="22" width="76" height="19" rx="2.5" fill="currentColor" fill-opacity="0.08"/>
                    <rect x="142" y="47" width="76" height="19" rx="2.5" fill="currentColor" fill-opacity="0.08"/>
                </g>
                <text x="48" y="42" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">lib.rs</text>
                <text x="48" y="54" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="7.5" opacity="0.65">#[plugin]</text>
                <text x="180" y="34" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">plugin.toml</text>
                <text x="180" y="59" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">plugin.wasm</text>
            </svg>`
        },
        "cli": {
            id: "SPEC // 13",
            caption: "PACKAGE · CLIENT · INSPECT · CALL",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="14" y="12" width="212" height="64" rx="5" fill="currentColor" fill-opacity="0.04"/>
                    <line x1="14" y1="28" x2="226" y2="28" stroke-opacity="0.4"/>
                    <circle cx="26" cy="20" r="2.2" fill="currentColor" stroke="none"/>
                    <circle cx="34" cy="20" r="2.2" fill="currentColor" stroke="none" opacity="0.5"/>
                    <path d="M28 43L35 48L28 53" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"/>
                    <line x1="40" y1="54" x2="50" y2="54" stroke-width="1.5" stroke-linecap="round"/>
                </g>
                <text x="60" y="52" fill="currentColor" font-family="var(--mono-font)" font-size="9.5" font-weight="600">kernel inspect | call</text>
            </svg>`
        },
        "not-this": {
            id: "SPEC // 14",
            caption: "DELIBERATE NON-GOALS · BOUNDARY",
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="24" y="14" width="192" height="60" rx="5" stroke-dasharray="4 3" fill="currentColor" fill-opacity="0.03"/>
                    <rect x="64" y="26" width="112" height="36" rx="3.5" fill="currentColor" fill-opacity="0.09"/>
                    <line x1="36" y1="24" x2="52" y2="40" stroke-opacity="0.55"/>
                    <line x1="52" y1="24" x2="36" y2="40" stroke-opacity="0.55"/>
                    <line x1="188" y1="48" x2="204" y2="64" stroke-opacity="0.55"/>
                    <line x1="204" y1="48" x2="188" y2="64" stroke-opacity="0.55"/>
                </g>
                <text x="120" y="48" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="9" font-weight="600">EXPLICIT SCOPE</text>
            </svg>`
        }
    };

    function generateProceduralHero(main, activeIndex) {
        const codes = [...main.querySelectorAll("code")]
            .map((c) => c.textContent.trim())
            .filter((t) => /^[A-Za-z_][A-Za-z0-9_:]*$/.test(t) && t.length <= 18);
        const unique = [...new Set(codes)].slice(0, 3);
        while (unique.length < 3) unique.push(["KERNEL", "MODULE", "STATE"][unique.length]);

        return {
            id: `SPEC // ${String(activeIndex + 1).padStart(2, "0")}`,
            caption: unique.map((s) => s.toUpperCase()).join(" · "),
            svg: `<svg viewBox="0 0 240 88" fill="none" xmlns="http://www.w3.org/2000/svg">
                <g stroke="currentColor" stroke-width="1.25">
                    <rect x="10" y="22" width="64" height="44" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <rect x="88" y="16" width="64" height="56" rx="4" fill="currentColor" fill-opacity="0.09"/>
                    <rect x="166" y="22" width="64" height="44" rx="4" fill="currentColor" fill-opacity="0.04"/>
                    <path d="M74 44H88M152 44H166" stroke-dasharray="2.5 2"/>
                </g>
                <text x="42" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">${unique[0].slice(0, 9)}</text>
                <text x="120" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8.5" font-weight="600">${unique[1].slice(0, 9)}</text>
                <text x="198" y="47" text-anchor="middle" fill="currentColor" font-family="var(--mono-font)" font-size="8">${unique[2].slice(0, 9)}</text>
            </svg>`
        };
    }

    return {
        BRAND_EMBLEM_SVG,
        PHASE_STRIP_SVG,
        CHAPTER_HERO_SVGS,
        generateProceduralHero,
    };
})();
