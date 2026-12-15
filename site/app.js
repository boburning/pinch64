// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Progressive enhancement only: the generated page is complete without it.
(() => {
  const form = document.getElementById("compatibility-filters");
  const search = document.getElementById("game-search");
  const status = document.getElementById("status-filter");
  const clear = document.getElementById("clear-filters");
  const emptyClear = document.getElementById("empty-clear-filters");
  const summary = document.getElementById("filter-summary");
  const empty = document.getElementById("filter-empty");
  const emptyHeading = document.getElementById("filter-empty-heading");
  const emptyText = document.getElementById("filter-empty-text");
  const groups = [...document.querySelectorAll(".label-group")].map((element) => ({
    element,
    label: element.dataset.label,
    name: element.dataset.name,
    games: [...element.querySelectorAll(".game")].map((game) => ({
      element: game,
      searchText: game.dataset.search || "",
    })),
  }));
  const total = groups.reduce((sum, group) => sum + group.games.length, 0);

  if (!form || !search || !status || !clear || !emptyClear || !summary || !empty || !emptyHeading || !emptyText || !total) return;

  // Match the generator's folding: case, accents and punctuation do not matter.
  const fold = (value) => value.normalize("NFKD").replace(/\p{M}/gu, "").replace(/[’']/gu, "")
    .toLocaleLowerCase().match(/[\p{L}\p{N}]+/gu) || [];
  const count = (value, one, many) => `${value} ${value === 1 ? one : many}`;

  for (const group of groups) {
    const option = document.createElement("option");
    option.value = group.label;
    option.textContent = `${group.name} (${group.games.length})`;
    status.append(option);
  }

  const update = () => {
    const terms = fold(search.value);
    const label = status.value;
    let visible = 0;
    for (const group of groups) {
      let shown = 0;
      for (const game of group.games) {
        const matches = (!label || group.label === label) && terms.every((term) => game.searchText.includes(term));
        game.element.hidden = !matches;
        if (matches) shown += 1;
      }
      group.element.hidden = shown === 0;
      visible += shown;
    }
    const filtered = Boolean(search.value.trim() || label);
    clear.disabled = !filtered;
    empty.hidden = visible > 0;
    if (!visible) {
      const query = search.value.trim();
      const within = label ? groups.find((group) => group.label === label)?.name : "";
      emptyHeading.textContent = query ? `No recorded result for “${query}”${within ? ` under ${within}` : ""}` : `Nothing under ${within}`;
      emptyText.textContent = within
        ? "Try every result instead. A title missing from this list has not been tried: that means unknown, not broken."
        : "Nobody has recorded trying this in Pinch64 yet. That means unknown, not broken: it may work, and nobody has looked.";
    }
    summary.textContent = filtered ? `Showing ${visible} of ${count(total, "title", "titles")}.` : "";
  };

  const reset = () => {
    form.reset();
    update();
  };
  const clearAndFocus = () => {
    reset();
    search.focus();
  };

  // Open the game, its contributor records and the observation a link names.
  const revealFragment = () => {
    let id;
    try {
      id = decodeURIComponent(window.location.hash.slice(1));
    } catch {
      return;
    }
    const target = id && document.getElementById(id);
    if (!target || !target.closest(".game, .label-group")) return;
    if (target.closest("[hidden]")) reset();
    for (let parent = target.parentElement?.closest("details"); parent; parent = parent.parentElement?.closest("details")) {
      parent.open = true;
    }
    if (target.matches("details")) target.open = true;
    const game = target.matches(".game") ? target : null;
    const details = game?.querySelector(":scope > details");
    if (details) details.open = true;
    const focusable = target.matches("details") ? target.querySelector(":scope > summary") : details?.querySelector(":scope > summary");
    focusable?.focus({ preventScroll: true });
    target.scrollIntoView({ block: "start" });
  };

  form.addEventListener("submit", (event) => event.preventDefault());
  search.addEventListener("input", update);
  search.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && search.value) {
      event.preventDefault();
      reset();
    }
  });
  status.addEventListener("change", update);
  clear.addEventListener("click", clearAndFocus);
  emptyClear.addEventListener("click", clearAndFocus);
  document.addEventListener("keydown", (event) => {
    if (event.key !== "/" || event.defaultPrevented || event.metaKey || event.ctrlKey || event.altKey) return;
    if (event.target.closest?.("input, select, textarea, [contenteditable]")) return;
    event.preventDefault();
    search.focus();
  });
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const anchor = event.target.closest?.('a[href^="#observation-"], a[href^="#game-"]');
    // Following the current fragment does not emit hashchange, and the
    // target may have been hidden or closed since.
    if (anchor && anchor.getAttribute("href") === window.location.hash) revealFragment();
  });
  window.addEventListener("hashchange", revealFragment);
  update();
  form.hidden = false;
  summary.hidden = false;
  revealFragment();
})();
