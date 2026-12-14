// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

(() => {
  const form = document.getElementById("compatibility-filters");
  const search = document.getElementById("game-search");
  const level = document.getElementById("evidence-level");
  const outcome = document.getElementById("evidence-outcome");
  const clear = document.getElementById("clear-filters");
  const emptyClear = document.getElementById("empty-clear-filters");
  const summary = document.getElementById("filter-summary");
  const empty = document.getElementById("filter-empty");
  const games = [...document.querySelectorAll(".game")].map((element) => ({
    element,
    searchText: (element.dataset.search || "").toLocaleLowerCase(),
    observations: [...element.querySelectorAll(".observation")],
  }));

  if (!form || !search || !level || !outcome || !clear || !emptyClear || !summary || !empty || !games.length) return;

  const observations = games.flatMap((game) => game.observations);
  const addOptions = (select, values) => {
    [...new Set(values)].filter(Boolean).sort((a, b) => a.localeCompare(b)).forEach((value) => {
      const option = document.createElement("option");
      option.value = value;
      option.textContent = value.charAt(0).toLocaleUpperCase() + value.slice(1);
      select.append(option);
    });
  };
  addOptions(level, observations.map((record) => record.dataset.level));
  addOptions(outcome, observations.map((record) => record.dataset.outcome));

  const update = () => {
    const terms = search.value.trim().toLocaleLowerCase().split(/\s+/u).filter(Boolean);
    let visibleGames = 0;
    let visibleObservations = 0;

    for (const game of games) {
      const titleMatches = terms.every((term) => game.searchText.includes(term));
      let matchingObservations = 0;
      for (const record of game.observations) {
        // Level and outcome must describe the same observation.
        const matches = titleMatches && (!level.value || record.dataset.level === level.value)
          && (!outcome.value || record.dataset.outcome === outcome.value);
        record.hidden = !matches;
        if (matches) matchingObservations += 1;
      }
      const untestedRecordMatches = titleMatches && !game.observations.length && !level.value && !outcome.value;
      game.element.hidden = !matchingObservations && !untestedRecordMatches;
      if (!game.element.hidden) visibleGames += 1;
      visibleObservations += matchingObservations;
    }

    clear.disabled = !search.value && !level.value && !outcome.value;
    empty.hidden = visibleGames > 0;
    summary.textContent = `Showing ${visibleGames} revision ${visibleGames === 1 ? "record" : "records"} and ${visibleObservations} ${visibleObservations === 1 ? "observation" : "observations"}.`;
  };

  const reset = () => {
    form.reset();
    update();
  };
  const clearAndFocus = () => {
    reset();
    search.focus();
  };

  const revealFragment = () => {
    let id;
    try {
      id = decodeURIComponent(window.location.hash.slice(1));
    } catch {
      return;
    }
    const target = document.getElementById(id);
    if (!target || !target.matches("details.observation")) return;
    const game = target.closest(".game");
    if (target.hidden || game?.hidden) reset();
    target.open = true;
    target.querySelector("summary")?.focus({ preventScroll: true });
    target.scrollIntoView({ block: "start" });
  };

  form.addEventListener("submit", (event) => event.preventDefault());
  search.addEventListener("input", update);
  level.addEventListener("change", update);
  outcome.addEventListener("change", update);
  clear.addEventListener("click", clearAndFocus);
  emptyClear.addEventListener("click", clearAndFocus);
  document.addEventListener("click", (event) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const anchor = event.target.closest?.('a[href^="#observation-"]');
    // Clicking the current fragment does not emit hashchange. It may have
    // become hidden by filters since the last time it was followed.
    if (anchor && anchor.getAttribute("href") === window.location.hash) revealFragment();
  });
  window.addEventListener("hashchange", revealFragment);
  update();
  form.hidden = false;
  summary.hidden = false;
  const inventorySummary = document.querySelector("#compatibility-records > .inventory-summary");
  if (inventorySummary) inventorySummary.hidden = true;
  revealFragment();
})();
