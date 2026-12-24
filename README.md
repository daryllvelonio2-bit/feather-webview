<div align="center">

# 🪶 Feather

### A webview that weighs almost nothing.

[![License: MIT OR Apache-2.0](https://img.shields.io/badge/License-MIT%20OR%20Apache--2.0-blue.svg)](docs/03-nonfunctional/LEGAL.md)
[![Language: Rust](https://img.shields.io/badge/Language-Rust-dea584?logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Status: Design Phase](https://img.shields.io/badge/Status-Design%20Phase-orange.svg)](#-status)

> **≤ 3 MB idle RAM · heavy sites in ≤ 20 MB · ~0% idle CPU · 100% Rust · zero Chromium**

<br>

*Feather is an embeddable webview — and a tiny browser built on it — written entirely
in Rust, from scratch. No embedded Chrome. No 100 MB runtime wedged into your app.
Just your OS window, a few MB of memory, and a CPU that sleeps until something changes.*

</div>

---

<div align="center">

| | |
|:---:|:---:|
| 🪶 **Featherweight** | ≤ 3 MB idle RAM in static mode |
| 😴 **Sleeps idle** | ~0% CPU when there's nothing to draw |
| 🦀 **Pure Rust** | Written from scratch — no Chromium, ever |
| 🔒 **Private by design** | No telemetry, no accounts, nothing phones home |
| 🧩 **Reusable engine** | Drop it into any Rust app |

</div>

---

## 🌍 The problem

Every app that shows web content today drags in a full browser engine.
Chromium-based webviews mean **hundreds of megabytes** of RAM, background wakeups,
and slow cold starts — a terrible price for rendering a help page, a docs viewer,
or a lightweight interface.

**Feather asks a simpler question:** what if a webview used about as much memory
as the window it's drawn in?

## ✨ What you'll get

<div align="center">
<table>
<tr>
<td align="center" width="33%">

### 🪶 The Engine

A complete, embeddable webview library in Rust.
Create it, point it at a page, and it renders.

**The product.** Publishable on its own. Reusable anywhere.

</td>
<td align="center" width="33%">

### 🌐 The Browser

A minimal Feather browser — tabs, address bar,
history, bookmarks — built *on top of* the engine.

**One consumer, not the owner.** Proof the engine stands alone.

</td>
<td align="center" width="33%">

### 🚀 The Vision

Web content for apps that value speed and lightness:
embedded Linux, low-end hardware, indie desktop apps,
and anyone tired of shipping a browser inside their app.

</td>
</tr>
</table>
</div>

## ⚡ The numbers

<div align="center">

| Metric | Target |
|:---|---:|
| Idle memory (static mode) | **≤ 3 MB** |
| Heavy site (200–400 MB elsewhere) | **≤ 20 MB settled — renders normally, unchanged** |
| Idle CPU | **~0%** |
| Cold start to first paint | **< 100 ms** |
| Stripped binary (tiered by feature set) | **< 3 MB static · < 8 MB +JS · < 12 MB full** (PERFORMANCE §1) |

</div>

*Measured, not marketed — full budgets and methodology in the
[Performance doc](docs/03-nonfunctional/PERFORMANCE.md).*

## 🧭 Principles

- **Faithful first** — websites render normally, exactly as they should; optimization stays invisible. A page never looks or behaves differently to save memory.
- **Lightness first** — memory and CPU are features, not afterthoughts.
- **Spec-driven** — built against the real web standards, openly tracked.
- **Honest by default** — limitations are documented, never hidden.
- **Private by design** — local data stays local; nothing is collected.
- **Small slices, real progress** — every phase renders something you can see.

---

<div align="center">

## 📍 Status

**Design & documentation phase** — the complete blueprint is written;
code begins with a tiny static viewer. **Mobile-first (ADR-006): the
first target is Android** (engine host at P0, consumer shell at P3),
then iOS, then desktop — the same reusable engine everywhere.
See the [Roadmap](docs/01-product/ROADMAP.md).

</div>

## 🤝 Join the journey

New to the project? Start here:

- 📖 **[Product overview](docs/01-product/PRD.md)** — why Feather exists
- 🗺️ **[Roadmap](docs/01-product/ROADMAP.md)** — where it's headed
- ✅ **[Test records](TEST-RECORDS.md)** — every feature, tracked until it passes
- 🗺️ **[Workflow](WORKFLOW-TODO.md)** — the full step-by-step build plan (1,900 steps, incl. the ADR-006 mobile-first track M1–M3 and the Z1–Z3/Z5–Z7 deferred track), every step to the finish line
- 🤖 **[AGENTS.md](AGENTS.md)** — the working rules for everyone (human or AI) contributing

## 📄 License

MIT **OR** Apache-2.0 — pick whichever suits you. (License texts land before the first public release.)

## Install (from CI artifacts)

Download the binary + `.sha256` from the GitHub Release, verify `sha256sum -c`, then run `./feather-browser [URL]` (USER-MANUAL §2).
