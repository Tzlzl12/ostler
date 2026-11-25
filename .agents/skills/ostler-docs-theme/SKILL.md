---
name: ostler-docs-theme
description: >-
  Authoring, styling, and SVG blueprint rendering guide for the ostler mdBook
  documentation under docs/. Activate this skill whenever creating, editing, or
  reviewing documentation chapters in docs/src/ or modifying theme assets in
  docs/theme/.
---

# Ostler Documentation & SVG Blueprint Rendering Skill

This skill defines the visual architecture, Markdown authoring conventions, and SVG blueprint rendering rules for the `ostler` mdBook documentation (`docs/`).

---

## 1. Core Philosophy: The 80/20 Visual Rhythm

The documentation follows a **"Technical Blueprint on Warm Paper / Dark Slate"** aesthetic:

- **80% Quiet Reading Flow**: Body paragraphs, bullet lists, and tables must stay clean, continuous, and unboxed. Never wrap every paragraph or list item in cards, badges, or icons.
- **20% High-Signal Visual Anchors**: Visual weight is reserved strictly for:
  1. **Chapter Hero Banner (`.chapter-hero`)**: A top header card pairing the chapter title with a single-color line-art SVG schematic (`240×88` viewBox).
  2. **Structural / Flow Diagrams (`.arch-diagram` / `.phase-flow-strip`)**: Dynamic SVG diagrams compiled from arrow text blocks (`→`) or state-machine tables.
  3. **Restrained Micro-Accents**: Dictionary-style lead term emphasis (`code.term-lead`), clean numbered steppers (`ol.clean-stepper`), and at most **one** left-bordered key note (`p.key-note`) per chapter.
- **Zero Markdown Pollution**: Files in `docs/src/**/*.md` must remain pure, idiomatic Markdown. Never embed raw `<svg>`, `<div class="...">`, or inline styles inside `.md` files.

---

## 2. Theme File Architecture (`docs/theme/`)

All styling and rendering logic is modularized by responsibility and registered in `docs/book.toml`:

| File | Responsibility | When to Edit |
| --- | --- | --- |
| `docs/theme/reading.css` | Paper (`light`) & dark (`navy`) color tokens, typography, sidebar, top menu bar, base tables, and code blocks. | Changing colors, font sizes, page width, or navigation layout. |
| `docs/theme/diagrams.css` | Styles for `.chapter-hero`, `.arch-diagram`, `.phase-flow-strip`, `code.term-lead`, `ol.clean-stepper`, and `p.key-note`. | Tweaking diagram containers, banner grid texture, or micro-accents. |
| `docs/theme/svg-figures.js` | Pure SVG asset registry (`window.OstlerFigures`): `BRAND_EMBLEM_SVG`, `PHASE_STRIP_SVG`, `CHAPTER_HERO_SVGS`, and `generateProceduralHero()`. | Adding or updating a chapter's top SVG schematic. |
| `docs/theme/navigation.js` | Page chrome & navigation: sidebar brand header, `01..N` chapter numbering, top breadcrumb, search shortcut badge, and Prev/Next cards. | Modifying sidebar, toolbar, or chapter navigation behavior. |
| `docs/theme/content-enhance.js` | Semantic DOM upgrade engine: mounts the chapter hero, compiles `→` codeblocks into SVG flowcharts, attaches the phase strip, and applies subtle typography classes. | Changing how Markdown patterns are automatically enhanced. |
| `docs/theme/theme-names.js` | Localizes mdBook theme switcher labels (`跟随系统`, `纸色`, `暗色`). | Renaming theme menu items. |

---

## 3. Markdown Authoring Conventions (Triggering Auto-Enhancements)

When writing or editing Markdown in `docs/src/*.md`, follow these patterns so `content-enhance.js` automatically renders them cleanly:

### A. Flowcharts (`A → B → C` Text Codeblocks)
Write sequential pipelines as a fenced `text` codeblock using `→` (or `->`). Put secondary notes inside parentheses `（...）` or `(...)`:

````markdown
```text
编译模块
    → 打包成目录（不执行）
    → 创建 Kernel
    → install（编译，不执行）
    → activate 入队
    → drive（这时才初始化）
```
````

**How it renders automatically:**
- Parenthesized text becomes the muted subtitle inside the SVG node.
- If the block contains `入队` followed by `drive`, the compiler automatically splits the SVG into **Phase 1 (Static Preparation dashed box)** and **Phase 2 (Enqueue `Operation` vs. `drive()` execution paired cards)**.
- Otherwise, it compiles into a multi-row SVG blueprint sequence chart (`FLOW // EXECUTION SEQUENCE`).

### B. Type & Concept Definitions (Lead `<code>` Paragraphs)
Start a type definition paragraph with a single inline code identifier followed by `是`, `只`, `可选`, `在 `, `假定`, `用完`, `决定`, or `回答`:

```markdown
`Kernel` 是这台宿主。制品、实例、队列都在它手里。

`Limits` 是这台宿主实际执行时用的上限。
```

**How it renders automatically:**
- The leading `<code>` receives `.term-lead` (subtle teal accent tint and bolder weight, acting like a dictionary headword) without boxing the paragraph.

### C. Ordered Steps (`1. 2. 3.`)
Any `<ol>` with 3 or more items automatically becomes a `.clean-stepper` with monospaced `01`, `02`, `03` badges aligned on the left rail.

### D. Lifecycle Phase Table
A table whose first column header is `阶段` (like in `docs/src/types.md`) automatically receives the horizontal SVG state-machine strip (`PHASE_STRIP_SVG`) above the table.

---

## 4. How to Add or Edit a Chapter SVG Schematic

When adding a new chapter (e.g., `docs/src/upgrade.md`):

1. **Automatic Fallback**: Even if you do nothing in `docs/theme/svg-figures.js`, `generateProceduralHero()` will scan the chapter's top 3 `<code>` identifiers and auto-generate a 3-node blueprint SVG and `SPEC // NN` badge.
2. **Custom Curated SVG (Recommended)**: Add an entry to `CHAPTER_HERO_SVGS` in `docs/theme/svg-figures.js` keyed by the chapter's relative path without `.md` (e.g., `"upgrade"` or `"design/new-topic"`):
   - **ViewBox**: Always use `viewBox="0 0 240 88"`.
   - **Colors**: Never hardcode hex colors. Use `stroke="currentColor"`, `fill="currentColor"` with low `fill-opacity` (`0.04` to `0.16`), or `fill="var(--bg)"` to mask crossing lines. This guarantees automatic adaptation between `light` (warm paper) and `navy` (dark slate) themes.
   - **Stroke & Typography**: Use `stroke-width="1.25"`, `rx="3"` to `"5"`, dashed lines (`stroke-dasharray="3 2.5"`) for boundaries/unexecuted states, and `font-family="var(--mono-font)"` with `font-size="7.5"` to `"10"` for labels.

---

## 5. Verification Checklist

After modifying any file in `docs/src/` or `docs/theme/`:

1. Validate JavaScript syntax if any `.js` file was changed:
   ```sh
   node -c docs/theme/svg-figures.js && node -c docs/theme/navigation.js && node -c docs/theme/content-enhance.js
   ```
2. Build the book from the repository root:
   ```sh
   mdbook build docs
   ```
   *(Never edit files inside `docs/book/` directly; they are build outputs.)*
