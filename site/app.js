// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Progressive enhancement only: the generated page is complete without it.
(() => {
  function createSearch(catalog, identities) {
    // Match the generator's folding: case, accents and punctuation do not matter.
    const fold = value => value.normalize("NFKD").replace(/\p{M}/gu, "").replace(/[’']/gu, "")
      .toLowerCase().match(/[\p{L}\p{N}]+/gu) || [];
    // Keep version components in order. The J in a title cannot satisfy NTSC-J.
    const normalizeEdition = value => value.toLowerCase()
      .replace(/\bntsc\s*\(\s*([aju])\s*\)/gu, "ntsc-$1")
      .replace(/\bntsc\s*(?:[\p{Pd}/]\s*)?([aju])\b/gu, "ntsc-$1");
    const editionTerm = /\b(?:ntsc-[aju]|pal|v?\d+(?:\.\d+)+[a-z]*|rev(?:ision)?\.? *\d+(?!\.\d))\b/gu;
    const key = term => term.replace(/^v(?=\d)/, "").replace(/^rev(?:ision)?\.? */, "rev");
    const editions = new Map();
    for (const el of identities) {
      editions.set(el, (normalizeEdition(el.dataset.identity).match(editionTerm) || []).map(key));
    }
    return query => {
      const exact = catalog.get(query.toLowerCase().replace(/’/gu, "'"));
      const normalized = normalizeEdition(query);
      const required = (normalized.match(editionTerm) || []).map(key);
      const terms = fold(normalized.replace(editionTerm, " "));
      // A 4 Kibit query must not match the 4 in “64” on a different edition.
      const matches = el => exact ? (el.dataset.revision || el.id) === exact
        : required.every(term => editions.get(el)?.includes(term))
        && terms.every(term => /^\d+$/.test(term)
          ? el.dataset.search.match(/\d+/g)?.includes(term)
          : el.dataset.search.includes(term));
      return { exact, matches };
    };
  }

  if (typeof document === "undefined") {
    module.exports = createSearch;
    return;
  }

  const form = document.getElementById("compatibility-filters");
  const search = document.getElementById("game-search");
  const status = document.getElementById("status-filter");
  const platform = document.getElementById("platform-filter");
  const clear = document.getElementById("clear-filters");
  const relax = document.getElementById("relax-filters");
  const emptyClear = document.getElementById("empty-clear-filters");
  const summary = document.getElementById("filter-summary");
  const empty = document.getElementById("filter-empty");
  const emptyHeading = document.getElementById("filter-empty-heading");
  const emptyText = document.getElementById("filter-empty-text");
  const columns = document.querySelector(".list-columns");
  const groups = [...document.querySelectorAll(".label-group")].map(element => ({
    element,
    heading: element.querySelector(".group-head"),
    games: [...element.querySelectorAll(".game")].map(element => ({
      element,
      row: element.querySelector(".game-row"),
      results: [...element.querySelectorAll(".platform-result")],
    })),
  }));
  const total = groups.reduce((sum, group) => sum + group.games.length, 0);
  if (!total || !form || !columns || !relax) return;
  // An older cached page can load this script before it has the release index.
  const catalog = new Map(Object.entries(JSON.parse(form.dataset.editions || "{}")));

  const searchFor = createSearch(catalog, document.querySelectorAll("[data-identity]"));
  const count = n => `${n} ${n === 1 ? "entry" : "entries"}`;

  // A status can exist on just one edition, without its own headline group.
  const labels = new Map();
  const names = new Set();
  for (const el of document.querySelectorAll(".label-group, .platform-result[data-label]")) {
    labels.set(el.dataset.label, el.dataset.name);
    if (el.dataset.platform) names.add(el.dataset.platform);
  }
  for (const [key, name] of labels) status.add(new Option(name, key));
  for (const name of [...names].sort()) platform.add(new Option(name, name));

  const fragment = () => {
    try {
      return document.getElementById(decodeURIComponent(location.hash.slice(1)));
    } catch {
      return null;
    }
  };

  // Keep the original title summary available as clearly labeled context.
  const showMatches = (game, scoped) => {
    if (game.element.classList.contains("is-scoped") === scoped) return;
    game.element.classList.toggle("is-scoped", scoped);
    for (const el of game.row.querySelectorAll(".game-status, .game-answers, .game-checked")) el.hidden = scoped;
    game.row.querySelector(".matched-results").hidden = !scoped;
    game.element.querySelector(".all-tests").hidden = !scoped;
    if (scoped) {
      game.name = game.row.getAttribute("aria-label");
      game.row.removeAttribute("aria-label"); // Use the text of the visible matches.
    } else {
      game.row.setAttribute("aria-label", game.name);
    }
  };

  let announcement;
  const update = (userAction = false) => {
    const query = search.value.trim();
    const { exact, matches } = searchFor(query);
    const label = status.value;
    const route = platform.value;
    const constrained = Boolean(label || route);
    const target = userAction && location.hash && fragment();
    const edition = target && target.closest(".record-revision");
    let excludedEdition = false;
    let visible = 0;
    let titleMatches = 0;
    let scoped = false;

    for (const group of groups) {
      let shown = 0;
      for (const game of group.games) {
        const title = matches(game.element);
        let include = title;
        if (game.results.length) {
          // All terms and both selectors must hold on a single edition and setup.
          const filtered = constrained || !title;
          let found = false;
          let anyEdition = false;
          for (const result of game.results) {
            const data = result.dataset;
            const textMatch = title || matches(result);
            anyEdition ||= textMatch;
            const hit = textMatch && (!route || route === data.platform) && (!label || label === data.label);
            result.hidden = !hit;
            found ||= hit;
          }
          if (anyEdition) titleMatches++;
          include = found;
          if (include) {
            showMatches(game, filtered);
            scoped ||= filtered;
            if (edition && game.element.contains(edition)) {
              excludedEdition = !game.results.some(el => !el.hidden && el.dataset.revision === edition.id);
            }
          }
        } else {
          if (title) titleMatches++;
          include = title && !route && (!label || label === game.element.dataset.label);
        }
        game.element.hidden = !include;
        if (include) shown++;
      }
      group.element.hidden = !shown;
      group.heading.querySelector(".group-count").textContent = count(shown);
      visible += shown;
    }
    // An edition-only search can also surface a secondary label.
    for (const group of groups) {
      group.heading.hidden = constrained || scoped;
      if (group.heading.hidden) group.element.removeAttribute("aria-labelledby");
      else group.element.setAttribute("aria-labelledby", group.heading.querySelector("h2").id);
    }
    columns.hidden = !visible || scoped;
    clear.disabled = !query && !constrained;
    empty.hidden = visible > 0;
    if (!visible) {
      const within = [labels.get(label), route].filter(Boolean).join(" · ");
      emptyHeading.textContent = query ? `No recorded result for “${query}”${within ? ` under ${within}` : ""}` : `Nothing under ${within}`;
      relax.hidden = !(query && constrained && titleMatches);
      relax.textContent = `Show ${count(titleMatches)} without filters`;
      emptyText.textContent = "A missing result means unknown, not broken. Try another edition, setup or spelling.";
      if (exact === "pending") {
        emptyHeading.textContent = `Match pending for “${query}”`;
        emptyText.textContent = "No-Intro has no SHA-256 for this edition. We can’t confirm whether it was tested.";
      } else if (exact === "unrecorded") {
        emptyText.textContent = "No recorded test for this edition. Other editions may have results.";
      } else if (exact === "bad-dump") {
        emptyHeading.textContent = `Known bad dump for “${query}”`;
        emptyText.textContent = "No-Intro flagged this copy. It is excluded from compatibility coverage.";
      }
    }
    const message = query || constrained ? `Showing ${visible} of ${count(total)}.` : `Showing all ${count(total)}.`;
    // Let typing and the focus change after Clear finish before speaking the count.
    clearTimeout(announcement);
    if (userAction) announcement = setTimeout(() => { summary.textContent = message; }, 300);
    else summary.textContent = message;
    if (target && target.closest(".game, .label-group") && (target.closest("[hidden]") || excludedEdition)) {
      history.replaceState(history.state, "", location.pathname + location.search);
    }
  };

  const clearAndFocus = (keepTitle = false) => {
    const changedSelection = status.value || platform.value;
    if (!keepTitle) search.value = "";
    if (status.value) status.value = "";
    if (platform.value) platform.value = "";
    update(true);
    if (!changedSelection) return search.focus();

    // Firefox reports menu resets to Orca at paint. Focusing earlier leaves
    // Orca on the menu and silences the next result. Respect intervening Tab.
    const active = document.activeElement;
    requestAnimationFrame(() => requestAnimationFrame(() => {
      if (document.activeElement === active || document.activeElement === document.body) search.focus();
    }));
  };

  // Explicit navigation takes precedence over any active filter.
  const revealFragment = () => {
    const target = fragment();
    if (!target || !target.closest(".game, .label-group")) return;
    if (target.closest("[hidden]")) {
      form.reset();
      update();
    }
    for (let parent = target.parentElement?.closest("details"); parent; parent = parent.parentElement?.closest("details")) {
      parent.open = true;
    }
    if (target.matches("details")) target.open = true;
    const details = target.matches(".game") ? target.querySelector(":scope > details") : null;
    if (details) details.open = true;
    const focusable = target.matches("details") ? target.querySelector(":scope > summary") : details?.querySelector(":scope > summary");
    focusable?.focus({ preventScroll: true });
    target.scrollIntoView({ block: "start" });
  };

  form.addEventListener("submit", event => event.preventDefault());
  for (const control of [search, status, platform]) {
    control.addEventListener(control === search ? "input" : "change", () => update(true));
  }
  search.addEventListener("keydown", event => {
    if (event.key === "Escape" && !clear.disabled) {
      event.preventDefault();
      clearAndFocus();
    }
  });
  clear.addEventListener("click", () => clearAndFocus());
  emptyClear.addEventListener("click", () => clearAndFocus());
  relax.addEventListener("click", () => clearAndFocus(true));
  document.addEventListener("click", event => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const anchor = event.target.closest?.('a[href^="#observation-"], a[href^="#game-"]');
    if (anchor && anchor.hash === location.hash) {
      // No hashchange fires here. A second native jump would drop summary focus.
      event.preventDefault();
      revealFragment();
    }
  });
  window.addEventListener("hashchange", revealFragment);
  update();
  form.removeAttribute("inert");
  // Let the browser finish its initial fragment navigation before moving focus.
  if (location.hash) window.addEventListener("load", () => requestAnimationFrame(revealFragment), { once: true });
})();
