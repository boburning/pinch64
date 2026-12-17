// SPDX-License-Identifier: GPL-3.0-or-later
"use strict";

// Filter the static list in place. No filenames or search terms leave this page.
(() => {
  const form = document.querySelector(".catalog-filters");
  const { query, scope, result } = form.elements;
  const clear = form.querySelector("button");
  const summary = document.querySelector(".filter-summary");
  const list = document.getElementById("archives");
  const normalize = s => s.toLowerCase().replace(/’/gu, "'");
  const fold = s => normalize(s).normalize("NFKD").replace(/\p{M}/gu, "").replace(/'/gu, "")
    .replace(/[^\p{L}\p{N}]+/gu, " ").trim();
  const exact = new Map();
  const rows = Array.from(list.children, row => {
    const name = row.querySelector("strong").textContent;
    exact.set(normalize(name), row);
    exact.set(normalize(row.dataset.file), row);
    return { row, text: fold(name + " " + row.dataset.file), id: row.id.slice("archive-".length) };
  });
  // Preserve the current view on Back without including searches in URLs or requests.
  let family = "";
  if (history.state?.catalog) {
    const saved = history.state.catalog;
    query.value = saved.query;
    scope.value = saved.scope;
    result.value = saved.result;
    family = saved.family;
    history.replaceState(null, "");
  }
  document.addEventListener("click", event => {
    if (event.target.closest("a[href^='index.html']")) {
      history.replaceState({ catalog: { query: query.value, scope: scope.value, result: result.value, family } }, "");
    }
  });
  const update = () => {
    const search = query.value.trim();
    const match = exact.get(normalize(search));
    const archive = /^#(\d+)$/u.exec(search);
    const terms = fold(search).split(" ");
    let visible = 0;
    for (const { row, text, id } of rows) {
      const group = row.dataset.family;
      const fits = archive ? archive[1] === id : match ? row === match : search === id || terms.every(t => text.includes(t));
      row.hidden = !fits || (family && group !== family) || (result.value && row.dataset.result !== result.value)
        || (scope.value && (group ? "retail" : "other") !== scope.value);
      if (!row.hidden) visible++;
    }
    clear.disabled = !(search || family || result.value || scope.value);
    const count = visible.toLocaleString("en-US");
    summary.textContent = (family ? "Related retail editions · " : "") +
      (visible ? count + (visible === 1 ? " release" : " releases") : "No matching releases. Clear filters or try another name.");
  };
  const reset = (group = "") => {
    form.reset();
    family = group;
    update();
    query.focus({ preventScroll: true });
    form.scrollIntoView({ block: "start" });
  };
  form.addEventListener("submit", event => event.preventDefault());
  form.addEventListener("input", update);
  form.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.preventDefault();
      reset();
    }
  });
  clear.addEventListener("click", () => reset());
  list.addEventListener("click", event => {
    if (event.target.matches("button[data-family]")) reset(event.target.dataset.family);
  });
  for (const button of list.querySelectorAll("button")) button.hidden = false;
  form.hidden = false;
  update();
})();
